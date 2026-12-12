//! GPU views: views whose box a renderer of the app's own draws with wgpu
//! ([`nsh_core::gpu`], `MountItem::GpuView`), on the surface's render
//! thread (`nsh_engine::gpu`), shown as the contents of a sublayer under
//! the children.
//!
//! The surface keeps one [`GpuViews`] (made with the first GPU view, which
//! starts the render thread). Its frames go to IOSurfaces
//! ([`GpuViews::show_on_surfaces`]): while any view wants a frame, a draw
//! callback of the surface's display link (the shaders' frame clock) asks
//! for the frames due on every display frame, at each view's size and
//! backing scale, and sets each new frame's IOSurface as its view's layer
//! contents, which the window server shows without a copy. Where a frame
//! has no surface it is read back and shown as a CGImage. The layer is
//! shaped as a shader's fill ([`crate::decor`]: under the children, inside
//! the rounded corners). A view out of sight (a list row scrolled away, a
//! screen under another) renders nothing until it shows again ([`shown`],
//! from [`crate::mount::Mounter::revisit`]). The renderers' events reach
//! the app as the views' `NativeEvent`s.

use std::{rc::Rc, sync::Arc};

use nsh_core::{
    EventKind, EventPayload, JsonValue, NodeId, animation::AnimatedPropValue, canvas::Damage,
    gpu::GpuSource,
};
use nsh_engine::{gpu::GpuViews, shader::PixelFormat};
use objc2::rc::Retained;
use objc2_quartz_core::CALayer;

use crate::{surface::Surface, view::NshView};

/// What a GPU view shows.
pub(crate) struct GpuState {
    /// Shows the frames: a sublayer of the view's layer, under its
    /// children ([`crate::decor`] shapes it).
    layer: Retained<CALayer>,
}

impl GpuState {
    /// The layer the frames show in.
    pub(crate) fn layer(&self) -> &CALayer {
        &self.layer
    }
}

/// The surface's GPU views, and whether its draw callback runs.
pub(crate) struct SurfaceGpu {
    views: Option<GpuViews>,
    /// The GPU views, to size them and tell those out of sight.
    shown: Vec<NshView>,
    ticking: bool,
    // MagicTutor fork: 仅在布局/可见性/尺寸变动后才全量同步 GPU 视图尺寸与可见性，非 GPU 批次走 O(1) 快路径；退场条件：上游内置按脏同步后可移除。
    layout_dirty: bool,
}

impl Default for SurfaceGpu {
    fn default() -> Self {
        Self {
            views: None,
            shown: Vec::new(),
            ticking: false,
            layout_dirty: true,
        }
    }
}

// MagicTutor fork: revisit 检测到节点位置变更时标记 GPU 视图需重检尺寸与可见性；退场条件：上游内置按脏同步后可移除。
pub(crate) fn mark_layout_dirty(surface: &Surface) {
    surface.gpu.borrow_mut().layout_dirty = true;
}

impl SurfaceGpu {
    fn views(&mut self) -> &mut GpuViews {
        // RGBA, as the shaders' frames ([`crate::shader`]).
        self.views
            .get_or_insert_with(|| GpuViews::new(PixelFormat::Rgba))
    }
}

/// Mounts `source`'s renderer on `view` (`None`: it draws nothing of its
/// own).
pub(crate) fn set(surface: &Rc<Surface>, view: &NshView, source: Option<GpuSource>) {
    {
        let mut state = view.state_mut();
        let gpu = state.gpu.get_or_insert_with(|| {
            Box::new(GpuState {
                layer: crate::shader::fill_layer(),
            })
        });
        if source.is_none() {
            // SAFETY: clearing the contents.
            crate::surface::quiet(|| unsafe { gpu.layer.setContents(None) });
        }
    }
    {
        let mut gpu = surface.gpu.borrow_mut();
        gpu.layout_dirty = true;
        if !gpu.shown.contains(view) {
            gpu.shown.push(view.clone());
        }
        let on = source.is_some();
        let views = gpu.views();
        views.set(view.id(), source);
        if on {
            views.show_on_surfaces(view.id(), true);
        }
    }
    // The decoration shapes the layer and adds it to the view's.
    view.restyle();
    start(surface);
}

/// Whether view `id` is a GPU view.
pub(crate) fn has(surface: &Surface, id: NodeId) -> bool {
    surface
        .gpu
        .borrow()
        .views
        .as_ref()
        .is_some_and(|v| v.has(id))
}

/// Props of `view`'s renderer changed; `false` when it is no GPU view.
pub(crate) fn props(
    surface: &Rc<Surface>,
    view: &NshView,
    props: &[(Arc<str>, Option<JsonValue>)],
) -> bool {
    if view.state().gpu.is_none() {
        return false;
    }
    surface.gpu.borrow_mut().views().set_props(view.id(), props);
    // MagicTutor fork: props 仅在 Surface::apply_batch 中调用，同事务末尾由 flush_sync 同步呈现；若同步后仍有在途/动画帧，再由 flush_sync 兜底调用 start(surface)，避免常驻空转 frame_callback 触发 defers_batches() 与异步 Command::Frame 抢跑；退场条件：上游内置同步帧锁后可移除。
    true
}

/// Takes the bound props that moved for GPU views out of `moved` and
/// hands them to their renderers.
pub(crate) fn animated(surface: &Surface, moved: &mut Vec<(NodeId, Arc<str>, AnimatedPropValue)>) {
    let any = {
        let mut gpu = surface.gpu.borrow_mut();
        let Some(views) = gpu.views.as_mut() else {
            return;
        };
        let before = moved.len();
        moved.retain(|(id, name, value)| {
            if !views.has(*id) {
                return true;
            }
            views.set_animated(*id, name, *value);
            false
        });
        moved.len() != before
    };
    if any && let Some(surface) = Surface::with_key(surface.key()) {
        start(&surface);
    }
}

/// Its size changed: a frame of the new size is rendered.
pub(crate) fn resized(surface: &Rc<Surface>, view: &NshView) {
    if view.state().gpu.is_some() {
        surface.gpu.borrow_mut().layout_dirty = true;
        start(surface);
    }
}

/// `view` was deleted: its renderer goes.
pub(crate) fn deleted(surface: &Surface, view: &NshView) {
    if view.state().gpu.is_none() {
        return;
    }
    let mut gpu = surface.gpu.borrow_mut();
    gpu.layout_dirty = true;
    gpu.shown.retain(|v| v != view);
    if let Some(views) = gpu.views.as_mut() {
        views.remove(view.id());
    }
}

/// It can be seen again (after [`crate::mount::Mounter::draw_when_shown`]
/// put it off): renders what it missed.
pub(crate) fn shown(view: &NshView) {
    if view.state().gpu.is_none() {
        return;
    }
    if let Some(surface) = view.surface() {
        surface.gpu.borrow_mut().layout_dirty = true;
        start(&surface);
    }
}

/// The app stopped: its views render no more.
pub(crate) fn clear(surface: &Surface) {
    let mut gpu = surface.gpu.borrow_mut();
    gpu.shown.clear();
    gpu.views = None;
}

/// Sizes the views and, with `sight`, tells those out of sight (shown
/// again through [`shown`]); `true` when one wants a frame. Sight is only
/// decided on a display frame, as shaders do: while mounting, AppKit has
/// not placed the views yet and every one would look out of sight.
fn sync(surface: &Surface, sight: bool) -> bool {
    let root_window = surface.root.ns().window();
    let root_scale = crate::view::backing_scale_of(surface.root.ns()) as f32;
    let hidden = {
        let mut gpu = surface.gpu.borrow_mut();
        let SurfaceGpu {
            views,
            shown,
            layout_dirty,
            ..
        } = &mut *gpu;
        let Some(views) = views.as_mut() else {
            return false;
        };
        let mut hidden = Vec::new();
        for view in shown.iter() {
            let size = view.state().frame.size;
            let ns = view.ns();
            // MagicTutor fork: 同窗口视图复用 root_scale，避免每次 drain 对所有 GpuView 重复调用 -[NSView convertSizeToBacking:]；退场条件：上游缓存 backing_scale 后可移除。
            let scale = if ns.window() == root_window {
                root_scale
            } else {
                crate::view::backing_scale_of(ns) as f32
            };
            views.set_size(view.id(), size, scale);
            let out = sight && !view.shown();
            views.set_hidden(view.id(), out);
            if out {
                hidden.push(view.clone());
            }
        }
        if sight {
            *layout_dirty = false;
        }
        hidden
    };
    if !hidden.is_empty()
        && let Ok(mounter) = surface.mounter.try_borrow()
    {
        for view in &hidden {
            mounter.draw_when_shown(view, Damage::All);
        }
    }
    surface
        .gpu
        .borrow()
        .views
        .as_ref()
        .is_some_and(GpuViews::wants_frame)
}

/// Starts the display link's draw callback while a view wants a frame.
fn start(surface: &Rc<Surface>) {
    if surface.gpu.borrow().ticking || !sync(surface, false) {
        return;
    }
    surface.gpu.borrow_mut().ticking = true;
    surface.add_draw_callback(|surface, _| {
        let go_on = frame(surface);
        if !go_on {
            surface.gpu.borrow_mut().ticking = false;
        }
        go_on
    });
}

/// One frame of the clock: asks for the frames due, shows those done,
/// reports the events; whether to tick again.
fn frame(surface: &Rc<Surface>) -> bool {
    sync(surface, true);
    let mut new = Vec::new();
    let events = {
        let mut gpu = surface.gpu.borrow_mut();
        let SurfaceGpu { views, shown, .. } = &mut *gpu;
        let Some(views) = views.as_mut() else {
            return false;
        };
        views.tick(|id| new.push(id));
        present(views, shown, &new);
        views.take_events()
    };
    dispatch_events(surface, events);
    surface
        .gpu
        .borrow()
        .views
        .as_ref()
        .is_some_and(GpuViews::wants_frame)
}

fn view_label(shown: &[NshView], id: NodeId) -> String {
    if let Some(view) = shown.iter().find(|v| v.id() == id)
        && let Some(test_id) = view
            .state()
            .props
            .as_ref()
            .and_then(|p| p.test_id.as_deref())
    {
        return format!("{id}:{test_id}");
    }
    id.to_string()
}

// MagicTutor fork: 在 CATransaction 事务内同步提交并原子替换所有已就绪 GpuView 图层内容，消除与 CALayer 动画/位移的 2 帧相位撕裂；退场条件：上游合入同步帧锁后可移除。
pub(crate) fn flush_sync(surface: &Rc<Surface>) {
    {
        let gpu = surface.gpu.borrow();
        let Some(views) = gpu.views.as_ref() else {
            return;
        };
        if !gpu.layout_dirty && !views.wants_frame() {
            return;
        }
    }
    let trace = log::log_enabled!(target: "nsh::perf", log::Level::Info);
    let t_sync = trace.then(std::time::Instant::now);
    if !sync(surface, true) {
        return;
    }
    let sync_us = t_sync.map_or(0, |t| t.elapsed().as_micros());
    let mut new = Vec::new();
    let t_wait = trace.then(std::time::Instant::now);
    let mut wait_us: u128 = 0;
    let mut present_us: u128 = 0;
    let events = {
        let mut gpu = surface.gpu.borrow_mut();
        let SurfaceGpu { views, shown, .. } = &mut *gpu;
        let Some(views) = views.as_mut() else {
            return;
        };
        views.flush_sync(std::time::Duration::from_millis(33), |id| new.push(id));
        if let Some(t) = t_wait {
            wait_us = t.elapsed().as_micros();
        }
        let t_present = trace.then(std::time::Instant::now);
        present(views, shown, &new);
        if let Some(t) = t_present {
            present_us = t.elapsed().as_micros();
        }
        views.take_events()
    };
    dispatch_events(surface, events);
    let (still_wants_frame, pending_labels, new_labels, views_len) = {
        let gpu = surface.gpu.borrow();
        let still = gpu.views.as_ref().is_some_and(GpuViews::wants_frame);
        let need_labels = trace && (still || sync_us + wait_us + present_us >= 4000);
        if need_labels {
            let pending = gpu
                .views
                .as_ref()
                .map(|v| {
                    v.pending_view_ids()
                        .into_iter()
                        .map(|id| view_label(&gpu.shown, id))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let news = new
                .iter()
                .map(|&id| view_label(&gpu.shown, id))
                .collect::<Vec<_>>();
            (still, pending, news, gpu.shown.len())
        } else {
            (still, Vec::new(), Vec::new(), gpu.shown.len())
        }
    };
    if still_wants_frame {
        log::warn!(
            target: "nsh::perf",
            "gpu_view_flush_sync_miss new_count={} views={} sync_us={} wait_us={} present_us={} new={:?} pending={:?}",
            new.len(),
            views_len,
            sync_us,
            wait_us,
            present_us,
            new_labels,
            pending_labels
        );
        start(surface);
    } else if trace && sync_us + wait_us + present_us >= 4000 {
        log::info!(
            target: "nsh::perf",
            "gpu_view_flush_sync_slow total_us={} sync_us={} wait_us={} present_us={} new={:?}",
            sync_us + wait_us + present_us,
            sync_us,
            wait_us,
            present_us,
            new_labels
        );
    }
}

fn present(views: &GpuViews, shown: &[NshView], new: &[NodeId]) {
    for id in new {
        let Some(view) = shown.iter().find(|v| v.id() == *id) else {
            continue;
        };
        let state = view.state();
        let Some(layer) = state.gpu.as_ref().map(|g| &g.layer) else {
            continue;
        };
        if views
            .with_surface(*id, |s| crate::shader::show_surface(layer, s))
            .is_none()
        {
            // No surface (no Metal device): the frame read back.
            views.with_frame(*id, |f| crate::shader::show_pixels(layer, f));
        }
    }
}

fn dispatch_events(surface: &Rc<Surface>, events: Vec<(NodeId, Arc<str>, JsonValue)>) {
    for (id, name, data) in events {
        surface.event(
            id,
            EventKind::NativeEvent,
            EventPayload::Native { name, data },
        );
    }
}

// MagicTutor fork: 供 MacNative::canvas_paths 查询 gpu_view() 的测试路径几何；退场条件：上游支持后可移除。
#[cfg(any(feature = "dev", feature = "native-test"))]
pub(crate) fn inspect_paths(surface: &Surface, id: NodeId) -> Option<JsonValue> {
    surface.gpu.borrow().views.as_ref()?.inspect_paths(id)
}
