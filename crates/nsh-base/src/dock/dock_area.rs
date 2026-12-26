//! `DockArea`: a dockable workspace (`gpui-base`'s `DockArea` with its
//! `TabGroup`s), nested splits of tab groups in the center and docks on the
//! left, right and bottom edges, which the user rearranges by dragging
//! tabs, with no look of its own.
//!
//! # The layout is the app's
//!
//! The area renders a [`DockAreaLayout`] (`layout`, controlled, or
//! `defaultLayout`) and reports every edit as the whole new layout
//! (`onLayoutChange`): a tab dragged to another group or to the edge of
//! one, a tab selected, a split or dock resized, a dock opened or closed, a
//! panel added, moved or closed through the ref's methods. A controlled
//! area shows the edit once the app passes the layout back; an
//! uncontrolled one keeps it itself. Edits run on the layout algebra of
//! [`super::PaneTree`] in the core ([`super::area`]: across the trees of the
//! center and the docks), so a drag never waits for JS.
//!
//! # What it renders
//!
//! Each split is a [`crate::ResizablePanelGroup`] of its children (their
//! handles are the `handle` part), each tab group a group frame
//! (`group`) holding its tab bar (`tabBar`, one `tab` per visible panel)
//! and its content frame (`content`), where every panel of the group is
//! placed and only the displayed one shown; each dock a frame (`dock`)
//! across its edge with a [`crate::ResizeHandle`] (`handle` too) on the
//! side facing the center. Every part takes the app's `<part>Class` and
//! `<part>Style`; what is drawn is the app's render functions':
//!
//! - `renderPanel(panel)`: a panel's content, keyed by its id. The core
//!   keeps what the app's function rendered for a key while any element
//!   places it (`core/renders.rs`), so a panel moved to another group or
//!   region, or a tab switched away from, keeps its JS state: its content
//!   moves rather than being made again.
//! - `renderTab(tab)`: what a tab shows; the area wraps it (a press
//!   selects it, a drag moves it; the `tab` role, selected for screen
//!   readers and `selected:` classes). Without one a tab shows the
//!   panel's key.
//! - `renderDropIndicator`, `renderDock`, `renderEmpty`,
//!   `renderDragPreview`: the placeholder where a drag would land, a dock's
//!   own chrome before its layout, what an empty center shows, and what
//!   follows the pointer during a drag.
//!
//! # Drag and drop
//!
//! A tab is dragged with the core's touch responder (`tab_group.rs`): by
//! a pointer (a mouse, a trackpad, a pen; any press on the desktops) once
//! it moves a few points, by a finger after a long press (as iPadOS's drag
//! and drop), so a tab strip still scrolls under a swipe; an iPad with a
//! trackpad or a phone-width browser window driven by a mouse drags as a
//! desktop does. On the desktop OSes every press counts as a pointer's (a
//! mouse pressed before the hover is picked again, as Linux and Windows do
//! only on the next move, still drags at once), so a finger on a
//! touchscreen laptop drags without the long press. When the drag starts the area measures every group's tab bar,
//! tabs and content frame in the root view's coordinates; each move
//! resolves the target from them (the tab strip inserts at the slot under
//! the pointer, a content frame merges in its middle and splits at its
//! edges: [`super::DropPlaceholderBounds`], `split_placement_at`), shows
//! the drop indicator part over that group (an overlay above the area, so
//! the handles' lines never cover it), and the release applies one
//! move. A locked area, a zoomed one, and the center's last panel when
//! nothing sits beside its group drag nothing. A dock's last panel can be
//! dragged out: the dock, empty, then takes no room (it keeps its `open`
//! and size, and shows again when a panel is added to it).
//!
//! # Its bounds
//!
//! The area is as big as its parent makes it and never more: its root
//! clips and takes no minimum from its content, a dock shows at its size
//! clamped to what the area leaves it (`DockSizing::clamp`, the center's
//! minimum kept) and shrinks with the rest when even that does not fit, and
//! the splits' minimum sizes yield to a group smaller than their sum.
//!
//! # Compact width
//!
//! Below 600 points of the area's own width, as it is laid out (phones,
//! narrow split views, windows and containers: NSH is embedded, so a dock
//! in a narrow pane of a wide window is compact too; the window's width
//! stands in until the area is laid out; `compact` decides instead when
//! set) the layout keeps its data
//! and changes its presentation (`compact.rs`): the center shows one tab
//! group at a time, its tab bar listing every center panel; the side docks
//! are drawers over the center from their edge and the bottom dock a sheet,
//! one presented at a time (none at first: `toggleDock` presents one),
//! dismissed by a press on its backdrop, Escape or back; the layout's
//! `open` stays the full presentation's. A drag there only reorders tabs.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use nsh_core::{
    element::{
        LayoutAnimation, LayoutCurve, LayoutTransition, Renderer, Style,
        desktop::{WindowRef, current_window},
        watch_measure,
    },
    geometry::{Axis, Bounds, Edges, Point, Points, Size},
    prelude::*,
};

use super::{
    PANEL_MIN_SIZE,
    area::{Area, Shape},
    dock_placement::DockSizing,
    layout::{InsertTarget, NodeId, PanelId},
    state::DockPlacement,
    value::DockAreaLayout,
};
use crate::resizable::{
    HANDLE_SIZE, HandleEdge, ResizeHandleContext, ShowHandles, resizable_panel,
    resizable_panel_group, resize_handle,
};

/// Below this width of its own the area presents itself compactly.
const COMPACT_WIDTH: Points = px(600.0);

// --- The values JS exchanges ------------------------------------------------

/// A panel, as `renderPanel` renders it.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct DockPanel {
    /// The panel's key, as the layout lists it.
    pub id: PanelId,
}

/// A tab, as `renderTab`, `renderDragPreview`, `renderToolbar` and
/// `renderTabBarPrefix` render it.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct DockTab {
    /// The panel's key.
    pub panel: PanelId,
    /// The id of the tab group it is in.
    pub group: u64,
    /// Its place among the group's visible tabs.
    pub index: usize,
    /// It is the group's displayed tab.
    pub active: bool,
    /// The area would close it (`closePanel`): it is closable, and its
    /// group may give it away.
    pub closable: bool,
    /// Its group is zoomed.
    pub zoomed: bool,
    // MagicTutor fork: 拖拽预览需要源标签的实测尺寸，避免浮动预览与原标签尺寸跳变；退场条件：上游 DockTab 原生透传拖拽预览尺寸。
    /// Source tab width while rendering a drag preview, otherwise zero.
    pub drag_width: f32,
    /// Source tab height while rendering a drag preview, otherwise zero.
    pub drag_height: f32,
}

/// Where a drag would land, as `renderDropIndicator` renders it.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct DockDropIndicator {
    /// The id of the tab group it lands on.
    pub group: u64,
    /// The edge of the group it splits off (`null`: into the group).
    #[prop(skip_none)]
    pub side: Option<Placement>,
    /// The slot in the group's tab bar it goes to, when dropped on the bar.
    /// A drag over a tab bar shows the area's insertion line rather than
    /// the indicator, so `renderDropIndicator` is not called for one and
    /// this is kept for compatibility.
    #[prop(skip_none)]
    pub index: Option<usize>,
}

/// A dock, as `renderDock` renders it.
#[derive(Clone, Debug, PartialEq, JsObject)]
#[non_exhaustive]
pub struct DockInfo {
    /// Its edge.
    pub placement: DockPlacement,
    /// Whether it is open.
    pub open: bool,
    /// Its size across its edge, in points.
    pub size: Points,
    /// Whether dragging its edge below its minimum closes it.
    pub collapsible: bool,
}

impl Default for DockInfo {
    fn default() -> Self {
        Self {
            placement: DockPlacement::Left,
            open: true,
            size: super::Dock::DEFAULT_SIZE,
            collapsible: true,
        }
    }
}

/// What a panel allows (`panels`), the app's counterpart of `gpui-base`'s
/// `Panel` hooks; a panel not listed allows everything.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct DockPanelOptions {
    /// The panel's key.
    pub id: PanelId,
    // MagicTutor fork: 暴露标签的自定义无障碍名称与稳定 test_id，供 CUA 自动化精确定位与语义断言；退场条件：上游 DockPanelOptions 原生支持 tab_label/tab_test_id。
    /// The application-facing name announced for the tab.
    #[prop(skip_none)]
    pub tab_label: Option<SharedString>,
    /// The application's stable test id for the tab.
    #[prop(skip_none)]
    pub tab_test_id: Option<SharedString>,
    /// It may be closed (default true).
    #[prop(skip_none)]
    pub closable: Option<bool>,
    /// Its group may zoom while it is displayed (default true).
    #[prop(skip_none)]
    pub zoomable: Option<bool>,
    /// It shows (default true): a hidden panel keeps its place and comes
    /// back there; a group or split whose panels are all hidden takes no
    /// space.
    #[prop(skip_none)]
    pub visible: Option<bool>,
}

impl DockPanelOptions {
    /// The options of panel `id`, everything allowed.
    pub fn new(id: impl Into<PanelId>) -> Self {
        Self {
            id: id.into(),
            ..Default::default()
        }
    }
}

/// Where `movePanel` puts a panel.
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct DockTarget {
    /// The id of the container it goes to or beside (a tab group's for
    /// `index`).
    pub group: u64,
    /// The edge of `group` it splits off into a new tab group (`null`:
    /// into the tab group).
    #[prop(skip_none)]
    pub side: Option<Placement>,
    /// Its slot among the group's tabs (default: last).
    #[prop(skip_none)]
    pub index: Option<usize>,
    /// It becomes the displayed tab (default true).
    #[prop(skip_none)]
    pub activate: Option<bool>,
    /// Its slot along the new split, in points, when it splits (default:
    /// half of what it lands beside).
    #[prop(skip_none)]
    pub size: Option<Points>,
}

impl DockTarget {
    fn insert_target(&self) -> InsertTarget {
        let node = NodeId::from_u64(self.group);
        match self.side {
            Some(placement) => InsertTarget::Split {
                node,
                placement,
                size: self.size,
            },
            None => InsertTarget::Tabs {
                node,
                ix: self.index,
                activate: self.activate.unwrap_or(true),
            },
        }
    }
}

// --- The component ----------------------------------------------------------

/// The props of [`DockArea`].
#[derive(Debug, Clone, Copy, PartialEq, Props)]
pub struct DockAreaProps {
    /// The layout (controlled): the app owns it, passing back what
    /// `onLayoutChange` reports. Without it the area keeps its own,
    /// starting from `defaultLayout`.
    pub layout: Prop<Option<DockAreaLayout>>,
    /// The layout at first, while `layout` is not set.
    pub default_layout: Prop<Option<DockAreaLayout>>,
    /// Nothing is rearranged: no drags, no drops, no closes.
    #[prop(default)]
    pub locked: Prop<bool>,
    /// The compact presentation (one group in the center, the docks as
    /// drawers and a sheet) when true, the full one when false; by default
    /// compact below 600 points of the area's own width.
    pub compact: Prop<Option<bool>>,
    /// What each panel allows (closable, zoomable, visible), by key.
    #[prop(default)]
    pub panels: Prop<Vec<DockPanelOptions>>,
    /// A panel's content, keyed by its id: it keeps its state as the panel
    /// moves between groups and docks.
    pub render_panel: Prop<Option<Renderer<DockPanel>>>,
    /// What a tab shows (the panel's key without one); the area makes it
    /// the tab: a press selects it, a drag moves it. It is one view inside
    /// the tab, so a row of a title and a close button is a `flex-row` view
    /// of them.
    pub render_tab: Prop<Option<Renderer<DockTab>>>,
    // MagicTutor fork: 在标签列表末尾、可拖拽标签外部挂载操作区（如新建标签按钮）；退场条件：上游 DockArea 原生支持按 group id 渲染 tab_bar_end。
    /// Content following the tabs, outside every draggable tab. Receives
    /// the stable group id (zero for the combined compact bar).
    pub render_tab_bar_end: Prop<Option<Renderer<u64>>>,
    /// The toolbar at the end of a tab group's tab bar, given its displayed
    /// tab: that panel's actions (as a GPUI dock panel's toolbar buttons).
    pub render_toolbar: Prop<Option<Renderer<DockTab>>>,
    /// What a tab group's tab bar starts with, before its tabs, given its
    /// displayed tab: room or controls that stay put while the tabs scroll
    /// (`TabBar::prefix` in GPUI Kit).
    pub render_tab_bar_prefix: Prop<Option<Renderer<DockTab>>>,
    /// What shows where a drag would land, placed over the part of the
    /// group it would take. Not called for a tab bar's slot: there the area
    /// draws an insertion line between the tabs instead.
    pub render_drop_indicator: Prop<Option<Renderer<DockDropIndicator>>>,
    /// A dock's own chrome (a title strip, a collapse button), before its
    /// layout.
    pub render_dock: Prop<Option<Renderer<DockInfo>>>,
    /// What an empty center shows.
    pub render_empty: Prop<Option<Renderer<DockPlacement>>>,
    /// What follows the pointer while a tab is dragged.
    pub render_drag_preview: Prop<Option<Renderer<DockTab>>>,
    /// The classes of each tab group's frame.
    pub group_class: Prop<Option<SharedString>>,
    /// The style of each tab group's frame.
    #[prop(default)]
    pub group_style: Prop<Style>,
    /// The classes of each tab bar: its height, surface and border. Its
    /// tabs are a row in a horizontal scroll view inside it, so tabs that
    /// do not fit scroll; space them with `tab_class`.
    pub tab_bar_class: Prop<Option<SharedString>>,
    /// The style of each tab bar.
    #[prop(default)]
    pub tab_bar_style: Prop<Style>,
    // MagicTutor fork: 桌面浏览器级标签栏交互（压缩不滚动、双域宽分配、重排缓动、按下即选、栏内约束拖拽与声明式拓扑动画）；退场条件：上游 DockArea 原生支持同类标签栏交互策略。
    /// Shrink tabs to share the bar when their requested widths exceed it
    /// (default false). Tabs remain in one fixed row; the bar never scrolls.
    #[prop(default)]
    pub tab_bar_shrink: Prop<bool>,
    /// Explicit two-domain width allocation for regular horizontal tab bars.
    /// Unset keeps the app's intrinsic and flex sizing.
    pub tab_sizing: Prop<Option<super::DockTabSizing>>,
    /// Use a quadratic ease-out reorder animation of this duration in
    /// milliseconds. Without a value, tabs use the default spring.
    pub tab_reorder_duration_ms: Prop<Option<f32>>,
    /// Select tabs on press-down rather than release. Cancelling a drag
    /// restores the selection from before that press.
    #[prop(default)]
    pub tab_select_on_press_down: Prop<bool>,
    /// While dragging over the source horizontal bar, constrain the preview
    /// to its baseline and edges and omit the pane drop indicator there.
    #[prop(default)]
    pub tab_drag_in_bar: Prop<bool>,
    // MagicTutor fork: 声明式局部拓扑布局动画时长（毫秒）：覆盖分屏展开/坍缩、标签增删与关闭宽冻结解冻，自动跳过首帧挂载与连续分隔条拖拽；退场条件：上游 DockArea 原生支持 layout_animation_duration_ms。
    /// Duration in milliseconds for scoped topological layout animations
    /// (split expand/collapse, tab insert/remove, and post-close tab unfreeze).
    /// `None` disables layout animations; continuous handle resizing and
    /// initial mount never animate.
    pub layout_animation_duration_ms: Prop<Option<f32>>,
    /// The classes of each tab (`selected:` for the displayed one).
    pub tab_class: Prop<Option<SharedString>>,
    /// The style of each tab.
    #[prop(default)]
    pub tab_style: Prop<Style>,
    /// The classes of each group's content frame, where its panels show.
    pub content_class: Prop<Option<SharedString>>,
    /// The style of each group's content frame.
    #[prop(default)]
    pub content_style: Prop<Style>,
    /// The classes of the drop indicator.
    pub drop_indicator_class: Prop<Option<SharedString>>,
    /// The style of the drop indicator.
    #[prop(default)]
    pub drop_indicator_style: Prop<Style>,
    /// The classes of the indicator of each handle, between the groups of
    /// a split and at each dock's edge (`group-hover:` and `group-active:`
    /// restyle it while the pointer is over the handle and while it is
    /// dragged).
    pub handle_class: Prop<Option<SharedString>>,
    /// The style of the indicator of each handle.
    #[prop(default)]
    pub handle_style: Prop<Style>,
    /// The classes of the thumb of each handle: a grip centered on its
    /// indicator, drawn upright as on a vertical line and turned a quarter
    /// on a horizontal one (`ResizablePanelGroup`'s `handleThumbClass`).
    pub handle_thumb_class: Prop<Option<SharedString>>,
    /// The style of the thumb of each handle.
    #[prop(default)]
    pub handle_thumb_style: Prop<Style>,
    /// What is inside the indicator of each handle between the groups of a
    /// split, drawn again when the handle's state changes: a grip, an icon
    /// (`ResizablePanelGroup`'s `renderHandle`). The handles at the docks'
    /// edges keep the indicator the classes style.
    pub render_handle: Prop<Option<Renderer<ResizeHandleContext>>>,
    /// What screen readers say for each handle (an `adjustable` element):
    /// what dragging it resizes.
    pub handle_accessibility_label: Prop<Option<SharedString>>,
    /// The classes of each dock's frame.
    pub dock_class: Prop<Option<SharedString>>,
    /// The style of each dock's frame.
    #[prop(default)]
    pub dock_style: Prop<Style>,
    /// Compact: the classes of the side docks' drawers.
    pub drawer_class: Prop<Option<SharedString>>,
    /// Compact: the style of the side docks' drawers.
    #[prop(default)]
    pub drawer_style: Prop<Style>,
    /// Compact: the classes of the bottom dock's sheet.
    pub sheet_class: Prop<Option<SharedString>>,
    /// Compact: the style of the bottom dock's sheet.
    #[prop(default)]
    pub sheet_style: Prop<Style>,
    /// Compact: the classes of the backdrop behind an open drawer or
    /// sheet, which takes the presses that close it.
    pub backdrop_class: Prop<Option<SharedString>>,
    /// Compact: the style of the backdrop.
    #[prop(default)]
    pub backdrop_style: Prop<Style>,
}

/// The events of a [`DockArea`].
#[derive(Debug, Clone, PartialEq, Event)]
#[allow(
    clippy::large_enum_variant,
    reason = "one event per edit, handed on as it is"
)]
pub enum DockAreaEvent {
    /// The layout changed (a drag, a selection, a resize, a dock opened or
    /// closed, a method of the ref): the whole new layout, every id in it.
    /// Pass it back as `layout` (and save it, debounced: it comes on every
    /// edit).
    #[args(layout)]
    LayoutChange(DockAreaLayout),
    /// A panel became, or stopped being, the displayed tab of its group
    /// (a closed dock displays none). Once per change; a panel that leaves
    /// is not told `false`: `onPanelRemove` is its end.
    #[args(panel, active)]
    PanelActiveChange(PanelId, bool),
    /// A panel left the area for good (closed or removed, or not in a new
    /// layout); one moved never hears it.
    #[args(panel)]
    PanelRemove(PanelId),
    /// A group zoomed in (with the panel it displays) or out (`null`).
    #[args(panel)]
    ZoomChange(Option<PanelId>),
    /// A dock opened or closed, as it shows: in the full presentation its
    /// `open` changed; at compact width it was presented as a drawer (a
    /// sheet at the bottom) or dismissed. At first it reports where what
    /// shows differs from the layout's `open` (a compact area presents no
    /// dock), so an app that starts from the layout follows it with this
    /// event alone.
    #[args(placement, open)]
    DockOpenChange(DockPlacement, bool),
    /// Desktop only (macOS, Windows, Linux): a tab was dragged out of the
    /// area's window and released there, outside it. The layout does not
    /// change: to tear the panel off, open a window (`Window.open`, placed
    /// at `screen_point` when there is one) and move the panel into an
    /// area there. `screen_point` is where the pointer lifted, in screen
    /// coordinates (`Window.open`'s `defaultPosition`); `None` where the platform
    /// does not tell a window where it is on screen (Linux). An area in a
    /// modal (a `Dialog`) reports nothing.
    #[args(panel, screen_point)]
    PanelDropOutside(PanelId, Option<Point<Points>>),
}

/// The methods of a [`DockArea`]'s ref.
pub struct DockAreaApi {
    a: AreaCx,
}

#[methods]
impl DockAreaApi {
    // MagicTutor fork: 实时查询标签拖拽或落位动画是否进行中，供宿主在交互期间抑制 hover 高亮闪烁；退场条件：上游 DockAreaApi 原生暴露 tab_motion_active。
    /// Whether a tab is being dragged or its drop/cancel preview is settling.
    /// Reads the live signals so custom tab styles can suppress hover until
    /// the entire pointer interaction has finished.
    pub fn tab_motion_active(&self) -> bool {
        self.a.drag.with(Option::is_some) || self.a.settling.with(Option::is_some)
    }

    /// The layout shown.
    pub fn layout(&self) -> DockAreaLayout {
        self.a.area.get_untracked().to_layout()
    }

    /// Adds panel `panel` to region `placement` (default the center): into
    /// its first tab group, displayed; a dock missing there is made,
    /// `size` across. A panel the area holds moves there.
    pub fn add_panel(
        &self,
        panel: PanelId,
        placement: Option<DockPlacement>,
        size: Option<Points>,
    ) {
        let placement = placement.unwrap_or(DockPlacement::Center);
        self.a.edit(|area| area.add_panel(panel, placement, size));
    }

    /// Removes panel `panel`, whatever its options say.
    pub fn remove_panel(&self, panel: PanelId) {
        if self.a.has_panel("removePanel", &panel) {
            self.a.edit(|area| area.remove_panel(panel.as_str()));
        }
    }

    /// Closes panel `panel` as its tab would: unless the area is locked,
    /// the panel is not closable, or it is the last panel of a group with
    /// nothing beside it.
    pub fn close_panel(&self, panel: PanelId) {
        if self.a.has_panel("closePanel", &panel) {
            // MagicTutor fork: 非指针关闭立即解除标签宽冻结；退场条件：上游 DockArea 原生支持双域标签宽冻结策略。
            if let Some(group) = self
                .a
                .area
                .with_untracked(|area| area.group_of_panel(panel.as_str()))
            {
                self.a.clear_group_frozen(group);
            }
            self.a.close(&panel);
        }
    }

    // MagicTutor fork: 指针点击关闭标签时按 Chrome/Safari 习惯冻结剩余标签宽度，保持后续关闭按钮位置不变，指针离开关闭区再解冻；非悬停/触控指针跳过冻结避免移动端永久锁死；退场条件：上游 DockArea 原生支持指针关闭冻结。
    /// Close a tab from a pointer action, keeping following close targets
    /// in place until the pointer leaves the bar's closing region.
    pub fn close_panel_from_pointer(&self, panel: PanelId) {
        if !self.a.has_panel("closePanelFromPointer", &panel)
            || !untracked(|| self.a.closable(&panel))
        {
            return;
        }
        let group = self.a.area.with_untracked(|area| {
            area.group_of_panel(panel.as_str())
                .and_then(|node| area.group(node))
        });
        if let (Some(group), Some(policy)) = (group, self.a.props.tab_sizing.get_untracked())
            && let Some(sizing) = self.a.group_sizing_of(group.node)
        {
            let can_freeze = is_desktop()
                || crate::terminal::is_terminal()
                || sizing.pointer_hovered.get();
            if can_freeze {
                let panels: Vec<_> = group
                    .panels
                    .iter()
                    .filter(|panel| untracked(|| self.a.visible(panel)))
                    .collect();
                if let Some(index) = panels.iter().position(|id| **id == panel) {
                    let active = group
                        .active()
                        .and_then(|active| panels.iter().position(|id| **id == *active))
                        .unwrap_or(0);
                    sizing.frozen.set(policy.after_pointer_close(
                        &sizing.widths.get_untracked(),
                        index,
                        active,
                    ));
                }
            }
        }
        self.a.close(&panel);
    }

    /// Moves panel `panel` to `target` (a panel the area does not hold yet
    /// is added there).
    pub fn move_panel(&self, panel: PanelId, target: DockTarget) {
        let target = target.insert_target();
        let known = match target {
            InsertTarget::Tabs { node, .. } => self.a.has_group("movePanel", node),
            InsertTarget::Split { node, .. } => self.a.has_node("movePanel", node),
        };
        if known {
            self.a.edit(|area| area.move_panel(panel, target));
        }
    }

    /// Puts panel `panel` in a new tab group on the `side` of container
    /// `group`.
    pub fn split_at(&self, group: u64, panel: PanelId, side: Placement) {
        let node = NodeId::from_u64(group);
        if self.a.has_node("splitAt", node) {
            self.a.edit(|area| area.split_at(node, panel, side, None));
        }
    }

    /// Displays panel `panel` in its group.
    pub fn select_panel(&self, panel: PanelId) {
        if self.a.has_panel("selectPanel", &panel) {
            self.a.select(&panel);
        }
    }

    /// Displays tab `index` of tab group `group`.
    pub fn select_tab(&self, group: u64, index: usize) {
        let node = NodeId::from_u64(group);
        if !self.a.has_group("selectTab", node) {
            return;
        }
        let count = self
            .a
            .latest(|area| area.group(node).map_or(0, |group| group.panels.len()));
        if index >= count {
            log::warn!(
                "DockArea.selectTab: tab {index} out of range (group {group} has {count} tabs)"
            );
            return;
        }
        self.a.edit(|area| area.set_active(node, index));
    }

    /// Opens the dock at `placement` when it is closed, closes it when it
    /// is open (unless it is not collapsible). At compact width it
    /// presents the dock as a drawer (a sheet at the bottom), dismissing
    /// the one presented, or dismisses it; the layout stays as it is.
    pub fn toggle_dock(&self, placement: DockPlacement) {
        if self.a.has_dock("toggleDock", placement) {
            let open = self.a.is_dock_open_untracked(placement);
            self.a.set_dock_open(placement, !open);
        }
    }

    /// Opens (`true`) or closes the dock at `placement` (at compact width:
    /// presents or dismisses it, as `toggleDock`).
    pub fn set_dock_open(&self, placement: DockPlacement, open: bool) {
        if self.a.has_dock("setDockOpen", placement) {
            self.a.set_dock_open(placement, open);
        }
    }

    /// Sets the size of the dock at `placement` across its edge (never
    /// below 100 points).
    pub fn set_dock_size(&self, placement: DockPlacement, size: Points) {
        if self.a.has_dock("setDockSize", placement) {
            self.a.edit(|area| area.set_dock_size(placement, size));
        }
    }

    /// Zooms tab group `group` in (it fills the area) or, when it is
    /// zoomed, out; without `group`, the zoomed group out.
    pub fn toggle_zoom(&self, group: Option<u64>) {
        match group {
            Some(group) => {
                let node = NodeId::from_u64(group);
                if self.a.has_group("toggleZoom", node) {
                    self.a.toggle_zoom(node);
                }
            }
            None => self.a.set_zoom(None),
        }
    }

    /// The zoomed tab group's id (`null`: none).
    pub fn zoomed_group(&self) -> Option<u64> {
        self.a.zoomed.get_untracked().map(NodeId::as_u64)
    }

    /// The id of the tab group holding panel `panel`.
    pub fn group_of(&self, panel: PanelId) -> Option<u64> {
        self.a
            .area
            .with_untracked(|area| area.group_of_panel(panel.as_str()))
            .map(NodeId::as_u64)
    }
}

/// A dockable workspace (`gpui-base`'s `DockArea`): splits of tab groups in
/// the center and docks on its left, right and bottom edges, which the
/// user rearranges by dragging tabs between groups, to the edges of a
/// group (a new split) or onto a tab bar, resizes by dragging the splits'
/// and docks' handles, and closes and zooms through the ref. It owns the
/// behavior (the drags, run natively, resizing, selection, the rules of
/// what may move and close, focus of the tab role) and draws nothing: the
/// app's render functions draw the panels and tabs (`renderPanel`, keyed by
/// panel, so a panel keeps its state wherever it moves; `renderTab`) and
/// the optional parts (`renderDropIndicator`, `renderDock`, `renderEmpty`,
/// `renderDragPreview`), and its `<part>Class` / `<part>Style` props style
/// every part. The layout is controlled (`layout` with `onLayoutChange`,
/// or `defaultLayout`). Below 600 points of its own width (or with
/// `compact`) it shows one group at a time and its docks as drawers and a
/// sheet.
#[component(methods = DockAreaApi)]
pub fn DockArea(props: DockAreaProps, cx: Scope<DockAreaEvent>) -> impl IntoElement {
    let a = AreaCx::new(props, move |event| cx.emit(event), true);
    cx.methods(DockAreaApi { a });
    area_view(a)
}

/// The view of area `a`: what `DockArea` renders, and what another
/// component of `nsh/base` built on the area renders in its own view
/// (`SplitView`), so the slots it places in the panels are its own.
pub(crate) fn area_view(a: AreaCx) -> View {
    a.watch();
    super::tab_group::cancel_drag_on_escape(a);
    let me = element_ref();
    // Where it is in its root view, in the batch that moves it (also when
    // a container around it moved it without changing its frame).
    watch_measure(
        move || me.node(),
        move |m: &Measurement, root: Size<Points>| {
            a.root.replace(root);
            // A terminal sizes the area by its content (a row or two), not
            // its parent: the drawers keep the window's edges there, or the
            // sheet would sit above the area's top, off the screen.
            if crate::terminal::is_terminal() {
                return;
            }
            a.insets.set(Edges {
                top: m.page.y,
                right: root.width - (m.page.x + m.frame.size.width),
                bottom: root.height - (m.page.y + m.frame.size.height),
                left: m.page.x,
            });
        },
    );
    // Its size is its parent's: what it holds never makes it bigger (no
    // minimum from its content), and what does not fit is clipped.
    view()
        .element_ref(&me)
        .relative()
        .flex_row()
        .overflow_hidden()
        .min_w(px(0.0))
        .min_h(px(0.0))
        // A terminal keeps no percentage height for a box of content: the
        // area grows into its parent's room instead.
        .when(crate::terminal::is_terminal(), |v| v.flex_grow(1.0))
        .on_layout(move |frame: &Bounds<Points>| a.size.set(frame.size))
        .child(
            // MagicTutor fork: 包裹内容根节点以承载局部拓扑 LayoutAnimation，不影响上层拖拽预览与落区指示层；退场条件：上游 DockArea 原生支持局部布局动画。
            view()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .element_ref(&a.content_ref)
                .child(
                    when(
                        move || a.compact.get(),
                        move || super::compact::compact_view(a),
                    )
                    .otherwise(move || regular_view(a)),
                ),
        )
        .child(super::tab_group::drop_indicator(a))
        .child(super::tab_group::drop_line(a))
        .child(drag_preview(a))
}

// --- The area's state -------------------------------------------------------

/// What a drag of a tab is about, and where it would land.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TabDrag {
    pub(crate) panel: PanelId,
    /// The group it came from (`None`: the compact strip's).
    pub(crate) source: Option<NodeId>,
    /// The pointer, in the root view's coordinates.
    pub(crate) pointer: Point<Points>,
    // MagicTutor fork: 记录拖拽起点、源标签几何、按下前激活面板以及异步测量中的延迟落位，防止快速拖放因测量未完成而静默取消；退场条件：上游 TabDrag 原生维护这些字段。
    pub(crate) origin: Point<Points>,
    pub(crate) source_bounds: Option<Bounds<Points>>,
    pub(crate) original_active: Option<PanelId>,
    pub(crate) measuring: bool,
    pub(crate) pending_drop: Option<Point<Points>>,
    pub(crate) target: Option<DropAt>,
}

// MagicTutor fork: 标签放下/取消后的落位缓动状态与相邻标签布局补偿；退场条件：上游 DockArea 原生支持拖拽预览落位动画。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SettlingTab {
    pub(crate) panel: PanelId,
    pub(crate) source_bounds: Bounds<Points>,
    pub(crate) start: Point<Points>,
    pub(crate) target: Option<Point<Points>>,
    pub(crate) generation: u64,
    pub(crate) committed: bool,
    pub(crate) layout_offsets: Vec<(PanelId, Point<Points>)>,
}

/// Where a drag would land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DropAt {
    pub(crate) group: NodeId,
    pub(crate) side: Option<Placement>,
    pub(crate) index: Option<usize>,
    // MagicTutor fork: 记录视觉标签栏内的槽位索引，供实时重排位移动画与双域宽补偿计算；退场条件：上游 DropAt 原生区分视觉栏槽位。
    /// The slot among every tab in the visual bar. It differs from
    /// `index` in compact mode, where one bar lists several groups.
    pub(crate) bar_index: Option<usize>,
    /// The group's content frame, in the root view's coordinates.
    pub(crate) content: Bounds<Points>,
    /// Over a tab bar (`index` some): the insertion line at the slot, in
    /// the root view's coordinates, drawn instead of the drop indicator
    /// (`tab_group.rs` `slot_line`).
    pub(crate) line: Option<Bounds<Points>>,
}

/// The views of a tab group a drag measures: its tab bar, its tabs and
/// its content frame (`None` group: the compact strip).
#[derive(Clone)]
pub(crate) struct GroupRefs {
    pub(crate) group: Option<NodeId>,
    pub(crate) bar: ElementRef,
    pub(crate) content: Option<ElementRef>,
    pub(crate) tabs: Rc<RefCell<Vec<(PanelId, ElementRef)>>>,
}

// MagicTutor fork: 标签组双域宽分配、指针关闭冻结与悬停指针状态；退场条件：上游 DockArea 原生内置双域宽分配。
#[derive(Clone, Copy)]
pub(crate) struct GroupTabSizing {
    pub(crate) frozen: Signal<Option<f32>>,
    pub(crate) widths: Memo<Vec<f32>>,
    pub(crate) pointer_hovered: Stored<bool>,
}

/// A group's measured views, in the root view's coordinates.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Zone {
    pub(crate) group: Option<NodeId>,
    pub(crate) bar: Option<Bounds<Points>>,
    pub(crate) content: Option<Bounds<Points>>,
    pub(crate) tabs: Vec<(PanelId, Bounds<Points>)>,
}

/// A dock's size while its handle is dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DockDrag {
    placement: DockPlacement,
    from: Points,
    raw: Points,
}

/// Where an area's events go: the `DockArea`'s scope, or the component of
/// `nsh/base` that renders the area in its own view (`SplitView`).
pub(crate) type AreaEmit = Rc<dyn Fn(DockAreaEvent)>;

/// Per-column min/max size constraints for components built on [`AreaCx`]
/// (`SplitView`). Plain `DockArea` leaves bounds unset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SizeBounds {
    pub(crate) min: Points,
    pub(crate) max: Option<Points>,
}

impl Default for SizeBounds {
    fn default() -> Self {
        Self {
            min: PANEL_MIN_SIZE,
            max: None,
        }
    }
}

/// Optional per-column bounds for [`AreaCx`]: the left dock, and the center
/// split's child that holds only the named panel. The owner names the panel,
/// so the area knows nothing of what its panels are.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct AreaBounds {
    pub(crate) left: SizeBounds,
    pub(crate) center_panel: Option<(&'static str, SizeBounds)>,
}

/// What the area's views and listeners share (`Copy`: handles).
#[derive(Clone, Copy)]
pub(crate) struct AreaCx {
    // MagicTutor fork: 保留组件 Owner 供取消拖拽后的异步测量任务在有效响应式作用域内 spawn；退场条件：上游 AreaCx 原生处理落位异步测量作用域。
    pub(crate) owner: Owner,
    pub(crate) props: DockAreaProps,
    emit: Stored<AreaEmit>,
    /// The user resizes the splits and the docks by their handles. Off for
    /// an area whose sizes its owner keeps (`SplitView`): its splits and
    /// docks have no handles (`ShowHandles`).
    pub(crate) resizable: bool,
    /// The layout shown: the app's, or the area's own.
    pub(crate) area: Memo<Area>,
    own: Signal<Area>,
    pub(crate) zoomed: Signal<Option<NodeId>>,
    pub(crate) drag: Signal<Option<TabDrag>>,
    // MagicTutor fork: 拖拽落位动画状态与拖拽代次计数，防止异步测量竞态污染后续拖拽；退场条件：上游 DockArea 原生支持落位动画与代次防护。
    pub(crate) settling: Signal<Option<SettlingTab>>,
    pub(crate) drag_generation: Stored<u64>,
    pub(crate) zones: Stored<Vec<Zone>>,
    pub(crate) refs: Stored<Vec<GroupRefs>>,
    // MagicTutor fork: 独立登记各常规标签组的双域宽分配状态，保持 GroupRefs 与 compact.rs 与上游完全一致；退场条件：上游 DockArea 原生内置双域宽分配。
    group_sizing: Stored<Vec<(NodeId, GroupTabSizing)>>,
    pub(crate) compact: Memo<bool>,
    /// Compact: the center group shown.
    pub(crate) current: Signal<Option<NodeId>>,
    /// Compact: the dock presented as a drawer or the sheet, at most one;
    /// none whenever the area becomes compact. The layout's `open` is the
    /// full presentation's and compact leaves it alone.
    pub(crate) presented: Signal<Option<DockPlacement>>,
    /// The area's size.
    size: Signal<Size<Points>>,
    /// How far the area's edges are from those of its root view (the
    /// window's content, a modal, the surface): what the compact
    /// presentation's drawers and backdrops, laid out against the root
    /// view, keep inside the area by. Zero until it is laid out.
    pub(crate) insets: Signal<Edges<Points>>,
    dock_drag: Signal<Option<DockDrag>>,
    /// Bumped each time the drop indicator's or the insertion line's
    /// overlay is first laid out (a commit after it opened): the key of the
    /// drag preview's row, which mounts the preview again, above them.
    pub(crate) indicator_shown: Signal<u32>,
    /// The last edit of a controlled area, until the app passes a layout.
    pending: Stored<Option<Area>>,
    /// A dock opened in the full presentation in this turn: presented if
    /// the area becomes compact in the same turn (#5386).
    opened: Stored<Option<DockPlacement>>,
    /// The size of the area's root view (the window's content, a modal),
    /// whose coordinates a drag's pointer is in: a release past it is
    /// outside the window. Zero until it is laid out.
    pub(crate) root: Stored<Size<Points>>,
    /// The window the area renders in, kept while rendering: where a tab
    /// released outside it lands on screen.
    window: Stored<WindowRef>,
    /// Optional per-column min/max bounds (`SplitView`).
    bounds: Option<Memo<AreaBounds>>,
    // MagicTutor fork: 指向内容区根节点以派发局部作用域 LayoutAnimation，不影响浮动拖拽预览与落区指示层；退场条件：上游 DockArea 原生支持局部布局动画。
    content_ref: ElementRef,
}

impl AreaCx {
    /// An area of `props` reporting its events to `emit`; `resizable` lets
    /// the user resize its splits and docks.
    pub(crate) fn new(
        props: DockAreaProps,
        emit: impl Fn(DockAreaEvent) + 'static,
        resizable: bool,
    ) -> Self {
        Self::with_bounds(props, emit, resizable, None)
    }

    /// Like [`Self::new`], with reactive min/max bounds for the left dock
    /// and `"content"` split column (`SplitView`).
    pub(crate) fn with_bounds(
        props: DockAreaProps,
        emit: impl Fn(DockAreaEvent) + 'static,
        resizable: bool,
        bounds: Option<Memo<AreaBounds>>,
    ) -> Self {
        let dock_min = move |placement: DockPlacement| match (bounds, placement) {
            (Some(b), DockPlacement::Left) => b.get().left.min,
            _ => PANEL_MIN_SIZE,
        };
        let own = signal(untracked(|| {
            Area::from_layout_with_dock_min(
                &props.default_layout.get().unwrap_or_default(),
                dock_min,
            )
        }));
        // The last layout the app passed, as the area read it: ids and all.
        let passed = stored(None::<DockAreaLayout>);
        let area = computed(move || match props.layout.get() {
            Some(layout) => {
                // A layout written without ids keeps the identity of the
                // containers it continues, not a new one on every pass.
                let layout = match passed.with(|prior| prior.clone()) {
                    Some(prior) => layout.keeping_ids_of(&prior),
                    None => layout,
                };
                let area = Area::from_layout_with_dock_min(&layout, dock_min);
                passed.replace(Some(area.to_layout()));
                area
            }
            None => own.get(),
        });
        let size = signal(Size::<Points>::default());
        // The area's own width (NSH is embedded: a dock in a narrow
        // container is compact too); the window's until it is laid out.
        let compact = computed(move || {
            props.compact.get().unwrap_or_else(|| {
                let width = size.get().width;
                let width = if width > Points::ZERO {
                    width
                } else {
                    window().width
                };
                width < COMPACT_WIDTH
            })
        });
        let emit: AreaEmit = Rc::new(emit);
        Self {
            owner: Owner::current(),
            props,
            emit: stored(emit),
            resizable,
            area,
            own,
            zoomed: signal(None),
            drag: signal(None),
            settling: signal(None),
            drag_generation: stored(0),
            zones: stored(Vec::new()),
            refs: stored(Vec::new()),
            group_sizing: stored(Vec::new()),
            compact,
            current: signal(None),
            presented: signal(None),
            size,
            insets: signal(Edges::default()),
            dock_drag: signal(None),
            indicator_shown: signal(0),
            pending: stored(None),
            opened: stored(None),
            root: stored(Size::default()),
            window: stored(current_window()),
            bounds,
            content_ref: element_ref(),
        }
    }

    /// Where `pointer` (in the root view's coordinates) is on screen: the
    /// window's content origin plus it. `None` where the platform does not
    /// tell a window its position (Linux: GTK on Wayland, and GTK 4 on X11
    /// too, reports its content at the origin) or the window has not
    /// reported its state yet.
    pub(crate) fn screen_point(self, pointer: Point<Points>) -> Option<Point<Points>> {
        if !matches!(
            os(),
            nsh_core::platform::Os::MacOs | nsh_core::platform::Os::Windows
        ) {
            return None;
        }
        let state = self.window.with(|w| untracked(|| w.state()))?;
        Some(state.content_bounds.origin + pointer)
    }

    /// The size of the area's window's content, as the window last
    /// reported it; `None` before it has.
    pub(crate) fn window_content_size(self) -> Option<Size<Points>> {
        let state = self.window.with(|w| untracked(|| w.state()))?;
        Some(state.content_bounds.size)
    }

    fn dock_bounds(self, placement: DockPlacement) -> SizeBounds {
        match (self.bounds, placement) {
            (Some(bounds), DockPlacement::Left) => bounds.get().left,
            _ => SizeBounds::default(),
        }
    }

    fn center_panel_bounds(self) -> Option<(&'static str, SizeBounds)> {
        self.bounds.and_then(|bounds| bounds.get().center_panel)
    }

    /// Reports `event` to whoever renders the area.
    pub(crate) fn emit(self, event: DockAreaEvent) {
        // Called outside the stored value's borrow: a listener may reach the
        // area again.
        let emit = self.emit.get();
        emit(event);
    }

    /// Reads the layout the next edit builds on: the one waiting for the
    /// app to pass it back, else the one shown.
    pub(crate) fn latest<R>(self, f: impl FnOnce(&Area) -> R) -> R {
        match self.pending.with(|p| p.clone()) {
            Some(area) => f(&area),
            None => self.area.with_untracked(f),
        }
    }

    // A ref's command runs when called and cannot throw: an id the layout
    // does not hold does nothing and is logged, never a silent no-op.

    fn has_panel(self, method: &str, panel: &PanelId) -> bool {
        let has = self.latest(|area| area.placement_of_panel(panel.as_str()).is_some());
        if !has {
            log::warn!("DockArea.{method}: no panel `{panel}` in the layout");
        }
        has
    }

    fn has_node(self, method: &str, node: NodeId) -> bool {
        let has = self.latest(|area| area.placement_of_node(node).is_some());
        if !has {
            log::warn!(
                "DockArea.{method}: no group {} in the layout",
                node.as_u64()
            );
        }
        has
    }

    fn has_group(self, method: &str, node: NodeId) -> bool {
        let has = self.latest(|area| area.group(node).is_some());
        if !has {
            log::warn!(
                "DockArea.{method}: no tab group {} in the layout",
                node.as_u64()
            );
        }
        has
    }

    fn has_dock(self, method: &str, placement: DockPlacement) -> bool {
        let has = self.latest(|area| area.dock(placement).is_some());
        if !has {
            log::warn!("DockArea.{method}: the layout has no dock at {placement:?}");
        }
        has
    }

    /// Applies `f` to the layout; when it changed something, reports the
    /// new layout (and the panels that left), keeping it when the app does
    /// not control it.
    pub(crate) fn edit(self, f: impl FnOnce(&mut Area) -> bool) -> bool {
        // Edits made before the app passes the last one back build on it,
        // so several in one turn (a method called in a loop) all count.
        let before = self
            .pending
            .with(|p| p.clone())
            .unwrap_or_else(|| self.area.get_untracked());
        let mut next = before.clone();
        if !f(&mut next) || next == before {
            return false;
        }
        if self.props.layout.get_untracked().is_none() {
            self.own.set(next.clone());
        } else {
            self.pending.replace(Some(next.clone()));
            // An app that does not take it back leaves the layout it has.
            let pending = self.pending;
            set_timeout(std::time::Duration::ZERO, move || {
                pending.replace(None);
            });
        }
        self.emit(DockAreaEvent::LayoutChange(next.to_layout()));
        for panel in before.removed_in(&next) {
            self.emit(DockAreaEvent::PanelRemove(panel));
        }
        true
    }

    // MagicTutor fork: 登记与查询常规标签组的双域标签宽状态，并在组卸载时清理；退场条件：上游 DockArea 原生支持双域标签宽分配。
    pub(crate) fn register_sizing(self, group: NodeId, sizing: GroupTabSizing) {
        self.group_sizing.with(|all| {
            all.retain(|(id, _)| *id != group);
            all.push((group, sizing));
        });
        cleanup(move || {
            self.group_sizing.with(|all| {
                all.retain(|(id, entry)| !(*id == group && entry.frozen == sizing.frozen));
            });
        });
    }

    pub(crate) fn group_sizing_of(self, group: NodeId) -> Option<GroupTabSizing> {
        self.group_sizing.with(|all| {
            all.iter()
                .find(|(id, _)| *id == group)
                .map(|(_, sizing)| *sizing)
        })
    }

    pub(crate) fn clear_group_frozen(self, group: NodeId) {
        if let Some(sizing) = self.group_sizing_of(group) {
            sizing.frozen.set(None);
        }
    }

    // MagicTutor fork: 读取指定面板的 DockPanelOptions（供标签读取 tab_label 与 tab_test_id）；退场条件：上游 DockPanelOptions 原生暴露标签身份与无障碍名。
    pub(crate) fn options(self, panel: &PanelId) -> DockPanelOptions {
        self.props.panels.with(|panels| {
            panels
                .iter()
                .find(|p| p.id == *panel)
                .cloned()
                .unwrap_or_else(|| DockPanelOptions {
                    id: panel.clone(),
                    ..Default::default()
                })
        })
    }

    /// Panel `panel`'s flag `flag` (tracked): on unless `panels` lists the
    /// panel with it off. Read in place, so the checks (several per panel
    /// whenever a group renders) clone nothing.
    fn panel_flag(
        self,
        panel: &PanelId,
        flag: impl FnOnce(&DockPanelOptions) -> Option<bool>,
    ) -> bool {
        self.props.panels.with(|panels| {
            panels
                .iter()
                .find(|options| options.id == *panel)
                .and_then(flag)
                .unwrap_or(true)
        })
    }

    /// Whether panel `panel` shows (tracked).
    pub(crate) fn visible(self, panel: &PanelId) -> bool {
        self.panel_flag(panel, |options| options.visible)
    }

    /// Whether tab group `node`'s tabs can be dragged out of it (tracked).
    pub(crate) fn draggable(self, node: NodeId) -> bool {
        let locked = self.props.locked.get() || self.zoomed.get().is_some();
        self.area
            .with(|area| area.rules(node, locked, |p| self.visible(p)).draggable)
    }

    /// Whether the area would close panel `panel` (tracked).
    pub(crate) fn closable(self, panel: &PanelId) -> bool {
        let Some(node) = self.area.with(|area| area.group_of_panel(panel.as_str())) else {
            return false;
        };
        let locked = self.props.locked.get();
        self.panel_flag(panel, |options| options.closable)
            && !locked
            && self
                .area
                .with(|area| area.rules(node, locked, |p| self.visible(p)).closable)
    }

    pub(crate) fn close(self, panel: &PanelId) {
        if untracked(|| self.closable(panel)) {
            self.edit(|area| area.remove_panel(panel.as_str()));
        }
    }

    pub(crate) fn select(self, panel: &PanelId) {
        if let Some(node) = self
            .area
            .with_untracked(|area| area.group_of_panel(panel.as_str()))
        {
            self.current.set(Some(node));
        }
        self.edit(|area| area.select_panel(panel.as_str()));
    }

    /// Whether the dock at `placement` shows (tracked): open in the layout,
    /// or at compact width presented.
    pub(crate) fn is_dock_open(self, placement: DockPlacement) -> bool {
        if !self.area.with(|area| area.dock(placement).is_some()) {
            return false;
        }
        match self.compact.get() {
            true => self.presented.get() == Some(placement),
            false => self.area.with(|area| area.is_dock_open(placement)),
        }
    }

    /// Whether the dock at `placement` shows no panel (tracked): it takes
    /// no room and presents nothing (`Area::is_dock_empty`).
    pub(crate) fn is_dock_empty(self, placement: DockPlacement) -> bool {
        self.area
            .with(|area| area.is_dock_empty(placement, |p| self.visible(p)))
    }

    pub(crate) fn is_dock_open_untracked(self, placement: DockPlacement) -> bool {
        untracked(|| self.is_dock_open(placement))
    }

    /// Opens or closes the dock at `placement`: an edit of the layout, or
    /// at compact width the presented dock.
    pub(crate) fn set_dock_open(self, placement: DockPlacement, open: bool) {
        if !self.compact.get_untracked() {
            if self.edit(|area| area.set_dock_open(placement, open)) {
                // An app whose `compact` follows the dock being open
                // flips it in this turn: carry the open across.
                self.opened.replace(open.then_some(placement));
                if open {
                    let opened = self.opened;
                    set_timeout(std::time::Duration::ZERO, move || {
                        opened.replace(None);
                    });
                }
            }
            return;
        }
        let has = self
            .area
            .with_untracked(|area| area.dock(placement).is_some());
        let presented = self.presented.get_untracked();
        match open {
            true if has => self.presented.set(Some(placement)),
            false if presented == Some(placement) => self.presented.set(None),
            _ => {}
        }
    }

    pub(crate) fn toggle_zoom(self, node: NodeId) {
        if self.zoomed.get_untracked() == Some(node) {
            self.set_zoom(None);
            return;
        }
        let zoomable = untracked(|| {
            self.area
                .with(|area| area.group(node))
                .is_some_and(|group| {
                    group
                        .active()
                        .is_some_and(|panel| self.panel_flag(panel, |options| options.zoomable))
                })
        });
        if zoomable {
            self.set_zoom(Some(node));
        }
    }

    pub(crate) fn set_zoom(self, node: Option<NodeId>) {
        if self.zoomed.get_untracked() == node {
            return;
        }
        self.zoomed.set(node);
        let panel = node.and_then(|node| {
            self.area
                .with_untracked(|area| area.group(node))
                .and_then(|group| group.active().cloned())
        });
        self.emit(DockAreaEvent::ZoomChange(panel));
    }

    /// The effects that follow the layout: which panels are displayed
    /// (each edge once, deactivations first), the zoom ending with its
    /// group, and active tab drags cancelling when the area locks or zooms.
    fn watch(self) {
        effect(move || {
            self.area.with(|_| ());
            self.pending.replace(None);
        });
        // MagicTutor fork: 统一观察 DockArea 拓扑变化（含外部 layout 变更与内部关窗/拆合），按粒度派发局部作用域 LayoutAnimation，自动跳过首帧挂载与连续分隔条拖拽；退场条件：上游 DockArea 原生支持 layout_animation_duration_ms。
        let prev_topology = stored(None::<AreaTopologySnapshot>);
        effect(move || {
            let now = self.area.with(AreaTopologySnapshot::from_area);
            let Some(old) = prev_topology.replace(Some(now.clone())) else {
                return;
            };
            if old == now {
                return;
            }
            untracked(|| {
                let Some(ms) = self
                    .props
                    .layout_animation_duration_ms
                    .get()
                    .filter(|ms| *ms > 0.0)
                else {
                    return;
                };
                if self.drag.with(Option::is_some) || self.dock_drag.with(Option::is_some) {
                    return;
                }
                let split_changed = old.center_empty != now.center_empty
                    || old.docks_open != now.docks_open
                    || old.groups.len() != now.groups.len()
                    || old
                        .groups
                        .iter()
                        .zip(&now.groups)
                        .any(|((a_id, _), (b_id, _))| a_id != b_id);
                if split_changed {
                    self.content_ref
                        .animate_layout_with(split_layout_animation(ms));
                } else if self.settling.with(Option::is_none) {
                    for ((gid, old_panels), (_, now_panels)) in old.groups.iter().zip(&now.groups) {
                        if old_panels != now_panels {
                            self.animate_group_bar(*gid, tab_layout_animation(ms));
                        }
                    }
                }
            });
        });
        // Entering or leaving the compact presentation presents nothing,
        // but a dock opened in the turn it becomes compact (#5386).
        let was_compact = stored(None::<bool>);
        effect(move || {
            let compact = self.compact.get();
            if was_compact
                .replace(Some(compact))
                .is_some_and(|was| was != compact)
            {
                let carried = self.opened.replace(None).filter(|placement| {
                    compact
                        && self
                            .area
                            .with_untracked(|area| area.dock(*placement).is_some())
                });
                untracked(|| self.presented.set(carried));
            }
        });
        // A presented drawer whose last panel left it is dismissed, so
        // the area reports it closed and the next toggle presents again.
        effect(move || {
            if let Some(placement) = self.presented.get()
                && self.is_dock_empty(placement)
            {
                untracked(|| self.presented.set(None));
            }
        });
        // Each dock's shown state, reported as it changes.
        let shown = stored(None::<[bool; 3]>);
        effect(move || {
            let now = DockPlacement::DOCKS.map(|p| self.is_dock_open(p));
            // At first, against what the layout says (`open`): an app
            // that starts from the layout hears where the area differs
            // (compact from the start shows no dock).
            let before = shown.replace(Some(now)).unwrap_or_else(|| {
                untracked(|| {
                    DockPlacement::DOCKS.map(|p| self.area.with(|area| area.is_dock_open(p)))
                })
            });
            {
                untracked(|| {
                    for (ix, placement) in DockPlacement::DOCKS.into_iter().enumerate() {
                        if before[ix] != now[ix] {
                            self.emit(DockAreaEvent::DockOpenChange(placement, now[ix]));
                        }
                    }
                });
            }
        });
        let told = stored(HashMap::<PanelId, bool>::new());
        effect(move || {
            let now = self.area.with(Area::displayed);
            untracked(|| {
                let mut off = Vec::new();
                let mut on = Vec::new();
                told.with(|told| {
                    let mut ids: Vec<&PanelId> = now.keys().collect();
                    crate::sort::sort_by(&mut ids, |a, b| a.cmp(b));
                    for panel in ids {
                        let active = now[panel];
                        match told.get(panel) {
                            Some(was) if *was == active => {}
                            None if !active => {}
                            _ if active => on.push(panel.clone()),
                            _ => off.push(panel.clone()),
                        }
                    }
                });
                told.replace(now);
                for panel in off {
                    self.emit(DockAreaEvent::PanelActiveChange(panel, false));
                }
                for panel in on {
                    self.emit(DockAreaEvent::PanelActiveChange(panel, true));
                }
            });
        });
        effect(move || {
            let gone = self
                .zoomed
                .get()
                .is_some_and(|node| !self.area.with(|area| area.group(node).is_some()));
            if gone {
                untracked(|| self.set_zoom(None));
            }
        });
        // Locking or zooming the area cancels any active tab drag.
        effect(move || {
            let locked = self.props.locked.get();
            let zoomed = self.zoomed.get().is_some();
            if (locked || zoomed) && self.drag.with_untracked(Option::is_some) {
                untracked(|| self.cancel_drag());
            }
        });
    }

    fn animate_group_bar(self, group_id: NodeId, animation: LayoutAnimation) {
        self.refs.with(|refs| {
            if let Some(entry) = refs.iter().find(|r| r.group == Some(group_id)) {
                entry.bar.animate_layout_with(animation);
            }
        });
    }
}

// MagicTutor fork: DockArea 声明式拓扑快照与局部布局动画曲线；退场条件：上游 DockArea 原生支持 layout_animation_duration_ms。
#[derive(Clone, PartialEq)]
struct AreaTopologySnapshot {
    groups: Vec<(NodeId, Vec<PanelId>)>,
    docks_open: [bool; 3],
    center_empty: bool,
}

impl AreaTopologySnapshot {
    fn from_area(area: &Area) -> Self {
        Self {
            groups: area
                .groups()
                .into_iter()
                .map(|g| (g.node, g.panels))
                .collect(),
            docks_open: DockPlacement::DOCKS.map(|p| area.is_dock_open(p)),
            center_empty: area.center.panels().next().is_none(),
        }
    }
}

fn split_layout_animation(ms: f32) -> LayoutAnimation {
    LayoutAnimation {
        create: Some(LayoutTransition::new(
            LayoutCurve::EaseOut,
            (ms * 0.8).max(120.0),
        )),
        update: Some(LayoutTransition::new(LayoutCurve::EaseOut, ms)),
        delete: Some(LayoutTransition::new(
            LayoutCurve::EaseOut,
            (ms * 0.9).max(120.0),
        )),
    }
}

fn tab_layout_animation(ms: f32) -> LayoutAnimation {
    LayoutAnimation {
        create: Some(LayoutTransition::new(
            LayoutCurve::EaseOut,
            (ms * 0.75).max(110.0),
        )),
        update: Some(LayoutTransition::new(
            LayoutCurve::EaseOut,
            (ms * 0.85).max(120.0),
        )),
        delete: Some(LayoutTransition::new(
            LayoutCurve::EaseOut,
            (ms * 0.75).max(110.0),
        )),
    }
}

// --- The full presentation --------------------------------------------------

fn regular_view(a: AreaCx) -> impl IntoElement {
    let zoomed = move || a.zoomed.get();
    view()
        .flex_1()
        .flex_row()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .child(
            // The layout stays placed while a group is zoomed, so what it
            // shows keeps its state; the zoomed group's own view places
            // that group's panels last, which shows them there.
            view()
                .flex_1()
                .flex_row()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .style_when(move || zoomed().is_some(), |s| s.hidden())
                .child(dock_frame(a, DockPlacement::Left))
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .child(
                            view()
                                .flex_1()
                                .min_h(px(0.0))
                                .child(region(a, DockPlacement::Center)),
                        )
                        .child(dock_frame(a, DockPlacement::Bottom)),
                )
                .child(dock_frame(a, DockPlacement::Right)),
        )
        .child(dynamic(move || {
            zoomed().map(|node| {
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(super::tab_group::tab_group(a, node))
            })
        }))
}

/// The layout of region `placement`: its root container, made again when
/// the root is another one.
pub(crate) fn region(a: AreaCx, placement: DockPlacement) -> AnyElement {
    let root = computed(move || {
        a.area
            .with(|area| area.tree(placement).map(|tree| tree.root().id()))
    });
    let empty = computed(move || {
        a.area.with(|area| {
            area.tree(placement)
                .is_none_or(|tree| tree.panels().next().is_none())
        })
    });
    view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .child(
            when(
                move || empty.get(),
                move || {
                    dynamic(move || {
                        let r = a.props.render_empty.get();
                        r.filter(|_| placement == DockPlacement::Center)
                            .map(|r| r.render("empty", placement).flex_1())
                    })
                },
            )
            .otherwise(move || dynamic(move || root.get().map(|root| node_view(a, root)))),
        )
        .into_element()
}

/// Container `node`: a split of its children, or a tab group. A container
/// is one or the other for as long as its id lives.
pub(crate) fn node_view(a: AreaCx, node: NodeId) -> AnyElement {
    match untracked(|| a.area.with(|area| area.shape(node))) {
        Some(Shape::Split(_)) => split_view(a, node),
        Some(Shape::Tabs) => super::tab_group::tab_group(a, node),
        None => view().into_element(),
    }
}

/// One child of a split: its container, slot size and whether anything in
/// it shows.
#[derive(Clone, Debug, PartialEq)]
struct Slot {
    node: NodeId,
    size: Option<Points>,
    min_size: Points,
    max_size: Option<Points>,
    /// It takes the room the others leave.
    grows: bool,
    visible: bool,
}

fn split_view(a: AreaCx, node: NodeId) -> AnyElement {
    let axis = computed(move || match a.area.with(|area| area.shape(node)) {
        Some(Shape::Split(split)) => split.axis,
        _ => Axis::Horizontal,
    });
    let slots = computed(move || {
        let shape = a.area.with(|area| area.shape(node));
        let Some(Shape::Split(split)) = shape else {
            return Vec::new();
        };
        let center_panel = a.center_panel_bounds();
        let mut slots: Vec<Slot> = split
            .children
            .iter()
            .zip(&split.sizes)
            .map(|(&child, &size)| {
                let (visible, bounds) = a.area.with(|area| {
                    let panels = area.panels_under(child);
                    let visible = panels.iter().any(|panel| a.visible(panel));
                    let bounds = match (center_panel, panels.as_slice()) {
                        (Some((id, bounds)), [panel]) if panel.as_str() == id => bounds,
                        _ => SizeBounds::default(),
                    };
                    (visible, bounds)
                });
                Slot {
                    node: child,
                    size,
                    min_size: bounds.min,
                    max_size: bounds.max,
                    grows: false,
                    visible,
                }
            })
            .collect();
        // The last shown slot takes what the others leave, whatever its
        // size: with every slot sized, the split would end short of its
        // frame once that grows (`gpui-base`'s rule).
        if let Some(last) = slots.iter_mut().rev().find(|slot| slot.visible) {
            last.grows = true;
        }
        slots
    });
    if !a.resizable {
        // The group made next has no handles: nothing drags, adjusts or
        // focuses a boundary the owner keeps (it provides handles again to
        // the panels' content).
        provide_context(ShowHandles(false));
    }
    let mut group = resizable_panel_group();
    // The app's style prop as it is (the setter takes typed styles).
    group.__element().__props_mut().handle_style = a.props.handle_style;
    group.__element().__props_mut().render_handle = a.props.render_handle;
    group.__element().__props_mut().handle_thumb_style = a.props.handle_thumb_style;
    let group = group
        .axis(move || axis.get())
        .handle_class(a.props.handle_class)
        .handle_thumb_class(a.props.handle_thumb_class)
        .handle_accessibility_label(a.props.handle_accessibility_label)
        .on_resize(move |sizes: &Vec<Points>| {
            // The sizes of the visible children, in order: the hidden ones
            // keep theirs.
            let slots = slots.get_untracked();
            let mut sizes = sizes.iter();
            let next: Vec<Option<Points>> = slots
                .iter()
                .map(|slot| match slot.visible {
                    true => sizes.next().copied().or(slot.size),
                    false => slot.size,
                })
                .collect();
            a.edit(|area| area.set_split_sizes(node, next));
        })
        .child(each(
            move || slots.get(),
            |slot: &Slot| slot.node,
            move |slot, _| {
                let child = slot.get_untracked().node;
                resizable_panel()
                    .size(move || slot.with(|s| s.size.filter(|_| !s.grows)))
                    .min_size(move || {
                        slot.with(|s| if s.grows { PANEL_MIN_SIZE } else { s.min_size })
                    })
                    .max_size(move || slot.with(|s| s.max_size.filter(|_| !s.grows)))
                    .visible(move || slot.get().visible)
                    .child(node_view(a, child))
            },
        ));
    group.into_element()
}

// --- Docks ------------------------------------------------------------------

/// The dock at `placement`, while the area has one: a frame as wide (or
/// tall) as the dock, its chrome and its layout, and the handle that
/// resizes it on the side facing the center. A closed dock takes no space
/// and stays placed, hidden, so its panels keep their state.
fn dock_frame(a: AreaCx, placement: DockPlacement) -> AnyElement {
    let has = computed(move || a.area.with(|area| area.dock(placement).is_some()));
    when(
        move || has.get(),
        move || {
            let info = computed(move || {
                a.area.with(|area| {
                    area.dock(placement).map(|pane| DockInfo {
                        placement,
                        open: pane.dock.is_open(),
                        size: pane.dock.size(),
                        collapsible: pane.dock.is_collapsible(),
                    })
                })
            });
            let size = move || match a.dock_drag.get() {
                Some(drag) if drag.placement == placement => {
                    shown_dock_size(a, placement, drag.raw)
                }
                _ => info
                    .get()
                    .map_or(Points::ZERO, |info| fit_dock(a, placement, info.size)),
            };
            // A dock whose last panel left it takes no room until one
            // comes back, open or not.
            let empty = computed(move || a.is_dock_empty(placement));
            let open = move || info.get().is_some_and(|info| info.open) && !empty.get();
            let terminal = crate::terminal::is_terminal();
            let (axis, edge) = match placement {
                DockPlacement::Left => (Axis::Horizontal, HandleEdge::Trailing),
                DockPlacement::Right => (Axis::Horizontal, HandleEdge::Leading),
                _ => (Axis::Vertical, HandleEdge::Leading),
            };
            let sign = if placement == DockPlacement::Left {
                1.0
            } else {
                -1.0
            };
            view()
                .relative()
                // Its size, unless the area is too small for it and the
                // center's minimum: then it shrinks with the rest.
                .flex_grow(0.0)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .min_h(px(0.0))
                .flex_col()
                .overflow_hidden()
                .style_with(move |s| match placement {
                    // A terminal keeps no explicit height for a box of
                    // content: the dock's rows are its basis in the column.
                    // Its handle's line takes a Cell of its own on the
                    // edge it hugs, not one of the dock's tabs or content.
                    DockPlacement::Bottom if terminal => s.basis(size()).pt(px(24.0)),
                    DockPlacement::Left if terminal => s.w(size()).pr(px(8.0)),
                    DockPlacement::Right if terminal => s.w(size()).pl(px(8.0)),
                    DockPlacement::Bottom => s.h(size()),
                    _ => s.w(size()),
                })
                .style_when(move || !open(), |s| s.hidden())
                .app_class(a.props.dock_class)
                .inline_style(a.props.dock_style)
                .child(dynamic(move || {
                    let info = info.get()?;
                    a.props
                        .render_dock
                        .get()
                        .map(|r| r.render(dock_key(placement), info))
                }))
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .min_w(px(0.0))
                        .child(region(a, placement)),
                )
                // An area whose sizes its owner keeps has no handle here.
                .when(a.resizable, |v| {
                    v.child(
                        {
                            let mut handle = resize_handle();
                            // The app's style prop as it is (the setter takes
                            // typed styles).
                            handle.__element().__props_mut().thumb_style =
                                a.props.handle_thumb_style;
                            handle
                        }
                        .axis(axis)
                        .edge(edge)
                        .thumb_class(a.props.handle_thumb_class)
                        .accessibility_label(a.props.handle_accessibility_label)
                        .on_drag_start(move || {
                            let from = info.get_untracked().map_or(Points::ZERO, |i| i.size);
                            a.dock_drag.set(Some(DockDrag {
                                placement,
                                from,
                                raw: from,
                            }));
                        })
                        .on_drag_move(move |offset: &Points| {
                            a.dock_drag.update(|drag| {
                                if let Some(drag) = drag {
                                    drag.raw = drag.from + *offset * sign;
                                }
                            });
                        })
                        .on_drag_end(move |offset: &Points| {
                            let Some(drag) = a.dock_drag.get_untracked() else {
                                return;
                            };
                            a.dock_drag.set(None);
                            end_dock_drag(a, placement, drag.from + *offset * sign);
                        })
                        .child(
                            // The indicator is the band's line, 1 point
                            // across (the band stretches it along): the
                            // app's class colors it, or makes it thicker.
                            view()
                                .map(|v| match axis {
                                    Axis::Horizontal => v.w(HANDLE_SIZE),
                                    Axis::Vertical => v.h(HANDLE_SIZE),
                                })
                                .app_class(a.props.handle_class)
                                .inline_style(a.props.handle_style),
                        ),
                    )
                })
        },
    )
    .into_element()
}

pub(crate) fn dock_key(placement: DockPlacement) -> &'static str {
    match placement {
        DockPlacement::Left => "left",
        DockPlacement::Right => "right",
        DockPlacement::Bottom => "bottom",
        DockPlacement::Center => "center",
    }
}

/// How big the dock at `placement` may be in this area (tracked).
fn dock_sizing(a: AreaCx, placement: DockPlacement) -> DockSizing {
    let size = a.size.get();
    let opposite = match placement {
        DockPlacement::Left => Some(DockPlacement::Right),
        DockPlacement::Right => Some(DockPlacement::Left),
        _ => None,
    };
    let opposite = opposite
        .and_then(|p| {
            a.area.with(|area| {
                area.dock(p)
                    .filter(|pane| pane.dock.is_open())
                    .map(|pane| pane.dock.size())
            })
        })
        .unwrap_or(Points::ZERO);
    let bounds = a.dock_bounds(placement);
    DockSizing::new(placement)
        .with_area_width(size.width)
        .with_area_height(size.height)
        .with_opposite_dock_size(opposite)
        .with_size_bounds(bounds.min, bounds.max)
}

/// The size the dock at `placement` shows at for its `size` (tracked):
/// within what the area leaves it (`DockSizing::clamp`, as `gpui-base`'s
/// area clamps it to its bounds), and never more than the area, once the
/// area is laid out.
fn fit_dock(a: AreaCx, placement: DockPlacement, size: Points) -> Points {
    let area = a.size.get();
    let across = match placement {
        DockPlacement::Bottom => area.height,
        _ => area.width,
    };
    if across <= Points::ZERO {
        return size;
    }
    dock_sizing(a, placement).clamp(size).min(across)
}

fn collapsible(a: AreaCx, placement: DockPlacement) -> bool {
    a.area.with_untracked(|area| {
        area.dock(placement)
            .is_some_and(|pane| pane.dock.is_collapsible())
    })
}

/// The size a dock shows while its handle is dragged to `raw`: within its
/// range, or (a collapsible one) following the pointer below its minimum,
/// towards closing.
fn shown_dock_size(a: AreaCx, placement: DockPlacement, raw: Points) -> Points {
    let min = a.dock_bounds(placement).min;
    if raw < min && collapsible(a, placement) {
        return raw.max(Points::ZERO);
    }
    dock_sizing(a, placement).clamp(raw)
}

/// A drag of a dock's handle ended at `raw`: a collapsible dock let go
/// nearer closed than its minimum closes (keeping its size for when it
/// opens), otherwise it takes the size within its range.
fn end_dock_drag(a: AreaCx, placement: DockPlacement, raw: Points) {
    let min = a.dock_bounds(placement).min;
    if collapsible(a, placement) && raw < min * 0.5 {
        a.edit(|area| area.set_dock_open(placement, false));
        return;
    }
    let size = dock_sizing(a, placement).clamp(raw);
    a.edit(|area| area.set_dock_size_with_min(placement, size, min));
}

// --- The drag preview -------------------------------------------------------

/// What follows the pointer while a tab is dragged: the app's
/// `renderDragPreview`, in an overlay at the pointer that takes no touches.
/// It moves by a transform, not its frame, so the drop indicator's layout
/// animation (`tab_group.rs`) leaves it at the pointer.
///
/// Overlays stack in the order they open, and the drop indicator opens
/// once the drag has a target, after the preview: the preview is mounted
/// again each time the indicator opens, a row keyed by
/// [`AreaCx::indicator_shown`] (a region run again would keep its node and
/// its place), so it stays on top (the indicator's outline would cross the
/// dragged tab's label in a terminal).
// MagicTutor fork: 拖拽预览支持源标签几何对齐、落位缓动动画、drag_width/drag_height 透传与稳定 test_id("dock-drag-preview")；退场条件：上游 DockArea 原生支持拖拽预览落位动画与尺寸透传。
fn drag_preview(a: AreaCx) -> AnyElement {
    let shown = computed(move || {
        a.drag.with(|drag| {
            drag.as_ref()
                .is_some_and(|drag| drag.source_bounds.is_some())
        }) || a.settling.with(Option::is_some)
    });
    let shown = computed(move || shown.get() && a.props.render_drag_preview.with(Option::is_some));
    let dragged = computed(move || {
        a.drag
            .with(|drag| drag.as_ref().map(|d| d.panel.clone()))
            .or_else(|| {
                a.settling
                    .with(|settling| settling.as_ref().map(|settling| settling.panel.clone()))
            })
    });
    let x = animated_value(0.0);
    let y = animated_value(0.0);
    effect(move || {
        if let Some(at) = a
            .drag
            .with(|drag| drag.as_ref().map(|drag| a.preview_origin(drag)))
        {
            x.set(at.x.0);
            y.set(at.y.0);
            return;
        }
        if let Some(settling) = a.settling.get() {
            let Some(target) = settling.target else {
                x.set(settling.start.x.0);
                y.set(settling.start.y.0);
                return;
            };
            let duration = if reduce_motion() {
                0.0
            } else {
                a.props.tab_reorder_duration_ms.get().unwrap_or(0.0)
            };
            let easing = Easing::Curve(Curve::Quad, EaseMode::Out);
            let horizontal = x.timing(target.x.0, duration, easing);
            let vertical = y.timing(target.y.0, duration, easing);
            spawn(async move {
                let _ = horizontal.await;
                let _ = vertical.await;
                if a.settling.with_untracked(|current| {
                    current
                        .as_ref()
                        .is_some_and(|current| current.generation == settling.generation)
                }) {
                    a.settling.set(None);
                }
            });
        }
    });
    // One row while the drag shows its preview, keyed by the indicator's
    // openings: a new key is a new row, so the old preview's node goes and
    // a new one opens, in the same commit.
    each(
        move || match shown.get() {
            true => vec![a.indicator_shown.get()],
            false => Vec::new(),
        },
        |&opened: &u32| opened,
        move |_, _| preview(a, dragged, x, y),
    )
}

/// The drag preview's overlay, at the pointer by `x` and `y`.
fn preview(
    a: AreaCx,
    dragged: Memo<Option<PanelId>>,
    x: AnimatedValue,
    y: AnimatedValue,
) -> impl IntoElement {
    let size = computed(move || {
        a.drag
            .with(|drag| {
                drag.as_ref()
                    .and_then(|drag| drag.source_bounds.map(|bounds| bounds.size))
            })
            .or_else(|| {
                a.settling.with(|settling| {
                    settling
                        .as_ref()
                        .map(|settling| settling.source_bounds.size)
                })
            })
    });
    overlay()
        .test_id("dock-drag-preview")
        .pointer_events(PointerEvents::None)
        .focusable(false)
        .left(Points::ZERO)
        .top(Points::ZERO)
        .bind_translate_x(&x)
        .bind_translate_y(&y)
        .child(dynamic(move || {
            let panel = dragged.get()?;
            let mut tab = untracked(|| super::tab_group::tab_value(a, &panel))?;
            if let Some(size) = size.get() {
                tab.drag_width = size.width.0;
                tab.drag_height = size.height.0;
            }
            a.props
                .render_drag_preview
                .get()
                .map(|r| r.render("preview", tab))
        }))
}
