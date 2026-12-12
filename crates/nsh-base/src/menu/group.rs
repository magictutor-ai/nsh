// MagicTutor fork: 菜单互斥组（MenuGroup）与子菜单斜向指针走廊（SubmenuAim）；退场条件：上游 Menu 原生支持互斥组与斜向安全走廊。
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fmt,
    rc::{Rc, Weak},
    time::Duration,
};

use nsh_core::{
    element::{JsHost, JsIn, JsOwned, PropError, TsTypes},
    prelude::*,
};

use super::{MenuChange, js};
use crate::popup::OpenChangeReason;

/// A set of menus that stay mutually exclusive: opening one closes the
/// open menu in the same group. Menus keep their own open state, so a
/// context menu keeps the pointer at which it opened. Share one value with
/// every menu in the group.
#[derive(Clone, Default)]
pub struct MenuGroup(Rc<MenuGroupState>);

#[derive(Default)]
struct MenuGroupState {
    next: Cell<u64>,
    open: Cell<Option<u64>>,
    menus: RefCell<HashMap<u64, Weak<dyn Fn(bool, OpenChangeReason)>>>,
}

impl PartialEq for MenuGroup {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl JsValue for MenuGroup {
    fn ts_type(_types: &mut TsTypes) -> String {
        js::ts_type(_types)
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        js::from_js(value)
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        js::to_js(self, host)
    }
}

impl fmt::Debug for MenuGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MenuGroup")
            .field(&Rc::as_ptr(&self.0))
            .finish()
    }
}

impl MenuGroup {
    /// A new group with no open menu.
    pub fn new() -> Self {
        Self::default()
    }

    fn join(&self) -> MenuMembership {
        let id = self.0.next.get();
        self.0.next.set(id.wrapping_add(1));
        MenuMembership {
            group: self.0.clone(),
            id,
        }
    }
}

#[derive(Clone)]
struct MenuMembership {
    group: Rc<MenuGroupState>,
    id: u64,
}

impl MenuMembership {
    fn register(&self, change: Weak<dyn Fn(bool, OpenChangeReason)>) {
        self.group.menus.borrow_mut().insert(self.id, change);
    }

    fn opening(&self) {
        let previous = self.group.open.get().filter(|id| *id != self.id);
        if let Some(previous) = previous
            && let Some(close) = self
                .group
                .menus
                .borrow()
                .get(&previous)
                .and_then(Weak::upgrade)
        {
            close(false, OpenChangeReason::Hover);
        }
        self.group.open.set(Some(self.id));
    }

    fn closing(&self) {
        if self.group.open.get() == Some(self.id) {
            self.group.open.set(None);
        }
    }
}

pub(super) fn grouped_change(
    group: Prop<Option<MenuGroup>>,
    report: impl Fn(bool, OpenChangeReason) + 'static,
) -> MenuChange {
    let membership = group.get_untracked().map(|group| group.join());
    let registration = membership.clone();
    let change: MenuChange = Rc::new(move |open, reason| {
        if let Some(membership) = &membership {
            if open {
                membership.opening();
            } else {
                membership.closing();
            }
        }
        report(open, reason);
    });
    if let Some(membership) = registration {
        membership.register(Rc::downgrade(&change));
    }
    change
}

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
        self.0.try_with(|(_, corridor)| *corridor = None).is_some()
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
        let deadline = nsh_core::time::now() + Duration::from_millis(300);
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

    /// Defer this row's action while the pointer remains in the active corridor.
    pub fn defer(self, key: u64, at: Point<Points>, action: Rc<dyn Fn()>) -> bool {
        self.0
            .try_with(|(_, corridor)| {
                if let Some(aim) = corridor {
                    let width = aim.near_x.0 - aim.origin.x.0;
                    let progress = (at.x.0 - aim.origin.x.0) / width;
                    let toward = (at.x.0 - aim.last_x.0) / width >= 0.0;
                    let edge_y = aim.origin.y.0;
                    let top = edge_y + (aim.top.0 - edge_y) * progress;
                    let bottom = edge_y + (aim.bottom.0 - edge_y) * progress;
                    if toward && (0.0..=1.0).contains(&progress) && (top..=bottom).contains(&at.y.0)
                    {
                        aim.last_x = at.x;
                        aim.pending = Some((key, action));
                        return true;
                    }
                }
                *corridor = None;
                false
            })
            .unwrap_or(true)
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
