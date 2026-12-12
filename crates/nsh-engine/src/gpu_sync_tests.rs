// MagicTutor fork: 同步 GPU 帧提交、IOSurface 零拷贝采集与无轮询唤醒回归测试；退场条件：上游 GpuViews 原生支持同步帧提交后可移除。
use std::time::{Duration, Instant};

use nsh_core::geometry::{px, size};
use nsh_gpu::{GpuFrame, GpuRenderer, GpuSource, JsonValue};

use super::{GpuViews, PixelFormat, tests::{fill, wait_for_frame}};

#[test]
fn same_frame_tick_lags_behind_prop_update() {
    let mut views = GpuViews::new(PixelFormat::Rgba);
    let (source, _) = fill();
    views.set(1, Some(source));
    views.set_size(1, size(px(2.0), px(2.0)), 1.0);
    if !wait_for_frame(&mut views) {
        return; // No GPU here.
    }
    // 更新 props 后立即在同一帧内调用 tick：旧异步路径在首次 tick 只发送 Command::Frame，同帧拿不到新帧
    views.set_props(1, &[("red".into(), Some(JsonValue::from(1.0)))]);
    let mut changed_same_frame = false;
    views.tick(|id| changed_same_frame |= id == 1);
    assert!(
        !changed_same_frame,
        "旧 tick 异步管线在同帧内拿不到新帧，必然导致 1~2 帧相位滞后"
    );

    // 等待刚才 tick 的异步帧完成，再验证 flush_sync 能够在单次调用同帧内立刻拿到新帧（0 帧相位误差）
    while views.wants_frame() {
        views.tick(|_| {});
        std::thread::sleep(Duration::from_millis(2));
    }
    views.set_props(1, &[("red".into(), Some(JsonValue::from(0.0)))]);
    let mut synced_same_frame = false;
    views.flush_sync(Duration::from_millis(200), |id| {
        synced_same_frame |= id == 1
    });
    assert!(
        synced_same_frame,
        "flush_sync 应在同一帧内立即完成渲染并采集新帧"
    );
    let px_bytes = views
        .with_frame(1, |f| f.rows().flatten().copied().collect::<Vec<_>>())
        .unwrap();
    assert_eq!(&px_bytes[..4], &[0, 0, 0, 255]);
}

#[cfg(target_vendor = "apple")]
#[test]
fn flush_sync_delivers_iosurface_in_same_call() {
    let mut views = GpuViews::new(PixelFormat::Rgba);
    let (source, _) = fill();
    views.set(1, Some(source));
    views.show_on_surfaces(1, true);
    views.set_size(1, size(px(64.0), px(64.0)), 2.0);
    if !wait_for_frame(&mut views) {
        return; // No GPU here.
    }
    if views.with_surface(1, |_| ()).is_none() {
        return; // Surface sharing unavailable on this device.
    }
    for i in 0..20 {
        let red = if i % 2 == 0 { 1.0 } else { 0.0 };
        views.set_props(1, &[("red".into(), Some(JsonValue::from(red)))]);
        let mut changed = false;
        views.flush_sync(Duration::from_millis(50), |id| changed |= id == 1);
        assert!(
            changed,
            "IOSurface 模式下第 {i} 次 flush_sync 应在同帧内完成渲染并采集到新 surface"
        );
    }
}

struct HeavyFill {
    red: f64,
    passes: usize,
}

impl GpuRenderer for HeavyFill {
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        if name == "red" {
            self.red = value.and_then(JsonValue::as_f64).unwrap_or(0.0);
        }
    }

    fn render(&mut self, frame: &mut GpuFrame<'_>) {
        let target = frame.target().clone();
        let red = self.red;
        for _ in 0..self.passes {
            let _pass = frame
                .encoder()
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: red,
                                g: 0.0,
                                b: 0.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
        }
    }
}

fn heavy_fill(passes: usize) -> GpuSource {
    nsh_gpu::renderer_source(move || HeavyFill { red: 0.0, passes })
}

#[cfg(target_vendor = "apple")]
#[test]
fn flush_sync_waits_for_in_flight_frame_after_tick() {
    let mut views = GpuViews::new(PixelFormat::Rgba);
    views.set(1, Some(heavy_fill(16)));
    views.show_on_surfaces(1, true);
    views.set_size(1, size(px(1024.0), px(1024.0)), 2.0);
    if !wait_for_frame(&mut views) {
        return; // No GPU here.
    }
    if views.with_surface(1, |_| ()).is_none() {
        return; // Surface sharing unavailable on this device.
    }
    for i in 0..10 {
        let red = if i % 2 == 0 { 1.0 } else { 0.0 };
        views.set_props(1, &[("red".into(), Some(JsonValue::from(red)))]);
        // 模拟 Surface::tick 中 frame_callbacks 抢先发送异步 Command::Frame
        views.tick(|_| {});
        let deadline = Instant::now() + Duration::from_millis(50);
        while views.views[&1].needs_render() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let mut collected = false;
        views.flush_sync(Duration::from_millis(50), |id| collected |= id == 1);
        assert!(
            collected,
            "第 {i} 轮：tick 抢先发起异步提交并清零 due 后，flush_sync 仍必须在同帧内等待在途 GPU 帧并采集到新 IOSurface"
        );
    }
}

#[cfg(target_vendor = "apple")]
#[test]
fn flush_sync_three_fullscreen_iosurfaces_every_frame() {
    let mut views = GpuViews::new(PixelFormat::Rgba);
    for id in 1..=3 {
        let (source, _) = fill();
        views.set(id, Some(source));
        views.show_on_surfaces(id, true);
        views.set_size(id, size(px(1400.0), px(820.0)), 2.0);
    }
    if !wait_for_frame(&mut views) {
        return;
    }
    if views.with_surface(1, |_| ()).is_none() {
        return;
    }
    // 等待 2、3 号视图也完成首帧
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5)
        && (2..=3).any(|id| views.with_surface(id, |_| ()).is_none())
    {
        views.tick(|_| {});
        std::thread::sleep(Duration::from_millis(2));
    }
    for i in 0..15 {
        let red = if i % 2 == 0 { 1.0 } else { 0.0 };
        for id in 1..=3 {
            views.set_props(id, &[("red".into(), Some(JsonValue::from(red)))]);
        }
        let mut collected = Vec::new();
        views.flush_sync(Duration::from_millis(20), |id| collected.push(id));
        assert_eq!(
            collected.len(),
            3,
            "第 {i} 轮：3 个全屏 IOSurface 视图应在同帧 flush_sync 中全部完成采集，实际={collected:?}"
        );
    }
}

#[cfg(target_vendor = "apple")]
#[test]
fn flush_sync_wakes_without_1ms_polling_sleep() {
    let mut views = GpuViews::new(PixelFormat::Rgba);
    let (source, _) = fill();
    views.set(1, Some(source));
    views.show_on_surfaces(1, true);
    views.set_size(1, size(px(64.0), px(64.0)), 2.0);
    if !wait_for_frame(&mut views) {
        return; // No GPU here.
    }
    if views.with_surface(1, |_| ()).is_none() {
        return; // Surface sharing unavailable on this device.
    }
    for i in 0..2 {
        views.set_props(1, &[("red".into(), Some(JsonValue::from(i as f64)))]);
        views.flush_sync(Duration::from_millis(33), |_| {});
    }
    let mut samples = Vec::with_capacity(20);
    for i in 0..20 {
        let red = if i % 2 == 0 { 1.0 } else { 0.0 };
        views.set_props(1, &[("red".into(), Some(JsonValue::from(red)))]);
        let t0 = Instant::now();
        let mut changed = false;
        views.flush_sync(Duration::from_millis(33), |id| changed |= id == 1);
        let elapsed = t0.elapsed();
        assert!(changed, "第 {i} 轮 flush_sync 应采集到新 surface");
        samples.push(elapsed);
    }
    samples.sort();
    let median = samples[samples.len() / 2];
    assert!(
        median < Duration::from_micros(900),
        "Metal flush_sync 不应命中 wgpu_hal 1ms sleep 轮询，实际中位数={median:?}, samples={samples:?}"
    );
}
