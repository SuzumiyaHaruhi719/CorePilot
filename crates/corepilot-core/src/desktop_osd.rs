//! **Native Win32 + Direct2D/DirectWrite Desktop OSD Overlay.**
//!
//! Replaces the entire WebView2 `osd.rs` + `OsdOverlay.tsx` + `OsdPlate.tsx`
//! pipeline with a lean, zero-GDI-leak, per-pixel-alpha layered popup window on
//! its own dedicated Win32 message-loop thread (`corepilot-desktop-osd`).
//!
//! The strip itself comes from `corepilot_osd_ipc::hud` (the same model the injected
//! overlay draws): the thread fills a block with [`fill_block`], builds a `HudFrame`
//! and replays it with Direct2D, text in the bundled Rajdhani faces.
//!
//! ### Three-State Performance Guarantees
//! - **Disabled** (`!enabled && !desktop_mode && no whitelist targets`):
//!   `KillTimer` + `ShowWindow(SW_HIDE)`. The thread blocks in `GetMessageW`
//!   with **0 wakeups/sec, 0% CPU, 0% GPU** until [`update_config`] posts
//!   `WM_APP_CONFIG`.
//! - **Idle / Hidden foreground** (enabled, but `resolve_osd` returns `None`):
//!   `ShowWindow(SW_HIDE)`, zero D2D work, checks foreground at 1 Hz.
//! - **Active** (game or desktop mode visible):
//!   Reads lock-free in-process snapshots (`sampler`, `gpu`, `fps`), builds the
//!   frame from cached text layouts, and skips D2D paint + `UpdateLayeredWindow`
//!   completely when the frame equals the one on screen. Cached D2D, DirectWrite,
//!   and 32bpp premultiplied DIB resources are reused across ticks and freed
//!   deterministically on `Drop` — zero GDI handle leaks.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use corepilot_osd_ipc::hud::{self, HudCmd, HudFont, HudFrame, HudMeasure};
use corepilot_osd_ipc::OsdSharedBlock;
use once_cell::sync::Lazy;
use parking_lot::Mutex;

use windows::core::{w, Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_END_CLOSED, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1PathGeometry, ID2D1SolidColorBrush,
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BRUSH_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection,
    IDWriteTextFormat, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_METRICS,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC, GetMonitorInfoW,
    GetObjectW, MonitorFromPoint, MonitorFromWindow, ReleaseDC, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ,
    MONITORINFO, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONULL,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetMessageW,
    GetWindow, GetWindowLongPtrW, IsWindowVisible, KillTimer, LoadCursorW, PostMessageW,
    PostQuitMessage, RegisterClassW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage,
    UpdateLayeredWindow, GWL_EXSTYLE, GW_HWNDPREV, HWND_TOPMOST, IDC_ARROW, MSG, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP,
    WM_DESTROY, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::overlay_inject::{fill_block, HudSamples};
use crate::rtss_osd::{self, AtlasBuilder, AtlasKey, ShapeSlot, StaticAtlas};
use crate::store::{resolve_osd, ListKind, OsdConfig, OsdTarget};

const TICK_TIMER: usize = 1;
/// 1 Hz cadence even during games. Measured (.tmp/fliptest, RTX 4090, 4K, 2026-11-21):
/// ANY repainting window over a flip-model game, layered at 1 Hz / every 5 s or DComp at
/// 1-165 Hz, keeps that game 100 % in Composed: Flip, and composition drops G-SYNC (vblank
/// 10 ms following a 100 fps game -> fixed 6.06 ms). That 4K output has no windowed
/// hardware composition (`CheckHardwareCompositionSupport` = 5, dxdiag MPO MaxPlanes 1),
/// so no window can ride on an overlay plane there. A static window gave independent flip
/// in one run and composed in another. Reported (g-helper#6120): NVIDIA's "windowed and
/// full screen" G-SYNC mode does not keep VRR under such an overlay either. A lower rate
/// does not help; the in-frame injected overlay (`overlay_inject`) does.
const TICK_NORMAL_MS: u32 = 1000;
const WM_APP_CONFIG: u32 = WM_APP + 1;
const WM_APP_QUIT: u32 = WM_APP + 2;

/// DIB size quantum (device px) so digit jitter never causes continuous surface
/// reallocation.
const SIZE_QUANTUM: i32 = 16;

/// Bound of each text-layout cache (per role) and of the triangle-shape cache; a full
/// cache is cleared and refilled.
const CACHE_CAP: usize = 64;

/// OLED anti burn-in 6-step pixel shift cycle (matches `OsdOverlay.tsx`).
const OLED_SHIFT_INTERVAL: Duration = Duration::from_secs(45);
const OLED_OFFSETS: [(i32, i32); 6] = [(0, 0), (4, 2), (2, 5), (5, 3), (1, 4), (3, 1)];

static STARTED: AtomicBool = AtomicBool::new(false);
static OSD_HWND: AtomicIsize = AtomicIsize::new(0);
static OSD_DEMOTED: AtomicBool = AtomicBool::new(false);
/// True only while the desktop OSD is actively rendering (visible or desktop_mode),
/// so `corepilot-sampler` can park cleanly on an idle desktop when OSD is waiting
/// for a game.
static ACTIVE_CONSUMER: AtomicBool = AtomicBool::new(false);

/// OSD settings pushed by [`update_config`]; also read by the injected overlay's writer.
pub(crate) struct SharedInput {
    pub(crate) config: OsdConfig,
    pub(crate) targets: Vec<OsdTarget>,
    pub(crate) theme_style: String,
}

impl Default for SharedInput {
    fn default() -> Self {
        Self {
            config: OsdConfig::default(),
            targets: Vec::new(),
            theme_style: "graphite".to_string(),
        }
    }
}

static INPUT: Lazy<Mutex<Arc<SharedInput>>> =
    Lazy::new(|| Mutex::new(Arc::new(SharedInput::default())));

/// The settings last pushed by [`update_config`].
pub(crate) fn settings() -> Arc<SharedInput> {
    Arc::clone(&INPUT.lock())
}

/// True while the desktop OSD is actively consuming sampler metrics.
pub fn is_active_consumer() -> bool {
    ACTIVE_CONSUMER.load(Ordering::Relaxed)
}

fn set_active_consumer(active: bool) {
    let prev = ACTIVE_CONSUMER.swap(active, Ordering::Relaxed);
    if prev != active {
        if active {
            crate::sampler::wake();
        }
        crate::sidecar::refresh_interval();
    }
}

/// Push updated OSD config, target list, and theme style to the native desktop
/// OSD thread. Wakes the thread immediately via `PostMessageW`.
pub fn update_config(config: OsdConfig, targets: Vec<OsdTarget>, theme_style: String) {
    let desktop_mode = config.desktop_mode;
    *INPUT.lock() = Arc::new(SharedInput {
        config,
        targets,
        theme_style,
    });
    if desktop_mode {
        set_active_consumer(true);
    }
    wake();
}

/// Wake the desktop OSD thread to re-evaluate visibility immediately.
pub fn wake() {
    let raw = OSD_HWND.load(Ordering::Relaxed);
    if raw != 0 {
        let hwnd = HWND(raw as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_CONFIG, WPARAM(0), LPARAM(0));
        }
    }
}

/// Request clean shutdown of the desktop OSD window + thread.
pub fn shutdown() {
    set_active_consumer(false);
    let raw = OSD_HWND.swap(0, Ordering::SeqCst);
    if raw != 0 {
        let hwnd = HWND(raw as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

/// Spawn the native Direct2D Desktop OSD thread (idempotent).
pub fn start() {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("corepilot-desktop-osd".into())
        .spawn(move || unsafe {
            run_thread();
        })
        .ok();
}

// =============================================================================
// HUD fonts and text layouts (DirectWrite)
// =============================================================================

/// Where the role faces come from, decided once per session.
enum HudFaces {
    /// The bundled Rajdhani faces (in-memory font collection).
    Bundled(IDWriteFontCollection),
    /// "Segoe UI" from the system collection: the factory does not support version 5.
    SegoeUi,
    /// The bundled faces failed to load on a version 5 factory: the plate is not drawn this
    /// session (no system font stands in).
    Unavailable,
}

impl HudFaces {
    /// Family name and collection (`None` = the system collection) of the role formats.
    fn source(&self) -> Option<(&'static str, Option<&IDWriteFontCollection>)> {
        match self {
            HudFaces::Bundled(collection) => Some((hud::FONT_FAMILY, Some(collection))),
            HudFaces::SegoeUi => Some(("Segoe UI", None)),
            HudFaces::Unavailable => None,
        }
    }
}

/// One [`HudFont`] role at the current scale: its format, metrics, and the layouts
/// of the strings it has measured or drawn.
struct Role {
    format: IDWriteTextFormat,
    /// Baseline to cap top (px).
    cap: f32,
    /// Layout top to baseline (px): the face's ascent.
    baseline: f32,
    /// Text → (layout, advance width).
    layouts: HashMap<Box<str>, (IDWriteTextLayout, f32)>,
}

/// The bundled faces through an in-memory font collection; "Segoe UI" from the system
/// collection for the session when the factory does not support version 5. Runs once per
/// session, so each outcome is logged once.
unsafe fn load_faces(dwrite: &IDWriteFactory) -> HudFaces {
    let Ok(factory) = dwrite.cast::<IDWriteFactory5>() else {
        tracing::warn!("desktop_osd: DirectWrite factory 5 unsupported; HUD text uses Segoe UI");
        return HudFaces::SegoeUi;
    };
    match bundled_collection(dwrite, &factory) {
        Ok(collection) => HudFaces::Bundled(collection),
        Err(e) => {
            tracing::warn!("desktop_osd: bundled HUD fonts failed to load ({e}); OSD not drawn");
            HudFaces::Unavailable
        }
    }
}

// ponytail: the in-memory loader stays registered on the shared factory for the process
// lifetime; this thread starts once and loads the faces once.
unsafe fn bundled_collection(
    dwrite: &IDWriteFactory,
    factory: &IDWriteFactory5,
) -> windows::core::Result<IDWriteFontCollection> {
    let loader = factory.CreateInMemoryFontFileLoader()?;
    dwrite.RegisterFontFileLoader(&loader)?;
    let builder = factory.CreateFontSetBuilder()?;
    for data in [hud::FONT_SEMIBOLD, hud::FONT_BOLD] {
        let file = loader.CreateInMemoryFontFileReference(
            dwrite,
            data.as_ptr().cast(),
            data.len() as u32,
            None,
        )?;
        builder.AddFontFile(&file)?;
    }
    Ok(factory
        .CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?
        .into())
}

unsafe fn make_role(
    dwrite: &IDWriteFactory,
    (family, collection): (&str, Option<&IDWriteFontCollection>),
    font: HudFont,
    px: f32,
) -> windows::core::Result<Role> {
    let family = wide(family);
    let weight = DWRITE_FONT_WEIGHT(i32::from(font.weight()));
    let format = dwrite.CreateTextFormat(
        PCWSTR(family.as_ptr()),
        collection,
        weight,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        px,
        w!(""),
    )?;
    let collection = format.GetFontCollection()?;
    let (mut index, mut exists) = (0, BOOL::default());
    collection.FindFamilyName(PCWSTR(family.as_ptr()), &mut index, &mut exists)?;
    let face = collection.GetFontFamily(index)?.GetFirstMatchingFont(
        weight,
        DWRITE_FONT_STRETCH_NORMAL,
        DWRITE_FONT_STYLE_NORMAL,
    )?;
    let mut m = DWRITE_FONT_METRICS::default();
    face.GetMetrics(&mut m);
    let em = px / f32::from(m.designUnitsPerEm);
    Ok(Role {
        format,
        cap: f32::from(m.capHeight) * em,
        baseline: f32::from(m.ascent) * em,
        layouts: HashMap::new(),
    })
}

/// Builds the four roles at `scale`; rebuilt only when a role's pixel size changes.
/// False when no roles are usable (a failure is retried at the next scale change; faces
/// that failed to load stay unavailable for the session).
unsafe fn ensure_roles(rs: &mut RenderState, dwrite: &IDWriteFactory, scale: f32) -> bool {
    let px = HudFont::ALL.map(|f| f.px(scale));
    if rs.roles_px == px {
        return !rs.roles.is_empty();
    }
    rs.roles_px = px;
    let Some(source) = rs.faces.get_or_insert_with(|| load_faces(dwrite)).source() else {
        rs.roles.clear();
        return false;
    };
    let roles = HudFont::ALL
        .into_iter()
        .zip(px)
        .map(|(font, size)| make_role(dwrite, source, font, size))
        .collect::<windows::core::Result<Vec<_>>>();
    match roles {
        Ok(roles) => {
            rs.roles = roles;
            true
        }
        Err(e) => {
            tracing::warn!("desktop_osd: HUD text formats failed: {e}");
            rs.roles.clear();
            false
        }
    }
}

/// The cached layout of `text` in `role`, created on first use.
fn layout<'r>(
    dwrite: &IDWriteFactory,
    role: &'r mut Role,
    text: &str,
) -> Option<&'r (IDWriteTextLayout, f32)> {
    if !role.layouts.contains_key(text) {
        if role.layouts.len() >= CACHE_CAP {
            role.layouts.clear();
        }
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        let l = unsafe {
            let l = dwrite
                .CreateTextLayout(&utf16, &role.format, 4096.0, 4096.0)
                .ok()?;
            l.GetMetrics(&mut m).ok()?;
            l
        };
        role.layouts
            .insert(text.into(), (l, m.widthIncludingTrailingWhitespace));
    }
    role.layouts.get(text)
}

/// [`HudMeasure`] over the roles' DirectWrite layouts (sized for the build's scale).
struct Measure<'a> {
    dwrite: &'a IDWriteFactory,
    roles: &'a mut [Role],
}

impl HudMeasure for Measure<'_> {
    fn width(&mut self, font: HudFont, _scale: f32, text: &str) -> f32 {
        layout(self.dwrite, &mut self.roles[font as usize], text).map_or(0.0, |l| l.1)
    }

    fn ascent(&mut self, font: HudFont, _scale: f32) -> f32 {
        self.roles[font as usize].cap
    }
}

fn same_frame(a: &HudFrame, b: &HudFrame) -> bool {
    a.width == b.width && a.height == b.height && a.cmds == b.cmds && a.text == b.text
}

fn color(rgba: u32) -> D2D1_COLOR_F {
    let [r, g, b, a] = rgba.to_be_bytes().map(|v| f32::from(v) / 255.0);
    D2D1_COLOR_F { r, g, b, a }
}

/// Replays `frame` on the bound target. Text layouts and triangle shapes come from the
/// caches; a shape (triangle relative to its first vertex) is a path geometry drawn
/// translated to the vertex.
unsafe fn paint(
    target: &ID2D1DCRenderTarget,
    brush: &ID2D1SolidColorBrush,
    factory: &ID2D1Factory,
    dwrite: &IDWriteFactory,
    roles: &mut [Role],
    tris: &mut HashMap<[i32; 4], ID2D1PathGeometry>,
    frame: &HudFrame,
) {
    // `windows_numerics` is not a dependency of this crate: its point and matrix types are
    // reached through D2D struct fields.
    let pt = |x: f32, y: f32| {
        let mut p = D2D1_BEZIER_SEGMENT::default().point1;
        p.X = x;
        p.Y = y;
        p
    };
    let translation = |x: f32, y: f32| {
        let mut m = D2D1_BRUSH_PROPERTIES::default().transform;
        m.M11 = 1.0;
        m.M22 = 1.0;
        m.M31 = x;
        m.M32 = y;
        m
    };
    let triangle = |k: [i32; 4]| -> Option<ID2D1PathGeometry> {
        let geometry = factory.CreatePathGeometry().ok()?;
        let sink = geometry.Open().ok()?;
        sink.BeginFigure(pt(0.0, 0.0), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLines(&[pt(k[0] as f32, k[1] as f32), pt(k[2] as f32, k[3] as f32)]);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close().ok()?;
        Some(geometry)
    };
    for cmd in &frame.cmds {
        match *cmd {
            HudCmd::Rect { x, y, w, h, rgba } => {
                brush.SetColor(&color(rgba));
                let rect = D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                };
                target.FillRectangle(&rect, brush);
            }
            HudCmd::Capsule { x, y, w, h, rgba } => {
                brush.SetColor(&color(rgba));
                let rect = D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                };
                let rounded = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: h / 2.0,
                    radiusY: h / 2.0,
                };
                target.FillRoundedRectangle(&rounded, brush);
            }
            HudCmd::Line {
                x0,
                y0,
                x1,
                y1,
                width,
                rgba,
            } => {
                brush.SetColor(&color(rgba));
                // Through pixel centres, as ImGui's `add_line` draws it.
                target.DrawLine(
                    pt(x0 + 0.5, y0 + 0.5),
                    pt(x1 + 0.5, y1 + 0.5),
                    brush,
                    width,
                    None,
                );
            }
            HudCmd::Tri { a, b, c, rgba } => {
                let key = [b[0] - a[0], b[1] - a[1], c[0] - a[0], c[1] - a[1]].map(|v| v as i32);
                if !tris.contains_key(&key) {
                    if tris.len() >= CACHE_CAP {
                        tris.clear();
                    }
                    let Some(geometry) = triangle(key) else {
                        continue;
                    };
                    tris.insert(key, geometry);
                }
                brush.SetColor(&color(rgba));
                target.SetTransform(&translation(a[0], a[1]));
                target.FillGeometry(&tris[&key], brush, None);
                target.SetTransform(&translation(0.0, 0.0));
            }
            HudCmd::Text {
                x,
                baseline,
                font,
                rgba,
                start,
                len,
            } => {
                let start = usize::from(start);
                let Some(text) = frame.text.get(start..start + usize::from(len)) else {
                    continue;
                };
                let role = &mut roles[font as usize];
                let top = baseline - role.baseline;
                let Some((layout, _)) = layout(dwrite, role, text) else {
                    continue;
                };
                brush.SetColor(&color(rgba));
                target.DrawTextLayout(pt(x, top), layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
    }
}

// =============================================================================
// Dedicated Win32 + Direct2D/DirectWrite state
// =============================================================================

struct RenderState {
    hwnd: HWND,
    visible: bool,
    timer_ms: u32,
    sticky_monitor: Option<RECT>,
    oled_idx: usize,
    oled_last_step: Instant,
    last_pos: (i32, i32),
    /// Exponential backoff (ticks) when a fullscreen game keeps demoting our
    /// topmost z-order, preventing 1 Hz `SetWindowPos` churn against the game.
    topmost_backoff: u8,
    topmost_wait: u8,
    // Cached 32bpp premultiplied BGRA DIB surface (recreated only on quantized size change)
    mem_dc: HDC,
    dib: HBITMAP,
    /// Original 1×1 stock bitmap returned by the first `SelectObject(mem_dc, ..)`,
    /// restored before deleting `dib` so Win32 never rejects `DeleteObject`.
    orig_dib: HGDIOBJ,
    dib_size: (i32, i32),
    // Cached Direct2D / DirectWrite resources
    d2d_factory: Option<ID2D1Factory>,
    dwrite_factory: Option<IDWriteFactory>,
    dc_target: Option<ID2D1DCRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    /// Indexed by `HudFont as usize`.
    roles: Vec<Role>,
    /// Pixel sizes the roles were built at (the rebuild key).
    roles_px: [f32; 4],
    faces: Option<HudFaces>,
    /// Triangle shapes keyed by their two edges from the first vertex.
    tris: HashMap<[i32; 4], ID2D1PathGeometry>,
    /// Frame built this tick, and the frame on screen (swapped after a paint).
    frame: HudFrame,
    shown: HudFrame,
    rtss: rtss_osd::Delivery,
    /// Which of the two plate PNG names the next push writes.
    rtss_alt: bool,
    /// Static white-alpha glyph/shape atlas cached per `(scale, zoom, h_cap)` for RTSS.
    rtss_atlas: Option<StaticAtlas>,
    rtss_atlas_gen: u32,
}

impl RenderState {
    fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            visible: false,
            timer_ms: 0,
            sticky_monitor: None,
            oled_idx: 0,
            oled_last_step: Instant::now(),
            last_pos: (0, 0),
            topmost_backoff: 0,
            topmost_wait: 0,
            mem_dc: HDC::default(),
            dib: HBITMAP::default(),
            orig_dib: HGDIOBJ::default(),
            dib_size: (0, 0),
            d2d_factory: None,
            dwrite_factory: None,
            dc_target: None,
            brush: None,
            roles: Vec::new(),
            roles_px: [0.0; 4],
            faces: None,
            tris: HashMap::new(),
            frame: HudFrame::default(),
            shown: HudFrame::default(),
            rtss: rtss_osd::Delivery::default(),
            rtss_alt: false,
            rtss_atlas: None,
            rtss_atlas_gen: 0,
        }
    }
}

impl Drop for RenderState {
    fn drop(&mut self) {
        if self.rtss.submitted() {
            rtss_osd::release();
        }
        rtss_osd::finish_release();
        self.rtss_atlas = None;
        unsafe {
            if !self.mem_dc.is_invalid() && !self.orig_dib.is_invalid() {
                SelectObject(self.mem_dc, self.orig_dib);
                self.orig_dib = HGDIOBJ::default();
            }
            if !self.dib.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.dib.0));
                self.dib = HBITMAP::default();
            }
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
                self.mem_dc = HDC::default();
            }
        }
    }
}

thread_local! {
    static RENDER: RefCell<Option<RenderState>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn init_d2d(rs: &mut RenderState) -> bool {
    if rs.d2d_factory.is_some()
        && rs.dwrite_factory.is_some()
        && rs.dc_target.is_some()
        && rs.brush.is_some()
    {
        return true;
    }
    if rs.d2d_factory.is_none() {
        match D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) {
            Ok(f) => rs.d2d_factory = Some(f),
            Err(e) => {
                tracing::warn!("desktop_osd: D2D1CreateFactory failed: {e}");
                return false;
            }
        }
    }
    if rs.dwrite_factory.is_none() {
        match DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) {
            Ok(f) => rs.dwrite_factory = Some(f),
            Err(e) => {
                tracing::warn!("desktop_osd: DWriteCreateFactory failed: {e}");
                return false;
            }
        }
    }
    let Some(factory) = rs.d2d_factory.as_ref() else {
        return false;
    };
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    };
    let target = match factory.CreateDCRenderTarget(&props) {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!("desktop_osd: CreateDCRenderTarget failed: {e}");
            return false;
        }
    };
    let brush = match target.CreateSolidColorBrush(
        &D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        None,
    ) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("desktop_osd: CreateSolidColorBrush failed: {e}");
            return false;
        }
    };
    target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

    rs.dc_target = Some(target);
    rs.brush = Some(brush);
    true
}

unsafe fn ensure_dib(rs: &mut RenderState, w: i32, h: i32) -> bool {
    let qw = ((w + SIZE_QUANTUM - 1) / SIZE_QUANTUM).max(1) * SIZE_QUANTUM;
    let qh = ((h + SIZE_QUANTUM - 1) / SIZE_QUANTUM).max(1) * SIZE_QUANTUM;
    if !rs.mem_dc.is_invalid() && !rs.dib.is_invalid() && rs.dib_size == (qw, qh) {
        return true;
    }
    if rs.mem_dc.is_invalid() {
        let screen = GetDC(None);
        rs.mem_dc = CreateCompatibleDC(Some(screen));
        ReleaseDC(None, screen);
        if rs.mem_dc.is_invalid() {
            return false;
        }
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: qw,
            biHeight: -qh, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    match CreateDIBSection(Some(rs.mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
        Ok(bmp) if !bmp.is_invalid() => {
            // Select the new bitmap BEFORE deleting the old one — Win32 silently
            // rejects DeleteObject on a bitmap still selected into an HDC.
            let prev = SelectObject(rs.mem_dc, HGDIOBJ(bmp.0));
            if rs.orig_dib.is_invalid() {
                rs.orig_dib = prev;
            }
            if !rs.dib.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(rs.dib.0));
            }
            rs.dib = bmp;
            rs.dib_size = (qw, qh);
            true
        }
        _ => false,
    }
}

unsafe fn foreground_monitor_rect() -> Option<RECT> {
    let fg = GetForegroundWindow();
    if fg.0.is_null() {
        return None;
    }
    let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONULL);
    if hmon.is_invalid() {
        return None;
    }
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        Some(mi.rcMonitor)
    } else {
        None
    }
}

unsafe fn primary_work_rect() -> RECT {
    let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        mi.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }
}

/// Non-leapfrogging z-order keep-alive with backoff: only calls
/// `SetWindowPos(HWND_TOPMOST)` when a visible NON-topmost window sits above us
/// AND backs off (1 → 2 → 4 → 8 ticks) if a fullscreen app keeps demoting us so
/// we never fight the game's swap-chain z-order every second.
unsafe fn ensure_topmost(rs: &mut RenderState) {
    if rs.topmost_wait > 0 {
        rs.topmost_wait -= 1;
        return;
    }
    let hwnd = rs.hwnd;
    let mut demoted = false;
    let mut cur = GetWindow(hwnd, GW_HWNDPREV).unwrap_or_default();
    while !cur.0.is_null() {
        if IsWindowVisible(cur).as_bool()
            && (GetWindowLongPtrW(cur, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize) == 0
        {
            demoted = true;
            break;
        }
        cur = GetWindow(cur, GW_HWNDPREV).unwrap_or_default();
    }
    if !demoted {
        OSD_DEMOTED.store(false, Ordering::Relaxed);
        rs.topmost_backoff = 0;
        rs.topmost_wait = 0;
        return;
    }
    if !OSD_DEMOTED.swap(true, Ordering::Relaxed) {
        tracing::debug!("desktop_osd: demoted below non-topmost window; re-asserting HWND_TOPMOST");
    }
    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    );
    rs.topmost_backoff = (rs.topmost_backoff.saturating_mul(2)).clamp(1, 8);
    rs.topmost_wait = rs.topmost_backoff;
}

unsafe fn set_timer_rate(rs: &mut RenderState, ms: u32) {
    if rs.timer_ms == ms {
        return;
    }
    if rs.timer_ms != 0 {
        let _ = KillTimer(Some(rs.hwnd), TICK_TIMER);
    }
    if ms != 0 {
        SetTimer(Some(rs.hwnd), TICK_TIMER, ms, None);
    }
    rs.timer_ms = ms;
}

unsafe fn hide_window(rs: &mut RenderState) {
    leave_rtss(rs);
    rtss_osd::retry_release();
    if rs.visible {
        let _ = ShowWindow(rs.hwnd, SW_HIDE);
        rs.visible = false;
        rs.shown.clear();
    }
    set_active_consumer(false);
}

/// Paints `rs.frame` into the DIB (premultiplied BGRA, top-left `frame.width × frame.height`).
/// False when the surface or the target is not usable; a lost target is dropped for a rebuild.
unsafe fn render_frame(rs: &mut RenderState, dwrite: &IDWriteFactory) -> bool {
    let (plate_w, plate_h) = (rs.frame.width as i32, rs.frame.height as i32);
    if !ensure_dib(rs, plate_w, plate_h) {
        return false;
    }
    let (Some(factory), Some(target), Some(brush)) = (
        rs.d2d_factory.clone(),
        rs.dc_target.clone(),
        rs.brush.clone(),
    ) else {
        return false;
    };

    let bind_rect = RECT {
        left: 0,
        top: 0,
        right: plate_w,
        bottom: plate_h,
    };
    if target.BindDC(rs.mem_dc, &bind_rect).is_err() {
        // Device loss (D2DERR_RECREATE_TARGET): drop target + brush so next tick rebuilds.
        rs.dc_target = None;
        rs.brush = None;
        return false;
    }

    target.BeginDraw();
    // Clear to fully transparent (premultiplied 0,0,0,0).
    target.Clear(Some(&D2D1_COLOR_F {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    }));
    paint(
        &target,
        &brush,
        &factory,
        dwrite,
        &mut rs.roles,
        &mut rs.tris,
        &rs.frame,
    );
    if target.EndDraw(None, None).is_err() {
        // Device loss (e.g. GPU driver reset): drop target + brush to rebuild next tick.
        rs.dc_target = None;
        rs.brush = None;
        return false;
    }
    true
}

/// Extracts tight non-zero alpha bbox `(min_x, min_y, gw, gh, alpha)` from premultiplied BGRA
/// painted in pure white (`B = G = R = A`, so `px[3]` is straight coverage alpha).
fn extract_alpha(bgra: &[u8], stride: usize, w: u32, h: u32) -> Option<(u32, u32, u32, u32, Vec<u8>)> {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0u32, 0u32);
    for y in 0..h {
        let row = &bgra[y as usize * stride..][..w as usize * 4];
        for x in 0..w {
            if row[x as usize * 4 + 3] != 0 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if min_x > max_x || min_y > max_y {
        return None;
    }
    let (gw, gh) = (max_x - min_x + 1, max_y - min_y + 1);
    Some((min_x, min_y, gw, gh, slice_alpha(bgra, stride, min_x, min_y, gw, gh)))
}

fn slice_alpha(bgra: &[u8], stride: usize, x0: u32, y0: u32, gw: u32, gh: u32) -> Vec<u8> {
    let mut alpha = Vec::with_capacity((gw * gh) as usize);
    for y in y0..y0 + gh {
        let row = &bgra[y as usize * stride..];
        for x in x0..x0 + gw {
            alpha.push(row[x as usize * 4 + 3]);
        }
    }
    alpha
}

struct ScratchSurface<'a> {
    dc_target: &'a ID2D1DCRenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    mem_dc: HDC,
    size: (i32, i32),
    stride: usize,
    bits: *const u8,
}

impl ScratchSurface<'_> {
    unsafe fn bake<F, E, R>(&self, draw: F, extract: E) -> Result<R, ()>
    where
        F: FnOnce(&ID2D1DCRenderTarget, &ID2D1SolidColorBrush),
        E: FnOnce(&[u8]) -> R,
    {
        let (scratch_w, scratch_h) = self.size;
        let bind_rect = RECT {
            left: 0,
            top: 0,
            right: scratch_w,
            bottom: scratch_h,
        };
        if self.dc_target.BindDC(self.mem_dc, &bind_rect).is_err() {
            return Err(());
        }
        self.dc_target.BeginDraw();
        self.dc_target.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }));
        self.brush.SetColor(&color(0xFFFF_FFFF));
        draw(self.dc_target, self.brush);
        if self.dc_target.EndDraw(None, None).is_err() {
            return Err(());
        }
        let _ = GdiFlush();
        let bgra = std::slice::from_raw_parts(self.bits, self.stride * scratch_h as usize);
        Ok(extract(bgra))
    }
}

/// Ensures `rs.rtss_atlas` is built and cached for `(scale, zoom, h_cap)`.
/// Returns `false` if atlas baking fails (device loss or out-of-capacity), leaving `None` so the
/// caller falls back cleanly to whole-plate PNGs.
unsafe fn ensure_rtss_atlas(
    rs: &mut RenderState,
    dwrite: &IDWriteFactory,
    scale: f32,
    zoom: u32,
    h_cap: u32,
) -> bool {
    let z = zoom.max(1);
    let key = AtlasKey {
        scale_bits: scale.to_bits(),
        zoom: z,
        h_cap,
    };
    if rs.rtss_atlas.as_ref().is_some_and(|a| a.key() == key) {
        return true;
    }
    if rs.rtss_atlas_gen == 0 {
        rtss_osd::cleanup_stale_atlases();
    }
    let scratch_w = 256.max(h_cap as i32 + 2 * z as i32 + 64);
    let scratch_h = 128.max(h_cap as i32 + 64);
    if !ensure_dib(rs, scratch_w, scratch_h) {
        return false;
    }
    let mut bm = BITMAP::default();
    let got = GetObjectW(
        HGDIOBJ(rs.dib.0),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut BITMAP as *mut c_void),
    );
    if got == 0 || bm.bmBits.is_null() {
        return false;
    }
    let stride = bm.bmWidthBytes as usize;
    let bits = bm.bmBits as *const u8;
    if rs.roles.len() < 4 {
        return false;
    }
    let role_baselines = [
        rs.roles[HudFont::Label as usize].baseline,
        rs.roles[HudFont::Value as usize].baseline,
        rs.roles[HudFont::Unit as usize].baseline,
        rs.roles[HudFont::Hero as usize].baseline,
    ];
    let mut glyphs_to_bake = Vec::with_capacity(72);
    for (font, items) in [
        (HudFont::Hero, hud::HERO_GLYPHS),
        (HudFont::Value, hud::VALUE_GLYPHS),
        (HudFont::Label, hud::LABEL_GLYPHS),
        (HudFont::Unit, hud::UNIT_GLYPHS),
    ] {
        let role = &mut rs.roles[font as usize];
        let base = role.baseline;
        for &txt in items {
            let Some((lay, _)) = layout(dwrite, role, txt) else {
                return false;
            };
            glyphs_to_bake.push((font, txt, lay.clone(), base));
        }
    }

    let (Some(factory), Some(dc_target), Some(brush)) = (
        rs.d2d_factory.clone(),
        rs.dc_target.clone(),
        rs.brush.clone(),
    ) else {
        return false;
    };
    let surface = ScratchSurface {
        dc_target: &dc_target,
        brush: &brush,
        mem_dc: rs.mem_dc,
        size: (scratch_w, scratch_h),
        stride,
        bits,
    };
    let pt = |x: f32, y: f32| {
        let mut p = D2D1_BEZIER_SEGMENT::default().point1;
        p.X = x;
        p.Y = y;
        p
    };
    let tri_geo = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| -> Option<ID2D1PathGeometry> {
        let g = factory.CreatePathGeometry().ok()?;
        let sink = g.Open().ok()?;
        sink.BeginFigure(pt(a[0], a[1]), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLines(&[pt(b[0], b[1]), pt(c[0], c[1])]);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close().ok()?;
        Some(g)
    };

    const ORIGIN: i32 = 16;
    let shapes = hud::shape_metrics(scale);
    let mut builder = AtlasBuilder::new(key, role_baselines, shapes);
    let handle_loss = |rs: &mut RenderState| {
        rs.dc_target = None;
        rs.brush = None;
        rs.rtss_atlas = None;
    };

    let ext = |bgra: &[u8]| extract_alpha(bgra, stride, scratch_w as u32, scratch_h as u32);

    for (font, txt, lay, base) in glyphs_to_bake {
        let Ok(mask) = surface.bake(
            |t, br| {
                let top = ORIGIN as f32 + (-base).rem_euclid(1.0);
                t.DrawTextLayout(pt(ORIGIN as f32, top), &lay, br, D2D1_DRAW_TEXT_OPTIONS_NONE);
            },
            ext,
        ) else {
            handle_loss(rs);
            return false;
        };
        if let Some((mx, my, gw, gh, alpha)) = mask {
            builder.add_glyph(font, txt, (gw, gh), (mx as i32 - ORIGIN, my as i32 - ORIGIN), alpha);
        }
    }

    // Dash
    let (dw, dh) = shapes.dash;
    let Ok(Some((mx, my, gw, gh, alpha))) = surface.bake(
        |t, br| {
            t.FillRectangle(
                &D2D_RECT_F {
                    left: ORIGIN as f32,
                    top: ORIGIN as f32,
                    right: (ORIGIN + dw as i32) as f32,
                    bottom: (ORIGIN + dh as i32) as f32,
                },
                br,
            );
        },
        ext,
    ) else {
        handle_loss(rs);
        return false;
    };
    builder.add_shape(ShapeSlot::Dash, (gw, gh), (mx as i32 - ORIGIN, my as i32 - ORIGIN), alpha);

    // Hairline separator
    let Ok(Some((mx, my, gw, gh, alpha))) = surface.bake(
        |t, br| {
            let o = ORIGIN as f32 + 0.5;
            t.DrawLine(pt(o, o), pt(o, o + shapes.hair_h as f32), br, shapes.hair_w, None);
        },
        ext,
    ) else {
        handle_loss(rs);
        return false;
    };
    builder.add_shape(ShapeSlot::Hair, (gw, gh), (mx as i32 - ORIGIN, my as i32 - ORIGIN), alpha);

    // Rate arrows
    let (aw, ah) = (shapes.arrow.0 as f32, shapes.arrow.1 as f32);
    let o = ORIGIN as f32;
    for (slot, a, b, c) in [
        (ShapeSlot::ArrowUp, [o + (aw / 2.0).round(), o], [o + aw, o + ah], [o, o + ah]),
        (ShapeSlot::ArrowDown, [o, o], [o + aw, o], [o + (aw / 2.0).round(), o + ah]),
    ] {
        let Some(geo) = tri_geo(a, b, c) else {
            return false;
        };
        let Ok(Some((mx, my, gw, gh, alpha))) = surface.bake(
            |t, br| {
                t.FillGeometry(&geo, br, None);
            },
            ext,
        ) else {
            handle_loss(rs);
            return false;
        };
        builder.add_shape(slot, (gw, gh), (mx as i32 - ORIGIN, my as i32 - ORIGIN), alpha);
    }

    // Horizontal-only shapes (hatch end-cap and capsule end-caps)
    if h_cap > 0 {
        let hw = shapes.hatch_w as f32;
        let hh = h_cap as f32;
        let Ok(Some((mx, my, gw, gh, alpha))) = surface.bake(
            |t, br| {
                let clip = D2D_RECT_F {
                    left: o,
                    top: o,
                    right: o + hw,
                    bottom: o + hh,
                };
                t.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
                for k in 1..shapes.hatch_lines {
                    let c = k as f32 * shapes.hatch_step;
                    let (x0, x1) = ((c - hh).max(0.0), c.min(hw));
                    let (rx0, ry0) = (x0.round(), (c - x0).round());
                    let (rx1, ry1) = (x1.round(), (c - x1).round());
                    t.DrawLine(
                        pt(o + rx0 + 0.5, o + ry0 + 0.5),
                        pt(o + rx1 + 0.5, o + ry1 + 0.5),
                        br,
                        shapes.hair_w,
                        None,
                    );
                }
                t.PopAxisAlignedClip();
            },
            ext,
        ) else {
            handle_loss(rs);
            return false;
        };
        builder.add_shape(ShapeSlot::Hatch, (gw, gh), (mx as i32 - ORIGIN, my as i32 - ORIGIN), alpha);

        let r = h_cap.div_ceil(2);
        let cap_w = r + z;
        let w_tmp = h_cap + 2 * z + 4;
        let oy = ORIGIN as u32;
        let Ok((left_alpha, right_alpha)) = surface.bake(
            |t, br| {
                let radius = h_cap as f32 / 2.0;
                let rounded = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: o,
                        top: o,
                        right: o + w_tmp as f32,
                        bottom: o + h_cap as f32,
                    },
                    radiusX: radius,
                    radiusY: radius,
                };
                t.FillRoundedRectangle(&rounded, br);
            },
            |bgra| {
                (
                    slice_alpha(bgra, stride, ORIGIN as u32, oy, cap_w, h_cap),
                    slice_alpha(bgra, stride, ORIGIN as u32 + w_tmp - cap_w, oy, cap_w, h_cap),
                )
            },
        ) else {
            handle_loss(rs);
            return false;
        };
        builder.add_shape(ShapeSlot::CapLeft, (cap_w, h_cap), (0, 0), left_alpha);
        builder.add_shape(ShapeSlot::CapRight, (cap_w, h_cap), (0, 0), right_alpha);
    }

    let next_gen = rs.rtss_atlas_gen.wrapping_add(1).max(1);
    let Some(path) = rtss_osd::atlas_temp_path(next_gen) else {
        return false;
    };
    let Some(atlas) = builder.finish(path) else {
        return false;
    };
    rs.rtss_atlas_gen = next_gen;
    rs.rtss_atlas = Some(atlas);
    true
}

/// Steady-state zero-IO RTSS update: composes hypertext against the cached static atlas and writes
/// it into our RTSS OSD slot (`szOSDEx` / `szOSDEx2`) without rebuilding or writing any PNG.
unsafe fn push_rtss_static(
    rs: &mut RenderState,
    dwrite: &IDWriteFactory,
    scale: f32,
    at: (i32, i32),
    zoom: u32,
    h_cap: u32,
) -> Option<u32> {
    if !ensure_rtss_atlas(rs, dwrite, scale, zoom, h_cap) {
        return None;
    }
    let text = rs.rtss_atlas.as_ref()?.compose(&rs.frame, at)?;
    rtss_osd::show(&text)
}

/// Fallback RTSS update: writes the painted plate in `rs.dib` as an alternating PNG.
unsafe fn push_rtss(rs: &mut RenderState, at: (i32, i32), zoom: u32) -> Option<u32> {
    let _ = GdiFlush();
    let mut bm = BITMAP::default();
    let got = GetObjectW(
        HGDIOBJ(rs.dib.0),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut BITMAP as *mut c_void),
    );
    if got == 0 || bm.bmBits.is_null() {
        return None;
    }
    let stride = bm.bmWidthBytes as usize;
    let bgra = std::slice::from_raw_parts(
        bm.bmBits as *const u8,
        stride * bm.bmHeight.unsigned_abs() as usize,
    );
    let wh = (rs.frame.width as u32, rs.frame.height as u32);
    let place = rtss_osd::place(at, wh, zoom)?;
    rs.rtss_alt = !rs.rtss_alt;
    let path = rtss_osd::write_plate(bgra, stride, wh, &place, rs.rtss_alt)?;
    rtss_osd::show(&rtss_osd::hypertext(&path, &place))
}

/// Takes the plate back out of RTSS's OSD slot (no-op when it is not there).
fn leave_rtss(rs: &mut RenderState) {
    if rs.rtss.submitted() {
        rtss_osd::release();
        rs.shown.clear();
    }
    rs.rtss = rtss_osd::Delivery::default();
}

fn defer_rtss(rs: &mut RenderState) {
    rtss_osd::release();
    rs.rtss.defer();
    rs.shown.clear();
}

unsafe fn tick() {
    if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
        return;
    }
    RENDER.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(rs) = borrow.as_mut() else { return };

        let input = settings();
        let has_white = input.targets.iter().any(|t| t.list == ListKind::White);
        let _span = crate::hitch_probe::Span::new(crate::hitch_probe::Src::Osd);

        // State 1 — Disabled: literally ZERO work, kill timer, hide window.
        if !input.config.enabled && !input.config.desktop_mode && !has_white {
            hide_window(rs);
            set_timer_rate(rs, 0);
            rtss_osd::finish_release();
            rs.sticky_monitor = None;
            return;
        }

        // Foreground app resolution (in-process, no IPC).
        let fg = crate::fps::foreground_info_now();

        // No double-plate: when the injected in-frame DLL overlay is actively
        // attached to the foreground game, hide the Win32 layered desktop OSD
        // immediately so the game keeps Windows 11 Independent Flip / VRR!
        if input.config.inject && crate::overlay_inject::is_attached_to(fg.pid) {
            hide_window(rs);
            set_timer_rate(rs, TICK_NORMAL_MS);
            return;
        }
        let resolved = resolve_osd(
            &input.config,
            &input.targets,
            fg.exe.as_deref(),
            fg.is_game,
        );

        let Some(cfg) = resolved else {
            hide_window(rs);
            set_timer_rate(rs, TICK_NORMAL_MS);
            return;
        };

        // Determine monitor bounds with stickiness for games/whitelisted apps.
        let whitelisted = fg.exe.as_deref().is_some_and(|e| {
            let norm = e.trim().to_lowercase();
            input
                .targets
                .iter()
                .any(|t| t.list == ListKind::White && t.name.eq_ignore_ascii_case(&norm))
        });
        let follow_fg = fg.is_game || whitelisted;
        let mon_rect = if follow_fg {
            if let Some(m) = foreground_monitor_rect() {
                rs.sticky_monitor = Some(m);
                m
            } else if let Some(prev) = rs.sticky_monitor {
                prev
            } else {
                // Wait for a valid foreground monitor instead of flashing on primary.
                hide_window(rs);
                set_timer_rate(rs, TICK_NORMAL_MS);
                return;
            }
        } else {
            rs.sticky_monitor = None;
            primary_work_rect()
        };

        // Actively rendering — tell `corepilot-sampler` we have a live consumer.
        set_active_consumer(true);

        // Gather metrics (only query GPU / FPS when those groups are active).
        let samples = HudSamples::read(&cfg, fg.is_game.then_some(fg.pid));

        // Keep 1 Hz cadence even during games to minimize DWM MPO / layered-window commits.
        set_timer_rate(rs, TICK_NORMAL_MS);

        // Hitch probe A/B phase: the readings above still run (they keep the sampler and NVML
        // awake as usual); only the plate's paint and window are off.
        if crate::hitch_probe::off(crate::hitch_probe::Src::Osd) {
            if rs.visible {
                let _ = ShowWindow(rs.hwnd, SW_HIDE);
                rs.visible = false;
                rs.shown.clear();
            }
            return;
        }

        // OLED 6-step shift every 45s while visible & enabled.
        if cfg.oled_shift && rs.oled_last_step.elapsed() >= OLED_SHIFT_INTERVAL {
            rs.oled_idx = (rs.oled_idx + 1) % OLED_OFFSETS.len();
            rs.oled_last_step = Instant::now();
        }

        // Compute DPI & scale.
        let dpi = {
            let d = GetDpiForWindow(rs.hwnd);
            if d == 0 { 96 } else { d }
        };
        let dpi_scale = dpi as f32 / 96.0;
        let mut block = OsdSharedBlock::default();
        fill_block(&mut block, &cfg, &input.theme_style, dpi_scale, &samples);

        // Build the frame from cached layouts (no D2D work).
        if !init_d2d(rs) {
            return;
        }
        let Some(dwrite) = rs.dwrite_factory.clone() else {
            return;
        };
        if !ensure_roles(rs, &dwrite, block.scale) {
            return;
        }
        let mut measure = Measure {
            dwrite: &dwrite,
            roles: &mut rs.roles,
        };
        hud::build(&block, fg.is_game, &mut measure, &mut rs.frame);
        let (plate_w, plate_h) = (rs.frame.width as i32, rs.frame.height as i32);

        let (px, py) = hud::place(
            &block,
            (mon_rect.right - mon_rect.left) as f32,
            (mon_rect.bottom - mon_rect.top) as f32,
            rs.frame.width,
            rs.frame.height,
        );
        let (ox, oy) = if cfg.oled_shift {
            let (dx, dy) = OLED_OFFSETS[rs.oled_idx];
            (
                (dx as f32 * dpi_scale).round() as i32,
                (dy as f32 * dpi_scale).round() as i32,
            )
        } else {
            (0, 0)
        };
        let (x, y) = (mon_rect.left + px as i32 + ox, mon_rect.top + py as i32 + oy);

        // Do not open a mapping for disabled, excluded or non-game foreground windows.
        if !input.config.rtss || !fg.is_game || rs.rtss.pid != fg.pid {
            leave_rtss(rs);
        }
        // The previous PID can have queued a release during leave_rtss above.
        // Drain it before claiming a new slot, even when switching in the same tick.
        let slot_available = rtss_osd::retry_release();
        if input.config.rtss && fg.is_game && slot_available && rs.rtss.probe(fg.pid) {
            if let Some(rtss) = rtss_osd::hooked(fg.pid) {
                use rtss_osd::Route;
                match rs.rtss.observe(rtss.osd_frame, rtss.frames, rtss.owns_slot) {
                    Route::Fallback => {
                        tracing::debug!("desktop_osd: RTSS did not consume the plate, retrying later");
                        defer_rtss(rs);
                    }
                    Route::Await if rs.rtss.confirmed => return,
                    Route::Await => {}
                    Route::Publish => {
                        let (rpx, rpy) = if rtss.res.0 > 0 && rtss.res.1 > 0 {
                            hud::place(
                                &block,
                                rtss.res.0 as f32,
                                rtss.res.1 as f32,
                                rs.frame.width,
                                rs.frame.height,
                            )
                        } else {
                            (px, py)
                        };
                        let at = (rpx as i32 + ox, rpy as i32 + oy);
                        if rs.rtss.confirmed
                            && !rs.visible
                            && rs.rtss.zoom == rtss.zoom
                            && rs.last_pos == at
                            && same_frame(&rs.frame, &rs.shown)
                        {
                            return;
                        }
                        // The user's RTSS settings do not decide: its OSD goes on in this game's profile
                        // and global visibility flag.
                        if !rs.rtss.submitted() && !rtss_osd::ensure_osd_on(&rtss.exe, rtss.api) {
                            tracing::warn!("desktop_osd: could not turn RTSS OSD on for pid {}", fg.pid);
                        }
                        let h_cap = if block.style == 0 {
                            rs.frame.height.round().max(0.0) as u32
                        } else {
                            0
                        };
                        let sent = push_rtss_static(rs, &dwrite, block.scale, at, rtss.zoom, h_cap)
                            .or_else(|| {
                                if render_frame(rs, &dwrite) {
                                    push_rtss(rs, at, rtss.zoom)
                                } else {
                                    None
                                }
                            });
                        if let Some(sent_frame) = sent {
                            rs.rtss.published(sent_frame, rtss.zoom);
                            // Keep the fallback drawn during startup. A write to shared
                            // memory alone is not evidence of an in-game frame.
                            if rs.rtss.confirmed {
                                if rs.visible {
                                    let _ = ShowWindow(rs.hwnd, SW_HIDE);
                                    rs.visible = false;
                                }
                                rs.last_pos = at;
                                std::mem::swap(&mut rs.frame, &mut rs.shown);
                                return;
                            }
                        } else if rs.rtss.write_failed() {
                            defer_rtss(rs);
                        } else if rs.rtss.confirmed && !rs.visible {
                            return; // one transient collision, previous plate still valid
                        } else if !rs.rtss.submitted() {
                            rtss_osd::release();
                        }
                    }
                }
            } else {
                // Missing server or app table. Do not blacklist this game.
                leave_rtss(rs);
            }
        }

        // Fast path: the frame on screen is identical — handle OLED shift / monitor
        // moves with a single SetWindowPos and 0 D2D work!
        if rs.visible && same_frame(&rs.frame, &rs.shown) {
            if rs.last_pos != (x, y) {
                // Pure position shift (e.g. 45 s OLED shift): keep z-order untouched
                // here and delegate topmost assertion to `ensure_topmost`'s backoff.
                if SetWindowPos(
                    rs.hwnd,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
                .is_ok()
                {
                    rs.last_pos = (x, y);
                }
            }
            ensure_topmost(rs);
            return;
        }

        if !render_frame(rs, &dwrite) {
            return;
        }

        // Present premultiplied alpha DIB via UpdateLayeredWindow (zero flicker).
        let pt_dst = POINT { x, y };
        let size = SIZE {
            cx: plate_w,
            cy: plate_h,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        if UpdateLayeredWindow(
            rs.hwnd,
            None,
            Some(&pt_dst),
            Some(&size),
            Some(rs.mem_dc),
            Some(&pt_src),
            windows::Win32::Foundation::COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
        .is_err()
        {
            // The next identical frame still needs to be presented. Keep the
            // last successful position, clear the content cache and retry.
            rs.shown.clear();
            return;
        }

        if !rs.visible {
            let _ = ShowWindow(rs.hwnd, SW_SHOWNOACTIVATE);
            rs.visible = true;
        }
        ensure_topmost(rs);
        rs.last_pos = (x, y);
        std::mem::swap(&mut rs.frame, &mut rs.shown);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            if wparam.0 == TICK_TIMER {
                tick();
            }
            LRESULT(0)
        }
        WM_APP_CONFIG => {
            RENDER.with(|cell| {
                if let Some(rs) = cell.borrow_mut().as_mut() {
                    rs.rtss.retry_now();
                }
            });
            tick();
            LRESULT(0)
        }
        WM_APP_QUIT => {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TICK_TIMER);
            RENDER.with(|cell| {
                cell.borrow_mut().take();
            });
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn run_thread() {
    let hinstance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
        .map(|h| windows::Win32::Foundation::HINSTANCE(h.0))
        .unwrap_or_default();
    let class_name = w!("CorePilotDesktopOsd");

    let mut wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance,
        lpszClassName: class_name,
        ..Default::default()
    };
    wc.hCursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
    let _ = RegisterClassW(&wc);

    let hwnd = match CreateWindowExW(
        WS_EX_LAYERED
            | WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_TRANSPARENT
            | WS_EX_NOACTIVATE,
        class_name,
        w!("CorePilot Desktop OSD"),
        WS_POPUP,
        0,
        0,
        16,
        16,
        None,
        None,
        Some(hinstance),
        None,
    ) {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!("desktop_osd: CreateWindowExW failed: {e}");
            return;
        }
    };

    OSD_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

    RENDER.with(|cell| {
        *cell.borrow_mut() = Some(RenderState::new(hwnd));
    });

    // Run once immediately so any persisted enabled/desktopMode starts right away
    // (or stays completely dormant with timer_ms == 0 when disabled).
    tick();

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{GdiFlush, GetObjectW, BITMAP};

    /// Renders the plate as the desktop OSD does (backdrop on, capsule ends, the user's scale)
    /// over a light and a dark backdrop, to the BMP named by `CP_PLATE_OUT` (default: temp dir).
    #[test]
    #[ignore = "writes an image for a look; run by hand"]
    fn render_plate_to_bmp() {
        unsafe {
            let mut rs = RenderState::new(HWND::default());
            assert!(init_d2d(&mut rs));
            let dwrite = rs.dwrite_factory.clone().expect("dwrite");
            let cfg = OsdConfig {
                opacity: 0.55,
                rounded: true,
                scale: 1.1,
                // The user's metric set (store, 2026-11-21).
                metrics: [
                    "fps", "fps.low1", "cpu.util", "cpu.temp", "gpu.util", "gpu.temp", "gpu.power",
                    "mem.util", "cpu.power", "cpu.freq", "gpu.coreClock", "net.up", "net.down",
                ]
                .map(String::from)
                .to_vec(),
                ..OsdConfig::default()
            };
            let samples = HudSamples::read(&cfg, None);
            let mut block = OsdSharedBlock::default();
            // The user's theme (store, 2026-11-22): accent `yellow_bar` #FEEF00.
            fill_block(&mut block, &cfg, "endfield", 1.75, &samples);
            // No game runs here: give the FPS group the widest values a game shows.
            (block.fps, block.low1_fps, block.frametime_ms) = (165.0, 128.0, 6.06);
            assert!(ensure_roles(&mut rs, &dwrite, block.scale));
            let mut measure = Measure {
                dwrite: &dwrite,
                roles: &mut rs.roles,
            };
            hud::build(&block, true, &mut measure, &mut rs.frame);
            assert!(render_frame(&mut rs, &dwrite));
            let _ = GdiFlush();

            let mut bm = BITMAP::default();
            let got = GetObjectW(
                HGDIOBJ(rs.dib.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut BITMAP as *mut c_void),
            );
            assert!(got > 0 && !bm.bmBits.is_null());
            let (w, h) = (rs.frame.width as usize, rs.frame.height as usize);
            let stride = bm.bmWidthBytes as usize;
            let src = std::slice::from_raw_parts(bm.bmBits as *const u8, stride * bm.bmHeight as usize);

            // Two bands: a bright game-like backdrop over a dark one, each `h` tall, 8 px apart.
            let (out_h, gap) = (2 * h + 8, 8);
            let back = |y: usize| -> [f32; 3] {
                if y < h { [196.0, 210.0, 170.0] } else { [40.0, 44.0, 52.0] }
            };
            let mut px = vec![0u8; w * out_h * 4];
            for y in 0..out_h {
                let band = if y < h { Some(y) } else if y >= h + gap { Some(y - h - gap) } else { None };
                for x in 0..w {
                    let bg = back(y);
                    let (b, g, r, a) = match band {
                        Some(py) => {
                            let p = &src[py * stride + x * 4..py * stride + x * 4 + 4];
                            (f32::from(p[0]), f32::from(p[1]), f32::from(p[2]), f32::from(p[3]) / 255.0)
                        }
                        None => (0.0, 0.0, 0.0, 0.0),
                    };
                    // Premultiplied over: out = src + bg × (1 − a).
                    let o = [b + bg[2] * (1.0 - a), g + bg[1] * (1.0 - a), r + bg[0] * (1.0 - a)];
                    let i = ((out_h - 1 - y) * w + x) * 4; // BMP rows run bottom-up
                    px[i..i + 3].copy_from_slice(&o.map(|v| v.round().clamp(0.0, 255.0) as u8));
                    px[i + 3] = 255;
                }
            }
            let mut file = Vec::with_capacity(54 + px.len());
            file.extend_from_slice(b"BM");
            file.extend_from_slice(&((54 + px.len()) as u32).to_le_bytes());
            file.extend_from_slice(&[0; 4]);
            file.extend_from_slice(&54u32.to_le_bytes());
            file.extend_from_slice(&40u32.to_le_bytes());
            file.extend_from_slice(&(w as i32).to_le_bytes());
            file.extend_from_slice(&(out_h as i32).to_le_bytes());
            file.extend_from_slice(&1u16.to_le_bytes());
            file.extend_from_slice(&32u16.to_le_bytes());
            file.extend_from_slice(&[0; 24]);
            file.extend_from_slice(&px);
            let out = std::env::var("CP_PLATE_OUT")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| std::env::temp_dir().join("cp-plate.bmp"));
            std::fs::write(&out, file).expect("write bmp");
            println!("plate {w}x{h} -> {}", out.display());
            // The exact image RTSS gets (straight alpha, no backdrop).
            let wh = (w as u32, h as u32);
            let place = crate::rtss_osd::place((0, 0), wh, 1).expect("place");
            let png = crate::rtss_osd::write_plate(src, stride, wh, &place, false).expect("png");
            println!("rtss plate -> {png}");
        }
    }

    #[test]
    fn static_atlas_bakes_and_composes_real_dwrite_frames() {
        unsafe {
            let mut rs = RenderState::new(HWND::default());
            assert!(init_d2d(&mut rs));
            let dwrite = rs.dwrite_factory.clone().expect("dwrite");
            // Skip `cleanup_stale_atlases`: in the shared rtss dir it would delete the running app's atlas.
            rs.rtss_atlas_gen = 1;

            let all_metrics: Vec<String> = hud::KEYS.iter().map(|k| (*k).to_owned()).collect();
            for (scale, zoom, rounded, vertical, anchor_val, opacity) in [
                (1.0f32, 1u32, true, false, corepilot_osd_ipc::anchor::TOP_CENTER, 0.0f32),
                (1.1f32, 3u32, true, false, corepilot_osd_ipc::anchor::TOP_CENTER, 0.55f32),
                (1.1f32, 3u32, false, false, corepilot_osd_ipc::anchor::TOP_LEFT, 0.0f32),
                (1.1f32, 3u32, false, true, corepilot_osd_ipc::anchor::TOP_RIGHT, 0.55f32),
                (2.0f32, 4u32, true, false, corepilot_osd_ipc::anchor::BOTTOM_RIGHT, 0.0f32),
            ] {
                let mut block = OsdSharedBlock::default();
                block.style = u32::from(vertical);
                block.rounded = u32::from(rounded);
                block.anchor = anchor_val;
                block.opacity = opacity;
                block.scale = scale;
                block.metric_mask = (1u32 << all_metrics.len()) - 1;
                block.color_rgba = 0xFFEE_00FF;
                (block.fps, block.low1_fps, block.low01_fps, block.frametime_ms) = (238.0, 78.0, 62.0, 4.2);
                (block.cpu_load, block.cpu_temp, block.cpu_power_w, block.cpu_clock_mhz) = (19.0, 60.0, 91.0, 5500.0);
                (block.gpu_load, block.gpu_temp, block.gpu_power_w, block.gpu_clock_mhz, block.gpu_mem_clock_mhz, block.gpu_fan_pct) =
                    (99.0, 67.0, 421.0, 2800.0, 1313.0, 45.0);
                (block.vram_used_mb, block.vram_total_mb, block.vram_used_bytes) = (8192, 24576, 8 << 30);
                (block.ram_used_mb, block.ram_total_mb, block.ram_used_bytes) = (16384, 65536, 16 << 30);
                (block.disk_pct, block.disk_read_bps, block.disk_write_bps) = (12.0, 1.5 * 1_048_576.0, 512.0 * 1024.0);
                (block.net_up_bps, block.net_down_bps) = (3072.0, 2048.0);

                assert!(ensure_roles(&mut rs, &dwrite, block.scale));
                {
                    let mut measure = Measure { dwrite: &dwrite, roles: &mut rs.roles };
                    hud::build(&block, true, &mut measure, &mut rs.frame);
                }
                let h_cap = if !vertical { rs.frame.height.round() as u32 } else { 0 };
                assert!(ensure_rtss_atlas(&mut rs, &dwrite, block.scale, zoom, h_cap));
                let atlas = rs.rtss_atlas.as_ref().expect("atlas cached");
                let text = atlas.compose(&rs.frame, (1137, 23)).expect("all 23 metrics compose");
                assert!(text.len() < 32_768, "len={} exceeds szOSDEx2", text.len());

                // Also verify unavailable sensors (dashes) + idle COREPILOT compose cleanly.
                let mut missing = block.clone();
                missing.cpu_temp = f32::NAN;
                missing.gpu_clock_mhz = f32::NAN;
                {
                    let mut measure = Measure { dwrite: &dwrite, roles: &mut rs.roles };
                    hud::build(&missing, true, &mut measure, &mut rs.frame);
                }
                assert!(rs.rtss_atlas.as_ref().unwrap().compose(&rs.frame, (100, 100)).is_some());

                missing.metric_mask = 0;
                {
                    let mut measure = Measure { dwrite: &dwrite, roles: &mut rs.roles };
                    hud::build(&missing, false, &mut measure, &mut rs.frame);
                }
                let h_cap_idle = if !vertical { rs.frame.height.round() as u32 } else { 0 };
                assert!(ensure_rtss_atlas(&mut rs, &dwrite, block.scale, zoom, h_cap_idle));
                assert!(rs.rtss_atlas.as_ref().unwrap().compose(&rs.frame, (100, 100)).is_some());
            }
            let path = std::path::PathBuf::from(rs.rtss_atlas.as_ref().unwrap().path());
            assert!(path.exists());
            drop(rs);
            assert!(!path.exists(), "Drop deletes temporary atlas PNG");
        }
    }
}
