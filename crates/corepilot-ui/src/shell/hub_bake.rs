//! The hub's chrome at rest as one image (`design-system/pages/52-hub-line.md` Revision D, LD1):
//! a list of shapes turned into pixels, once, on a background thread. No window, no view, no
//! global. This is the only user of the `tiny-skia` crate.

use std::sync::Arc;

use gpui_kit::RenderImage;
use tiny_skia::{
    BlendMode, Color, ColorU8, FillRule, FilterQuality, IntSize, Paint, PathBuilder, Pixmap,
    PixmapPaint, PremultipliedColorU8, Shader, Transform,
};

/// One part of the chrome, in bake px: device pixels from the bake's top-left corner.
pub(super) enum BakeItem {
    /// Polygons filled together, even-odd, in one colour (straight-alpha RGBA, each 0..=1).
    Fill { rings: Vec<Vec<[f32; 2]>>, rgba: [f32; 4] },
    /// An image stretched over `rect` (x0, y0, x1, y1) at opacity `alpha`.
    Glow { image: Arc<RenderImage>, rect: [f32; 4], alpha: f32 },
}

/// The chrome of one rest state, back to front.
pub(super) struct BakeJob {
    /// Width and height, device px.
    pub size: [u32; 2],
    pub items: Vec<BakeItem>,
}

/// Largest bake, px (width × height), and longest side (Direct3D 11's texture limit).
pub(super) const MAX_BAKE_PX: u64 = 40_000_000;
pub(super) const MAX_BAKE_SIDE: u32 = 16_384;

/// Bake size for a stage `stage_px` logical px at `dpr` device px per logical px: each side
/// `ceil(side × dpr)`; `None` when a side is not finite, is 0, exceeds `MAX_BAKE_SIDE`, or the
/// area exceeds `MAX_BAKE_PX`.
pub(super) fn bake_size(stage_px: [f32; 2], dpr: f32) -> Option<[u32; 2]> {
    let side = |logical: f32| {
        let device = (logical * dpr).ceil();
        // A side that is not finite, is 0 or is too long fails this one range test.
        (1.0..=MAX_BAKE_SIDE as f32)
            .contains(&device)
            .then_some(device as u32)
    };
    let size = [side(stage_px[0])?, side(stage_px[1])?];
    (u64::from(size[0]) * u64::from(size[1]) <= MAX_BAKE_PX).then_some(size)
}

/// `job` rasterised: straight-alpha BGRA8, `width × height × 4` bytes, rows top to bottom.
/// `None` when the pixmap cannot be made.
pub(super) fn rasterize(job: &BakeJob) -> Option<Vec<u8>> {
    let mut pixmap = Pixmap::new(job.size[0], job.size[1])?;
    for item in &job.items {
        match item {
            BakeItem::Fill { rings, rgba } => fill(&mut pixmap, rings, *rgba),
            BakeItem::Glow { image, rect, alpha } => glow(&mut pixmap, image, *rect, *alpha),
        }
    }
    let mut bytes = pixmap.take();
    for p in bytes.chunks_exact_mut(4) {
        // A premultiplied pixel never has a channel above its alpha, so this is always `Some`.
        let c = PremultipliedColorU8::from_rgba(p[0], p[1], p[2], p[3])?.demultiply();
        p.copy_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
    }
    Some(bytes)
}

/// `bgra` (as `rasterize` returns it) as an image GPUI paints; `None` if the length is not
/// `size[0] × size[1] × 4`.
pub(super) fn image(bgra: Vec<u8>, size: [u32; 2]) -> Option<Arc<RenderImage>> {
    let len = u64::from(size[0]) * u64::from(size[1]) * 4;
    if u64::try_from(bgra.len()) != Ok(len) {
        return None;
    }
    // The buffer is BGRA, GPUI's convention for a `RenderImage`.
    let buffer = image::RgbaImage::from_raw(size[0], size[1], bgra)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

/// One `Fill` item: every ring of at least 3 points in one even-odd path, source-over, in the
/// solid colour `rgba` (each channel clamped to 0..=1). Skipped when no ring qualifies or the
/// colour's alpha is not above 0.
fn fill(pixmap: &mut Pixmap, rings: &[Vec<[f32; 2]>], rgba: [f32; 4]) {
    let [r, g, b, a] = rgba.map(|c| c.clamp(0.0, 1.0));
    let Some(color) = Color::from_rgba(r, g, b, a).filter(|_| a > 0.0) else {
        return;
    };
    let mut builder = PathBuilder::new();
    for ring in rings.iter().filter(|ring| ring.len() >= 3) {
        for (i, &[x, y]) in ring.iter().enumerate() {
            if i == 0 {
                builder.move_to(x, y);
            } else {
                builder.line_to(x, y);
            }
        }
        builder.close();
    }
    let Some(path) = builder.finish() else {
        return;
    };
    let paint = Paint {
        shader: Shader::SolidColor(color),
        blend_mode: BlendMode::SourceOver,
        anti_alias: true,
        force_hq_pipeline: false,
    };
    pixmap.fill_path(&path, &paint, FillRule::EvenOdd, Transform::identity(), None);
}

/// One `Glow` item: frame 0 of `image` stretched over `rect` at opacity `alpha`, bilinear,
/// source-over. Skipped when `alpha` is not above 0, the rect is empty or the image has no
/// frame 0.
fn glow(pixmap: &mut Pixmap, image: &RenderImage, rect: [f32; 4], alpha: f32) {
    let [x0, y0, x1, y1] = rect;
    let shown = alpha > 0.0 && x1 > x0 && y1 > y0;
    let Some(src) = shown.then(|| premultiplied(image)).flatten() else {
        return;
    };
    let paint = PixmapPaint {
        opacity: alpha,
        blend_mode: BlendMode::SourceOver,
        quality: FilterQuality::Bilinear,
    };
    let sx = (x1 - x0) / src.width() as f32;
    let sy = (y1 - y0) / src.height() as f32;
    let place = Transform::from_row(sx, 0.0, 0.0, sy, x0, y0);
    pixmap.draw_pixmap(0, 0, src.as_ref(), &paint, place, None);
}

/// Frame 0 of `image` (GPUI's straight-alpha BGRA) as a premultiplied RGBA pixmap of the
/// image's size; `None` when there is no frame 0.
fn premultiplied(image: &RenderImage) -> Option<Pixmap> {
    let bgra = image.as_bytes(0)?;
    let size = image.size(0);
    let size = IntSize::from_wh(u32::from(size.width), u32::from(size.height))?;
    let rgba = bgra
        .chunks_exact(4)
        .flat_map(|p| {
            let c = ColorU8::from_rgba(p[2], p[1], p[0], p[3]).premultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Pixmap::from_vec(rgba, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Side of the test bakes, px.
    const SIDE: u32 = 8;

    fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<[f32; 2]> {
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    fn bake(items: Vec<BakeItem>) -> Vec<u8> {
        let Some(bgra) = rasterize(&BakeJob {
            size: [SIDE, SIDE],
            items,
        }) else {
            panic!("an {SIDE} x {SIDE} pixmap can be made");
        };
        assert_eq!(bgra.len(), (SIDE * SIDE * 4) as usize, "width x height x 4 bytes");
        bgra
    }

    /// B, G, R, A of pixel (x, y).
    fn pixel(bgra: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * SIDE + x) * 4) as usize;
        let Some(&[b, g, r, a]) = bgra.get(i..i + 4) else {
            panic!("pixel {x}, {y} is outside the bake");
        };
        [b, g, r, a]
    }

    fn near(v: u8, want: u8) -> bool {
        v.abs_diff(want) <= 1
    }

    #[test]
    fn hub_bake_fill_covers_its_inside_only() {
        let bgra = bake(vec![BakeItem::Fill {
            rings: vec![square(2.0, 2.0, 6.0, 6.0)],
            rgba: [1.0, 0.0, 0.0, 1.0],
        }]);
        assert_eq!(pixel(&bgra, 4, 4), [0, 0, 255, 255], "red, opaque, as B G R A");
        assert_eq!(pixel(&bgra, 0, 0), [0, 0, 0, 0], "outside stays transparent");
        // No pixmap of a zero side.
        let empty = BakeJob {
            size: [0, SIDE],
            items: Vec::new(),
        };
        assert!(rasterize(&empty).is_none());
    }

    #[test]
    fn hub_bake_fill_is_even_odd() {
        let bgra = bake(vec![BakeItem::Fill {
            rings: vec![square(0.0, 0.0, 8.0, 8.0), square(2.0, 2.0, 6.0, 6.0)],
            rgba: [1.0, 1.0, 1.0, 1.0],
        }]);
        assert_eq!(pixel(&bgra, 4, 4)[3], 0, "the hole stays transparent");
        assert_eq!(pixel(&bgra, 1, 1), [255, 255, 255, 255], "between the rings is filled");
    }

    #[test]
    fn hub_bake_items_paint_in_order() {
        let bgra = bake(vec![
            BakeItem::Fill {
                rings: vec![square(0.0, 0.0, 8.0, 8.0)],
                rgba: [1.0, 0.0, 0.0, 1.0],
            },
            BakeItem::Fill {
                rings: vec![square(0.0, 0.0, 8.0, 8.0)],
                rgba: [0.0, 0.0, 1.0, 0.5],
            },
        ]);
        let [b, g, r, a] = pixel(&bgra, 4, 4);
        assert!(near(r, 128) && near(b, 128), "half blue over red: {r} {b}");
        assert_eq!((g, a), (0, 255));
    }

    #[test]
    fn hub_bake_glow_stretches_at_its_opacity() {
        let Some(white) = image(vec![255; 2 * 2 * 4], [2, 2]) else {
            panic!("a 2 x 2 buffer of the right length is an image");
        };
        let bgra = bake(vec![BakeItem::Glow {
            image: white,
            rect: [0.0, 0.0, 8.0, 8.0],
            alpha: 0.5,
        }]);
        let [b, g, r, a] = pixel(&bgra, 4, 4);
        assert_eq!([b, g, r], [255, 255, 255], "straight alpha keeps the colour whole");
        assert!(near(a, 128), "alpha {a}");
    }

    #[test]
    fn hub_bake_size_rounds_up_and_stays_in_bounds() {
        assert_eq!(bake_size([1346.0, 789.0], 1.75), Some([2356, 1381]));
        assert_eq!(bake_size([0.0, 789.0], 1.75), None, "a zero side");
        assert_eq!(bake_size([1346.0, f32::NAN], 1.75), None, "a NaN side");
        let long = MAX_BAKE_SIDE as f32 + 1.0;
        assert_eq!(bake_size([long, 10.0], 1.0), None, "a side above MAX_BAKE_SIDE");
        assert_eq!(bake_size([10_000.0, 5_000.0], 1.0), None, "an area above MAX_BAKE_PX");
        assert_eq!(bake_size([16_384.0, 2_000.0], 1.0), Some([16_384, 2_000]));
    }

    #[test]
    fn hub_bake_image_takes_the_right_length_only() {
        let Some(img) = image(vec![0; 3 * 2 * 4], [3, 2]) else {
            panic!("a buffer of the right length is an image");
        };
        let size = img.size(0);
        assert_eq!((u32::from(size.width), u32::from(size.height)), (3, 2));
        assert!(image(vec![0; 3 * 2 * 4 - 1], [3, 2]).is_none(), "too short");
        assert!(image(vec![0; 3 * 2 * 4 + 4], [3, 2]).is_none(), "too long");
    }
}
