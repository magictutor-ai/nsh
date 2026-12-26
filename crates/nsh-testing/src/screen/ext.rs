// MagicTutor fork: Screen 视觉包围盒（含 transform 与滚动缩放）、祖先缩放因子、指针样式与图像源查询扩展；退场条件：上游 Screen 原生支持对应查询后可移除。
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::fmt::Write;

use nsh_core::{Bounds, NodeId, Points};

use super::Screen;
use crate::selector::Selector;

impl Screen {
    /// Effective pointer cursor for `selector`: walks upward from the matched
    /// view and returns the first non-default cursor, else `Cursor::Default`.
    pub fn cursor(&self, selector: &str) -> Result<nsh_core::Cursor, String> {
        let parsed = Selector::parse(selector)?;
        let mut cur = match self.resolve(&parsed)[..] {
            [id] => Some(id),
            [] => return Err(crate::failure::not_found("view", selector)),
            ref all => return Err(format!("`{selector}` matches {} views", all.len())),
        };
        while let Some(id) = cur {
            let Some(v) = self.nodes.get(&id) else { break };
            if let Some(c) = v.cursor
                && c != nsh_core::Cursor::Auto
            {
                return Ok(c);
            }
            cur = v.parent;
        }
        Ok(nsh_core::Cursor::Default)
    }

    /// Sources mounted on screen in views matching `selector` or their
    /// descendants, in screen order. Inline SVGs expose their data URI in
    /// place of the internal cache key. Headless observes mounts, not
    /// image decoding or compositing.
    pub fn image_sources(&self, selector: &str) -> Result<Vec<String>, String> {
        let roots = self.resolve(&Selector::parse(selector)?);
        Ok(self
            .by_layer()
            .into_iter()
            .filter(|id| {
                roots
                    .iter()
                    .any(|root| id == root || self.is_inside(*id, *root))
            })
            .filter_map(|id| self.images.get(&id))
            .map(|image| {
                let source = &image.source;
                if source.uri.starts_with("data:image/svg+xml;")
                    && let Some(data) = &source.data
                {
                    let mut uri = String::from("data:image/svg+xml,");
                    for byte in data.bytes() {
                        write!(&mut uri, "%{byte:02X}").expect("write to String");
                    }
                    uri
                } else {
                    source.uri.to_string()
                }
            })
            .collect())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn ancestor_zoom(&self, id: NodeId) -> f32 {
        self.chain(id)
            .into_iter()
            .skip(1)
            .filter_map(|id| self.scroll(id))
            .map(|scroll| scroll.scale())
            .product()
    }

    /// View `id`'s visual axis-aligned box in the root's points after
    /// view transforms (including animated transforms) and ancestor scroll
    /// offsets and zoom.
    pub fn visual_bounds_in_root(&self, id: NodeId) -> Option<Bounds<Points>> {
        self.drawn_bounds_in_root(id)
    }

    /// View `id`'s visual box in the root's points, clipped to ancestor scroll
    /// and clipping views.
    pub fn visual_visible_bounds_in_root(&self, id: NodeId) -> Option<Bounds<Points>> {
        self.visible_bounds_in_root(id)
    }
}
