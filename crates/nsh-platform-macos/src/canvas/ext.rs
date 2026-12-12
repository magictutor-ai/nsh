// MagicTutor fork: macOS Canvas 扩展原语（DrawShadow、DrawRgba 与原生测试路径检查）；退场条件：上游 Canvas 原生提供对应原语与路径检查接口。
use nsh_core::{
    Color,
    canvas::{Num, PathOp},
};
#[cfg(any(feature = "dev", feature = "native-test"))]
use nsh_core::{
    canvas::CanvasOp,
    geometry::{Bounds, Points},
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGMutablePath, CGPath};

#[cfg(any(feature = "dev", feature = "native-test"))]
use super::slot_number;
use super::{CanvasState, Replay};

impl CanvasState {
    #[cfg(any(feature = "dev", feature = "native-test"))]
    pub(crate) fn test_paths(&self, bounds: Bounds<Points>) -> Option<serde_json::Value> {
        use serde_json::json;

        let drawing = self.drawing.as_ref()?;
        let num = |value: Num| value.get(|slot| slot_number(&self.args, slot));
        let segment = |op: &PathOp| match *op {
            PathOp::MoveTo(x, y) => json!(["move_to", num(x), num(y)]),
            PathOp::LineTo(x, y) => json!(["line_to", num(x), num(y)]),
            PathOp::QuadTo(v) => json!(["quadratic_to", v.map(num)]),
            PathOp::CubicTo(v) => json!(["cubic_to", v.map(num)]),
            PathOp::Arc {
                x,
                y,
                radius,
                start,
                end,
                ccw,
            } => json!([
                "arc",
                num(x),
                num(y),
                num(radius),
                num(start),
                num(end),
                ccw
            ]),
            PathOp::ArcTo(v) => json!(["arc_to", v.map(num)]),
            PathOp::Rect(r) => json!(["rect", r.map(num)]),
            PathOp::RoundRect(r, rad) => json!(["round_rect", r.map(num), rad.map(num)]),
            PathOp::Ellipse {
                geometry,
                start,
                end,
                ccw,
            } => json!(["ellipse", geometry.map(num), num(start), num(end), ccw]),
            PathOp::Close => json!(["close"]),
        };
        let mut current = Vec::new();
        let mut paths = Vec::new();
        let mut has_transforms = false;
        for op in &drawing.ops {
            match op {
                CanvasOp::BeginPath => current.clear(),
                CanvasOp::Path(op) => current.push(segment(op)),
                CanvasOp::Fill(path, _) | CanvasOp::Stroke(path) => {
                    let paint = if matches!(op, CanvasOp::Fill(..)) {
                        "fill"
                    } else {
                        "stroke"
                    };
                    let segments = path
                        .as_ref()
                        .map_or_else(|| current.clone(), |p| p.iter().map(segment).collect());
                    paths.push(json!({ "paint": paint, "segments": segments }));
                }
                CanvasOp::Translate(..)
                | CanvasOp::Scale(..)
                | CanvasOp::Rotate(..)
                | CanvasOp::Transform(..)
                | CanvasOp::SetTransform(..) => has_transforms = true,
                _ => {}
            }
        }
        Some(json!({
            "bounds": [bounds.origin.x.0, bounds.origin.y.0, bounds.size.width.0, bounds.size.height.0],
            "has_transforms": has_transforms,
            "paths": paths,
        }))
    }
}

impl Replay<'_> {
    pub(super) fn draw_shadow(
        &self,
        rect: [f64; 4],
        radius: f64,
        color: Color,
        blur: f32,
        offset_x: f32,
        offset_y: f32,
    ) {
        let [x, y, width, height] = rect;
        if color.0 & 0xff == 0
            || width <= 0.0
            || height <= 0.0
            || !width.is_finite()
            || !height.is_finite()
        {
            return;
        }
        let n = Num::Const;
        let shape = CGMutablePath::new();
        self.add_path_op(
            &shape,
            &PathOp::RoundRect(
                [n(x as f32), n(y as f32), n(width as f32), n(height as f32)],
                [n(radius.max(0.0) as f32); 4],
            ),
            self.state.ctm,
        );
        if CGPath::is_empty(Some(&shape)) {
            return;
        }
        let bounds = CGPath::bounding_box(Some(&shape));
        let reach = (blur.abs() as f64 * 2.0 + offset_x.abs() as f64 + offset_y.abs() as f64 + 4.0)
            .max(1.0);
        let outer = CGMutablePath::new();
        unsafe {
            CGMutablePath::add_rect(
                Some(&outer),
                std::ptr::null(),
                CGRect::new(
                    CGPoint::new(bounds.origin.x - reach, bounds.origin.y - reach),
                    CGSize::new(
                        bounds.size.width + 2.0 * reach,
                        bounds.size.height + 2.0 * reach,
                    ),
                ),
            );
        }
        let c = self.cx();
        CGContext::save_g_state(c);
        CGContext::add_path(c, Some(&outer));
        CGContext::add_path(c, Some(&shape));
        CGContext::eo_clip(c);
        CGContext::set_alpha(c, self.state.alpha);
        let base = self.base;
        let offset = CGSize::new(
            base.a * offset_x as f64 + base.c * offset_y as f64,
            base.b * offset_x as f64 + base.d * offset_y as f64,
        );
        let scale = (base.a * base.d - base.b * base.c).abs().sqrt();
        CGContext::set_shadow_with_color(
            c,
            offset,
            blur.max(0.0) as f64 * scale,
            Some(&crate::text::cg_color(color)),
        );
        CGContext::set_fill_color_with_color(c, Some(&crate::text::cg_color(Color::BLACK)));
        CGContext::add_path(c, Some(&shape));
        CGContext::fill_path(c);
        CGContext::restore_g_state(c);
    }

    pub(super) fn draw_rgba(&self, width: u32, height: u32, pixels: &[u8], dest: &[Num; 4]) {
        use objc2_core_graphics::{
            CGBitmapContextCreate, CGBitmapContextCreateImage, CGBitmapContextGetBytesPerRow,
            CGBitmapContextGetData, CGColorSpace, CGImageAlphaInfo, CGImageByteOrderInfo,
            kCGColorSpaceSRGB,
        };
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || pixels.len() < w * h * 4 {
            return;
        }
        let [dx, dy, dw, dh] = dest.map(|v| self.n(v));
        if !dw.is_finite() || !dh.is_finite() || dw <= 0.0 || dh <= 0.0 {
            return;
        }
        let Some(space) = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })) else {
            return;
        };
        let image = unsafe {
            let Some(ctx) = CGBitmapContextCreate(
                std::ptr::null_mut(),
                w,
                h,
                8,
                w * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0,
            ) else {
                return;
            };
            let data = CGBitmapContextGetData(Some(&ctx)).cast::<u8>();
            if data.is_null() {
                return;
            }
            let stride = CGBitmapContextGetBytesPerRow(Some(&ctx));
            let row_bytes = w * 4;
            let dst = std::slice::from_raw_parts_mut(data, stride * h);
            for row in 0..h {
                let src_start = row * row_bytes;
                let dst_start = row * stride;
                dst[dst_start..dst_start + row_bytes]
                    .copy_from_slice(&pixels[src_start..src_start + row_bytes]);
            }
            CGBitmapContextCreateImage(Some(&ctx))
        };
        let Some(image) = image else {
            return;
        };
        let c = self.cx();
        CGContext::save_g_state(c);
        self.compositing();
        CGContext::concat_ctm(c, self.state.ctm.cg());
        CGContext::translate_ctm(c, dx, dy + dh);
        CGContext::scale_ctm(c, 1.0, -1.0);
        CGContext::draw_image(
            c,
            CGRect::new(CGPoint::ZERO, CGSize::new(dw, dh)),
            Some(&image),
        );
        CGContext::restore_g_state(c);
    }
}
