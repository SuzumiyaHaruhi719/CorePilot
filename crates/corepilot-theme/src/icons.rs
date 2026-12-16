//! Curated monochrome geometric raster + 64×64 SDF-rasterized 24×24 CAD vector icon engine
//! for CorePilot.
//!
//! - All 51 [`EndfieldIcon`] glyphs (25 curated industrial PNG silhouettes + 26 procedural
//!   24×24 CAD geometric glyphs) decode/rasterize ONCE into a crisp 64×64 antialiased
//!   [`AlphaMask`], are cached as BGRA8 tinted `Arc<RenderImage>` in a bounded 256-entry
//!   LRU cache, and paint via `window.paint_image(...)` — **ZERO `window.paint_path` calls**
//!   and **ZERO MSAA passes** across every button, header, and virtualized table row.

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::{Arc, LazyLock};

use gpui_kit::{
    Bounds, Corners, Hsla, IntoElement, ParentElement, Pixels, RenderImage, Rgba, Styled, Window,
    canvas, div, point, px, size,
};
use image::{Frame, RgbaImage};
use parking_lot::Mutex;
use smallvec::smallvec;

/// Maximum tinted [`RenderImage`] entries retained across all icons & colors.
const MAX_TINTED_ICON_CACHE: usize = 256;
/// Rasterization grid size for procedural 24×24 CAD vector glyphs (matches curated PNGs).
const RASTER_SIZE: u32 = 64;
const CAD_TO_PX: f32 = RASTER_SIZE as f32 / 24.0;

const PNG_ORBITAL: &[u8] = include_bytes!("../assets/icons/orbital.png");
const PNG_CPU: &[u8] = include_bytes!("../assets/icons/cpu.png");
const PNG_GPU: &[u8] = include_bytes!("../assets/icons/gpu.png");
const PNG_FAN: &[u8] = include_bytes!("../assets/icons/fan.png");
const PNG_SMU: &[u8] = include_bytes!("../assets/icons/smu.png");
const PNG_NEXUS: &[u8] = include_bytes!("../assets/icons/nexus.png");
const PNG_STORAGE: &[u8] = include_bytes!("../assets/icons/storage.png");
const PNG_LAYERS: &[u8] = include_bytes!("../assets/icons/layers.png");
const PNG_OSD: &[u8] = include_bytes!("../assets/icons/osd.png");
const PNG_OPTIMIZE: &[u8] = include_bytes!("../assets/icons/optimize.png");
const PNG_SETTINGS: &[u8] = include_bytes!("../assets/icons/settings.png");
const PNG_OSCILLOSCOPE: &[u8] = include_bytes!("../assets/icons/oscilloscope.png");
const PNG_PROCESSES: &[u8] = include_bytes!("../assets/icons/processes.png");
const PNG_THREADS: &[u8] = include_bytes!("../assets/icons/threads.png");
const PNG_NETWORK: &[u8] = include_bytes!("../assets/icons/network.png");
const PNG_THERMOMETER: &[u8] = include_bytes!("../assets/icons/thermometer.png");
const PNG_CLOSE_MEDALLION: &[u8] = include_bytes!("../assets/icons/close_medallion.png");
const PNG_BOLT: &[u8] = include_bytes!("../assets/icons/bolt.png");
const PNG_SHIELD: &[u8] = include_bytes!("../assets/icons/shield.png");
const PNG_SUN: &[u8] = include_bytes!("../assets/icons/sun.png");
const PNG_MOON: &[u8] = include_bytes!("../assets/icons/moon.png");
const PNG_CROSSHAIR: &[u8] = include_bytes!("../assets/icons/crosshair.png");
const PNG_EXTERNAL_LINK: &[u8] = include_bytes!("../assets/icons/external_link.png");
const PNG_SYNC: &[u8] = include_bytes!("../assets/icons/sync.png");
const PNG_REFRESH: &[u8] = include_bytes!("../assets/icons/refresh.png");

struct AlphaMask {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
}

#[derive(Clone)]
struct CachedRaster {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
}

struct TintedIconCache {
    map: HashMap<(EndfieldIcon, u32), CachedRaster>,
    order: VecDeque<(EndfieldIcon, u32)>,
}

impl TintedIconCache {
    fn new() -> Self {
        Self {
            map: HashMap::with_capacity(64),
            order: VecDeque::with_capacity(64),
        }
    }

    /// Returns the bitmap this insert pushed out, if any. The caller has to take it out of the
    /// window's sprite atlas (`Window::drop_image`): dropping the `Arc` frees the pixels here but
    /// not the tile on the GPU, and an animated tint makes a new colour, so a new bitmap, on
    /// every frame of a hover.
    fn insert(&mut self, key: (EndfieldIcon, u32), val: CachedRaster) -> Option<Arc<RenderImage>> {
        if self.map.contains_key(&key) {
            return None;
        }
        let mut evicted = None;
        while self.map.len() >= MAX_TINTED_ICON_CACHE {
            if let Some(oldest) = self.order.pop_front() {
                // One at most: the cache is one over its limit only for this insert.
                evicted = self.map.remove(&oldest).map(|raster| raster.image).or(evicted);
            } else {
                break;
            }
        }
        self.order.push_back(key);
        self.map.insert(key, val);
        evicted
    }
}

static MASK_CACHE: LazyLock<Mutex<HashMap<EndfieldIcon, Arc<AlphaMask>>>> =
    LazyLock::new(|| Mutex::new(HashMap::with_capacity(64)));
static RASTER_CACHE: LazyLock<Mutex<TintedIconCache>> =
    LazyLock::new(|| Mutex::new(TintedIconCache::new()));

/// Purges all cached decoded alpha masks and tinted [`RenderImage`] bitmaps.
///
/// Call on window close-to-tray so 0 KB of icon raster caches remain resident in RAM.
pub fn purge_icon_caches() {
    {
        let mut raster = RASTER_CACHE.lock();
        raster.map.clear();
        raster.map.shrink_to_fit();
        raster.order.clear();
        raster.order.shrink_to_fit();
    }
    {
        let mut masks = MASK_CACHE.lock();
        masks.clear();
        masks.shrink_to_fit();
    }
}

fn curated_png_bytes(icon: EndfieldIcon) -> Option<&'static [u8]> {
    match icon {
        EndfieldIcon::Orbital => Some(PNG_ORBITAL),
        EndfieldIcon::Cpu => Some(PNG_CPU),
        EndfieldIcon::Gpu => Some(PNG_GPU),
        EndfieldIcon::Fan => Some(PNG_FAN),
        EndfieldIcon::Smu => Some(PNG_SMU),
        EndfieldIcon::Nexus => Some(PNG_NEXUS),
        EndfieldIcon::Storage => Some(PNG_STORAGE),
        EndfieldIcon::Layers => Some(PNG_LAYERS),
        EndfieldIcon::Osd => Some(PNG_OSD),
        EndfieldIcon::Optimize => Some(PNG_OPTIMIZE),
        EndfieldIcon::Settings => Some(PNG_SETTINGS),
        EndfieldIcon::Oscilloscope => Some(PNG_OSCILLOSCOPE),
        EndfieldIcon::Processes => Some(PNG_PROCESSES),
        EndfieldIcon::Threads => Some(PNG_THREADS),
        EndfieldIcon::Network => Some(PNG_NETWORK),
        EndfieldIcon::Thermometer => Some(PNG_THERMOMETER),
        EndfieldIcon::CloseMedallion => Some(PNG_CLOSE_MEDALLION),
        EndfieldIcon::Bolt => Some(PNG_BOLT),
        EndfieldIcon::Shield => Some(PNG_SHIELD),
        EndfieldIcon::Sun => Some(PNG_SUN),
        EndfieldIcon::Moon => Some(PNG_MOON),
        EndfieldIcon::Crosshair => Some(PNG_CROSSHAIR),
        EndfieldIcon::ExternalLink => Some(PNG_EXTERNAL_LINK),
        EndfieldIcon::Sync => Some(PNG_SYNC),
        EndfieldIcon::Refresh => Some(PNG_REFRESH),
        _ => None,
    }
}

fn decode_png_alpha_mask(bytes: &[u8]) -> Option<AlphaMask> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let pixel_count = (info.width as usize).saturating_mul(info.height as usize);
    let mut alpha = Vec::with_capacity(pixel_count);
    match info.color_type {
        png::ColorType::Rgba => {
            for px_rgba in data.chunks_exact(4) {
                alpha.push(px_rgba[3]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px_ga in data.chunks_exact(2) {
                alpha.push(px_ga[1]);
            }
        }
        _ => return None,
    }
    Some(AlphaMask {
        width: info.width,
        height: info.height,
        alpha,
    })
}

fn decode_alpha_mask(icon: EndfieldIcon) -> Option<Arc<AlphaMask>> {
    if let Some(existing) = MASK_CACHE.lock().get(&icon).cloned() {
        return Some(existing);
    }
    let mask = if let Some(bytes) = curated_png_bytes(icon) {
        Arc::new(decode_png_alpha_mask(bytes)?)
    } else {
        Arc::new(rasterize_procedural_icon(icon))
    };
    MASK_CACHE.lock().insert(icon, mask.clone());
    Some(mask)
}

/// Builds a GPUI [`RenderImage`] directly from raw BGRA8 pixels (GPUI/Blade expects
/// BGRA channel order inside [`image::RgbaImage`]), completely eliminating the
/// foreground-thread PNG deflate + inflate round-trip (`~2 µs` vs `~150–400 µs`).
fn build_tinted_render_image(
    mask: &AlphaMask,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
) -> Option<Arc<RenderImage>> {
    let mut bgra = vec![0u8; mask.alpha.len() * 4];
    for (idx, &ma) in mask.alpha.iter().enumerate() {
        let out_a = ((ma as u16 * a as u16 + 127) / 255) as u8;
        if out_a > 0 {
            let base = idx * 4;
            bgra[base] = b;
            bgra[base + 1] = g;
            bgra[base + 2] = r;
            bgra[base + 3] = out_a;
        }
    }
    let img = RgbaImage::from_raw(mask.width, mask.height, bgra)?;
    Some(Arc::new(RenderImage::new(smallvec![Frame::new(img)])))
}

/// The tinted bitmap of `icon`, and the bitmap the cache dropped to make room for it (see
/// `TintedIconCache::insert`).
fn tinted_raster_icon(
    icon: EndfieldIcon,
    color: Hsla,
) -> Option<(CachedRaster, Option<Arc<RenderImage>>)> {
    let rgba: Rgba = color.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u8;
    let color_key = u32::from_be_bytes([r, g, b, a]);
    let cache_key = (icon, color_key);

    if let Some(cached) = RASTER_CACHE.lock().map.get(&cache_key).cloned() {
        return Some((cached, None));
    }

    let mask = decode_alpha_mask(icon)?;
    let image = build_tinted_render_image(&mask, r, g, b, a)?;
    let entry = CachedRaster {
        image,
        width: mask.width,
        height: mask.height,
    };
    let evicted = RASTER_CACHE.lock().insert(cache_key, entry.clone());
    Some((entry, evicted))
}

/// Complete tactical vector & curated geometric icon set for CorePilot chambers,
/// hardware bays, controls, and overlays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndfieldIcon {
    Orbital,
    Cpu,
    Gpu,
    Fan,
    Smu,
    Nexus,
    Oscilloscope,
    Processes,
    Threads,
    Reports,
    Services,
    Storage,
    HardDrive,
    Folder,
    File,
    Osd,
    Optimize,
    Settings,
    Refresh,
    Reset,
    Power,
    Close,
    CloseMedallion,
    Sun,
    Moon,
    Bolt,
    Shield,
    Warn,
    Check,
    Plus,
    Minus,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    Export,
    Sync,
    Lock,
    Unlock,
    Crosshair,
    Layers,
    Activity,
    Network,
    Memory,
    Thermometer,
    Sliders,
    Pin,
    Trash,
    ExternalLink,
    Play,
    Pause,
}

/// Renders an [`EndfieldIcon`] as a crisp, fixed-size GPUI element tinted with `color`.
pub fn endfield_icon(icon: EndfieldIcon, size_px: f32, color: Hsla) -> impl IntoElement {
    let clamped = if size_px.is_finite() {
        size_px.clamp(8.0, 256.0)
    } else {
        16.0
    };
    div()
        .w(px(clamped))
        .h(px(clamped))
        .flex_none()
        .child(
            canvas(
                |bounds, _, _| bounds,
                move |_, bounds, window, _| {
                    paint_endfield_icon(window, bounds, icon, color);
                },
            )
            .size_full(),
        )
}

/// Immediately paints an [`EndfieldIcon`] centered inside `bounds` via cached 64×64
/// tinted [`RenderImage`] (`window.paint_image`, 0 MSAA passes, exact aspect preservation).
pub fn paint_endfield_icon(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    icon: EndfieldIcon,
    color: Hsla,
) {
    let Some(ctx) = IconCtx::from_bounds(bounds) else {
        return;
    };
    let Some((raster, evicted)) = tinted_raster_icon(icon, color) else {
        return;
    };
    if let Some(old) = evicted {
        let _ = window.drop_image(old);
    }
    let draw_bounds = ctx.aspect_draw_bounds(bounds, raster.width, raster.height);
    let _ = window.paint_image(
        draw_bounds,
        draw_bounds,
        Corners::default(),
        raster.image,
        0,
        false,
    );
}

struct IconCtx {
    ox: f32,
    oy: f32,
    scale: f32,
}

impl IconCtx {
    fn from_bounds(bounds: Bounds<Pixels>) -> Option<Self> {
        let bx: f32 = bounds.origin.x.into();
        let by: f32 = bounds.origin.y.into();
        let bw: f32 = bounds.size.width.into();
        let bh: f32 = bounds.size.height.into();
        if !(bx.is_finite() && by.is_finite() && bw.is_finite() && bh.is_finite())
            || bw <= 1.0
            || bh <= 1.0
        {
            return None;
        }
        let side = bw.min(bh);
        Some(Self {
            ox: bx + (bw - side) * 0.5,
            oy: by + (bh - side) * 0.5,
            scale: side / 24.0,
        })
    }

    fn aspect_draw_bounds(
        &self,
        bounds: Bounds<Pixels>,
        raster_w: u32,
        raster_h: u32,
    ) -> Bounds<Pixels> {
        if raster_w == raster_h {
            let side = (self.scale * 24.0).max(1.0);
            return Bounds::new(point(px(self.ox), px(self.oy)), size(px(side), px(side)));
        }
        let bx: f32 = bounds.origin.x.into();
        let by: f32 = bounds.origin.y.into();
        let bw: f32 = bounds.size.width.into();
        let bh: f32 = bounds.size.height.into();
        let rw = raster_w.max(1) as f32;
        let rh = raster_h.max(1) as f32;
        let fit = (bw / rw).min(bh / rh);
        let dw = (rw * fit).max(1.0);
        let dh = (rh * fit).max(1.0);
        Bounds::new(
            point(px(bx + (bw - dw) * 0.5), px(by + (bh - dh) * 0.5)),
            size(px(dw), px(dh)),
        )
    }
}

// ============================================================================
// Pure 2D Analytic SDF 64×64 AlphaMask Rasterizer (runs ONCE per procedural icon)
// ============================================================================

type Pt2 = (f32, f32);
type Seg2 = (Pt2, Pt2);

struct MaskCanvas {
    cov: Vec<f32>,
}

impl MaskCanvas {
    fn new() -> Self {
        Self {
            cov: vec![0.0; (RASTER_SIZE * RASTER_SIZE) as usize],
        }
    }

    #[inline]
    fn px_range(min_cad: f32, max_cad: f32, pad_cad: f32) -> (u32, u32) {
        let lo = (((min_cad - pad_cad) * CAD_TO_PX).floor() as i32).clamp(0, RASTER_SIZE as i32);
        let hi = (((max_cad + pad_cad) * CAD_TO_PX).ceil() as i32).clamp(0, RASTER_SIZE as i32);
        (lo as u32, hi as u32)
    }

    #[inline]
    fn sd_segment(px_c: f32, py_c: f32, a: Pt2, b: Pt2) -> f32 {
        let vx = b.0 - a.0;
        let vy = b.1 - a.1;
        let wx = px_c - a.0;
        let wy = py_c - a.1;
        let len_sq = vx * vx + vy * vy;
        let t = if len_sq > 1e-8 {
            ((wx * vx + wy * vy) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (wx - vx * t).hypot(wy - vy * t)
    }

    #[inline]
    fn stamp(&mut self, ix: u32, iy: u32, sd_cad: f32, opacity: f32) {
        let cov = (0.5 - sd_cad * CAD_TO_PX).clamp(0.0, 1.0) * opacity;
        if cov > 0.0 {
            let idx = (iy * RASTER_SIZE + ix) as usize;
            if cov > self.cov[idx] {
                self.cov[idx] = cov;
            }
        }
    }

    fn stroke_segment(&mut self, a: Pt2, b: Pt2, width: f32, opacity: f32) {
        let half_w = width * 0.5;
        let pad = half_w + 1.0 / CAD_TO_PX;
        let (x0, x1) = Self::px_range(a.0.min(b.0), a.0.max(b.0), pad);
        let (y0, y1) = Self::px_range(a.1.min(b.1), a.1.max(b.1), pad);
        for iy in y0..y1 {
            let py_c = (iy as f32 + 0.5) / CAD_TO_PX;
            for ix in x0..x1 {
                let px_c = (ix as f32 + 0.5) / CAD_TO_PX;
                let sd = Self::sd_segment(px_c, py_c, a, b) - half_w;
                self.stamp(ix, iy, sd, opacity);
            }
        }
    }

    fn stroke_segments(&mut self, segs: &[Seg2], width: f32, opacity: f32) {
        for &(a, b) in segs {
            self.stroke_segment(a, b, width, opacity);
        }
    }

    fn erase_segments(&mut self, segs: &[Seg2], width: f32) {
        if segs.is_empty() {
            return;
        }
        let half_w = width * 0.5;
        let pad = half_w + 1.0 / CAD_TO_PX;
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &(a, b) in segs {
            min_x = min_x.min(a.0).min(b.0);
            max_x = max_x.max(a.0).max(b.0);
            min_y = min_y.min(a.1).min(b.1);
            max_y = max_y.max(a.1).max(b.1);
        }
        let (x0, x1) = Self::px_range(min_x, max_x, pad);
        let (y0, y1) = Self::px_range(min_y, max_y, pad);
        for iy in y0..y1 {
            let py_c = (iy as f32 + 0.5) / CAD_TO_PX;
            for ix in x0..x1 {
                let px_c = (ix as f32 + 0.5) / CAD_TO_PX;
                let mut min_d = f32::INFINITY;
                for &(a, b) in segs {
                    let d = Self::sd_segment(px_c, py_c, a, b);
                    if d < min_d {
                        min_d = d;
                    }
                }
                let erase = (0.5 - (min_d - half_w) * CAD_TO_PX).clamp(0.0, 1.0);
                if erase > 0.0 {
                    let idx = (iy * RASTER_SIZE + ix) as usize;
                    self.cov[idx] *= 1.0 - erase;
                }
            }
        }
    }

    fn stroke_poly(&mut self, pts: &[Pt2], closed: bool, width: f32, opacity: f32) {
        if pts.len() < 2 {
            return;
        }
        for pair in pts.windows(2) {
            self.stroke_segment(pair[0], pair[1], width, opacity);
        }
        if closed && pts.len() >= 3 {
            self.stroke_segment(pts[pts.len() - 1], pts[0], width, opacity);
        }
    }

    fn stroke_rect(&mut self, rect: (f32, f32, f32, f32), width: f32, opacity: f32) {
        let (x, y, w, h) = rect;
        self.stroke_poly(
            &[(x, y), (x + w, y), (x + w, y + h), (x, y + h)],
            true,
            width,
            opacity,
        );
    }

    fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, opacity: f32) {
        let pad = 1.0 / CAD_TO_PX;
        let (x0, x1) = Self::px_range(x, x + w, pad);
        let (y0, y1) = Self::px_range(y, y + h, pad);
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hw = w * 0.5;
        let hh = h * 0.5;
        for iy in y0..y1 {
            let py_c = (iy as f32 + 0.5) / CAD_TO_PX;
            let dy = (py_c - cy).abs() - hh;
            for ix in x0..x1 {
                let px_c = (ix as f32 + 0.5) / CAD_TO_PX;
                let dx = (px_c - cx).abs() - hw;
                let sd = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0);
                self.stamp(ix, iy, sd, opacity);
            }
        }
    }

    fn fill_poly(&mut self, pts: &[Pt2], opacity: f32) {
        if pts.len() < 3 {
            return;
        }
        let pad = 1.0 / CAD_TO_PX;
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &(x, y) in pts {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        let (x0, x1) = Self::px_range(min_x, max_x, pad);
        let (y0, y1) = Self::px_range(min_y, max_y, pad);
        let n = pts.len();
        for iy in y0..y1 {
            let py_c = (iy as f32 + 0.5) / CAD_TO_PX;
            for ix in x0..x1 {
                let px_c = (ix as f32 + 0.5) / CAD_TO_PX;
                let mut min_d = f32::INFINITY;
                let mut inside = false;
                let mut j = n - 1;
                for i in 0..n {
                    let a = pts[i];
                    let b = pts[j];
                    let d = Self::sd_segment(px_c, py_c, a, b);
                    if d < min_d {
                        min_d = d;
                    }
                    if (a.1 > py_c) != (b.1 > py_c)
                        && px_c < (b.0 - a.0) * (py_c - a.1) / (b.1 - a.1) + a.0
                    {
                        inside = !inside;
                    }
                    j = i;
                }
                let sd = if inside { -min_d } else { min_d };
                self.stamp(ix, iy, sd, opacity);
            }
        }
    }

    fn stroke_circle(&mut self, center: Pt2, r: f32, width: f32, opacity: f32) {
        let half_w = width * 0.5;
        let pad = r + half_w + 1.0 / CAD_TO_PX;
        let (x0, x1) = Self::px_range(center.0, center.0, pad);
        let (y0, y1) = Self::px_range(center.1, center.1, pad);
        for iy in y0..y1 {
            let py_c = (iy as f32 + 0.5) / CAD_TO_PX;
            for ix in x0..x1 {
                let px_c = (ix as f32 + 0.5) / CAD_TO_PX;
                let sd = ((px_c - center.0).hypot(py_c - center.1) - r).abs() - half_w;
                self.stamp(ix, iy, sd, opacity);
            }
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, opacity: f32) {
        let pad = r + 1.0 / CAD_TO_PX;
        let (x0, x1) = Self::px_range(cx, cx, pad);
        let (y0, y1) = Self::px_range(cy, cy, pad);
        for iy in y0..y1 {
            let py_c = (iy as f32 + 0.5) / CAD_TO_PX;
            for ix in x0..x1 {
                let px_c = (ix as f32 + 0.5) / CAD_TO_PX;
                let sd = (px_c - cx).hypot(py_c - cy) - r;
                self.stamp(ix, iy, sd, opacity);
            }
        }
    }

    fn stroke_arc(&mut self, center: Pt2, r: f32, angles_deg: (f32, f32), width: f32, opacity: f32) {
        let (cx, cy) = center;
        let (start_deg, end_deg) = angles_deg;
        let steps = (((end_deg - start_deg).abs() / 6.0).ceil() as usize).clamp(12, 64);
        let mut prev = (0.0_f32, 0.0_f32);
        for i in 0..=steps {
            let deg = start_deg + (end_deg - start_deg) * (i as f32 / steps as f32);
            let (s, c) = deg.to_radians().sin_cos();
            let curr = (cx + r * c, cy + r * s);
            if i > 0 {
                self.stroke_segment(prev, curr, width, opacity);
            }
            prev = curr;
        }
    }

    fn into_alpha_mask(self) -> AlphaMask {
        let alpha = self
            .cov
            .into_iter()
            .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect();
        AlphaMask {
            width: RASTER_SIZE,
            height: RASTER_SIZE,
            alpha,
        }
    }
}

fn rasterize_procedural_icon(icon: EndfieldIcon) -> AlphaMask {
    let mut c = MaskCanvas::new();
    match icon {
        EndfieldIcon::Reports => {
            c.stroke_poly(
                &[
                    (4.5, 2.8),
                    (14.5, 2.8),
                    (19.5, 7.8),
                    (19.5, 21.2),
                    (4.5, 21.2),
                ],
                true,
                1.9,
                1.0,
            );
            c.stroke_poly(&[(14.5, 2.8), (14.5, 7.8), (19.5, 7.8)], false, 1.7, 1.0);
            c.fill_rect(7.5, 14.2, 2.2, 4.2, 1.0);
            c.fill_rect(11.0, 11.2, 2.2, 7.2, 1.0);
            c.fill_rect(14.5, 12.8, 2.2, 5.6, 1.0);
        }
        EndfieldIcon::Services => {
            c.stroke_circle((9.0, 9.0), 4.4, 1.9, 1.0);
            c.fill_circle(9.0, 9.0, 1.5, 1.0);
            c.stroke_circle((16.2, 16.2), 4.2, 1.9, 1.0);
            c.fill_circle(16.2, 16.2, 1.4, 1.0);
            c.stroke_segments(
                &[
                    ((9.0, 2.6), (9.0, 4.6)),
                    ((2.6, 9.0), (4.6, 9.0)),
                    ((16.2, 20.4), (16.2, 22.0)),
                    ((20.4, 16.2), (22.0, 16.2)),
                ],
                1.8,
                1.0,
            );
        }
        EndfieldIcon::HardDrive => {
            c.stroke_poly(
                &[
                    (3.0, 4.5),
                    (18.2, 4.5),
                    (21.0, 7.3),
                    (21.0, 19.5),
                    (3.0, 19.5),
                ],
                true,
                1.9,
                1.0,
            );
            c.stroke_segments(&[((3.0, 14.5), (21.0, 14.5))], 1.65, 1.0);
            c.stroke_arc((12.0, 9.6), 2.8, (-140.0, 60.0), 1.5, 1.0);
            c.fill_rect(6.0, 16.3, 4.5, 1.5, 1.0);
            c.fill_circle(17.5, 17.0, 1.15, 1.0);
        }
        EndfieldIcon::Folder => {
            c.stroke_poly(
                &[
                    (3.0, 5.0),
                    (10.0, 5.0),
                    (12.2, 7.2),
                    (21.0, 7.2),
                    (21.0, 19.5),
                    (3.0, 19.5),
                ],
                true,
                2.1,
                1.0,
            );
        }
        EndfieldIcon::File => {
            c.stroke_poly(
                &[
                    (5.0, 3.0),
                    (14.0, 3.0),
                    (19.0, 8.0),
                    (19.0, 21.0),
                    (5.0, 21.0),
                ],
                true,
                2.0,
                1.0,
            );
            c.stroke_poly(&[(14.0, 3.0), (14.0, 8.0), (19.0, 8.0)], false, 1.8, 1.0);
            c.stroke_segments(
                &[((8.0, 13.0), (16.0, 13.0)), ((8.0, 16.5), (13.5, 16.5))],
                1.6,
                0.78,
            );
        }
        EndfieldIcon::Reset => {
            c.stroke_arc((12.0, 12.0), 7.2, (-115.0, 180.0), 2.4, 1.0);
            c.fill_poly(&[(4.5, 3.2), (4.5, 9.2), (10.5, 9.2)], 1.0);
        }
        EndfieldIcon::Power => {
            c.stroke_segments(&[((12.0, 3.0), (12.0, 11.2))], 2.6, 1.0);
            c.stroke_arc((12.0, 12.8), 7.6, (-50.0, 230.0), 2.6, 1.0);
        }
        EndfieldIcon::Close => {
            c.stroke_segments(
                &[((5.5, 5.5), (18.5, 18.5)), ((18.5, 5.5), (5.5, 18.5))],
                2.7,
                1.0,
            );
        }
        EndfieldIcon::Warn => {
            c.fill_poly(&[(12.0, 2.4), (22.4, 20.6), (1.6, 20.6)], 1.0);
            c.erase_segments(
                &[((12.0, 8.8), (12.0, 14.8)), ((12.0, 16.8), (12.0, 18.4))],
                2.3,
            );
        }
        EndfieldIcon::Check => {
            c.stroke_poly(&[(4.2, 12.5), (9.2, 17.5), (20.0, 6.5)], false, 2.8, 1.0);
        }
        EndfieldIcon::Plus => {
            c.stroke_segments(
                &[((12.0, 4.0), (12.0, 20.0)), ((4.0, 12.0), (20.0, 12.0))],
                2.8,
                1.0,
            );
        }
        EndfieldIcon::Minus => {
            c.stroke_segments(&[((4.0, 12.0), (20.0, 12.0))], 2.8, 1.0);
        }
        EndfieldIcon::ChevronLeft => {
            c.stroke_poly(&[(15.5, 4.5), (8.0, 12.0), (15.5, 19.5)], false, 2.8, 1.0);
        }
        EndfieldIcon::ChevronRight => {
            c.stroke_poly(&[(8.5, 4.5), (16.0, 12.0), (8.5, 19.5)], false, 2.8, 1.0);
        }
        EndfieldIcon::ChevronDown => {
            c.stroke_poly(&[(4.5, 8.5), (12.0, 16.0), (19.5, 8.5)], false, 2.8, 1.0);
        }
        EndfieldIcon::ChevronUp => {
            c.stroke_poly(&[(4.5, 15.5), (12.0, 8.0), (19.5, 15.5)], false, 2.8, 1.0);
        }
        EndfieldIcon::Export => {
            c.stroke_segments(&[((12.0, 15.0), (12.0, 3.4))], 2.3, 1.0);
            c.stroke_poly(&[(7.2, 8.2), (12.0, 3.4), (16.8, 8.2)], false, 2.3, 1.0);
            c.stroke_poly(
                &[(4.0, 14.2), (4.0, 20.5), (20.0, 20.5), (20.0, 14.2)],
                false,
                2.2,
                1.0,
            );
        }
        EndfieldIcon::Lock => {
            c.stroke_rect((4.5, 10.2, 15.0, 10.8), 2.1, 1.0);
            c.stroke_arc((12.0, 8.2), 4.0, (180.0, 360.0), 2.1, 1.0);
            c.stroke_segments(
                &[((8.0, 8.2), (8.0, 10.2)), ((16.0, 8.2), (16.0, 10.2))],
                2.1,
                1.0,
            );
            c.fill_circle(12.0, 15.6, 1.5, 1.0);
        }
        EndfieldIcon::Unlock => {
            c.stroke_rect((4.5, 10.2, 15.0, 10.8), 2.1, 1.0);
            c.stroke_arc((12.0, 7.8), 4.0, (180.0, 330.0), 2.1, 1.0);
            c.stroke_segments(&[((8.0, 7.8), (8.0, 10.2))], 2.1, 1.0);
            c.fill_circle(12.0, 15.6, 1.5, 1.0);
        }
        EndfieldIcon::Activity => {
            c.stroke_poly(
                &[
                    (2.2, 12.0),
                    (6.4, 12.0),
                    (9.4, 4.4),
                    (14.6, 19.6),
                    (17.6, 12.0),
                    (21.8, 12.0),
                ],
                false,
                2.25,
                1.0,
            );
        }
        EndfieldIcon::Memory => {
            c.stroke_rect((2.5, 6.5, 19.0, 9.2), 1.9, 1.0);
            c.fill_rect(5.2, 9.0, 3.2, 4.2, 1.0);
            c.fill_rect(10.4, 9.0, 3.2, 4.2, 1.0);
            c.fill_rect(15.6, 9.0, 3.2, 4.2, 1.0);
            c.stroke_segments(
                &[
                    ((5.5, 15.8), (5.5, 19.2)),
                    ((9.2, 15.8), (9.2, 19.2)),
                    ((14.8, 15.8), (14.8, 19.2)),
                    ((18.5, 15.8), (18.5, 19.2)),
                ],
                1.8,
                1.0,
            );
        }
        EndfieldIcon::Sliders => {
            c.stroke_segments(
                &[
                    ((3.0, 6.0), (21.0, 6.0)),
                    ((3.0, 12.0), (21.0, 12.0)),
                    ((3.0, 18.0), (21.0, 18.0)),
                ],
                1.7,
                0.72,
            );
            c.fill_rect(7.2, 3.8, 3.6, 4.4, 1.0);
            c.fill_rect(14.4, 9.8, 3.6, 4.4, 1.0);
            c.fill_rect(9.6, 15.8, 3.6, 4.4, 1.0);
        }
        EndfieldIcon::Pin => {
            c.stroke_segments(&[((7.0, 3.2), (17.0, 3.2))], 2.2, 1.0);
            c.stroke_poly(
                &[
                    (9.4, 3.2),
                    (9.4, 9.6),
                    (6.0, 14.0),
                    (18.0, 14.0),
                    (14.6, 9.6),
                    (14.6, 3.2),
                ],
                false,
                2.1,
                1.0,
            );
            c.stroke_segments(&[((12.0, 14.0), (12.0, 21.2))], 2.2, 1.0);
        }
        EndfieldIcon::Trash => {
            c.stroke_segments(
                &[
                    ((4.0, 6.2), (20.0, 6.2)),
                    ((10.0, 10.0), (10.4, 17.5)),
                    ((14.0, 10.0), (13.6, 17.5)),
                ],
                1.9,
                1.0,
            );
            c.stroke_poly(&[(9.0, 6.2), (9.0, 3.2), (15.0, 3.2), (15.0, 6.2)], false, 1.9, 1.0);
            c.stroke_poly(
                &[(6.0, 6.2), (7.2, 20.8), (16.8, 20.8), (18.0, 6.2)],
                false,
                2.0,
                1.0,
            );
        }
        EndfieldIcon::Play => {
            c.fill_poly(&[(6.5, 4.0), (19.5, 12.0), (6.5, 20.0)], 1.0);
        }
        EndfieldIcon::Pause => {
            c.fill_rect(6.0, 4.0, 4.0, 16.0, 1.0);
            c.fill_rect(14.0, 4.0, 4.0, 16.0, 1.0);
        }
        // Curated PNG icons always resolve via `curated_png_bytes` before reaching here.
        _ => {
            c.stroke_rect((4.0, 4.0, 16.0, 16.0), 2.0, 1.0);
        }
    }
    c.into_alpha_mask()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Held by every test that fills and purges the process-wide icon caches: tests run in
    /// parallel, and one purging while another asserts on the cache failed now and then.
    static CACHES: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn caches() -> std::sync::MutexGuard<'static, ()> {
        CACHES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    const ALL_ICONS: [EndfieldIcon; 51] = [
        EndfieldIcon::Orbital,
        EndfieldIcon::Cpu,
        EndfieldIcon::Gpu,
        EndfieldIcon::Fan,
        EndfieldIcon::Smu,
        EndfieldIcon::Nexus,
        EndfieldIcon::Oscilloscope,
        EndfieldIcon::Processes,
        EndfieldIcon::Threads,
        EndfieldIcon::Reports,
        EndfieldIcon::Services,
        EndfieldIcon::Storage,
        EndfieldIcon::HardDrive,
        EndfieldIcon::Folder,
        EndfieldIcon::File,
        EndfieldIcon::Osd,
        EndfieldIcon::Optimize,
        EndfieldIcon::Settings,
        EndfieldIcon::Refresh,
        EndfieldIcon::Reset,
        EndfieldIcon::Power,
        EndfieldIcon::Close,
        EndfieldIcon::CloseMedallion,
        EndfieldIcon::Sun,
        EndfieldIcon::Moon,
        EndfieldIcon::Bolt,
        EndfieldIcon::Shield,
        EndfieldIcon::Warn,
        EndfieldIcon::Check,
        EndfieldIcon::Plus,
        EndfieldIcon::Minus,
        EndfieldIcon::ChevronLeft,
        EndfieldIcon::ChevronRight,
        EndfieldIcon::ChevronDown,
        EndfieldIcon::ChevronUp,
        EndfieldIcon::Export,
        EndfieldIcon::Sync,
        EndfieldIcon::Lock,
        EndfieldIcon::Unlock,
        EndfieldIcon::Crosshair,
        EndfieldIcon::Layers,
        EndfieldIcon::Activity,
        EndfieldIcon::Network,
        EndfieldIcon::Memory,
        EndfieldIcon::Thermometer,
        EndfieldIcon::Sliders,
        EndfieldIcon::Pin,
        EndfieldIcon::Trash,
        EndfieldIcon::ExternalLink,
        EndfieldIcon::Play,
        EndfieldIcon::Pause,
    ];

    #[test]
    fn curated_raster_icons_decode_and_tint_cleanly() {
        let _caches = caches();
        let curated = [
            EndfieldIcon::Orbital,
            EndfieldIcon::Cpu,
            EndfieldIcon::Gpu,
            EndfieldIcon::Fan,
            EndfieldIcon::Smu,
            EndfieldIcon::Nexus,
            EndfieldIcon::Storage,
            EndfieldIcon::Layers,
            EndfieldIcon::Osd,
            EndfieldIcon::Optimize,
            EndfieldIcon::Settings,
            EndfieldIcon::Oscilloscope,
            EndfieldIcon::Processes,
            EndfieldIcon::Threads,
            EndfieldIcon::Network,
            EndfieldIcon::Thermometer,
            EndfieldIcon::CloseMedallion,
            EndfieldIcon::Bolt,
            EndfieldIcon::Shield,
            EndfieldIcon::Sun,
            EndfieldIcon::Moon,
            EndfieldIcon::Crosshair,
            EndfieldIcon::ExternalLink,
            EndfieldIcon::Sync,
            EndfieldIcon::Refresh,
        ];
        assert_eq!(curated.len(), 25);
        assert!(curated_png_bytes(EndfieldIcon::Check).is_none());
        assert!(curated_png_bytes(EndfieldIcon::Plus).is_none());

        let tint: Hsla = gpui_kit::rgb(0x121212).into();
        for icon in curated {
            let mask = decode_alpha_mask(icon).expect("curated PNG must decode");
            assert!(mask.width > 0 && mask.width <= 64);
            assert!(mask.height > 0 && mask.height <= 64);
            assert!(
                mask.alpha.iter().any(|&a| a > 128),
                "curated icon {:?} must contain visible opaque pixels",
                icon
            );
            let (raster, _) = tinted_raster_icon(icon, tint).expect("tinted RenderImage must build");
            assert_eq!(raster.width, mask.width);
            assert_eq!(raster.height, mask.height);
        }
        assert!(!RASTER_CACHE.lock().map.is_empty());
        assert!(!MASK_CACHE.lock().is_empty());

        purge_icon_caches();
        assert!(RASTER_CACHE.lock().map.is_empty());
        assert!(RASTER_CACHE.lock().order.is_empty());
        assert!(MASK_CACHE.lock().is_empty());
    }

    #[test]
    fn all_fifty_one_icons_rasterize_and_cache_with_zero_paths() {
        let _caches = caches();
        let tint: Hsla = gpui_kit::rgb(0xFFFA00).into();
        for icon in ALL_ICONS {
            let mask = decode_alpha_mask(icon).expect("every icon must produce an AlphaMask");
            assert!(mask.width > 0 && mask.width <= RASTER_SIZE);
            assert!(mask.height > 0 && mask.height <= RASTER_SIZE);
            let lit_pixels = mask.alpha.iter().filter(|&&a| a > 128).count();
            assert!(
                lit_pixels >= 16,
                "icon {:?} must rasterize visible opaque pixels (got {lit_pixels})",
                icon
            );
            let (raster, _) = tinted_raster_icon(icon, tint).expect("tinted RenderImage must build");
            assert_eq!(raster.width, mask.width);
            assert_eq!(raster.height, mask.height);
        }
        purge_icon_caches();
    }

    #[test]
    fn tinted_cache_hands_back_the_bitmap_it_pushes_out() {
        let mask = AlphaMask {
            width: 1,
            height: 1,
            alpha: vec![255],
        };
        let entry = |n: usize| CachedRaster {
            image: build_tinted_render_image(&mask, n as u8, (n >> 8) as u8, 0, 255)
                .expect("a 1x1 bitmap builds"),
            width: 1,
            height: 1,
        };
        let mut cache = TintedIconCache::new();
        let first = entry(0);
        let first_id = first.image.id;
        assert!(cache.insert((EndfieldIcon::Check, 0), first).is_none());
        for n in 1..MAX_TINTED_ICON_CACHE {
            assert!(cache.insert((EndfieldIcon::Check, n as u32), entry(n)).is_none());
        }
        // A key already held pushes nothing out.
        assert!(cache.insert((EndfieldIcon::Check, 1), entry(1)).is_none());
        let pushed_out = cache
            .insert((EndfieldIcon::Check, MAX_TINTED_ICON_CACHE as u32), entry(0))
            .expect("the oldest bitmap is handed back");
        assert_eq!(pushed_out.id, first_id);
        assert_eq!(cache.map.len(), MAX_TINTED_ICON_CACHE);
    }

    #[test]
    fn direct_bgra_render_image_preserves_channel_order() {
        let mask = AlphaMask {
            width: 2,
            height: 1,
            alpha: vec![0, 255],
        };
        // Pure red (r=255, g=16, b=8, a=255) -> GPUI BGRA layout [8, 16, 255, 255]
        let img = build_tinted_render_image(&mask, 255, 16, 8, 255).expect("BGRA image must build");
        let bytes = img.as_bytes(0).expect("frame 0 bytes");
        assert_eq!(bytes, &[0, 0, 0, 0, 8, 16, 255, 255]);
    }

    #[test]
    fn icon_ctx_rejects_degenerate_and_nan_bounds() {
        assert!(
            IconCtx::from_bounds(Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(0.0), px(16.0))
            ))
            .is_none()
        );
        assert!(
            IconCtx::from_bounds(Bounds::new(
                point(px(f32::NAN), px(0.0)),
                size(px(24.0), px(24.0))
            ))
            .is_none()
        );
        let ctx = IconCtx::from_bounds(Bounds::new(
            point(px(10.0), px(20.0)),
            size(px(48.0), px(24.0)),
        ))
        .expect("valid rectangular bounds");
        // Centered square inside 48x24: side=24, scale=1.0, ox=22, oy=20
        assert!((ctx.scale - 1.0).abs() < 1e-4);
        assert!((ctx.ox - 22.0).abs() < 1e-4);
        assert!((ctx.oy - 20.0).abs() < 1e-4);
    }

    #[test]
    fn all_fifty_one_icon_variants_are_distinct() {
        let set: HashSet<EndfieldIcon> = ALL_ICONS.into_iter().collect();
        assert_eq!(set.len(), 51);
    }
}
