// MagicTutor fork: Agent 扩展交互回放方法（键盘焦点判重、比例捏合缩放、局部起拖与续拖）；退场条件：上游 Agent 原生支持对应回放步骤后可移除。
use nsh_core::geometry::{Point, Points, point};
use nsh_dev::protocol::PickTarget;

use super::Agent;
use crate::{DragOptions, selector::Selector};

impl Agent {
    /// Uses the current field when it already has focus. Only the path
    /// that actually presses the field needs a pointer hit test.
    pub(super) fn ensure_input_focus(&self, selector: &str) -> Result<(), String> {
        self.settled()?;
        let picked = self.scene.pick(selector, PickTarget::KeyboardInput)?;
        let id = self.picked(picked, selector, "input")?;
        if self.native.focused() != Some(id) {
            self.focus(selector)?;
        }
        Ok(())
    }

    pub(super) fn pinch(
        &self,
        selector: &str,
        at: [f32; 2],
        scales: &[f32],
        cancelled: bool,
    ) -> Result<Point<Points>, String> {
        if !scales.iter().all(|value| value.is_finite() && *value > 0.0) {
            return Err("pinch needs positive finite scale samples".into());
        }
        let point = self.transform_point(selector, at)?;
        self.native.pinch(point, scales, cancelled)?;
        self.settled()?;
        Ok(point)
    }

    pub(super) fn transform_point(
        &self,
        selector: &str,
        at: [f32; 2],
    ) -> Result<Point<Points>, String> {
        if !at.iter().all(|value| (0.0..=1.0).contains(value)) {
            return Err("the gesture needs a point within the view".into());
        }
        let (id, _) = self.find(selector, "view", PickTarget::View)?;
        let bounds = self.native.bounds(id).ok_or("view has no native bounds")?;
        Ok(Point::new(
            bounds.origin.x + bounds.size.width * at[0],
            bounds.origin.y + bounds.size.height * at[1],
        ))
    }

    pub(super) fn drag_and_hold_at(
        &self,
        selector: &str,
        from_x: f32,
        from_y: f32,
        x: f32,
        y: f32,
    ) -> Result<(), String> {
        if ![from_x, from_y, x, y].iter().all(|value| value.is_finite()) {
            return Err("dragAndHoldAt needs finite local points".into());
        }
        self.release_held()?;
        let at = self.local_point(selector, from_x, from_y)?;
        let to = point(at.x + Points(x), at.y + Points(y));
        self.native.drag_and_hold(at, to, DragOptions::default())?;
        *self.held.lock().unwrap() = Some(to);
        self.settled()
    }

    pub(super) fn local_point(
        &self,
        selector: &str,
        x: f32,
        y: f32,
    ) -> Result<Point<Points>, String> {
        Selector::parse(selector)?;
        self.settled()?;
        let picked = self.scene.pick(selector, PickTarget::View)?;
        let id = self.picked(picked, selector, "view")?;
        self.native.target_window(self.scene.window_of(id)?)?;
        let bounds = self.native.bounds(id).ok_or("view has no native bounds")?;
        if !(0.0..=bounds.size.width.0).contains(&x) || !(0.0..=bounds.size.height.0).contains(&y)
        {
            return Err("the point is outside the selected view".into());
        }
        self.scroll_point_into_view(id, selector, Some(point(Points(x), Points(y))))
    }

    pub(super) fn move_held(&self, x: f32, y: f32) -> Result<(), String> {
        let from = (*self.held.lock().unwrap()).ok_or("moveHeld needs a held pointer")?;
        let to = Point::new(from.x + Points(x), from.y + Points(y));
        self.native.move_held(from, to)?;
        *self.held.lock().unwrap() = Some(to);
        self.settled()
    }
}
