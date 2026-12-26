// MagicTutor fork: 子菜单斜向指针安全三角走廊（SubmenuAim），防止鼠标斜向移入子菜单时经过兄弟行导致子菜单提前关闭；退场条件：上游 Menu 原生实现斜向安全三角走廊。
use std::{rc::Rc, time::Duration};

use nsh_core::prelude::*;

/// The pointer can cross sibling rows while going from a trigger to its
/// submenu. Each level owns its corridor and the last row crossed.
#[derive(Clone, Copy)]
pub struct SubmenuAim(Stored<(u64, Option<PointerCorridor>)>);

struct PointerCorridor {
    origin: Point<Points>,
    near_x: Points,
    top: Points,
    bottom: Points,
    last_x: Points,
    pending: Option<(u64, Rc<dyn Fn()>)>,
}

const CORRIDOR_IDLE_DELAY: Duration = Duration::from_millis(300);
const CORRIDOR_JITTER_TOLERANCE: f32 = 3.0;
const CORRIDOR_NEAR_EDGE_PAD: f32 = 4.0;

/// 纯几何判定：判断指针位置 `at` 是否仍在由 `origin` 指向子菜单近侧边 `(near_x, [top, bottom])`
/// 构成的安全三角形内，且整体朝目标推进（允许 `CORRIDOR_JITTER_TOLERANCE` 像素水平微抖）。
/// 返回 `(in_corridor, advanced)`：`advanced` 表示指针在推进方向上刷新了最远横坐标。
fn evaluate_corridor(
    origin: Point<Points>,
    last_x: Points,
    near_x: Points,
    top: Points,
    bottom: Points,
    at: Point<Points>,
) -> (bool, bool) {
    let width = near_x.0 - origin.x.0;
    if width.abs() < f32::EPSILON {
        return (false, false);
    }
    let dir = width.signum();
    let progress = (at.x.0 - origin.x.0) / width;
    let delta_toward = (at.x.0 - last_x.0) * dir;
    if delta_toward < -CORRIDOR_JITTER_TOLERANCE || !(0.0..=1.0).contains(&progress) {
        return (false, false);
    }
    let edge_y = origin.y.0;
    let padded_top = top.0 - CORRIDOR_NEAR_EDGE_PAD;
    let padded_bottom = bottom.0 + CORRIDOR_NEAR_EDGE_PAD;
    let min_y = edge_y + (padded_top - edge_y) * progress;
    let max_y = edge_y + (padded_bottom - edge_y) * progress;
    let in_triangle = (min_y.min(max_y)..=min_y.max(max_y)).contains(&at.y.0);
    (in_triangle, in_triangle && delta_toward > 0.0)
}

impl SubmenuAim {
    /// Create one corridor tracker in the current menu owner.
    pub fn new() -> Self {
        Self(stored((0, None)))
    }

    /// End the corridor when the pointer enters the submenu or a row is pressed.
    pub fn clear(self) {
        self.clear_if_live();
    }

    pub(super) fn clear_if_live(self) -> bool {
        self.0
            .try_with(|(generation, corridor)| {
                *generation += 1;
                *corridor = None;
            })
            .is_some()
    }

    fn arm_idle_timer(self, generation: u64) {
        let deadline = nsh_core::time::now() + CORRIDOR_IDLE_DELAY;
        spawn(async move {
            timer_until(deadline).await;
            let pending = self.0.try_with(|(current, corridor)| {
                if *current == generation {
                    corridor.take().and_then(|corridor| corridor.pending)
                } else {
                    None
                }
            });
            if let Some(Some((_, action))) = pending {
                action();
            }
        });
    }

    /// Keep the current submenu while the pointer moves towards its measured near edge.
    pub fn start(self, origin: Point<Points>, bounds: Bounds<Points>, side: Placement) {
        let near_x = match side {
            Placement::Right => bounds.origin.x,
            Placement::Left => bounds.origin.x + bounds.size.width,
            _ => return,
        };
        if near_x == origin.x {
            return;
        }
        let Some(generation) = self.0.try_with(|(generation, corridor)| {
            *generation += 1;
            *corridor = Some(PointerCorridor {
                origin,
                near_x,
                top: bounds.origin.y,
                bottom: bounds.origin.y + bounds.size.height,
                last_x: origin.x,
                pending: None,
            });
            *generation
        }) else {
            return;
        };
        self.arm_idle_timer(generation);
    }

    /// Defer this row's action while the pointer remains in the active corridor.
    pub fn defer(self, key: u64, at: Point<Points>, action: Rc<dyn Fn()>) -> bool {
        let mut reschedule = None;
        let deferred = self
            .0
            .try_with(|(generation, corridor)| {
                if let Some(aim) = corridor {
                    let (in_corridor, advanced) = evaluate_corridor(
                        aim.origin, aim.last_x, aim.near_x, aim.top, aim.bottom, at,
                    );
                    if in_corridor {
                        if advanced {
                            aim.last_x = at.x;
                            *generation += 1;
                            reschedule = Some(*generation);
                        }
                        aim.pending = Some((key, action));
                        return true;
                    }
                }
                *corridor = None;
                false
            })
            .unwrap_or(true);
        if let Some(generation) = reschedule {
            self.arm_idle_timer(generation);
        }
        deferred
    }

    /// Drop a pending switch when the pointer leaves that row.
    pub fn leave_row(self, key: u64) {
        self.0.try_with(|(_, corridor)| {
            if let Some(aim) = corridor
                && aim
                    .pending
                    .as_ref()
                    .is_some_and(|(pending, _)| *pending == key)
            {
                aim.pending = None;
            }
        });
    }
}

impl Default for SubmenuAim {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::evaluate_corridor;
    use nsh_core::prelude::*;

    #[test]
    fn corridor_allows_diagonal_move_and_rejects_straight_vertical_move() {
        let origin = Point::new(px(100.0), px(100.0));
        let (near_x, top, bottom) = (px(200.0), px(100.0), px(300.0));

        // 竖直向下移动立刻离开安全三角，不产生误拦截。
        assert_eq!(
            evaluate_corridor(
                origin,
                origin.x,
                near_x,
                top,
                bottom,
                Point::new(px(100.0), px(130.0)),
            ),
            (false, false)
        );

        // 斜向移往子菜单右下角受安全三角保护并刷新推进进度。
        assert_eq!(
            evaluate_corridor(
                origin,
                origin.x,
                near_x,
                top,
                bottom,
                Point::new(px(130.0), px(150.0)),
            ),
            (true, true)
        );
    }

    #[test]
    fn corridor_tolerates_small_horizontal_jitter_but_exits_on_retreat() {
        let origin = Point::new(px(100.0), px(100.0));
        let (near_x, top, bottom) = (px(200.0), px(100.0), px(300.0));

        // 轻微回抖 2px 仍在走廊内，但不重置推进进度。
        assert_eq!(
            evaluate_corridor(
                origin,
                px(150.0),
                near_x,
                top,
                bottom,
                Point::new(px(148.0), px(160.0)),
            ),
            (true, false)
        );

        // 明显回撤 10px 立即退出走廊。
        assert_eq!(
            evaluate_corridor(
                origin,
                px(150.0),
                near_x,
                top,
                bottom,
                Point::new(px(140.0), px(160.0)),
            ),
            (false, false)
        );
    }

    #[test]
    fn corridor_supports_left_side_submenu_placement() {
        let origin = Point::new(px(300.0), px(120.0));
        let (near_x, top, bottom) = (px(200.0), px(100.0), px(260.0));

        assert_eq!(
            evaluate_corridor(
                origin,
                origin.x,
                near_x,
                top,
                bottom,
                Point::new(px(260.0), px(160.0)),
            ),
            (true, true)
        );
        assert_eq!(
            evaluate_corridor(
                origin,
                px(260.0),
                near_x,
                top,
                bottom,
                Point::new(px(262.0), px(160.0)),
            ),
            (true, false)
        );
    }
}
