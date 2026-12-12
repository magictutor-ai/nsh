// MagicTutor fork: Screen 视觉包围盒（含 transform 与滚动缩放）、祖先缩放因子与图像源查询扩展；退场条件：上游 Screen 原生支持对应查询后可移除。
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::fmt::Write;

use nsh_core::{Bounds, NodeId, Points, ViewKind};

use super::{ROOT, Screen};
use crate::selector::Selector;

impl Screen {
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

    pub(crate) fn set_anim_transform(
        &mut self,
        id: NodeId,
        transform: [Option<f32>; nsh_core::MAX_TRANSFORMS],
    ) {
        if let Some(view) = self.nodes.get_mut(&id) {
            view.anim_transform = transform;
        }
    }

    /// View `id`'s visual axis-aligned box in the root's points after
    /// view transforms and ancestor scroll offsets.
    pub fn visual_bounds_in_root(&self, id: NodeId) -> Option<Bounds<Points>> {
        if let Some((text, ..)) = self.span(id) {
            return self.visual_bounds_in_root(text);
        }
        let view = self.nodes.get(&id)?;
        let mut points = [
            [0.0_f64, 0.0],
            [f64::from(view.frame.size.width.0), 0.0],
            [
                f64::from(view.frame.size.width.0),
                f64::from(view.frame.size.height.0),
            ],
            [0.0, f64::from(view.frame.size.height.0)],
        ];
        let mut at = Some(id);
        while let Some(cur) = at {
            let Some(v) = self.nodes.get(&cur) else {
                break;
            };
            if !v.transform.is_identity() || v.anim_transform.iter().any(Option::is_some) {
                let (offset, _) = v.transform_origin.offset(v.frame.size);
                let ox = f64::from(v.frame.size.width.0 / 2.0 + offset.x.0);
                let oy = f64::from(v.frame.size.height.0 / 2.0 + offset.y.0);
                let mut m = nsh_core::Matrix::IDENTITY;
                m.0[12] = -ox;
                m.0[13] = -oy;
                let mut back = nsh_core::Matrix::IDENTITY;
                back.0[12] = ox;
                back.0[13] = oy;
                let mat = m
                    .mul(
                        &v.transform
                            .matrix(|i| v.anim_transform.get(i).copied().flatten()),
                    )
                    .mul(&back);
                for p in &mut points {
                    let [x, y] = *p;
                    let w = x * mat.0[3] + y * mat.0[7] + mat.0[15];
                    if w.abs() >= 1e-12 {
                        p[0] = (x * mat.0[0] + y * mat.0[4] + mat.0[12]) / w;
                        p[1] = (x * mat.0[1] + y * mat.0[5] + mat.0[13]) / w;
                    }
                }
            }
            for p in &mut points {
                p[0] += f64::from(v.frame.origin.x.0);
                p[1] += f64::from(v.frame.origin.y.0);
            }
            if v.kind == Some(ViewKind::Modal) {
                break;
            }
            let Some(parent) = v.parent else {
                break;
            };
            if let Some(p) = self.nodes.get(&parent)
                && let Some(scroll) = &p.scroll
            {
                for p_xy in &mut points {
                    let zoom = f64::from(scroll.scale());
                    p_xy[0] = p_xy[0] * zoom - f64::from(scroll.x.0);
                    p_xy[1] = p_xy[1] * zoom - f64::from(scroll.y.0);
                }
            }
            at = Some(parent);
        }
        let min_x = points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
        let min_y = points.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
        let max_x = points
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let max_y = points
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max);
        if ![min_x, min_y, max_x, max_y].into_iter().all(f64::is_finite) {
            return None;
        }
        Some(Bounds::new(
            nsh_core::geometry::point(Points(min_x as f32), Points(min_y as f32)),
            nsh_core::geometry::size(
                Points((max_x - min_x).max(0.0) as f32),
                Points((max_y - min_y).max(0.0) as f32),
            ),
        ))
    }

    pub(crate) fn visual_visible_bounds_in_root(&self, id: NodeId) -> Option<Bounds<Points>> {
        let mut visible = self.visual_bounds_in_root(id)?;
        let mut at = self.nodes.get(&id).and_then(|v| v.parent);
        while let Some(parent) = at {
            let Some(p) = self.nodes.get(&parent) else {
                break;
            };
            if (p.scroll.is_some() || (p.clips && parent != ROOT))
                && let Some(box_) = self.visual_bounds_in_root(parent)
            {
                visible = visible.intersect(&box_);
            }
            if p.kind == Some(ViewKind::Modal) {
                break;
            }
            at = p.parent;
        }
        (!visible.is_empty()).then_some(visible)
    }
}
