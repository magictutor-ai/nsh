//! The context menu steps: `rightClick(<selector>)`, the mouse's secondary
//! button over a view, and choosing from (or closing) the menu the app
//! then shows with `Menu.popup`, as a user does on a desktop; and the
//! system's edit menu an editor opens over the selection it draws
//! (`Command::OpenEditMenu`), with the platform's labels.

use nsh_core::{
    ContextMenuEvent, EditAction, EventKind, EventPayload, MouseButton, MouseEvent, NodeId,
    PasteEvent, PayloadValue, Point, PointerType, Points, ROOT_ID, element::PropEnum,
    geometry::point, platform::Os,
};

use super::Headless;
use crate::{menu, selector::Selector};

impl Headless {
    /// The step `rightClick(<selector>)`: the mouse's secondary button over
    /// the middle of the view `selector` names, on a desktop (`open`'s
    /// `platform`): the view, or the nearest around it listening, hears
    /// `onContextMenu`; its handler shows a menu (`Menu.popup`) or its own
    /// UI. A phone has no mouse: there it fails.
    pub fn right_click(&mut self, selector: &str) -> Result<(), String> {
        let parsed = Selector::parse(selector)?;
        self.step(format!("rightClick({selector})"));
        self.input_with(nsh_core::platform::InputModality::Pointer);
        if !self.environment.desktop() {
            return Err(
                "a phone has no mouse to right-click with: open the app as a desktop (`platform`)"
                    .into(),
            );
        }
        let pick = self.screen.view(&parsed);
        let target = self.picked(pick, selector, "view")?;
        let at = self
            .screen
            .bounds_in_root(target)
            .ok_or_else(|| format!("`{selector}` is not on screen"))?
            .center();
        self.activate_window_of(target);
        if let Some(id) = self.screen.context_menu_target(target) {
            let origin = self
                .screen
                .bounds_in_root(id)
                .map_or(Default::default(), |b| b.origin);
            let event = ContextMenuEvent::new(
                point(at.x - origin.x, at.y - origin.y),
                at,
                Default::default(),
                Some(PointerType::Mouse),
            );
            self.send(id, EventKind::ContextMenu, EventPayload::ContextMenu(event));
        }
        // A click releases its button, as the desktop hosts report it.
        for id in self.screen.mouse_up_targets(target) {
            let origin = self
                .screen
                .bounds_in_root(id)
                .map_or(Default::default(), |b| b.origin);
            let event = MouseEvent::released(
                point(at.x - origin.x, at.y - origin.y),
                at,
                Default::default(),
                MouseButton::Right,
            );
            self.send(id, EventKind::MouseUp, EventPayload::Mouse(event));
        }
        self.done()
    }

    /// The actions of the context menu the app shows (`Menu.popup`), `None`
    /// when none is open.
    pub fn menu(&self) -> Option<Vec<menu::Entry>> {
        if let Some(items) = self.screen.menu() {
            return Some(menu::entries(items));
        }
        let (_, actions) = self.screen.edit_menu()?;
        let entries = self
            .edit_menu_items(actions)
            .into_iter()
            .map(|(label, _)| menu::Entry {
                label: label.into(),
                disabled: false,
                checked: None,
            })
            .collect();
        Some(entries)
    }

    /// What the platform's edit menu shows of `actions`, labelled as the
    /// system labels them: Paste only with something on the clipboard.
    fn edit_menu_items(&self, actions: &[EditAction]) -> Vec<(&'static str, EditAction)> {
        let android = self.environment.os == Os::Android;
        let pastes = self.screen.clipboard().is_some_and(|text| !text.is_empty());
        actions
            .iter()
            .filter_map(|&action| {
                let label = match action {
                    EditAction::Cut => "Cut",
                    EditAction::Copy => "Copy",
                    EditAction::Paste if pastes => "Paste",
                    EditAction::SelectAll if android => "Select all",
                    EditAction::SelectAll => "Select All",
                    _ => return None,
                };
                Some((label, action))
            })
            .collect()
    }

    /// Chooses `label` from the open edit menu: Paste pastes the clipboard
    /// into the input, the other actions go to it (`onEditAction`).
    fn choose_edit_menu_item(&mut self, label: &str) -> Result<(), String> {
        let (input, items) = {
            let (input, actions) = self.screen.edit_menu().ok_or("no menu is open")?;
            (input, self.edit_menu_items(actions))
        };
        let Some(&(_, action)) = items.iter().find(|(l, _)| *l == label) else {
            let shown: Vec<&str> = items.iter().map(|(l, _)| *l).collect();
            return Err(format!(
                "the edit menu has no `{label}`: it shows {}",
                shown.join(", ")
            ));
        };
        self.screen.edit_menu_closed();
        if action == EditAction::Paste {
            let text = self.screen.clipboard().unwrap_or_default().to_owned();
            self.paste_into(input, &PasteEvent::new(text));
        } else {
            self.send(
                input,
                EventKind::EditAction,
                EventPayload::Map(vec![("action", PayloadValue::Str(action.js_name().into()))]),
            );
        }
        Ok(())
    }

    /// The step `chooseMenuItem(<label>)`: chooses the open context menu's
    /// action labelled `label` (a submenu's: `"Share > Mail"`), as a click
    /// on it does: the app hears `onMenu` with its id, then the menu closes.
    pub fn choose_menu_item(&mut self, label: &str) -> Result<(), String> {
        self.step(format!("chooseMenuItem({label})"));
        if self.screen.menu().is_none() && self.screen.edit_menu().is_some() {
            self.choose_edit_menu_item(label)?;
            return self.done();
        }
        let items = self.screen.menu().ok_or("no context menu is open")?;
        let action = menu::find(items, label)?;
        let id = action.id;
        if id != 0 {
            self.menu_event(vec![("id", PayloadValue::Number(f64::from(id)))]);
        }
        self.close_open_menu();
        self.done()
    }

    /// The step `closeMenu()`: the open context menu closes with nothing
    /// chosen, as Escape or a click elsewhere closes it.
    pub fn close_menu(&mut self) -> Result<(), String> {
        self.step("closeMenu");
        if self.screen.menu().is_none() && self.screen.edit_menu().is_some() {
            self.screen.edit_menu_closed();
            return self.done();
        }
        if self.screen.menu().is_none() {
            return Err("no context menu is open".into());
        }
        self.close_open_menu();
        self.done()
    }

    fn close_open_menu(&mut self) {
        self.screen.menu_closed();
        // The app's `Menu.popup` promise settles.
        self.menu_event(vec![
            ("id", PayloadValue::Number(0.0)),
            ("closed", PayloadValue::Bool(true)),
        ]);
    }

    fn menu_event(&self, fields: Vec<(&'static str, PayloadValue)>) {
        self.engine
            .control()
            .dispatch_event(ROOT_ID, EventKind::Menu, EventPayload::Map(fields));
    }

    /// The step `dropFiles(<selector>, <uris>)`: local files (`file:`
    /// URLs) dragged from a file manager, or web links (`http:`, `https:`)
    /// dragged from a browser, dropped on the middle of the view `selector`
    /// names; it, or the nearest view around it listening, hears
    /// `onFileDrop`, the links in its `links`. Desktops only, as the
    /// platforms report it.
    pub fn drop_files(&mut self, selector: &str, uris: Vec<String>) -> Result<(), String> {
        self.drop_files_at(selector, uris, [0.5, 0.5])
    }

    // MagicTutor fork: 支持在目标视图指定比例坐标投放文件、持续拖拽移动与取消离开，并透传局部坐标 position；退场条件：上游 Headless 原生支持 drop_files_at/move_file_drag_at/leave_file_drag 后可移除。
    /// Drop files at fractions of the named view's visual width and height.
    pub fn drop_files_at(
        &mut self,
        selector: &str,
        uris: Vec<String>,
        fraction: [f32; 2],
    ) -> Result<(), String> {
        let Some(target) = self.file_drag_target_at(selector, fraction)? else {
            self.clear_file_drag();
            return Err(format!("no view at `{selector}` listens to `onFileDrop`"));
        };
        let (uris, links) = nsh_core::platform::split_dropped_urls(uris)?;
        let payload = if !links.is_empty() {
            EventPayload::FileContents(Box::new(
                nsh_core::FileContents::new(Vec::new(), Vec::new(), Some(target.page_position))
                    .with_uris(uris)
                    .with_links(links),
            ))
        } else {
            EventPayload::FileDropAt {
                uris,
                page_position: target.page_position,
                position: Some(target.position),
            }
        };
        self.send(target.id, EventKind::FileDrop, payload);
        self.clear_file_drag();
        self.done()
    }

    /// Moves an offered file drag to a view without dropping it.
    pub fn move_file_drag_at(
        &mut self,
        selector: &str,
        uris: Vec<String>,
        fraction: [f32; 2],
    ) -> Result<(), String> {
        let target = self
            .file_drag_target_at(selector, fraction)?
            .filter(|_| !uris.is_empty());
        let next = target.as_ref().map(|target| target.id);
        if self.file_drag_target != next {
            self.clear_file_drag();
            self.file_drag_target = next;
            if let Some(next) = next
                && self.screen.hears(next, EventKind::FileDragEnter)
            {
                self.send(next, EventKind::FileDragEnter, EventPayload::FileDrop(uris));
            }
        }
        if let Some(target) = target
            && self.screen.hears(target.id, EventKind::FileDragMove)
        {
            self.send(
                target.id,
                EventKind::FileDragMove,
                EventPayload::FileDragMove {
                    page_position: target.page_position,
                    position: target.position,
                },
            );
        }
        self.done()
    }

    /// Cancels a held file drag or moves it outside this window.
    pub fn leave_file_drag(&mut self) -> Result<(), String> {
        self.clear_file_drag();
        self.done()
    }

    fn clear_file_drag(&mut self) {
        if let Some(previous) = self.file_drag_target.take()
            && self.screen.hears(previous, EventKind::FileDragLeave)
        {
            self.send(previous, EventKind::FileDragLeave, EventPayload::None);
        }
    }

    fn file_drag_target_at(
        &mut self,
        selector: &str,
        fraction: [f32; 2],
    ) -> Result<Option<FileDragTarget>, String> {
        if fraction.iter().any(|value| !(0.0..=1.0).contains(value)) {
            return Err("file drag fractions must be between 0 and 1".into());
        }
        let parsed = Selector::parse(selector)?;
        self.step(format!("fileDrag({selector})"));
        if !self.environment.desktop() {
            return Err("files are dragged on a desktop: open the app as one (`platform`)".into());
        }
        let pick = self.screen.view(&parsed);
        let target = self.picked(pick, selector, "view")?;
        let Some(id) = self
            .screen
            .chain(target)
            .into_iter()
            .find(|&id| self.screen.hears(id, EventKind::FileDrop))
        else {
            return Ok(None);
        };
        let named = self.screen.match_inside(&parsed, target).unwrap_or(target);
        let at = self.screen.visual_bounds_in_root(named);
        let frames = self
            .screen
            .visual_bounds_in_root(id)
            .zip(self.screen.bounds_in_root(id));
        let (Some(at), Some((visual, layout))) = (at, frames) else {
            return Err(format!("no file drag geometry for `{selector}`"));
        };
        if visual.is_empty() {
            return Err(format!("empty file drag destination for `{selector}`"));
        }
        let page_position =
            at.origin + point(at.size.width * fraction[0], at.size.height * fraction[1]);
        let delta = page_position - visual.origin;
        let position = point(
            layout.size.width * (delta.x / visual.size.width),
            layout.size.height * (delta.y / visual.size.height),
        );
        Ok(Some(FileDragTarget {
            id,
            page_position,
            position,
        }))
    }

    /// Drops `text` (and `html`, the same as HTML, when not empty) at the
    /// middle of what `selector` names, on the closest view around it that
    /// takes text drops (a Rust component's such as `RichEditor`'s,
    /// [`EventKind::TextDrop`]), as iOS delivers a drag of text.
    pub fn drop_text(&mut self, selector: &str, text: &str, html: &str) -> Result<(), String> {
        let parsed = Selector::parse(selector)?;
        self.step(format!("dropText({selector})"));
        let pick = self.screen.view(&parsed);
        let target = self.picked(pick, selector, "view")?;
        let Some(at) = self
            .screen
            .match_inside(&parsed, target)
            .and_then(|inner| self.screen.bounds_in_root(inner))
            .or_else(|| self.screen.bounds_in_root(target))
            .map(|b| b.center())
        else {
            return Err(format!("`{selector}` has no frame to drop on"));
        };
        // As UIKit routes a drag: the view under the point, or the closest
        // one around it, that takes it.
        let under = self.screen.hit_pointer_at(at, target);
        let Some(id) = self
            .screen
            .chain(under)
            .into_iter()
            .find(|&id| self.screen.hears(id, EventKind::TextDrop))
        else {
            return Err(format!("no view at `{selector}` takes text drops"));
        };
        self.send(
            id,
            EventKind::TextDrop,
            EventPayload::TextDrop(Box::new(nsh_core::TextDrop::new(
                text.into(),
                html.into(),
                at,
            ))),
        );
        self.done()
    }
}

struct FileDragTarget {
    id: NodeId,
    page_position: Point<Points>,
    position: Point<Points>,
}
