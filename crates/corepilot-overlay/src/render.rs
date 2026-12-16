//! The ImGui render loop that draws the HUD strip into the game's frame.
//!
//! hudhook calls [`OsdRenderLoop::render`] once per presented frame on the
//! game's render thread. We:
//!   1. lazily open the shared-memory reader (and keep retrying if CorePilot
//!      isn't up yet),
//!   2. take a tear-free snapshot of the block,
//!   3. bail out (draw nothing) unless the block is valid, enabled, and either
//!      untargeted or targeted at our own PID,
//!   4. rebuild the strip with [`hud::build`] when the block's `seq` changed, and
//!      replay the cached [`HudFrame`] through the draw list of a single
//!      click-through, decoration-free, transparent window placed by [`hud::place`].
//!
//! The fonts are the two bundled HUD faces, baked into ImGui's atlas in
//! `initialize` and rebaked from `before_render` when `scale` drifts by more
//! than [`REBAKE_ABOVE`].
//!
//! Crash safety is paramount: a panic here would unwind across hudhook's FFI
//! boundary and take the game down. Every hook body therefore runs inside
//! [`std::panic::catch_unwind`] and never `unwrap`s on anything fallible.

use std::ffi::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

use corepilot_osd_ipc::hud::{self, HudCmd, HudFont, HudFrame, HudMeasure};
use corepilot_osd_ipc::{OsdShared, OsdSharedBlock};
use hudhook::RenderContext;
use imgui::{
    sys, Condition, Context, Font, FontAtlas, FontConfig, FontGlyphRanges, FontId, FontSource,
    FontStackToken, ImColor32, StyleVar, TextureId, Ui, WindowFlags,
};
use windows::Win32::System::Threading::GetCurrentProcessId;

// Keep the freshness clock in the injected DLL tiny and non-blocking. The
// overlay crate intentionally does not enable the larger SystemInformation
// Windows feature just for this one kernel32 call.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetTickCount64() -> u64;
}

const PUBLISH_STALE_AFTER_MS: u64 = 5_000;

/// Relative `scale` change above which the font atlas is rebuilt at the new sizes.
const REBAKE_ABOVE: f32 = 0.02;

/// Holds the lazily-opened shared-memory reader so the render loop can be
/// `Send + Sync` (required by hudhook's `Hooks::from_render_loop`).
///
/// [`OsdShared`] owns a raw pointer + handle and is therefore `!Send`/`!Sync` by
/// default. That is sound here because the reader is created and read **only**
/// from the single game render thread that hudhook drives — it never crosses
/// threads at runtime. We encapsulate that invariant in this newtype rather than
/// leaking an `unsafe impl` onto the whole render loop.
struct RenderThreadReader(Option<OsdShared>);

// SAFETY: the contained `OsdShared` is constructed and dereferenced exclusively
// on hudhook's render thread (see module docs). hudhook requires the render loop
// to be `Send + Sync` to move it onto that thread once; after that it is never
// shared. The block it points at is in shared memory that outlives the process.
unsafe impl Send for RenderThreadReader {}
unsafe impl Sync for RenderThreadReader {}

/// hudhook render loop for the CorePilot OSD. One instance is moved onto the
/// game's render thread at hook time.
pub struct OsdRenderLoop {
    /// Lazily-opened reader; `None` until CorePilot's shared block exists.
    reader: RenderThreadReader,
    /// Cached PID of the host process (cheap, never changes for our lifetime).
    self_pid: u32,
    /// Last seqlock value observed and when it changed. The publisher normally
    /// advances this every 333 ms; expiring it prevents stale metrics surviving
    /// a CorePilot crash while the mapping handle remains open in the game.
    last_seq: Option<u32>,
    last_seq_change_tick: u64,
    /// Cached snapshot from the last `seq` change. On unchanged frames (99%+
    /// at 240–500 FPS), `seq_now()` is checked (~1 ns) and the block's
    /// `read_volatile` copy is skipped entirely.
    last_block: Option<OsdSharedBlock>,
    /// The strip built for the block at `frame_seq`. Every publish bumps the
    /// seqlock value, so the same seq means the same strip: it is measured and
    /// rebuilt ~3×/s in place (`hud::build` keeps its capacity) and replayed on
    /// every other frame, for 0 heap allocations in `Present`.
    frame: HudFrame,
    frame_seq: Option<u32>,
    /// ImGui ascent of each role's font (indexed by `HudFont as usize`) when
    /// `frame` was built: turns a baseline into `add_text`'s top edge.
    frame_ascents: [f32; 4],
    /// The HUD fonts in ImGui's atlas; `None` until `initialize` ran.
    atlas: Option<HudAtlas>,
    /// `scale` of the last drawn block, which `before_render` bakes the atlas at.
    want_scale: f32,
    /// Tick of the last attempt to open the mapping while CorePilot is absent.
    last_open_try: u64,
}

impl OsdRenderLoop {
    /// Construct an un-opened render loop. No shared memory is touched yet — the
    /// reader is opened lazily on the first frame so injection never depends on
    /// CorePilot already running.
    pub fn new() -> Self {
        // SAFETY: GetCurrentProcessId has no preconditions and cannot fail.
        let self_pid = unsafe { GetCurrentProcessId() };
        Self {
            reader: RenderThreadReader(None),
            self_pid,
            last_seq: None,
            // Initialising this on construction gives a newly discovered block
            // a normal five-second grace period on its first observed sequence.
            last_seq_change_tick: tick_count_ms(),
            last_block: None,
            frame: HudFrame::default(),
            frame_seq: None,
            frame_ascents: [0.0; 4],
            atlas: None,
            want_scale: 1.0,
            last_open_try: 0,
        }
    }

    /// Ensure the shared-memory reader is open, retrying at most once per
    /// second until CorePilot creates the mapping. Returns `None` while absent.
    fn reader(&mut self) -> Option<&OsdShared> {
        if self.reader.0.is_none() {
            // `open()` fails (mapping absent) when CorePilot isn't running. Retry
            // once a second, not every frame (an OpenFileMappingW per frame).
            let now = tick_count_ms();
            if now.wrapping_sub(self.last_open_try) >= 1_000 || self.last_open_try == 0 {
                self.last_open_try = now.max(1);
                self.reader.0 = OsdShared::open().ok();
            }
        }
        self.reader.0.as_ref()
    }

    /// Decide whether this frame should draw, and return the snapshot if so.
    ///
    /// Gates, in order: a readable mapping, a valid+current block, a fresh
    /// publisher sequence, `enabled == 1`, and PID targeting (`target_pid == 0`
    /// means "any process", otherwise it must match ours). Returning `None` means
    /// "draw nothing this frame".
    fn snapshot_if_active(&mut self) -> Option<OsdSharedBlock> {
        let self_pid = self.self_pid;
        let cur_seq = {
            let reader = self.reader()?;
            reader.seq_now()
        };
        let block = if self.last_seq == Some(cur_seq) {
            if let Some(cached) = self.last_block {
                cached
            } else {
                let b = self.reader.0.as_ref()?.read();
                self.last_block = Some(b);
                b
            }
        } else if cur_seq & 1 != 0 {
            // Writer is mid-update right this microsecond; reuse the last clean
            // block if we already have one instead of spinning on the render thread.
            if let Some(cached) = self.last_block {
                cached
            } else {
                let b = self.reader.0.as_ref()?.read();
                self.last_block = Some(b);
                b
            }
        } else {
            let b = self.reader.0.as_ref()?.read();
            self.last_block = Some(b);
            b
        };
        let now = tick_count_ms();
        if !self.sequence_is_fresh(block.seq, now) || !block.is_valid() || block.enabled == 0 {
            return None;
        }
        if block.target_pid != 0 && block.target_pid != self_pid {
            return None;
        }
        Some(block)
    }

    /// Track publisher progress without waiting on the mapping or spinning in
    /// the render path. A stuck sequence means CorePilot died mid-update (or
    /// stopped publishing), so treating it as disabled avoids frozen numbers.
    fn sequence_is_fresh(&mut self, seq: u32, now: u64) -> bool {
        if self.last_seq != Some(seq) {
            self.last_seq = Some(seq);
            self.last_seq_change_tick = now;
            return true;
        }
        now.saturating_sub(self.last_seq_change_tick) <= PUBLISH_STALE_AFTER_MS
    }
}

#[inline]
fn tick_count_ms() -> u64 {
    // SAFETY: GetTickCount64 is a leaf kernel32 API with no pointer or handle
    // arguments; it cannot block on game-owned state and is safe per frame.
    unsafe { GetTickCount64() }
}

impl Default for OsdRenderLoop {
    fn default() -> Self {
        Self::new()
    }
}

impl hudhook::ImguiRenderLoop for OsdRenderLoop {
    fn initialize<'a>(&'a mut self, ctx: &mut Context, _render_context: &'a mut dyn RenderContext) {
        // Same guard as `render`: nothing may unwind into hudhook's FFI frames.
        // hudhook builds and uploads the atlas right after this returns.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let scale = self
                .reader()
                .map(OsdShared::read)
                .filter(OsdSharedBlock::is_valid)
                .map_or(1.0, |block| hud_scale(&block));
            self.atlas = Some(HudAtlas::new(ctx.fonts(), scale));
            self.want_scale = scale;
            self.frame_seq = None;
        }));
    }

    fn before_render<'a>(
        &'a mut self,
        ctx: &mut Context,
        render_context: &'a mut dyn RenderContext,
    ) {
        let want = self.want_scale;
        let Some(atlas) = self.atlas.as_mut().filter(|atlas| atlas.stale_for(want)) else {
            return;
        };
        let _ = catch_unwind(AssertUnwindSafe(|| {
            atlas.rebake(ctx.fonts(), render_context, want)
        }));
        // The fonts changed: the strip is measured again on the next frame.
        self.frame_seq = None;
    }

    fn render(&mut self, ui: &mut Ui) {
        // Catch any panic so it can never unwind into hudhook's C/FFI frames and
        // crash the host game. `AssertUnwindSafe` is justified: on a caught panic
        // we draw nothing and drop nothing observable — the worst case is a
        // skipped frame of OSD, and the next frame retries cleanly.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let Some(block) = self.snapshot_if_active() else {
                return;
            };
            let Some(atlas) = &self.atlas else {
                return;
            };
            if self.frame_seq != Some(block.seq) {
                if !rebuild(
                    ui.fonts(),
                    &atlas.fonts,
                    &block,
                    &mut self.frame,
                    &mut self.frame_ascents,
                ) {
                    return;
                }
                self.frame_seq = Some(block.seq);
            }
            self.want_scale = hud_scale(&block);
            draw(
                ui,
                &block,
                &self.frame,
                &atlas.fonts.ids,
                &self.frame_ascents,
            );
        }));
    }
}

/// The block's `scale` as `hud` uses it: finite and positive, else 1.
fn hud_scale(block: &OsdSharedBlock) -> f32 {
    if block.scale.is_finite() && block.scale > 0.0 {
        block.scale
    } else {
        1.0
    }
}

/// Vertical metrics of a HUD face per em, read from the file itself.
struct Face {
    /// hhea ascender − descender. ImGui sizes a font by this height
    /// (`stbtt_ScaleForPixelHeight`); `HudFont::px` and DirectWrite size the em.
    line: f32,
    /// OS/2 `sCapHeight`: baseline to cap top, what `HudMeasure::ascent` reports.
    cap: f32,
}

const fn face(ttf: &[u8]) -> Face {
    let upm = be16(ttf, table(ttf, *b"head") + 18) as f32;
    let hhea = table(ttf, *b"hhea");
    let os2 = table(ttf, *b"OS/2");
    assert!(
        be16(ttf, os2) >= 2,
        "OS/2 tables before version 2 have no sCapHeight"
    );
    let ascender = be16(ttf, hhea + 4) as i16 as f32;
    let descender = be16(ttf, hhea + 6) as i16 as f32;
    Face {
        line: (ascender - descender) / upm,
        cap: be16(ttf, os2 + 88) as i16 as f32 / upm,
    }
}

// Both bundled faces parse, so `face` cannot panic at run time.
const _: [Face; 2] = [face(hud::FONT_SEMIBOLD), face(hud::FONT_BOLD)];

/// Offset of table `tag` in an sfnt file.
const fn table(ttf: &[u8], tag: [u8; 4]) -> usize {
    let mut i = 0;
    while i < be16(ttf, 4) as usize {
        let rec = 12 + 16 * i;
        if ttf[rec] == tag[0]
            && ttf[rec + 1] == tag[1]
            && ttf[rec + 2] == tag[2]
            && ttf[rec + 3] == tag[3]
        {
            return u32::from_be_bytes([ttf[rec + 8], ttf[rec + 9], ttf[rec + 10], ttf[rec + 11]])
                as usize;
        }
        i += 1;
    }
    panic!("a HUD face lacks a required table");
}

const fn be16(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

/// The four role fonts of one atlas build.
struct HudFonts {
    /// Indexed by `HudFont as usize`.
    ids: [FontId; 4],
    /// Cap height of each role in px.
    caps: [f32; 4],
    /// `scale` they were baked at.
    scale: f32,
}

/// Replaces everything in `atlas` with the four roles at `scale`; the caller builds it.
fn bake(atlas: &mut FontAtlas, scale: f32) -> HudFonts {
    atlas.clear();
    let ids = HudFont::ALL.map(|font| {
        atlas.add_font(&[FontSource::TtfData {
            data: font.bytes(),
            size_pixels: face(font.bytes()).line * font.px(scale),
            config: Some(FontConfig {
                oversample_h: 2,
                oversample_v: 1,
                pixel_snap_h: true,
                // Basic Latin + Latin-1 Supplement.
                glyph_ranges: FontGlyphRanges::default(),
                ..FontConfig::default()
            }),
        }])
    });
    let caps = HudFont::ALL.map(|font| face(font.bytes()).cap * font.px(scale));
    HudFonts { ids, caps, scale }
}

/// The HUD fonts plus every texture they were uploaded to.
struct HudAtlas {
    fonts: HudFonts,
    /// Size and id of each atlas texture made so far. hudhook can overwrite a
    /// texture of the same size but never frees one, so they are reused by size.
    textures: Vec<([u32; 2], TextureId)>,
    /// Set by a failed rebake: the atlas stays at `fonts.scale` from then on.
    frozen: bool,
}

// SAFETY: like `RenderThreadReader`, a `HudAtlas` is created and used only on
// hudhook's render thread. Its `FontId`s are raw pointers that we never
// dereference: imgui-rs only compares them with the fonts of the atlas.
unsafe impl Send for HudAtlas {}
unsafe impl Sync for HudAtlas {}

impl HudAtlas {
    fn new(atlas: &mut FontAtlas, scale: f32) -> Self {
        Self {
            fonts: bake(atlas, scale),
            textures: Vec::new(),
            frozen: false,
        }
    }

    fn stale_for(&self, scale: f32) -> bool {
        !self.frozen && (scale / self.fonts.scale - 1.0).abs() > REBAKE_ABOVE
    }

    /// Rebuilds the atlas at `scale` and uploads it. A failed upload restores the
    /// previous fonts and texture and freezes the atlas.
    fn rebake(&mut self, atlas: &mut FontAtlas, gpu: &mut dyn RenderContext, scale: f32) {
        // First, so that a panic below cannot turn into a retry on every frame.
        self.frozen = true;
        let (old_scale, old_id) = (self.fonts.scale, atlas.tex_id);
        let old = atlas.build_rgba32_texture();
        let old_size = [old.width, old.height];
        if !self.textures.iter().any(|&(_, id)| id == old_id) {
            self.textures.push((old_size, old_id));
        }
        self.fonts = bake(atlas, scale);
        let tex = atlas.build_rgba32_texture();
        let size = [tex.width, tex.height];
        let reuse = self
            .textures
            .iter()
            .find(|&&(s, _)| s == size)
            .map(|&(_, id)| id);
        let uploaded = match reuse {
            Some(id) => gpu
                .replace_texture(id, tex.data, tex.width, tex.height)
                .map(|()| id),
            None => gpu
                .load_texture(tex.data, tex.width, tex.height)
                .inspect(|&id| self.textures.push((size, id))),
        };
        match uploaded {
            Ok(id) => {
                atlas.tex_id = id;
                self.frozen = false;
            }
            Err(e) => {
                tracing::warn!(
                    "CorePilot overlay: HUD font atlas upload at scale {scale} failed: {e:?}"
                );
                self.fonts = bake(atlas, old_scale);
                atlas.build_rgba32_texture();
                atlas.tex_id = old_id;
            }
        }
    }
}

/// `HudMeasure` over the atlas fonts, at the size they were baked at.
struct AtlasMeasure<'a> {
    fonts: [&'a Font; 4],
    caps: [f32; 4],
}

impl HudMeasure for AtlasMeasure<'_> {
    fn width(&mut self, font: HudFont, _scale: f32, text: &str) -> f32 {
        let font = self.fonts[font as usize];
        let mut size = sys::ImVec2 { x: 0.0, y: 0.0 };
        let begin: *const c_char = text.as_ptr().cast();
        // SAFETY: `font` is a live font of the built atlas and `begin..end` is
        // `text`. `ImFont::CalcTextSizeA` is a const method: it only reads the font.
        unsafe {
            sys::ImFont_CalcTextSizeA(
                &mut size,
                ptr::from_ref(font).cast_mut().cast(),
                font.font_size,
                f32::MAX,
                0.0,
                begin,
                begin.add(text.len()),
                ptr::null_mut(),
            );
        }
        size.x
    }

    fn ascent(&mut self, font: HudFont, _scale: f32) -> f32 {
        self.caps[font as usize]
    }
}

/// Measures and builds the strip for `block` into `frame`, and records each role's
/// ImGui ascent. `false` (nothing built) when a font is missing from the atlas.
fn rebuild(
    atlas: &FontAtlas,
    fonts: &HudFonts,
    block: &OsdSharedBlock,
    frame: &mut HudFrame,
    ascents: &mut [f32; 4],
) -> bool {
    let [Some(label), Some(value), Some(unit), Some(hero)] = fonts.ids.map(|id| atlas.get_font(id))
    else {
        return false;
    };
    let faces = [label, value, unit, hero];
    let mut measure = AtlasMeasure {
        fonts: faces,
        caps: fonts.caps,
    };
    hud::build(block, true, &mut measure, frame);
    *ascents = faces.map(|font| font.ascent);
    true
}

/// `0xRRGGBBAA` to ImGui's `IM_COL32` (red in the low byte).
fn colour(rgba: u32) -> ImColor32 {
    ImColor32::from_bits(rgba.swap_bytes())
}

/// Replays `frame` at the place `hud::place` gives it on this display.
fn draw(ui: &Ui, block: &OsdSharedBlock, frame: &HudFrame, ids: &[FontId; 4], ascents: &[f32; 4]) {
    let [display_w, display_h] = ui.io().display_size;
    let (ox, oy) = hud::place(block, display_w, display_h, frame.width, frame.height);

    // Click-through, no chrome, no background. Padding and border 0 keep the
    // draw list's clip rect equal to the window, which is exactly the strip.
    let flags = WindowFlags::NO_DECORATION
        | WindowFlags::NO_INPUTS
        | WindowFlags::NO_BACKGROUND
        | WindowFlags::NO_NAV
        | WindowFlags::NO_MOVE
        | WindowFlags::ALWAYS_AUTO_RESIZE;
    let _padding = ui.push_style_var(StyleVar::WindowPadding([0.0, 0.0]));
    let _border = ui.push_style_var(StyleVar::WindowBorderSize(0.0));

    ui.window("##corepilot_osd")
        .flags(flags)
        .position([ox, oy], Condition::Always)
        .size([frame.width, frame.height], Condition::Always)
        .build(|| {
            let list = ui.get_window_draw_list();
            let mut pushed: Option<(HudFont, FontStackToken<'_>)> = None;
            for cmd in &frame.cmds {
                match *cmd {
                    HudCmd::Rect { x, y, w, h, rgba } => list
                        .add_rect([ox + x, oy + y], [ox + x + w, oy + y + h], colour(rgba))
                        .filled(true)
                        .build(),
                    HudCmd::Capsule { x, y, w, h, rgba } => list
                        .add_rect([ox + x, oy + y], [ox + x + w, oy + y + h], colour(rgba))
                        .filled(true)
                        .rounding(h / 2.0)
                        .build(),
                    HudCmd::Line {
                        x0,
                        y0,
                        x1,
                        y1,
                        width,
                        rgba,
                    } => list
                        .add_line([ox + x0, oy + y0], [ox + x1, oy + y1], colour(rgba))
                        .thickness(width)
                        .build(),
                    HudCmd::Tri { a, b, c, rgba } => list
                        .add_triangle(
                            [ox + a[0], oy + a[1]],
                            [ox + b[0], oy + b[1]],
                            [ox + c[0], oy + c[1]],
                            colour(rgba),
                        )
                        .filled(true)
                        .build(),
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
                        let role = font as usize;
                        if pushed.as_ref().map(|&(f, _)| f) != Some(font) {
                            // Pop before pushing: the token pops the top of the stack.
                            drop(pushed.take());
                            pushed = Some((font, ui.push_font(ids[role])));
                        }
                        list.add_text([ox + x, oy + baseline - ascents[role]], colour(rgba), text);
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, PoisonError};

    use hudhook::windows::core::{Error, HRESULT};
    use imgui::DrawCmd;

    use super::*;

    /// imgui-rs allows one live context per process: the tests that need one take turns.
    static IMGUI: Mutex<()> = Mutex::new(());

    fn imgui() -> Context {
        let mut ctx = Context::create();
        ctx.set_ini_filename(None);
        ctx
    }

    /// Every metric shown and available.
    fn full_block() -> OsdSharedBlock {
        let mut b = OsdSharedBlock::default();
        b.enabled = 1;
        b.scale = 1.0;
        b.metric_mask = (1 << hud::KEYS.len()) - 1;
        b.fps = 144.0;
        b.low1_fps = 120.0;
        b.low01_fps = 98.0;
        b.frametime_ms = 6.9;
        b.cpu_load = 11.0;
        b.cpu_temp = 22.0;
        b.cpu_power_w = 33.0;
        b.cpu_clock_mhz = 4440.0;
        b.gpu_load = 12.0;
        b.gpu_temp = 44.0;
        b.gpu_power_w = 320.0;
        b.gpu_clock_mhz = 2730.0;
        b.gpu_mem_clock_mhz = 10_500.0;
        b.gpu_fan_pct = 45.0;
        b.vram_used_mb = 6144;
        b.vram_total_mb = 24_576;
        b.vram_used_bytes = 6 << 30;
        b.ram_used_mb = 8192;
        b.ram_total_mb = 32_768;
        b.ram_used_bytes = 8 << 30;
        b.disk_pct = 3.0;
        b.disk_read_bps = 2048.0;
        b.disk_write_bps = 4096.0;
        b.net_up_bps = 1024.0;
        b.net_down_bps = 8192.0;
        b
    }

    /// Counts uploads. Texture 0 is the one hudhook makes at start-up; loads count up from 1.
    #[derive(Default)]
    struct Gpu {
        loads: usize,
        replaces: usize,
        fail: bool,
    }

    impl RenderContext for Gpu {
        fn load_texture(&mut self, _: &[u8], _: u32, _: u32) -> Result<TextureId, Error> {
            if self.fail {
                return Err(Error::from_hresult(HRESULT(-1)));
            }
            self.loads += 1;
            Ok(TextureId::from(self.loads))
        }

        fn replace_texture(&mut self, _: TextureId, _: &[u8], _: u32, _: u32) -> Result<(), Error> {
            if self.fail {
                return Err(Error::from_hresult(HRESULT(-1)));
            }
            self.replaces += 1;
            Ok(())
        }
    }

    #[test]
    fn sequence_expires_after_publisher_stops() {
        let mut loop_state = OsdRenderLoop::new();
        assert!(loop_state.sequence_is_fresh(8, 100));
        assert!(loop_state.sequence_is_fresh(8, 5_100));
        assert!(!loop_state.sequence_is_fresh(8, 5_101));
        // Any publisher progress gives the overlay another grace period.
        assert!(loop_state.sequence_is_fresh(10, 5_101));
    }

    #[test]
    fn sequence_freshness_handles_tick_wrap_safely() {
        let mut loop_state = OsdRenderLoop::new();
        assert!(loop_state.sequence_is_fresh(3, u64::MAX));
        assert!(loop_state.sequence_is_fresh(3, 0));
    }

    #[test]
    fn faces_report_the_bundled_metrics() {
        // Rajdhani: upm 1000, hhea 930 / −346, sCapHeight 643 (both weights).
        for ttf in [hud::FONT_SEMIBOLD, hud::FONT_BOLD] {
            let f = face(ttf);
            assert!((f.line - 1.276).abs() < 1e-6, "line {}", f.line);
            assert!((f.cap - 0.643).abs() < 1e-6, "cap {}", f.cap);
        }
    }

    #[test]
    fn colour_puts_red_in_the_low_byte() {
        let c = colour(0x1122_3344);
        assert_eq!((c.r, c.g, c.b, c.a), (0x11, 0x22, 0x33, 0x44));
    }

    #[test]
    fn atlas_fonts_measure_and_draw_the_strip() {
        let _turn = IMGUI.lock().unwrap_or_else(PoisonError::into_inner);
        let mut ctx = imgui();
        let fonts = bake(ctx.fonts(), 1.0);
        ctx.fonts().build_rgba32_texture();
        let block = full_block();
        let mut frame = HudFrame::default();
        let mut ascents = [0.0; 4];
        {
            let atlas: &FontAtlas = ctx.fonts();
            assert!(rebuild(atlas, &fonts, &block, &mut frame, &mut ascents));
            for role in HudFont::ALL {
                let font = atlas.get_font(fonts.ids[role as usize]).expect("baked");
                let em = role.px(1.0);
                // The em is the role's px: the ascender (0.93 em) lands where stb_truetype puts it.
                assert!((font.font_size - em * 1.276).abs() < 1e-3, "{role:?}");
                assert_eq!(font.ascent, (0.93 * em + 1.0).floor(), "{role:?}");
            }
            for cmd in &frame.cmds {
                let HudCmd::Text {
                    font, start, len, ..
                } = *cmd
                else {
                    continue;
                };
                let start = usize::from(start);
                let text = &frame.text[start..start + usize::from(len)];
                let face = atlas.get_font(fonts.ids[font as usize]).expect("baked");
                for c in text.chars() {
                    let c = sys::ImWchar::try_from(u32::from(c)).expect("BMP character");
                    // SAFETY: `face` is a live font of the built atlas; the lookup only reads it.
                    let glyph = unsafe {
                        sys::ImFont_FindGlyphNoFallback(ptr::from_ref(face).cast_mut().cast(), c)
                    };
                    assert!(!glyph.is_null(), "{text:?} needs a glyph outside the atlas");
                }
            }
        }
        assert!(frame.width > 0.0 && frame.height > 0.0);

        ctx.io_mut().display_size = [1920.0, 1080.0];
        let (ox, oy) = hud::place(&block, 1920.0, 1080.0, frame.width, frame.height);
        let mut clips = Vec::new();
        for _ in 0..2 {
            draw(ctx.frame(), &block, &frame, &fonts.ids, &ascents);
            clips = ctx
                .render()
                .draw_lists()
                .flat_map(|list| list.commands())
                .filter_map(|cmd| match cmd {
                    DrawCmd::Elements { cmd_params, .. } => Some(cmd_params.clip_rect),
                    _ => None,
                })
                .collect();
        }
        assert!(!clips.is_empty());
        assert!(
            clips
                .iter()
                .all(|&clip| clip == [ox, oy, ox + frame.width, oy + frame.height]),
            "{clips:?}"
        );
    }

    #[test]
    fn rebake_reuses_textures_by_size_and_reverts_a_failed_upload() {
        let _turn = IMGUI.lock().unwrap_or_else(PoisonError::into_inner);
        let mut ctx = imgui();
        let mut atlas = HudAtlas::new(ctx.fonts(), 1.0);
        ctx.fonts().build_rgba32_texture();
        ctx.fonts().tex_id = TextureId::from(0);
        let mut gpu = Gpu::default();

        assert!(!atlas.stale_for(1.019) && atlas.stale_for(1.021) && atlas.stale_for(0.979));
        // At 3× the atlas outgrows the start-up texture: a new one.
        atlas.rebake(ctx.fonts(), &mut gpu, 3.0);
        assert_eq!(
            (gpu.loads, gpu.replaces, ctx.fonts().tex_id),
            (1, 0, TextureId::from(1))
        );
        // Back at 1× the start-up texture fits again and is overwritten.
        atlas.rebake(ctx.fonts(), &mut gpu, 1.0);
        assert_eq!(
            (gpu.loads, gpu.replaces, ctx.fonts().tex_id),
            (1, 1, TextureId::from(0))
        );
        // A failed upload restores 1× and its texture, and stops further attempts.
        gpu.fail = true;
        atlas.rebake(ctx.fonts(), &mut gpu, 3.0);
        assert_eq!(
            (atlas.fonts.scale, ctx.fonts().tex_id),
            (1.0, TextureId::from(0))
        );
        let label = ctx.fonts().get_font(atlas.fonts.ids[0]).expect("restored");
        assert!((label.font_size - HudFont::Label.px(1.0) * 1.276).abs() < 1e-3);
        assert!(!atlas.stale_for(3.0));
    }
}
