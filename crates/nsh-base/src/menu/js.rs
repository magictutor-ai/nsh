// MagicTutor fork: 为 MenuGroup 互斥菜单组提供 JS 宿主类桥接，使 JS 与原生菜单共享同一 Rc 句柄；退场条件：上游 Menu 原生支持互斥组。
//! The JS class owns a handle of the same native menu group. No JS registry
//! or second exclusivity implementation: native menus share its Rc directly.
use nsh_core::{
    element::{Arg, Instance, JsHost, JsIn, JsOwned, PropError, Ret, TsTypes},
    prelude::*,
};

/// A shared native menu group. Opening one member closes the previous one.
/// JS collection or dispose releases this handle; mounted menus keep theirs.
#[class]
#[derive(Debug)]
pub(crate) struct MenuGroup {
    inner: super::MenuGroup,
}
#[class]
impl MenuGroup {
    /// A group with no open menu.
    pub(crate) fn new() -> Self {
        Self {
            inner: super::MenuGroup::new(),
        }
    }
}
pub(super) fn ts_type(types: &mut TsTypes) -> String {
    <Instance<MenuGroup> as Arg>::ts_type(types)
}
pub(super) fn from_js(value: JsIn<'_>) -> Result<super::MenuGroup, PropError> {
    let group = <Instance<MenuGroup> as Arg>::from_js(value)?;
    if group.is_disposed() {
        return Err(value.expected("a live MenuGroup"));
    }
    Ok(group.with(|group| group.inner.clone()))
}
pub(super) fn to_js<'a>(
    group: &super::MenuGroup,
    host: &'a dyn JsHost,
) -> Result<JsOwned<'a>, PropError> {
    <Instance<MenuGroup> as Ret>::into_js(
        Instance::new(MenuGroup {
            inner: group.clone(),
        }),
        host,
    )
}
