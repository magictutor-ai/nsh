// MagicTutor fork: 标签栏实时重排位移动画、栏内约束拖拽预览与落位回弹；退场条件：上游 DockArea 原生支持标签重排与落位动效。
use nsh_core::{
    geometry::{Bounds, Point, Points},
    prelude::*,
};

use super::{
    dock_area::{AreaCx, GroupRefs, SettlingTab, TabDrag, Zone},
    layout::{NodeId, PanelId},
};
use super::tab_group::page_bounds;

/// The tab bar's reorder motion: GPUI Component's `spring_move` (280 ms
/// response, 0.85 damping), so crossing a midpoint moves the neighbor
/// with the same restrained spring as a selected-tab indicator.
const REORDER_SPRING: Spring = Spring {
    stiffness: 503.75,
    damping: 38.15,
    mass: 1.0,
    velocity: None,
    frame_rate: None,
};

pub(super) fn move_tab_value(
    value: AnimatedValue,
    to: f32,
    changed: bool,
    duration: Option<f32>,
) {
    if reduce_motion() {
        value.set(to);
    } else if !changed {
        return;
    } else if let Some(duration) = duration {
        let _ = value.timing(
            to,
            duration.max(0.0),
            Easing::Curve(Curve::Quad, EaseMode::Out),
        );
    } else {
        let _ = value.spring(to, REORDER_SPRING);
    }
}

/// The dragged tab's original index and the slot under the pointer, when
/// the pointer is over the bar that holds it.
fn reorder_target(zone: &Zone, drag: &TabDrag) -> Option<(usize, usize)> {
    let target = drag.target?;
    if target.side.is_some() || target.bar_index.is_none() {
        return None;
    }
    if zone.group.is_some() && zone.group != Some(target.group) {
        return None;
    }
    let source = zone
        .tabs
        .iter()
        .position(|(panel, _)| *panel == drag.panel)?;
    Some((source, target.bar_index?))
}

/// How far `tab` moves to open the dragged tab's slot. The underlying
/// layout stays untouched until drop: this is a live bar preview, so the
/// dragged tab's floating preview can keep following the pointer.
pub(super) fn reorder_offset(zone: &Zone, drag: &TabDrag, tab: &PanelId) -> Point<Points> {
    let Some((source, target)) = reorder_target(zone, drag) else {
        return Point::default();
    };
    let Some(index) = zone.tabs.iter().position(|(panel, _)| panel == tab) else {
        return Point::default();
    };
    let moves = if target < source {
        (target..source).contains(&index)
    } else if target > source {
        (source + 1..=target).contains(&index)
    } else {
        false
    };
    if !moves {
        return Point::default();
    }
    let source_bounds = &zone.tabs[source].1;
    let bar = zone.bar.unwrap_or(*source_bounds);
    let vertical = bar.size.height > bar.size.width;
    let step = if vertical {
        source_bounds.size.height + tab_gap(&zone.tabs, source, true)
    } else {
        source_bounds.size.width + tab_gap(&zone.tabs, source, false)
    };
    match (vertical, target < source) {
        (true, true) => Point::new(Points::ZERO, step),
        (true, false) => Point::new(Points::ZERO, Points(-step.0)),
        (false, true) => Point::new(step, Points::ZERO),
        (false, false) => Point::new(Points(-step.0), Points::ZERO),
    }
}

/// The empty space beside the dragged tab, in its bar's direction.
fn tab_gap(tabs: &[(PanelId, Bounds<Points>)], source: usize, vertical: bool) -> Points {
    let gap = if let Some((_, next)) = tabs.get(source + 1) {
        if vertical {
            next.origin.y - (tabs[source].1.origin.y + tabs[source].1.size.height)
        } else {
            next.origin.x - (tabs[source].1.origin.x + tabs[source].1.size.width)
        }
    } else if source > 0 {
        let previous = &tabs[source - 1].1;
        if vertical {
            tabs[source].1.origin.y - (previous.origin.y + previous.size.height)
        } else {
            tabs[source].1.origin.x - (previous.origin.x + previous.size.width)
        }
    } else {
        Points::ZERO
    };
    gap.max(Points::ZERO)
}

impl AreaCx {
    /// A tab's drag began at `pointer`: the groups are measured.
    // MagicTutor fork: 拖拽开始记录起点/原始激活标签、按视觉顺序排序测量结果并回填 source_bounds，防止重排后复用旧注册顺序；退场条件：上游 DockArea 原生支持视觉顺序排序与源几何记录。
    pub(crate) fn start_drag(
        self,
        panel: PanelId,
        source: Option<NodeId>,
        pointer: Point<Points>,
        origin: Point<Points>,
        original_active: Option<PanelId>,
    ) {
        let generation = self.drag_generation.get().wrapping_add(1);
        self.drag_generation.replace(generation);
        self.settling.set(None);
        let compact = self.compact.get_untracked();
        let refs: Vec<GroupRefs> = self.refs.with(|all| {
            all.iter()
                .filter(|r| r.group.is_none() == compact)
                .cloned()
                .collect()
        });
        self.drag.set(Some(TabDrag {
            panel,
            source,
            pointer,
            origin,
            source_bounds: None,
            original_active,
            measuring: !refs.is_empty(),
            pending_drop: None,
            target: None,
        }));
        self.zones.replace(Vec::new());
        if refs.is_empty() {
            return;
        }
        spawn(async move {
            let pending: Vec<_> = refs
                .iter()
                .map(|r| {
                    let tabs: Vec<_> = r
                        .tabs
                        .borrow()
                        .iter()
                        .map(|(p, e)| (p.clone(), e.measure()))
                        .collect();
                    (
                        r.group,
                        r.bar.measure(),
                        r.content.map(|c| c.measure()),
                        tabs,
                    )
                })
                .collect();
            let mut zones = Vec::with_capacity(pending.len());
            for (group, bar, content, tabs) in pending {
                let bar = bar.await.map(page_bounds);
                let content = match content {
                    Some(content) => content.await.map(page_bounds),
                    None => None,
                };
                let mut measured = Vec::with_capacity(tabs.len());
                for (panel, tab) in tabs {
                    if let Some(m) = tab.await {
                        measured.push((panel, page_bounds(m)));
                    }
                }
                let vertical = bar.is_some_and(|bar| bar.size.height > bar.size.width);
                measured.sort_by(|(_, a), (_, b)| {
                    let coordinate = |bounds: &Bounds<Points>| {
                        if vertical {
                            bounds.center().y.0
                        } else {
                            bounds.center().x.0
                        }
                    };
                    coordinate(a).total_cmp(&coordinate(b))
                });
                zones.push(Zone {
                    group,
                    bar,
                    content,
                    tabs: measured,
                });
            }
            if self.drag_generation.get() != generation || self.drag.with_untracked(Option::is_none)
            {
                return;
            }
            let source_bounds = self.drag.with_untracked(|drag| {
                drag.as_ref().and_then(|drag| {
                    zones
                        .iter()
                        .flat_map(|zone| zone.tabs.iter())
                        .find(|(panel, _)| *panel == drag.panel)
                        .map(|(_, bounds)| *bounds)
                })
            });
            self.drag.update(|drag| {
                if let Some(drag) = drag {
                    drag.source_bounds = source_bounds;
                }
            });
            self.zones.replace(zones);
            let mut pending_drop = None;
            let mut pointer = None;
            self.drag.update(|drag| {
                if let Some(drag) = drag {
                    drag.measuring = false;
                    pending_drop = drag.pending_drop.take();
                    pointer = Some(drag.pointer);
                }
            });
            if let Some(drop_pointer) = pending_drop {
                self.drop_at(drop_pointer);
            } else if let Some(pointer) = pointer {
                self.drag_to(pointer);
            }
        });
    }

    // MagicTutor fork: 计算拖拽预览原点，并在 tab_drag_in_bar 模式下将预览约束在源标签栏基线与左右边界内；退场条件：上游 DockArea 原生支持栏内约束拖拽预览。
    pub(crate) fn preview_origin(self, drag: &TabDrag) -> Point<Points> {
        let Some(source) = drag.source_bounds else {
            return drag.pointer;
        };
        let mut origin = drag.pointer - (drag.origin - source.origin);
        if !self.props.tab_drag_in_bar.get()
            || !drag.target.is_some_and(|target| {
                target.bar_index.is_some() && drag.source == Some(target.group)
            })
        {
            return origin;
        }
        let zone = self
            .zones
            .with(|zones| zones.iter().find(|zone| zone.group == drag.source).cloned());
        if let Some(zone) = zone {
            if let Some(bar) = zone.bar {
                let left = zone
                    .tabs
                    .iter()
                    .map(|(_, bounds)| bounds.origin.x)
                    .reduce(Points::min)
                    .unwrap_or(bar.origin.x);
                let reserved = self
                    .props
                    .tab_sizing
                    .get()
                    .map_or(0.0, |policy| policy.reserved);
                let right = left + px((bar.size.width.0 - reserved - source.size.width.0).max(0.0));
                origin.x = origin.x.max(left).min(right);
                origin.y = source.origin.y;
            }
        }
        origin
    }

    pub(super) fn begin_settle(
        self,
        drag: &TabDrag,
        committed: bool,
        target: Option<Point<Points>>,
    ) -> bool {
        let Some(bounds) = drag.source_bounds else {
            return false;
        };
        if untracked(reduce_motion)
            || self.props.tab_reorder_duration_ms.get_untracked().is_none()
            || self.props.render_drag_preview.get_untracked().is_none()
        {
            return false;
        }
        self.settling.set(Some(SettlingTab {
            panel: drag.panel.clone(),
            source_bounds: bounds,
            start: self.preview_origin(drag),
            target,
            generation: self.drag_generation.get().wrapping_add(1),
            committed,
            layout_offsets: if committed {
                self.committed_tab_offsets(drag)
            } else {
                Vec::new()
            },
        }));
        self.clear_drag();
        true
    }

    fn committed_tab_offsets(self, drag: &TabDrag) -> Vec<(PanelId, Point<Points>)> {
        let Some(policy) = self.props.tab_sizing.get_untracked() else {
            return Vec::new();
        };
        let Some(group) = drag
            .source
            .and_then(|source| self.area.with_untracked(|area| area.group(source)))
        else {
            return Vec::new();
        };
        let sizing = self.refs.with(|refs| {
            refs.iter()
                .find(|refs| refs.group == Some(group.node))
                .and_then(|refs| refs.sizing)
        });
        let Some(sizing) = sizing else {
            return Vec::new();
        };
        let old: Vec<_> = group
            .panels
            .into_iter()
            .filter(|panel| untracked(|| self.visible(panel)))
            .collect();
        let Some(source) = old.iter().position(|panel| *panel == drag.panel) else {
            return Vec::new();
        };
        let widths = sizing.widths.get_untracked();
        if widths.len() != old.len() {
            return Vec::new();
        }
        let mut next = old.clone();
        let panel = next.remove(source);
        let target = drag
            .target
            .and_then(|target| target.bar_index)
            .unwrap_or(source)
            .min(next.len());
        next.insert(target, panel);
        let available = widths.iter().sum::<f32>()
            + policy.gap * old.len().saturating_sub(1) as f32
            + policy.reserved;
        let next_widths = policy.widths(next.len(), target, available);
        let mut old_x = 0.0;
        let before: Vec<_> = old
            .into_iter()
            .zip(widths)
            .map(|(panel, width)| {
                let origin = old_x;
                old_x += width + policy.gap;
                (panel, origin)
            })
            .collect();
        let mut next_x = 0.0;
        next.into_iter()
            .zip(next_widths)
            .map(|(panel, width)| {
                let prior = before
                    .iter()
                    .find(|(id, _)| *id == panel)
                    .map_or(next_x, |(_, x)| *x);
                let delta = Point::new(px(next_x - prior), px(0.0));
                next_x += width + policy.gap;
                (panel, delta)
            })
            .collect()
    }

    pub(super) fn clear_drag(self) {
        self.drag_generation
            .replace(self.drag_generation.get().wrapping_add(1));
        self.drag.set(None);
        self.zones.replace(Vec::new());
    }
}
