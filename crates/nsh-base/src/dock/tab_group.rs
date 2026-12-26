//! A `DockArea`'s tab groups (`gpui-base`'s `TabGroup`): the tab bar, the
//! tabs the area wraps around the app's `renderTab`, the content frame
//! where every panel of the group is placed and the displayed one shown;
//! the drop indicator; and the drag of a tab, which runs in the core.
//!
//! For assistive technologies the bar is a tab list and the content frame
//! the tab panel, which every tab of the bar names as the element it
//! controls: the frame shows the selected tab's panel, the others hidden.
//!
//! # A drag
//!
//! A tab claims the touches of a gesture with the core's responder
//! (`claim_touches(on_move)`) once it has moved [`DRAG_SLOP`] from where
//! it went down, when the press armed it: a pointer's press (a mouse, a
//! trackpad, a pen: what hovered the tab before pressing it, as a finger
//! never does) and any press on the desktops arm it at once, a finger's
//! only after a long press, so a swipe over the tabs is no drag. The core's
//! touches do not say which input made them, so hovering tells. It keeps them
//! (`keep_touches`) against the scroll views around it. The grant starts
//! the drag ([`AreaCx::start_drag`]): every registered group's tab bar,
//! tabs and content frame are measured in the root view's coordinates (the
//! touches' `page`), in one task whose answers come with the next commit.
//! Each move resolves the target from those bounds
//! ([`AreaCx::drag_to`]): over a tab bar, the slot between the tabs the
//! pointer is past (counted without the dragged tab, which is where
//! [`super::PaneTree::move_panel`] puts it after taking it out); over a
//! content frame, its middle merges and its edges split
//! (`split_placement_at`), except back onto its own group when that would
//! change nothing. The drop indicator part, an overlay above the area,
//! covers what the panel would take in the group the target names
//! ([`super::DropPlaceholderBounds::for_placement`]); over a tab bar an
//! insertion line between the tabs shows the slot instead ([`drop_line`]).
//! The release applies
//! one move ([`AreaCx::drop_at`]); a gesture the system takes away drops
//! nothing.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use nsh_core::{
    AccessibilityState, RevealOptions, ScrollAlignment,
    element::{LayoutAnimation, LayoutCurve, LayoutTransition, Renderer},
    geometry::{Bounds, Point, Points, Size},
    keymap::{OverFocused, When},
    prelude::*,
};

use super::{
    area::Group,
    dock_area::{
        AreaCx, DockAreaEvent, DockDropIndicator, DockPanel, DockTab, DropAt, GroupRefs,
        GroupTabSizing, TabDrag, Zone,
    },
    drag::{DropPlaceholderBounds, split_placement_at},
    layout::{InsertTarget, NodeId, PanelId},
    tab_drag::{move_tab_value, reorder_offset},
};

/// How far the pointer moves on a tab before it drags it.
pub(crate) const DRAG_SLOP: Points = px(4.0);

/// The panel group `group` shows: its displayed one when visible, else
/// its first visible one (tracked).
pub(crate) fn shown_of(a: AreaCx, group: &Group) -> Option<PanelId> {
    match group.active() {
        Some(panel) if a.visible(panel) => Some(panel.clone()),
        _ => group.panels.iter().find(|p| a.visible(p)).cloned(),
    }
}

/// What `renderTab` gets for panel `panel` (tracked).
pub(crate) fn tab_value(a: AreaCx, panel: &PanelId) -> Option<DockTab> {
    let group = a.area.with(|area| {
        let node = area.group_of_panel(panel.as_str())?;
        area.group(node)
    })?;
    let index = group
        .panels
        .iter()
        .filter(|p| a.visible(p))
        .position(|p| p == panel)
        .unwrap_or(0);
    Some(DockTab {
        panel: panel.clone(),
        group: group.node.as_u64(),
        index,
        active: shown_of(a, &group).as_ref() == Some(panel),
        closable: a.closable(panel),
        zoomed: a.zoomed.get() == Some(group.node),
        drag_width: 0.0,
        drag_height: 0.0,
    })
}

/// The toolbar at the end of the tab bar of `group`: what `renderToolbar`
/// draws for its displayed tab, nothing without the prop or a shown panel.
/// It takes the room the tabs leave in the bar, so what it draws can fill
/// it (`flex-1`) or sit at its end (`ml-auto`).
pub(crate) fn toolbar(a: AreaCx, group: Memo<Option<Group>>) -> AnyElement {
    bar_part(a, group, true, |a| a.props.render_toolbar.get())
}

/// The content at the start of the tab bar of `group`, before its tabs:
/// what `renderTabBarPrefix` draws for its displayed tab, nothing without
/// the prop or a shown panel.
pub(crate) fn prefix(a: AreaCx, group: Memo<Option<Group>>) -> AnyElement {
    bar_part(a, group, false, |a| a.props.render_tab_bar_prefix.get())
}

/// The render of `group`'s displayed tab by `renderer`, in a view of its
/// own; with `grow`, that view takes the room left in the bar.
fn bar_part(
    a: AreaCx,
    group: Memo<Option<Group>>,
    grow: bool,
    renderer: impl Fn(AreaCx) -> Option<Renderer<DockTab>> + 'static,
) -> AnyElement {
    let value = computed(move || {
        let shown = group.with(|g| g.as_ref().and_then(|g| shown_of(a, g)))?;
        tab_value(a, &shown)
    });
    dynamic(move || {
        let render = renderer(a)?;
        let value = value.get()?;
        let part = render.render(value.panel.to_string(), value);
        Some(match grow {
            // From what it draws, it grows into the room the tabs leave
            // and never shrinks below it: the tabs scroll first. Not
            // `flex-1`, whose zero basis lets it collapse to nothing
            // and its content draw over the tabs.
            true => part.flex_grow(1.0).flex_shrink_0(),
            false => part,
        })
    })
}

/// The tabs of a tab bar: `tabs` in a row in a horizontal scroll view, so
/// tabs that do not fit scroll instead of running past the bar's end. The
/// scroll view is as wide as its tabs and shrinks to the room the bar
/// leaves it. Its laid-out width goes to `width`, for the displayed tab
/// to come back into view when the bar narrows.
pub(crate) fn tab_strip(width: Signal<Option<Points>>, tabs: impl IntoElement) -> AnyElement {
    scroll()
        .horizontal()
        .scrollbar(false)
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .on_layout(move |frame: &Bounds<Points>| width.set(Some(frame.size.width)))
        .child(view().flex_row().child(tabs))
        .into_element()
}

/// Tab group `node`: its frame, tab bar and content frame.
pub(crate) fn tab_group(a: AreaCx, node: NodeId) -> AnyElement {
    let group = computed(move || a.area.with(|area| area.group(node)));
    let panels =
        computed(move || group.with(|g| g.as_ref().map(|g| g.panels.clone()).unwrap_or_default()));
    let tabs = computed(move || {
        panels
            .get()
            .into_iter()
            .filter(|p| a.visible(p))
            .collect::<Vec<_>>()
    });
    let shown = computed(move || group.with(|g| g.as_ref().and_then(|g| shown_of(a, g))));
    // MagicTutor fork: 双域标签宽分配与指针关闭宽冻结状态；宽度变化时在 on_layout 直接解冻（避免在 effect 中写 Signal 触发 v0.11 告警），并追踪悬停指针状态以保护移动端触控；退场条件：上游 DockArea 原生支持双域标签宽分配。
    let bar_width = signal(0.0);
    let bar_height = signal(0.0);
    let frozen = signal(None::<f32>);
    let pointer_hovered = stored(false);
    let widths = computed(move || {
        let panels = tabs.get();
        let active = shown
            .get()
            .and_then(|panel| panels.iter().position(|id| *id == panel))
            .unwrap_or(0);
        a.props
            .tab_sizing
            .get()
            .map(|policy| {
                policy.widths(
                    panels.len(),
                    active,
                    frozen.get().unwrap_or(bar_width.get()).min(bar_width.get()),
                )
            })
            .unwrap_or_default()
    });
    let refs = GroupRefs {
        group: Some(node),
        bar: element_ref(),
        content: Some(element_ref()),
        tabs: Rc::default(),
    };
    a.register(refs.clone());
    a.register_sizing(
        node,
        GroupTabSizing {
            frozen,
            widths,
            pointer_hovered,
        },
    );
    let tab_refs = refs.tabs.clone();
    let strip = signal(None::<Points>);
    let content = refs.content.expect("a group's content");
    let unfreeze = {
        let bar = refs.bar;
        move || {
            if frozen.get_untracked().is_some() {
                if let Some(ms) = untracked(|| {
                    a.props
                        .layout_animation_duration_ms
                        .get()
                        .filter(|ms| *ms > 0.0)
                }) {
                    bar.animate_layout(LayoutTransition::new(
                        LayoutCurve::EaseOut,
                        (ms * 0.85).max(120.0),
                    ));
                }
                frozen.set(None);
            }
        }
    };
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .app_class(a.props.group_class)
        .inline_style(a.props.group_style)
        .on_mouse_enter(move |_: &MouseEvent| {
            pointer_hovered.replace(true);
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            pointer_hovered.replace(false);
            unfreeze();
        })
        .on_mouse_move(move |event: &MouseEvent| {
            pointer_hovered.replace(true);
            if frozen.get_untracked().is_some()
                && (event.position.y.0 < 0.0
                    || event.position.y.0 > bar_height.get_untracked() + 40.0
                    || event.position.x.0 < 0.0
                    || event.position.x.0 > bar_width.get_untracked() + 60.0)
            {
                unfreeze();
            }
        })
        .child(tab_bar(
            a,
            refs.bar,
            Some(node),
            Some(bar_width),
            Some(bar_height),
            Some(frozen),
            group,
            strip,
            each(
                move || tabs.get(),
                |panel: &PanelId| panel.clone(),
                move |panel, _| {
                    let id = panel.get_untracked();
                    let value = {
                        let id = id.clone();
                        computed(move || tab_value(a, &id))
                    };
                    tab_with_widths(
                        a,
                        id,
                        Some(node),
                        value,
                        content,
                        tab_refs.clone(),
                        strip,
                        Some(widths),
                    )
                },
            ),
        ))
        .child(
            view()
                .role(AccessibilityRole::TabPanel)
                .relative()
                .flex_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .element_ref(&content)
                .app_class(a.props.content_class)
                .inline_style(a.props.content_style)
                .child(each(
                    move || panels.get(),
                    |panel: &PanelId| panel.clone(),
                    move |panel, _| {
                        let id = panel.get_untracked();
                        let me = id.clone();
                        panel_slot(a, id, move || shown.with(|s| s.as_ref() == Some(&me)))
                    },
                )),
        )
        .into_element()
}

// MagicTutor fork: 统一标签栏容器，兼容上游 prefix/scroll-strip/toolbar 与 fork 的 tab_sizing/tab_bar_shrink/render_tab_bar_end，并在 on_layout 直接解冻宽冻结；退场条件：上游 DockArea 原生支持非滚动定宽压缩与 tab_bar_end。
#[allow(clippy::too_many_arguments)]
fn tab_bar(
    a: AreaCx,
    bar: ElementRef,
    group_id: Option<NodeId>,
    width: Option<Signal<f32>>,
    height: Option<Signal<f32>>,
    frozen: Option<Signal<Option<f32>>>,
    group: Memo<Option<Group>>,
    strip: Signal<Option<Points>>,
    content: AnyElement,
) -> AnyElement {
    let fixed_row =
        untracked(|| a.props.tab_sizing.get().is_some() || a.props.tab_bar_shrink.get());
    let tabs_el = if fixed_row {
        content
    } else {
        tab_strip(strip, content)
    };
    view()
        .role(AccessibilityRole::Tablist)
        .element_ref(&bar)
        .on_layout(move |bounds: &Bounds<Points>| {
            if let Some(width) = width {
                let next = bounds.size.width.0;
                if width.get_untracked() != next {
                    width.set(next);
                    if let Some(frozen) = frozen
                        && frozen.get_untracked().is_some()
                    {
                        frozen.set(None);
                    }
                }
            }
            if let Some(height) = height {
                height.set(bounds.size.height.0);
            }
        })
        .app_class(a.props.tab_bar_class)
        .inline_style(a.props.tab_bar_style)
        .child(prefix(a, group))
        .child(tabs_el)
        .child(dynamic(move || {
            a.props.render_tab_bar_end.get().map(|render| {
                let gid = group_id.map_or(0, NodeId::as_u64);
                render
                    .render(format!("tab-bar-end-{gid}"), gid)
                    .flex_shrink(0.0)
            })
        }))
        .child(toolbar(a, group))
        .into_element()
}

/// Where panel `id` is placed: over its content frame, hidden while
/// `shown` does not hold (so its content keeps its state), its content the
/// app's `renderPanel`. The placeholder is a grid of one cell, so what JS
/// renders into it fills it.
pub(crate) fn panel_slot(a: AreaCx, id: PanelId, shown: impl Fn() -> bool + 'static) -> View {
    let shown = computed(shown);
    view()
        .absolute()
        .inset_0()
        .style_when(move || !shown.get(), |s| s.hidden())
        // MagicTutor fork: 隐藏非当前面板的辅助功能子树，避免 macOS AX 树暴露不可见标签页控件；退场条件：上游 DockArea 原生对隐藏 panel_slot 设置 accessibility_elements_hidden。
        .accessibility_elements_hidden(move || !shown.get())
        .child(dynamic(move || {
            a.props.render_panel.get().map(|r| {
                r.render(id.key().clone(), DockPanel { id: id.clone() })
                    .flex_1()
                    .grid()
                    .grid_cols(1)
                    .grid_rows(1)
            })
        }))
}

/// How long the drop indicator takes to move to another place or to fade
/// in or out, in milliseconds.
const INDICATOR_MOTION_MS: f32 = 160.0;

/// Animates the next commit's layout changes for the drop indicator: its
/// frame eases to the new place, and it fades in as it appears and out as
/// it goes. During a drag nothing else changes its frame there (the drag
/// preview moves by a transform), so only the indicator moves. Nothing
/// when the user asked for less motion.
fn animate_indicator(fade: bool) {
    if untracked(reduce_motion) {
        return;
    }
    let transition = LayoutTransition::new(LayoutCurve::EaseOut, INDICATOR_MOTION_MS);
    animate_layout(LayoutAnimation {
        create: fade.then_some(transition),
        update: Some(transition),
        delete: fade.then_some(transition),
    });
}

/// The alpha of the accent band under a terminal's drop indicator: as
/// faint as the terminal's bands go.
const DROP_WASH: f32 = 0.12;

/// The drop indicator: while a drag would land on a group's content
/// frame, over the part of it the panel would take (all of it to merge, a
/// half to split). It is an overlay in the root view, under the drag preview
/// (mounted again after it, `dock_area.rs` `drag_preview`), placed with
/// the frame the drag measured, so it is drawn above everything in the
/// area: the handles' lines, which lie over the edges of the groups beside
/// them, never cover its edges, and no frame clips it. It moves from place to
/// place, across groups too. The compact presentation has none, and a drag
/// over a tab bar shows the insertion line ([`drop_line`]) instead: it is
/// not drawn, nor `renderDropIndicator` called, for a tab bar's slot.
///
/// In a terminal it is the region's outline, one Cell in the accent (the
/// hue of the focus ring) around it, over a faint band of the accent: a
/// mark laid over what the region shows, whose text stays readable under
/// it, not a surface. None of the app's parts are drawn, and it jumps from
/// Cell to Cell.
pub(crate) fn drop_indicator(a: AreaCx) -> AnyElement {
    let terminal = crate::terminal::is_terminal();
    let target = computed(move || {
        if a.compact.get() {
            return None;
        }
        a.drag.with(|drag| {
            drag.as_ref().and_then(|d| {
                d.target
                    .filter(|t| t.line.is_none())
                    // MagicTutor fork: tab_drag_in_bar 模式下在源标签栏内重排时不显示面板落点遮罩；退场条件：上游 DockArea 原生支持栏内重排模式。
                    .filter(|target| {
                        !(a.props.tab_drag_in_bar.get()
                            && d.source == Some(target.group)
                            && target.bar_index.is_some())
                    })
            })
        })
    });
    when(
        move || target.with(Option::is_some),
        move || {
            let place = move || {
                target.get().map(|t| {
                    let p = DropPlaceholderBounds::for_placement(t.content, t.side);
                    Bounds {
                        origin: t.content.origin + p.origin(),
                        size: p.size(),
                    }
                })
            };
            indicator_overlay(a, place)
                .map(|v| match terminal {
                    true => v
                        .border(px(1.0))
                        .border_color(crate::terminal::ACCENT)
                        .bg(crate::terminal::ACCENT.alpha(DROP_WASH))
                        .rounded(px(4.0)),
                    false => v
                        .app_class(a.props.drop_indicator_class)
                        .inline_style(a.props.drop_indicator_style),
                })
                .child(dynamic(move || {
                    if terminal {
                        return None;
                    }
                    let target = target.get()?;
                    let value = DockDropIndicator {
                        group: target.group.as_u64(),
                        side: target.side,
                        index: target.index,
                    };
                    a.props
                        .render_drop_indicator
                        .get()
                        .map(|r| r.render(target.group.as_u64().to_string(), value).flex_1())
                }))
        },
    )
    .into_element()
}

/// How thick the insertion line is: two points (one Cell in a terminal,
/// `resolve_bar`).
const LINE_THICKNESS: Points = px(2.0);

/// The insertion line: while a drag would land on a slot of a tab bar
/// (the compact strip's too), a thin line across the bar at the boundary
/// between the tabs before and after the slot ([`slot_line`]), as the
/// editors draw it; the content frame is not tinted then. An overlay as the
/// drop indicator is, with its ordering under the drag preview and its
/// motion, in the theme's focus-ring color (the accent in a terminal,
/// where it jumps from Cell to Cell).
pub(crate) fn drop_line(a: AreaCx) -> AnyElement {
    let terminal = crate::terminal::is_terminal();
    let line = computed(move || {
        a.drag.with(|drag| {
            drag.as_ref().and_then(|d| {
                d.target
                    // MagicTutor fork: tab_drag_in_bar 模式下由相邻标签平滑位移动画指示落位，隐藏插入竖线；退场条件：上游 DockArea 原生支持栏内实时重排让位动画。
                    .filter(|target| {
                        !(a.props.tab_drag_in_bar.get()
                            && d.source == Some(target.group)
                            && target.bar_index.is_some())
                    })
                    .and_then(|t| t.line)
            })
        })
    });
    when(
        move || line.with(Option::is_some),
        move || {
            indicator_overlay(a, move || line.get()).map(|v| match terminal {
                // A terminal draws no fills: the line is a Cell's border
                // in the accent, `│` across a row of tabs (`─` down a
                // column of them).
                true => match line.with(|l| l.is_some_and(|l| l.size.width > l.size.height)) {
                    true => v.border_t(px(1.0)),
                    false => v.border_l(px(1.0)),
                }
                .border_color(crate::terminal::ACCENT),
                false => v
                    .bg(move || crate::theme::theme().ring)
                    .rounded(LINE_THICKNESS * 0.5),
            })
        },
    )
    .into_element()
}

/// The overlay of the drop indicator or the insertion line, at `place`:
/// it takes no touches, eases from place to place (fading in as it
/// appears) outside a terminal, and once laid out bumps
/// [`AreaCx::indicator_shown`], so the drag preview is mounted again above
/// it.
fn indicator_overlay(
    a: AreaCx,
    place: impl Fn() -> Option<Bounds<Points>> + Copy + 'static,
) -> Overlay {
    let terminal = crate::terminal::is_terminal();
    // The first place is where it appears; a later one, where it moves to.
    let shown = Cell::new(None);
    effect(move || {
        let now = place();
        let before = shown.replace(now);
        if before != now && !terminal && !a.settling.with_untracked(Option::is_some) {
            animate_indicator(before.is_none());
        }
    });
    // Once its overlay is shown (laid out, so opened in a commit before):
    // the drag preview is mounted again, in a later commit, above it.
    let opened = Cell::new(false);
    overlay()
        .on_layout(move |_: &Bounds<Points>| {
            if !opened.replace(true) {
                a.indicator_shown.update(|n| *n = n.wrapping_add(1));
            }
        })
        .pointer_events(PointerEvents::None)
        .focusable(false)
        .style_with(move |s| match place() {
            Some(p) => s
                .left(p.origin.x)
                .top(p.origin.y)
                .w(p.size.width)
                .h(p.size.height),
            None => s,
        })
}

/// The tab of panel `panel` (in group `source`; `None`: the compact
/// strip): the app's `renderTab` inside, the tab role and its selected
/// state, the tab panel `content` as what it controls, a press that
/// selects it and a drag that moves it. It registers its view in `tabs`
/// for the drags to measure.
pub(crate) fn tab(
    a: AreaCx,
    panel: PanelId,
    source: Option<NodeId>,
    value: Memo<Option<DockTab>>,
    content: ElementRef,
    tabs: Rc<RefCell<Vec<(PanelId, ElementRef)>>>,
    strip: Signal<Option<Points>>,
) -> View {
    tab_with_widths(a, panel, source, value, content, tabs, strip, None)
}

#[allow(clippy::too_many_arguments)]
fn tab_with_widths(
    a: AreaCx,
    panel: PanelId,
    source: Option<NodeId>,
    value: Memo<Option<DockTab>>,
    content: ElementRef,
    tabs: Rc<RefCell<Vec<(PanelId, ElementRef)>>>,
    strip: Signal<Option<Points>>,
    widths: Option<Memo<Vec<f32>>>,
) -> View {
    let me = element_ref();
    tabs.borrow_mut().push((panel.clone(), me));
    {
        let panel = panel.clone();
        cleanup(move || {
            tabs.borrow_mut()
                .retain(|(p, r)| !(*p == panel && *r == me));
        });
    }
    // A terminal's pointer is a mouse: it has no fingers.
    let desktop = is_desktop() || crate::terminal::is_terminal();
    // A pointer (a mouse, a trackpad, a pen over the screen) hovers the
    // tab before it presses it, and a finger never does: a press of a
    // hovering pointer, or any press on the desktops, arms the drag at
    // once; a finger's needs a long press first.
    let hovered = stored(false);
    let armed = stored(false);
    let press_origin = stored(None::<Point<Points>>);
    let original_active = stored(None::<PanelId>);
    let can_drag = move || {
        untracked(|| match source {
            Some(node) => a.draggable(node),
            None => a.droppable(),
        })
    };
    let selected = move || value.with(|v| v.as_ref().is_some_and(|v| v.active));
    // The tab that becomes the displayed one (a press in another group,
    // the ref's `selectPanel`, a panel added) comes into view in its bar's
    // scroll view, by as little as shows it; and again when that scroll
    // view changes width, so a bar that narrows keeps it in view (#4713).
    // A bar that widens leaves the strip where it is: the user may have
    // scrolled it.
    let last = Cell::new((false, None::<Points>));
    effect(move || {
        let width = strip.get();
        let now = selected();
        let (was, before) = last.replace((now, width));
        let narrowed = matches!((before, width), (Some(b), Some(w)) if w < b);
        if now && (!was || narrowed || before.is_none()) {
            me.reveal(RevealOptions::default().vertical(ScrollAlignment::Nearest));
        }
    });
    let pressed = panel.clone();
    let pressed_down = panel.clone();
    let dragged = panel.clone();
    // MagicTutor fork: 拖拽重排实时让位动画与落位补偿、提离隐藏、自定义 test_id/tab_label、tab_bar_shrink/tab_sizing 定宽以及按下即选；退场条件：上游 DockArea 原生支持同类标签栏交互。
    let x = animated_value(0.0);
    let y = animated_value(0.0);
    let last_offset = stored(Point::<Points>::default());
    let last_commit = stored(None::<u64>);
    let offset_panel = panel.clone();
    effect(move || {
        let drag = a.drag.get();
        let settling = a.settling.get();
        let commit = settling
            .as_ref()
            .filter(|settling| drag.is_none() && settling.committed)
            .filter(|settling| {
                last_commit.replace(Some(settling.generation)) != Some(settling.generation)
            });
        let offset = drag
            .as_ref()
            .and_then(|drag| {
                a.zones
                    .get()
                    .into_iter()
                    .find(|zone| zone.tabs.iter().any(|(panel, _)| *panel == drag.panel))
                    .map(|zone| reorder_offset(&zone, drag, &offset_panel))
            })
            .unwrap_or(Point::default());
        let previous = last_offset.replace(offset);
        let compensation = commit
            .map(|settling| {
                if settling.panel == offset_panel {
                    return Point::default();
                }
                settling
                    .layout_offsets
                    .iter()
                    .find(|(panel, _)| *panel == offset_panel)
                    .map(|(_, delta)| *delta)
                    .unwrap_or(previous)
            })
            .unwrap_or_default();
        let changed = previous != offset || compensation != Point::default();
        if compensation != Point::default() {
            x.set_offset(-compensation.x.0);
            y.set_offset(-compensation.y.0);
            x.flatten_offset();
            y.flatten_offset();
        }
        let duration = a.props.tab_reorder_duration_ms.get();
        move_tab_value(x, offset.x.0, changed, duration);
        move_tab_value(y, offset.y.0, changed, duration);
    });
    let lifted_panel = panel.clone();
    let lifted = move || {
        a.drag
            .with(|drag| drag.as_ref().is_some_and(|drag| drag.panel == lifted_panel))
            || a.settling.with(|settling| {
                settling
                    .as_ref()
                    .is_some_and(|settling| settling.panel == lifted_panel)
            })
    };
    let test_id = untracked(|| a.options(&panel).tab_test_id)
        .unwrap_or_else(|| SharedString::from(format!("dock-tab-{panel}")));
    let label_panel = panel.clone();
    view()
        .test_id(&test_id)
        .optional_label(move || a.options(&label_panel).tab_label)
        .role(AccessibilityRole::Tab)
        .bind_translate_x(&x)
        .bind_translate_y(&y)
        .style_when(
            move || a.props.tab_bar_shrink.get(),
            |style| style.flex_shrink(1.0).min_w(px(0.0)).overflow_hidden(),
        )
        .style_when(lifted, |style| style.invisible())
        .accessibility_state(move || AccessibilityState {
            selected: selected(),
            ..AccessibilityState::default()
        })
        .accessibility_controls(Some(content))
        .app_class(a.props.tab_class)
        .inline_style(a.props.tab_style)
        .style_with(move |style| {
            if !widths.is_some_and(|widths| !widths.with(Vec::is_empty)) {
                return style;
            }
            let index = value.with(|value| value.as_ref().map_or(0, |tab| tab.index));
            let width = widths
                .and_then(|widths| widths.with(|widths| widths.get(index).copied()))
                .unwrap_or(0.0);
            style
                .w(px(width))
                .flex_shrink(0.0)
                .flex_grow(0.0)
                .min_w(px(0.0))
                .overflow_hidden()
        })
        .element_ref(&me)
        .on_press(move || a.select(&pressed))
        .on_mouse_enter(move |_: &MouseEvent| {
            hovered.replace(true);
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            hovered.replace(false);
        })
        .on_press_down(move || {
            armed.replace(false);
            press_origin.replace(None);
            original_active.replace(None);
            if a.props.tab_select_on_press_down.get_untracked() {
                original_active.replace(untracked(|| {
                    a.area.with(|area| {
                        let node = area.group_of_panel(pressed_down.as_str())?;
                        let group = area.group(node)?;
                        shown_of(a, &group)
                    })
                }));
                a.select(&pressed_down);
            }
        })
        .on_long_press(move || {
            armed.replace(true);
        })
        .claim_touches(TouchClaim::on_move().ask(move |request: &ClaimRequest| {
            // The desktops' rule is decided here, from the touches alone:
            // a platform may report no press for a gesture its responder
            // takes.
            if !(desktop || hovered.get() || armed.get()) || !can_drag() {
                return;
            }
            let moved = request.event.gesture.delta;
            if moved.x.0.hypot(moved.y.0) >= DRAG_SLOP.0 {
                press_origin.replace(Some(request.event.gesture.origin));
                request.claim();
            }
        }))
        // A terminal's pointer scrolls a scroll view by dragging it, and
        // would take the tabs' before the claim above is answered: there
        // the platform itself recognizes the tab's drag, as a pan.
        .when(crate::terminal::is_terminal(), |tab| {
            tab.claim_touches(TouchClaim::on_pan(PanActivation::default()).ask(
                move |request: &ClaimRequest| {
                    if can_drag() {
                        request.claim();
                    }
                },
            ))
        })
        .keep_touches(true)
        .on_responder_grant(move |e: &ResponderEvent| {
            a.start_drag(
                dragged.clone(),
                source,
                e.page,
                press_origin.get().unwrap_or(e.page),
                original_active.get(),
            )
        })
        .on_responder_move(move |e: &ResponderEvent| a.drag_to(e.page))
        .on_responder_release(move |e: &ResponderEvent| a.drop_at(e.page))
        .on_responder_terminate(move |_: &ResponderEvent| a.cancel_drag())
        .child(dynamic(move || {
            let value = value.get()?;
            Some(match a.props.render_tab.get() {
                Some(r) => r.render(value.panel.key().clone(), value).into_element(),
                None => text(value.panel.key().clone()).into_element(),
            })
        }))
}

/// A measured view's bounds in the root view's coordinates.
pub(super) fn page_bounds(m: nsh_core::Measurement) -> Bounds<Points> {
    Bounds {
        origin: m.page,
        size: m.frame.size,
    }
}

/// Whether tab bar `bar` lists its tabs top to bottom: it is taller than
/// wide.
fn is_vertical(bar: Bounds<Points>) -> bool {
    bar.size.height > bar.size.width
}

/// The slot among `tabs` (left to right, or top to bottom when `bar` is
/// taller than wide) that `at` is past, `panel` left out, and the others
/// in that order.
fn slot_at<'t>(
    bar: Bounds<Points>,
    tabs: &'t [(PanelId, Bounds<Points>)],
    panel: &PanelId,
    at: Point<Points>,
) -> (usize, Vec<&'t (PanelId, Bounds<Points>)>) {
    let across = is_vertical(bar);
    let mut others: Vec<&(PanelId, Bounds<Points>)> =
        tabs.iter().filter(|(p, _)| p != panel).collect();
    let key = |b: &Bounds<Points>| if across { b.center().y } else { b.center().x };
    crate::sort::sort_by(&mut others, |x, y| key(&x.1).0.total_cmp(&key(&y.1).0));
    let pointer = if across { at.y } else { at.x };
    let index = others.iter().filter(|(_, b)| key(b) < pointer).count();
    (index, others)
}

/// The insertion line at slot `index` of tab bar `bar` whose tabs (the
/// dragged one left out) are `others`, in the order [`slot_at`] gives:
/// `thickness` across, the bar's height (its width for a vertical bar)
/// long, centered on the boundary between the tab before the slot and the
/// one after it (the first tab's start for the first slot, the last one's
/// end for the last; the bar's start with no tabs), kept inside the bar.
fn slot_line(
    bar: Bounds<Points>,
    others: &[Bounds<Points>],
    index: usize,
    thickness: Points,
) -> Bounds<Points> {
    let vertical = is_vertical(bar);
    // A frame's start and end along the bar.
    let span = |b: &Bounds<Points>| match vertical {
        true => (b.origin.y, b.origin.y + b.size.height),
        false => (b.origin.x, b.origin.x + b.size.width),
    };
    let (bar_start, bar_end) = span(&bar);
    let before = index
        .checked_sub(1)
        .and_then(|i| others.get(i))
        .map(|b| span(b).1);
    let after = others.get(index).map(|b| span(b).0);
    let boundary = match (before, after) {
        (Some(end), Some(start)) => (end + start) * 0.5,
        (Some(end), None) => end,
        (None, Some(start)) => start,
        (None, None) => bar_start,
    };
    let along = (boundary - thickness * 0.5)
        .max(bar_start)
        .min(bar_end - thickness);
    match vertical {
        true => Bounds {
            origin: Point {
                x: bar.origin.x,
                y: along,
            },
            size: Size {
                width: bar.size.width,
                height: thickness,
            },
        },
        false => Bounds {
            origin: Point {
                x: along,
                y: bar.origin.y,
            },
            size: Size {
                width: thickness,
                height: bar.size.height,
            },
        },
    }
}

/// Escape cancels a drag of one of `a`'s tabs, as a desktop's own drags
/// do: the drop indicator goes and the release moves nothing. The key is
/// the area's only while a drag runs (in a text field, or over a focused
/// control's own Escape, too); otherwise it goes on to what else takes it,
/// such as a compact drawer's dismissal. An open overlay's Escape comes
/// before every binding: the compact drawer's cancels the drag itself
/// (`compact`), while an area inside another overlay with `onCancel` (a
/// dialog, a sheet) loses Escape to it, which closes it and drops nothing.
pub(crate) fn cancel_drag_on_escape(a: AreaCx) {
    let dragging = computed(move || a.drag.with(|d| d.is_some()));
    effect(move || {
        if !dragging.get() {
            return;
        }
        on_key_with(
            "escape",
            KeyOptions {
                when: When::Always,
                over_focused: OverFocused::Always,
                ..Default::default()
            },
            move |_| a.cancel_drag(),
        );
    });
}

impl AreaCx {
    /// Registers the views of a group for drags to measure, while the view
    /// making them lives.
    pub(crate) fn register(self, refs: GroupRefs) {
        let mine = refs.tabs.clone();
        self.refs.with(|all| all.push(refs));
        cleanup(move || {
            self.refs
                .with(|all| all.retain(|r| !Rc::ptr_eq(&r.tabs, &mine)));
        });
    }

    /// Whether panels may be dropped (tracked).
    pub(super) fn droppable(self) -> bool {
        !self.props.locked.get() && self.zoomed.get().is_none()
    }

    /// The pointer moved to `pointer`: where the drag would land.
    pub(crate) fn drag_to(self, pointer: Point<Points>) {
        let Some(drag) = self.drag.get_untracked() else {
            return;
        };
        if !untracked(|| self.droppable()) {
            self.cancel_drag();
            return;
        }
        let target = untracked(|| self.resolve(&drag, pointer));
        self.drag.set(Some(TabDrag {
            pointer,
            target,
            ..drag
        }));
    }

    /// The pointer lifted at `pointer`: the panel moves where it lands.
    // MagicTutor fork: 同栏落位时启动 SettlingTab 缓动并计算相邻标签布局位移补偿，同时保留上游 droppable 守卫与 PanelDropOutside 事件；退场条件：上游 DockArea 原生支持标签落位动画。
    pub(crate) fn drop_at(self, pointer: Point<Points>) {
        if !untracked(|| self.droppable()) {
            self.cancel_drag();
            return;
        }
        if self
            .drag
            .with_untracked(|drag| drag.as_ref().is_some_and(|drag| drag.measuring))
        {
            self.drag.update(|drag| {
                if let Some(drag) = drag {
                    drag.pointer = pointer;
                    drag.pending_drop = Some(pointer);
                }
            });
            return;
        }
        self.drag_to(pointer);
        let Some(drag) = self.drag.get_untracked() else {
            return;
        };
        let Some(at) = drag.target else {
            self.cancel_drag();
            if self.outside_window(pointer) {
                let screen = self.screen_point(pointer);
                self.emit(DockAreaEvent::PanelDropOutside(drag.panel, screen));
            }
            return;
        };
        let source_ref = self.refs.with(|refs| {
            refs.iter()
                .flat_map(|refs| refs.tabs.borrow().clone())
                .find(|(panel, _)| *panel == drag.panel)
                .map(|(_, tab)| tab)
        });
        let settle = at.side.is_none()
            && Some(at.group) == drag.source
            && at.bar_index.is_some()
            && self.begin_settle(&drag, true, None);
        if !settle {
            self.clear_drag();
        }
        let generation = self.drag_generation.get();
        let panel = drag.panel.clone();
        let target = match at.side {
            Some(placement) => InsertTarget::Split {
                node: at.group,
                placement,
                size: None,
            },
            None => InsertTarget::Tabs {
                node: at.group,
                ix: at.index,
                activate: true,
            },
        };
        if self.compact.get_untracked() {
            self.current.set(Some(at.group));
        }
        self.edit(|area| area.move_panel(drag.panel, target));
        if settle {
            spawn(async move {
                let target = match source_ref {
                    Some(tab) => tab.measure().await.map(|measurement| measurement.page),
                    None => None,
                };
                if self.settling.with_untracked(|current| {
                    current.as_ref().is_some_and(|current| {
                        current.generation == generation && current.panel == panel
                    })
                }) {
                    if let Some(target) = target {
                        self.settling.update(|settling| {
                            if let Some(settling) = settling {
                                settling.target = Some(target);
                            }
                        });
                    } else {
                        self.settling.set(None);
                    }
                }
            });
        }
    }

    /// Whether a tab released at `pointer` (in the root view's
    /// coordinates) left the area's window: on the desktops (not a
    /// terminal, whose window is the terminal's), the pointer past the root
    /// view's edges, that root view being the window's content. A modal's
    /// (a `Dialog` shown in the window) starts its own coordinates: past
    /// its edges may still be in the window, so an area in one reports
    /// nothing. The window's content is as wide as its root view whatever
    /// its title bar takes; a modal on the desktops is narrower.
    fn outside_window(self, pointer: Point<Points>) -> bool {
        if !os().is_desktop() || crate::terminal::is_terminal() {
            return false;
        }
        let root = self.root.get();
        if root.width <= Points::ZERO || root.height <= Points::ZERO {
            return false;
        }
        if let Some(content) = self.window_content_size()
            && (content.width - root.width).0.abs() > 1.0
        {
            return false;
        }
        pointer.x < Points::ZERO
            || pointer.y < Points::ZERO
            || pointer.x >= root.width
            || pointer.y >= root.height
    }

    /// The drag ended without a drop.
    // MagicTutor fork: 取消拖拽时恢复按下前激活面板并平滑回弹预览到原槽位；退场条件：上游 DockArea 原生支持取消拖拽回弹与选中恢复。
    pub(crate) fn cancel_drag(self) {
        if let Some(drag) = self.drag.get_untracked() {
            let restore = drag.original_active.as_ref().filter(|panel| {
                untracked(|| self.visible(panel))
                    && self
                        .area
                        .with_untracked(|area| area.group_of_panel(panel.as_str()).is_some())
            });
            if let Some(panel) = restore {
                self.select(panel);
            }
            let target = if restore.is_some() {
                None
            } else {
                drag.source_bounds.map(|bounds| bounds.origin)
            };
            if self.begin_settle(&drag, false, target) {
                if restore.is_some() {
                    let generation = self.drag_generation.get();
                    let source = self.refs.with(|refs| {
                        refs.iter()
                            .flat_map(|refs| refs.tabs.borrow().clone())
                            .find(|(panel, _)| *panel == drag.panel)
                            .map(|(_, tab)| tab)
                    });
                    self.owner.run(|| {
                        spawn(async move {
                            let target = match source {
                                Some(tab) => {
                                    tab.measure().await.map(|measurement| measurement.page)
                                }
                                None => None,
                            };
                            if self.settling.with_untracked(|current| {
                                current
                                    .as_ref()
                                    .is_some_and(|current| current.generation == generation)
                            }) {
                                if let Some(target) = target {
                                    self.settling.update(|current| {
                                        if let Some(current) = current {
                                            current.target = Some(target);
                                        }
                                    });
                                } else {
                                    self.settling.set(None);
                                }
                            }
                        })
                    });
                }
                return;
            }
        }
        self.clear_drag();
    }

    /// Where `drag` would land with the pointer at `at`.
    fn resolve(self, drag: &TabDrag, at: Point<Points>) -> Option<DropAt> {
        if !self.droppable() {
            return None;
        }
        let zones = self.zones.get();
        if let Some(zone) = zones
            .iter()
            .find(|z| z.bar.is_some_and(|bar| bar.contains(&at)))
        {
            let resolved = self.resolve_bar(drag, zone, at);
            // MagicTutor fork: tab_drag_in_bar 模式下保留原槽位命中以维持栏内预览约束；非栏内模式沿用上游原槽位过滤；退场条件：上游支持栏内重排模式。
            return if self.props.tab_drag_in_bar.get() {
                resolved
            } else {
                resolved.filter(|t| !self.is_own_slot(drag, t))
            };
        }
        zones.iter().find_map(|zone| {
            let (group, content) = (zone.group?, zone.content?);
            if !content.contains(&at) {
                return None;
            }
            let side = split_placement_at(content, at);
            let alone = self
                .area
                .with(|area| area.group(group).is_some_and(|g| g.panels.len() == 1));
            if drag.source == Some(group) && (side.is_none() || alone) {
                return None;
            }
            Some(DropAt {
                group,
                side,
                index: None,
                bar_index: None,
                content,
                line: None,
            })
        })
    }

    /// Whether `target` is the slot `drag`'s panel already holds: a drop
    /// there moves nothing, so it shows no insertion line (as the source
    /// group's own content shows no indicator) and drops nothing.
    fn is_own_slot(self, drag: &TabDrag, target: &DropAt) -> bool {
        target.side.is_none()
            && self.area.with(|area| {
                area.group_of_panel(drag.panel.as_str()) == Some(target.group)
                    && area.group(target.group).is_some_and(|g| {
                        g.panels.iter().position(|p| *p == drag.panel) == target.index
                    })
            })
    }

    /// Over a tab bar: the slot the pointer is at. The compact strip lists
    /// several groups' panels; its slot is the place before (or after the
    /// last) panel there, in that panel's group.
    fn resolve_bar(self, drag: &TabDrag, zone: &Zone, at: Point<Points>) -> Option<DropAt> {
        let bar = zone.bar?;
        let (index, others) = slot_at(bar, &zone.tabs, &drag.panel, at);
        // One Cell in a terminal: a Cell is wider and taller than a point,
        // and a thinner line covers no Cell at all.
        let thickness = match (crate::terminal::is_terminal(), is_vertical(bar)) {
            (true, true) => crate::terminal::cell_height(),
            (true, false) => crate::terminal::cell_width(),
            (false, _) => LINE_THICKNESS,
        };
        let frames: Vec<Bounds<Points>> = others.iter().map(|(_, b)| *b).collect();
        let line = Some(slot_line(bar, &frames, index, thickness));
        let others: Vec<PanelId> = others.into_iter().map(|(p, _)| p.clone()).collect();
        match zone.group {
            Some(group) => Some(DropAt {
                group,
                side: None,
                index: Some(index),
                bar_index: Some(index),
                content: zone.content.unwrap_or(bar),
                line,
            }),
            None => {
                let (neighbor, after) = match others.get(index) {
                    Some(next) => (next.clone(), false),
                    None => (others.last()?.clone(), true),
                };
                self.area.with(|area| {
                    let group = area.group(area.group_of_panel(neighbor.as_str())?)?;
                    let kept: Vec<&PanelId> =
                        group.panels.iter().filter(|p| **p != drag.panel).collect();
                    let at = kept.iter().position(|p| **p == neighbor)? + usize::from(after);
                    Some(DropAt {
                        group: group.node,
                        side: None,
                        index: Some(at),
                        bar_index: Some(index),
                        content: bar,
                        line,
                    })
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::geometry::{point, size};

    use super::*;

    fn frame(x: f32, y: f32, w: f32, h: f32) -> Bounds<Points> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    /// A bar at (100, 50), 400 × 24, with tabs a, b and c 80 wide from its
    /// start, 4 apart.
    fn bar_of_three() -> (Bounds<Points>, Vec<(PanelId, Bounds<Points>)>) {
        let bar = frame(100.0, 50.0, 400.0, 24.0);
        let tabs = ["a", "b", "c"]
            .iter()
            .enumerate()
            .map(|(i, p)| {
                (
                    PanelId::from(*p),
                    frame(100.0 + 84.0 * i as f32, 50.0, 80.0, 24.0),
                )
            })
            .collect();
        (bar, tabs)
    }

    /// The line where dragging `panel` over the bar of three at `x` lands.
    fn line_at(panel: &'static str, x: f32) -> (usize, Bounds<Points>) {
        let (bar, tabs) = bar_of_three();
        let (index, others) = slot_at(bar, &tabs, &panel.into(), point(px(x), px(60.0)));
        let frames: Vec<_> = others.iter().map(|(_, b)| *b).collect();
        (index, slot_line(bar, &frames, index, px(2.0)))
    }

    #[test]
    fn the_first_slot_s_line_is_at_the_first_tab_s_start() {
        // c dragged before a: the bar's start, kept inside it.
        assert_eq!(line_at("c", 110.0), (0, frame(100.0, 50.0, 2.0, 24.0)));
        // a dragged before b (where it was): b's start, centered on it.
        assert_eq!(line_at("a", 150.0), (0, frame(183.0, 50.0, 2.0, 24.0)));
    }

    #[test]
    fn a_middle_slot_s_line_is_centered_between_its_tabs() {
        // c dragged between a (ending at 180) and b (starting at 184).
        assert_eq!(line_at("c", 190.0), (1, frame(181.0, 50.0, 2.0, 24.0)));
    }

    #[test]
    fn the_last_slot_s_line_is_at_the_last_tab_s_end() {
        // a dragged past c, which ends at 348.
        assert_eq!(line_at("a", 450.0), (2, frame(347.0, 50.0, 2.0, 24.0)));
    }

    #[test]
    fn a_bar_with_no_other_tab_has_its_line_at_its_start() {
        let bar = frame(0.0, 0.0, 300.0, 24.0);
        assert_eq!(slot_line(bar, &[], 0, px(2.0)), frame(0.0, 0.0, 2.0, 24.0));
    }

    #[test]
    fn a_vertical_bar_s_line_is_horizontal() {
        // A bar 30 wide and 300 tall, tabs 30 × 40 down it, 10 apart.
        let bar = frame(10.0, 100.0, 30.0, 300.0);
        let tabs: Vec<(PanelId, Bounds<Points>)> = ["a", "b", "c"]
            .iter()
            .enumerate()
            .map(|(i, p)| {
                (
                    PanelId::from(*p),
                    frame(10.0, 100.0 + 50.0 * i as f32, 30.0, 40.0),
                )
            })
            .collect();
        let line = |y: f32| {
            let (index, others) = slot_at(bar, &tabs, &"a".into(), point(px(25.0), px(y)));
            let frames: Vec<_> = others.iter().map(|(_, b)| *b).collect();
            (index, slot_line(bar, &frames, index, px(2.0)))
        };
        // Before b (starting at 150), between b (ending at 190) and c
        // (starting at 200), after c (ending at 240).
        assert_eq!(line(120.0), (0, frame(10.0, 149.0, 30.0, 2.0)));
        assert_eq!(line(180.0), (1, frame(10.0, 194.0, 30.0, 2.0)));
        assert_eq!(line(300.0), (2, frame(10.0, 239.0, 30.0, 2.0)));
    }
}
