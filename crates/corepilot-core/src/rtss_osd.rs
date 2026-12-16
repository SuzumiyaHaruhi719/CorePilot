//! Hands the finished desktop OSD plate to a running RivaTuner Statistics Server (RTSS), which
//! draws it inside the game's own frame. No window then sits over the game, so the game keeps
//! independent flip on a monitor without overlay planes (see `desktop_osd::TICK_NORMAL_MS`).
//!
//! Only an RTSS the user installed is used, through its published shared-memory interface
//! (`RTSS\SDK\Include\RTSSSharedMemory.h`). One OSD slot is owned by "CorePilot"; normally its
//! text loads a static white-alpha glyph/shape atlas PNG once (`<LI=..>`) and draws each element
//! with color (`<C=..>`) and sticky-layer positioning (`<P0><M=..><L254/255>`). When RTSS lacks
//! `szOSDEx2` or an atlas sprite is unavailable, it falls back to alternating whole-plate PNGs.
//! The game's own RTSS profile gets its OSD switched on through the SDK's profile interface, so
//! the user's RTSS settings do not decide. RTSS is never bundled or patched (its EULA forbids both).

use std::collections::HashMap;
use std::ffi::CString;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use corepilot_osd_ipc::hud::{self, HudCmd, HudFont, HudFrame, ShapeMetrics};
use parking_lot::Mutex;
use windows::core::{s, w, BOOL, HSTRING, PCSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery, FILE_MAP_ALL_ACCESS,
    MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY,
};

const OWNER: &[u8] = b"CorePilot";
/// `'RTSS'`, the C multi-character constant the header compares against.
const SIGNATURE: u32 = u32::from_be_bytes(*b"RTSS");
/// v2.14 is the first layout with the `dwBusy` writer lock.
const MIN_VERSION: u32 = 0x0002_000E;

// Byte offsets in the v2 header and its entries (RTSSSharedMemory.h).
const H_VERSION: usize = 4;
const H_APP_ENTRY_SIZE: usize = 8;
const H_APP_ARR_OFFSET: usize = 12;
const H_APP_ARR_SIZE: usize = 16;
const H_OSD_ENTRY_SIZE: usize = 20;
const H_OSD_ARR_OFFSET: usize = 24;
const H_OSD_ARR_SIZE: usize = 28;
const H_OSD_FRAME: usize = 32;
const H_BUSY: usize = 36;
const OSD_OWNER: usize = 256;
const OSD_OWNER_LEN: usize = 256;
const OSD_TEXT_EX: usize = 512;
const OSD_TEXT_EX_LEN: usize = 4096;
/// `szOSDEx2[32768]` in `RTSS_SHARED_MEMORY_OSD_ENTRY` (v2.20+): follows `szOSD` (256),
/// `szOSDOwner` (256), `szOSDEx` (4096), and `buffer` (262144).
const OSD_TEXT_EX2: usize = OSD_TEXT_EX + OSD_TEXT_EX_LEN + 262_144;
const OSD_TEXT_EX2_LEN: usize = 32_768;
/// `szName[MAX_PATH]`, the app's exe path (ANSI), after `dwProcessID`.
const APP_NAME: usize = 4;
const APP_NAME_LEN: usize = 260;
/// `dwFlags` follows `dwProcessID` and `szName[MAX_PATH]`.
const APP_FLAGS: usize = APP_NAME + APP_NAME_LEN;
/// `dwFrames`, frames counted in RTSS's current averaging window.
const APP_FRAMES: usize = APP_FLAGS + 3 * 4;
/// `dwOSDPixel`, the per-app OSD zoom.
const APP_OSD_PIXEL: usize = APP_FLAGS + 15 * 4;
/// `dwOSDFrame`, updated by RTSS inside `PrepareBatches` whenever it renders OSD for the app.
const APP_OSD_FRAME: usize = APP_FLAGS + 17 * 4;
/// `dwResolutionX` / `dwResolutionY` in `RTSS_SHARED_MEMORY_APP_ENTRY` (v2.20+).
const APP_RES_X: usize = 9224;
const APP_RES_Y: usize = 9228;
const MIN_RES_VERSION: u32 = 0x0002_0014;
const APP_API_MASK: u32 = 0xFFFF;
/// `APPFLAG_D3D10`: what RTSS reports for an app whose swap chain it never saw being made.
const APPFLAG_D3D10: u32 = 6;/// Global OSD visibility bit in `RTSSHooks64.dll` (`RTSSHOOKSFLAG_OSD_VISIBLE`).
const RTSSHOOKSFLAG_OSD_VISIBLE: u32 = 1;
/// RTSS packs `<LI>` + font glyphs into a square atlas (`TextureSize`, default 1024), starting at
/// 256 and doubling (`256 -> 512 -> 1024`) only when `png_height + glyphs_height > atlas_size`.
const ATLAS_MIN: u32 = 256;
const ATLAS_MID: u32 = 512;
const ATLAS_MAX: u32 = 1024;
/// One transparent gutter row between stacked tiles to avoid bilinear bleed across strips.
const TILE_GUTTER: u32 = 1;
/// Dedicated RTSS sticky layer IDs (`0..=255`, highest slots to stay clear of OverlayEditor's
/// `0..N` layers). Alternating `254` / `255` prevents RTSS `MeasureOSD` from doing an O(N²)
/// forward layer-merge scan across ~100–250 sprites while keeping every sprite anchored to `(0, 0)`
/// plus signed zoomed margins (`<P0><M=x,y,0,0><L254/255>`), ignoring `PositionX`/`PositionY`.
const LAYER_IDS: [u8; 2] = [254, 255];

/// The mapped RTSS block; unmapped on drop.
struct Shm {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    block: Block,
}

impl Shm {
    unsafe fn open() -> Option<Self> {
        let handle = OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, w!("RTSSSharedMemoryV2")).ok()?;
        let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, 0);
        if view.Value.is_null() {
            let _ = CloseHandle(handle);
            return None;
        }
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        let got = VirtualQuery(Some(view.Value), &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>());
        let len = if got == 0 { 0 } else { mbi.RegionSize };
        let block = Block { base: view.Value.cast(), len };
        let shm = Self { handle, view, block };
        shm.block.valid().then_some(shm)
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}

/// `len` bytes of an RTSS v2 block at `base` (the mapping, or a buffer in tests).
struct Block {
    base: *mut u8,
    len: usize,
}

struct Writer<'a>(&'a AtomicU32);

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        self.0.fetch_and(!1, Ordering::Release);
    }
}

impl Block {
    unsafe fn try_writer(&self) -> Option<Writer<'_>> {
        let busy = self.atomic(H_BUSY);
        (busy.fetch_or(1, Ordering::AcqRel) & 1 == 0).then(|| Writer(busy))
    }

    unsafe fn valid(&self) -> bool {
        self.len >= H_BUSY + 4 && self.u32(0) == SIGNATURE && self.u32(H_VERSION) >= MIN_VERSION
    }

    fn base(&self) -> *mut u8 {
        self.base
    }

    /// `at` is a fixed header offset (checked by `valid`) or inside an entry from `entries`.
    unsafe fn u32(&self, at: usize) -> u32 {
        self.base().add(at).cast::<u32>().read_volatile()
    }

    unsafe fn atomic(&self, at: usize) -> &AtomicU32 {
        &*self.base().add(at).cast::<AtomicU32>()
    }

    /// Entries of the array the header describes at (`size_at`, `off_at`, `count_at`), those of at
    /// least `min_size` bytes that lie inside the view, from index `first`.
    unsafe fn entries(
        &self,
        size_at: usize,
        off_at: usize,
        count_at: usize,
        min_size: usize,
        first: usize,
    ) -> impl Iterator<Item = *mut u8> + '_ {
        let (size, off, n) = (
            self.u32(size_at) as usize,
            self.u32(off_at) as usize,
            self.u32(count_at) as usize,
        );
        let count = if size >= min_size && off >= H_BUSY + 4 && (off | size) & 3 == 0 {
            n.min(self.len.saturating_sub(off) / size)
        } else {
            0
        };
        (first..count).map(move |i| self.base().add(off + i * size))
    }

    unsafe fn osd_slots(&self) -> impl Iterator<Item = *mut u8> + '_ {
        // Slot 0 belongs to the primary client (Afterburner); third parties start at 1.
        self.entries(H_OSD_ENTRY_SIZE, H_OSD_ARR_OFFSET, H_OSD_ARR_SIZE, OSD_TEXT_EX + OSD_TEXT_EX_LEN, 1)
    }

    unsafe fn owns_slot(&self) -> bool {
        self.osd_slots().any(|p| {
            cstr(std::slice::from_raw_parts(p.add(OSD_OWNER), OSD_OWNER_LEN)) == OWNER
        })
    }

    /// Our slot, claiming the first free one while holding the writer lock.
    unsafe fn slot(&self) -> Option<*mut u8> {
        let owner = |p: *mut u8| std::slice::from_raw_parts(p.add(OSD_OWNER), OSD_OWNER_LEN);
        if let Some(p) = self.osd_slots().find(|&p| cstr(owner(p)) == OWNER) {
            return Some(p);
        }
        let p = self.osd_slots().find(|&p| owner(p)[0] == 0)?;
        std::ptr::copy_nonoverlapping(OWNER.as_ptr(), p.add(OSD_OWNER), OWNER.len());
        *p.add(OSD_OWNER + OWNER.len()) = 0;
        Some(p)
    }

    unsafe fn app(&self, pid: u32) -> Option<Hooked> {
        let entry_size = self.u32(H_APP_ENTRY_SIZE) as usize;
        let ver = self.u32(H_VERSION);
        let app = self
            .entries(H_APP_ENTRY_SIZE, H_APP_ARR_OFFSET, H_APP_ARR_SIZE, APP_OSD_FRAME + 4, 0)
            .find(|&p| p.cast::<u32>().read_volatile() == pid)?;
        let u32_at = |at: usize| app.add(at).cast::<u32>().read_volatile();
        (u32_at(APP_FLAGS) & APP_API_MASK != 0).then(|| {
            let path = cstr(std::slice::from_raw_parts(app.add(APP_NAME), APP_NAME_LEN));
            let exe = path.rsplit(|&b| b == b'\\').next().unwrap_or(path).to_vec();
            let res = if ver >= MIN_RES_VERSION && entry_size >= APP_RES_Y + 4 {
                (u32_at(APP_RES_X), u32_at(APP_RES_Y))
            } else {
                (0, 0)
            };
            Hooked {
                owns_slot: self.owns_slot(),
                zoom: u32_at(APP_OSD_PIXEL),
                exe,
                osd_frame: u32_at(APP_OSD_FRAME),
                frames: u32_at(APP_FRAMES),
                res,
                api: u32_at(APP_FLAGS) & APP_API_MASK,
            }
        })
    }

    unsafe fn show(&self, text: &str) -> Option<u32> {
        let has_ex2 = self.u32(H_VERSION) >= MIN_RES_VERSION
            && (self.u32(H_OSD_ENTRY_SIZE) as usize) >= OSD_TEXT_EX2 + OSD_TEXT_EX2_LEN;
        if text.len() >= if has_ex2 { OSD_TEXT_EX2_LEN } else { OSD_TEXT_EX_LEN } {
            return None;
        }
        let _writer = self.try_writer()?;
        let slot = self.slot()?;
        // Keep `szOSD` empty and clear whichever extended buffer is inactive so RTSS concatenates
        // cleanly without stale tail bytes, never truncating mid-tag.
        if text.len() < OSD_TEXT_EX_LEN {
            *slot = 0;
            std::ptr::copy_nonoverlapping(text.as_ptr(), slot.add(OSD_TEXT_EX), text.len());
            *slot.add(OSD_TEXT_EX + text.len()) = 0;
            if has_ex2 {
                *slot.add(OSD_TEXT_EX2) = 0;
            }
        } else {
            *slot = 0;
            *slot.add(OSD_TEXT_EX) = 0;
            std::ptr::copy_nonoverlapping(text.as_ptr(), slot.add(OSD_TEXT_EX2), text.len());
            *slot.add(OSD_TEXT_EX2 + text.len()) = 0;
        }
        let prev = self.atomic(H_OSD_FRAME).fetch_add(1, Ordering::AcqRel);
        Some(prev.wrapping_add(1))
    }

    unsafe fn release(&self) -> bool {
        let Some(_writer) = self.try_writer() else { return false };
        let size = self.u32(H_OSD_ENTRY_SIZE) as usize;
        for p in self.osd_slots() {
            if cstr(std::slice::from_raw_parts(p.add(OSD_OWNER), OSD_OWNER_LEN)) == OWNER {
                std::ptr::write_bytes(p, 0, size);
                self.atomic(H_OSD_FRAME).fetch_add(1, Ordering::AcqRel);
            }
        }
        true
    }
}

fn cstr(bytes: &[u8]) -> &[u8] {
    bytes.split(|&b| b == 0).next().unwrap_or(&[])
}

/// Delivery is per foreground process. A successful publish proves that the server
/// accepted a slot, not that the game has consumed it. Keep the desktop plate until
/// the first acknowledgement, then tolerate a short delay on later updates.
#[derive(Default)]
pub(super) struct Delivery {
    pub(super) pid: u32,
    pub(super) zoom: u32,
    sent: Option<u32>,
    pub(super) confirmed: bool,
    lag: u8,
    busy: u8,
    cooldown: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Publish,
    Await,
    Fallback,
}

impl Delivery {
    pub(super) fn submitted(&self) -> bool {
        self.sent.is_some()
    }

    pub(super) fn retry_now(&mut self) {
        self.cooldown = 0;
    }

    // Called only by the existing OSD tick, never by a game render thread.
    pub(super) fn probe(&mut self, pid: u32) -> bool {
        debug_assert!(!self.submitted() || self.pid == pid);
        if self.pid != pid {
            *self = Self { pid, ..Self::default() };
        }
        if self.cooldown != 0 {
            self.cooldown -= 1;
            return false;
        }
        pid != 0
    }

    pub(super) fn defer(&mut self) {
        *self = Self { pid: self.pid, cooldown: 4, ..Self::default() };
    }

    pub(super) fn published(&mut self, frame: u32, zoom: u32) {
        self.sent = Some(frame);
        self.zoom = zoom;
        self.lag = 0;
        self.busy = 0;
    }

    pub(super) fn write_failed(&mut self) -> bool {
        self.busy = self.busy.saturating_add(1);
        self.busy >= 3
    }

    pub(super) fn observe(&mut self, app: u32, frames: u32, owned: bool) -> Route {
        let Some(sent) = self.sent else { return Route::Publish };
        if !owned {
            return Route::Fallback;
        }
        // Another client may have published after us. Serial arithmetic permits
        // newer acknowledgements and wraparound, never an older, moving counter.
        if app.wrapping_sub(sent) < 1 << 31 {
            self.lag = 0;
            self.confirmed = true;
            return Route::Publish;
        }
        self.lag = self.lag.saturating_add(1);
        // During a load the averaging window can be empty for several ticks.
        if self.lag >= if frames == 0 { 8 } else { 3 } {
            Route::Fallback
        } else {
            Route::Await
        }
    }
}

#[cfg(test)]
mod delivery_tests {
    use super::{drain_pending, Delivery, Route};

    #[test]
    fn final_release_retries_a_transient_lock_once_the_timer_is_gone() {
        for n in 0..=12 {
            let (mut attempts, mut pauses) = (0usize, 0usize);
            let ok = drain_pending(
                || {
                    attempts += 1;
                    attempts > n
                },
                || pauses += 1,
            );
            assert_eq!(ok, n < 9);
            assert_eq!(attempts, (n + 1).min(9));
            assert_eq!(pauses, n.min(8));
        }
    }

    #[test]
    fn late_consumer_does_not_lose_the_window_or_chase_a_moving_frame() {
        let mut d = Delivery::default();
        assert!(d.probe(42));
        assert_eq!(d.observe(8, 0, false), Route::Publish);
        d.published(10, 2);
        for frame in [8, 9] {
            assert_eq!(d.observe(frame, 62, true), Route::Await);
            assert!(!d.confirmed);
        }
        assert_eq!(d.observe(11, 1, true), Route::Publish);
        assert!(d.confirmed);
        d.published(13, 1);
        assert_eq!(d.observe(11, 62, true), Route::Await);
        assert!(d.confirmed);
    }

    #[test]
    fn unresponsive_game_can_recover_without_alt_tab_or_config_write() {
        let mut d = Delivery::default();
        assert!(d.probe(42));
        d.published(18, 1);
        for _ in 0..2 {
            assert_eq!(d.observe(17, 60, true), Route::Await);
        }
        assert_eq!(d.observe(17, 60, true), Route::Fallback);
        d.defer();
        assert!(!d.confirmed && !d.submitted());
        for _ in 0..4 {
            assert!(!d.probe(42));
        }
        assert!(d.probe(42));
        d.published(21, 1);
        assert_eq!(d.observe(21, 1, true), Route::Publish);
        assert!(d.confirmed);
        assert_eq!(d.observe(21, 1, false), Route::Fallback);
        d.defer();
        assert!(d.probe(43));
        d.defer();
        d.retry_now();
        assert!(d.probe(43));
    }

    #[test]
    fn paused_game_wraparound_and_contended_slot_are_bounded() {
        let mut d = Delivery::default();
        assert!(!d.probe(0));
        assert!(d.probe(9));
        d.published(0, 1);
        for _ in 0..7 {
            assert_eq!(d.observe(u32::MAX, 0, true), Route::Await);
        }
        assert_eq!(d.observe(u32::MAX, 0, true), Route::Fallback);
        d.defer();
        d.retry_now();
        assert!(d.probe(9));
        d.published(u32::MAX, 2);
        assert_eq!(d.observe(0, 2, true), Route::Publish);
        assert_eq!(d.zoom, 2);
        assert!(d.confirmed);
        assert!(!d.write_failed());
        assert!(!d.write_failed());
        assert!(d.write_failed());
        d.published(2, 1);
        assert!(!d.write_failed());
        assert_eq!(d.observe(2, 1, true), Route::Publish);
    }
}

/// An app RTSS has hooked and renders into: its OSD zoom and its exe name (ANSI, as RTSS names its
/// profile).
#[derive(Debug, PartialEq, Eq)]
pub struct Hooked {
    pub owns_slot: bool,
    pub zoom: u32,
    pub exe: Vec<u8>,
    /// App-local OSD frame counter RTSS updates inside `PrepareBatches` when it renders OSD.
    pub osd_frame: u32,
    /// Frames counted in RTSS's current averaging window (nonzero while the game presents).
    pub frames: u32,
    /// Game render resolution from RTSS v2.20+ when populated (`(0, 0)` when unavailable).
    pub res: (u32, u32),
    /// RTSS's API class for the app (`APPFLAG_*` in the SDK header).
    pub api: u32,
}

/// RTSS has hooked `pid` and renders into it. Per PID, from RTSS's own app table.
pub fn hooked(pid: u32) -> Option<Hooked> {
    if pid == 0 {
        return None;
    }
    unsafe { Shm::open()?.block.app(pid) }
}

/// RTSS skips OSD rendering unless BOTH the global "Show On-Screen Display" flag
/// (`RTSSHOOKSFLAG_OSD_VISIBLE` in `RTSSHooks64.dll`) AND the app profile's `EnableOSD` are on.
/// Turns both on so the user's RTSS settings do not hide our plate; restores global visibility in
/// [`release`] if CorePilot turned it on. The profile also gets `CoordinateSpace=1` (framebuffer):
/// the plate is placed in backbuffer pixels, but RTSS's default origin is the last viewport the frame
/// used, which a game or another Present hook (DCS's mods) can leave as a sub-rect.
pub fn ensure_osd_on(exe: &[u8], api: u32) -> bool {
    let (Some(h), Ok(profile)) = (Hooks::get(), CString::new(exe)) else {
        return false;
    };
    let name = PCSTR(profile.as_ptr().cast());
    unsafe {
        (h.load)(name);
        let mut save = false;
        if h.prop(s!("EnableOSD")).unwrap_or(0) == 0 {
            if !h.put(s!("EnableOSD"), 1) {
                return false;
            }
            save = true;
        }
        // Best effort: an RTSS without the property keeps its viewport origin.
        if h.prop(s!("CoordinateSpace")) != Some(1) && h.put(s!("CoordinateSpace"), 1) {
            save = true;
        }
        // RTSS that joins a game after the game made its swap chain only meets its Present, classes it
        // D3D10 and draws nothing into a D3D11 swap chain (DCS, 2026-11-24: RTSS's own capture of such a
        // frame was empty; launches it joined early read 0x7 and drew). Detection level High (3: RTSS
        // also hooks LoadLibrary) lets it meet the renderer DLLs as they load, from the next start on.
        // Only games seen in that state get it: High can trip anti-cheat.
        if api == APPFLAG_D3D10
            && h.prop(s!("AppDetectionLevel")).is_some_and(|v| v < 3)
            && h.put(s!("AppDetectionLevel"), 3)
        {
            save = true;
            tracing::warn!(
                "rtss_osd: RTSS joined {} late (D3D10 class, draws nothing); detection level High from its next start",
                String::from_utf8_lossy(exe)
            );
        }
        if save {
            (h.save)(name);
            (h.update)();
            tracing::warn!(
                "rtss_osd: RTSS profile {} set to OSD on, framebuffer coordinates",
                String::from_utf8_lossy(exe)
            );
        }
        if (h.get_flags)() & RTSSHOOKSFLAG_OSD_VISIBLE == 0 {
            (h.set_flags)(!RTSSHOOKSFLAG_OSD_VISIBLE, RTSSHOOKSFLAG_OSD_VISIBLE);
            WE_UNHID_OSD.store(true, Ordering::Relaxed);
            tracing::warn!(
                "rtss_osd: enabled RTSS global OSD visibility (Show On-Screen Display) for {}",
                String::from_utf8_lossy(exe)
            );
        }
    }
    true
}

type ProfileFn = unsafe extern "C" fn(PCSTR);
type PropertyFn = unsafe extern "C" fn(PCSTR, *mut u8, u32) -> BOOL;
type GetFlagsFn = unsafe extern "C" fn() -> u32;
type SetFlagsFn = unsafe extern "C" fn(u32, u32) -> u32;

static HOOKS: Mutex<Option<Hooks>> = Mutex::new(None);
static WE_UNHID_OSD: AtomicBool = AtomicBool::new(false);

/// The SDK's profile & shared-flag interface (`RTSSHooks64.dll`): load a profile (`""` = Global),
/// read and set its properties (`.cfg`), save it, make running apps reload, and read/set shared
/// flags (`RTSSHOOKSFLAG_OSD_VISIBLE`).
#[derive(Clone, Copy)]
struct Hooks {
    load: ProfileFn,
    save: ProfileFn,
    get: PropertyFn,
    set: PropertyFn,
    update: unsafe extern "C" fn(),
    get_flags: GetFlagsFn,
    set_flags: SetFlagsFn,
}

impl Hooks {
    fn get() -> Option<Self> {
        let mut guard = HOOKS.lock();
        if let Some(h) = *guard {
            return Some(h);
        }
        let h = Self::open()?;
        *guard = Some(h);
        Some(h)
    }

    fn open() -> Option<Self> {
        type Farproc = unsafe extern "system" fn() -> isize;
        let dll = hooks_dll()?;
        unsafe {
            // Cached in `HOOKS` so `LoadLibraryW` only takes one reference for the process lifetime.
            let lib = LoadLibraryW(&HSTRING::from(dll.as_os_str())).ok()?;
            let f = |sym: PCSTR| GetProcAddress(lib, sym);
            Some(Self {
                load: std::mem::transmute::<Farproc, ProfileFn>(f(s!("LoadProfile"))?),
                save: std::mem::transmute::<Farproc, ProfileFn>(f(s!("SaveProfile"))?),
                get: std::mem::transmute::<Farproc, PropertyFn>(f(s!("GetProfileProperty"))?),
                set: std::mem::transmute::<Farproc, PropertyFn>(f(s!("SetProfileProperty"))?),
                update: std::mem::transmute::<Farproc, unsafe extern "C" fn()>(f(s!("UpdateProfiles"))?),
                get_flags: std::mem::transmute::<Farproc, GetFlagsFn>(f(s!("GetFlags"))?),
                set_flags: std::mem::transmute::<Farproc, SetFlagsFn>(f(s!("SetFlags"))?),
            })
        }
    }

    /// A DWORD property of the profile loaded last; None when RTSS does not know it.
    unsafe fn prop(&self, name: PCSTR) -> Option<u32> {
        let mut cur = 0u32;
        (self.get)(name, (&raw mut cur).cast(), 4).as_bool().then_some(cur)
    }

    unsafe fn put(&self, name: PCSTR, mut v: u32) -> bool {
        (self.set)(name, (&raw mut v).cast(), 4).as_bool()
    }
}

/// `RTSSHooks64.dll` next to the `RTSS.exe` the installer registered (32-bit registry view).
fn hooks_dll() -> Option<PathBuf> {
    let mut buf = [0u16; 520];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Unwinder\RTSS"),
            w!("InstallPath"),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6432KEY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..n])).parent()?.join("RTSSHooks64.dll"))
}

/// Puts `text` in our OSD slot, returning the incremented `dwOSDFrame`. `None` when RTSS is gone,
/// has no free slot, or is reading the slots right now (try again next tick).
pub fn show(text: &str) -> Option<u32> {
    unsafe { Shm::open()?.block.show(text) }
}

static RELEASE_PENDING: AtomicBool = AtomicBool::new(false);

pub(super) fn retry_release() -> bool {
    if RELEASE_PENDING.load(Ordering::Relaxed) {
        release();
    }
    !RELEASE_PENDING.load(Ordering::Relaxed)
}

// WM_DESTROY and the final disable event have no following timer. Briefly
// yield on the OSD worker only, never in a game or on GPUI's foreground thread.
fn drain_pending(mut retry: impl FnMut() -> bool, mut pause: impl FnMut()) -> bool {
    for _ in 0..8 {
        if retry() {
            return true;
        }
        pause();
    }
    retry()
}

pub(super) fn finish_release() {
    if RELEASE_PENDING.load(Ordering::Relaxed)
        && !drain_pending(retry_release, || std::thread::sleep(std::time::Duration::from_millis(2)))
    {
        tracing::warn!("desktop_osd: RTSS slot stayed busy at shutdown; left writer lock intact");
    }
}

/// Empties and frees our slot, so RTSS stops drawing the plate everywhere, and restores RTSS's
/// global OSD visibility if CorePilot was the one that turned it on.
pub fn release() {
    unsafe {
        if let Some(shm) = Shm::open() {
            // No sleeping or waiting for another application. An active OSD tick can
            // retry later if the lock stays busy while we switch outputs.
            let cleared = (0..16).any(|_| {
                if shm.block.release() {
                    return true;
                }
                std::hint::spin_loop();
                false
            });
            RELEASE_PENDING.store(!cleared, Ordering::Relaxed);
        } else {
            RELEASE_PENDING.store(false, Ordering::Relaxed);
        }
        if WE_UNHID_OSD.swap(false, Ordering::Relaxed) {
            if let Some(h) = Hooks::get() {
                (h.set_flags)(!RTSSHOOKSFLAG_OSD_VISIBLE, 0);
            }
        }
    }
}

/// Where the plate goes in RTSS's OSD, which counts in zoomed pixels: `<M=tx,ty,0,0>` under
/// `<P0><L255>` and the drawn size of `<I>` are multiplied by the app's OSD zoom. The plate canvas
/// is split into `tiles` horizontal slices of `tile_w` (each a multiple of `zoom`) stacked
/// vertically in a `sheet` PNG guaranteed to fit inside RTSS's square font+image atlas (`256`,
/// `512`, or `1024`).
#[derive(Debug, PartialEq, Eq)]
pub struct Placement {
    pub pad: (u32, u32),
    /// Logical plate canvas size (whole zoomed pixels, including `pad`).
    pub size: (u32, u32),
    /// Width of each horizontal slice (multiple of `zoom`), and count of stacked tiles.
    pub tile_w: u32,
    pub tiles: u32,
    /// Actual PNG sheet dimensions guaranteed to fit inside RTSS's square atlas.
    pub sheet: (u32, u32),
    at: (i32, i32),
    zoom: u32,
}

/// The plate's top-left at (`x`, `y`) game pixels, `w` x `h` of them, under RTSS zoom `zoom`.
/// `None` when the plate is empty or exceeds RTSS's 1024x1024 atlas capacity.
pub fn place((x, y): (i32, i32), (w, h): (u32, u32), zoom: u32) -> Option<Placement> {
    let z = zoom.max(1);
    if w == 0 || h == 0 || z > ATLAS_MAX {
        return None;
    }
    let zi = z as i32;
    let at = (x.div_euclid(zi), y.div_euclid(zi));
    let pad = ((x - at.0 * zi) as u32, (y - at.1 * zi) as u32);
    let (cw, ch) = ((pad.0 + w).div_ceil(z) * z, (pad.1 + h).div_ceil(z) * z);

    let floor_mult = |cap: u32| (cap / z) * z;
    let stacked_h = |n: u32| if n <= 1 { ch } else { n * ch + (n - 1) * TILE_GUTTER };

    if cw <= ATLAS_MIN && ch <= ATLAS_MAX {
        return Some(Placement {
            pad,
            size: (cw, ch),
            tile_w: cw,
            tiles: 1,
            sheet: (cw, ch),
            at,
            zoom: z,
        });
    }

    let tw_mid = floor_mult(ATLAS_MID);
    if tw_mid >= z {
        let n = cw.div_ceil(tw_mid);
        let used_h = stacked_h(n);
        if used_h <= ATLAS_MID {
            let tile_w = tw_mid.min(cw);
            return Some(Placement {
                pad,
                size: (cw, ch),
                tile_w,
                tiles: n,
                sheet: (tile_w, used_h.max(ATLAS_MIN)),
                at,
                zoom: z,
            });
        }
    }

    let tw_max = floor_mult(ATLAS_MAX);
    if tw_max < z {
        return None;
    }
    let n = cw.div_ceil(tw_max);
    let used_h = stacked_h(n);
    if used_h <= ATLAS_MAX {
        let tile_w = tw_max.min(cw);
        Some(Placement {
            pad,
            size: (cw, ch),
            tile_w,
            tiles: n,
            sheet: (tile_w, used_h.max(ATLAS_MID)),
            at,
            zoom: z,
        })
    } else {
        None
    }
}

/// The slot text: load the tiled PNG at `path`, reset color (`<C>`) so preceding slots cannot
/// tint our sprites, and draw each slice via sticky top-left (`<P0>`), zoomed margin (`<M>`),
/// and alternating layer (`<L254/255>`) so RTSS's `PositionX`/`PositionY` and `EnableBgnd`
/// never shift or box it.
pub fn hypertext(path: &str, p: &Placement) -> String {
    let mut out = format!("<LI=\"{path}\"><C>");
    let dh = p.size.1 / p.zoom;
    let sh = p.size.1;
    let ty = p.at.1;
    for i in 0..p.tiles {
        let x0 = i * p.tile_w;
        let tw = (p.size.0 - x0).min(p.tile_w);
        let sy = i * (sh + TILE_GUTTER);
        let tx = p.at.0 + (x0 / p.zoom) as i32;
        let lid = LAYER_IDS[i as usize & 1];
        let _ = write!(
            out,
            "<P0><M={tx},{ty},0,0><L{lid}><I={},{dh},0,{sy},{tw},{sh}>",
            tw / p.zoom
        );
    }
    out
}

/// Directory holding the PNGs RTSS loads. Not %TEMP%: CorePilot's own hourly `clean_temp` job
/// empties that, and the cached atlas kept pointing RTSS at the deleted file, so every game started
/// afterwards got an empty plate (DCS, 2026-11-22). Readable by unelevated games.
fn rtss_dir() -> PathBuf {
    crate::win_util::app_data_dir().join("rtss")
}

/// Writes straight-alpha RGBA rows to an ASCII-path PNG file.
fn write_rgba_png(path: &std::path::Path, (w, h): (u32, u32), rgba: &[u8]) -> Option<String> {
    let text = path.to_str().filter(|s| s.is_ascii())?.to_owned();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok()?;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path).ok()?);
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut out = enc.write_header().ok()?;
    out.write_image_data(rgba).ok()?;
    out.finish().ok()?;
    Some(text)
}

/// Returns a unique ASCII PNG path (`atlas-{pid}-{gen}.png`) for a static RTSS atlas.
pub fn atlas_temp_path(gen: u32) -> Option<PathBuf> {
    let path = rtss_dir().join(format!("atlas-{}-{gen}.png", std::process::id()));
    path.to_str().is_some_and(|s| s.is_ascii()).then_some(path)
}

/// Best-effort cleanup of stale `atlas-<other_pid>-*.png` files left by previous runs.
pub fn cleanup_stale_atlases() {
    let Ok(rd) = std::fs::read_dir(rtss_dir()) else {
        return;
    };
    let my_pid = std::process::id();
    for entry in rd.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(rest) = name.strip_prefix("atlas-").and_then(|s| s.strip_suffix(".png")) else {
            continue;
        };
        let Some((pid_str, _)) = rest.split_once('-') else {
            continue;
        };
        if pid_str.parse::<u32>().is_ok_and(|pid| pid != my_pid) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Cache key identifying when a baked [`StaticAtlas`] stays valid without rebuilding PNGs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasKey {
    pub scale_bits: u32,
    pub zoom: u32,
    /// Horizontal plate height (used for capsule caps and diagonal hatch), or `0` in vertical mode.
    pub h_cap: u32,
}

/// Fixed non-text shape sprites baked into a [`StaticAtlas`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeSlot {
    Dash,
    Hair,
    ArrowUp,
    ArrowDown,
    Hatch,
    CapLeft,
    CapRight,
}

/// Tight-ink sprite location inside a [`StaticAtlas`] PNG and draw-origin offset in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sprite {
    pub gx: u32,
    pub gy: u32,
    pub gw: u32,
    pub gh: u32,
    pub off_x: i32,
    pub off_y: i32,
}

#[derive(Clone)]
enum SpriteKind {
    Glyph(u8, String),
    Shape(ShapeSlot),
    White,
    Bar,
}

struct PendingSprite {
    kind: SpriteKind,
    gw: u32,
    gh: u32,
    off_x: i32,
    off_y: i32,
    alpha: Vec<u8>,
}

/// Collects baked straight-alpha glyph/shape masks and packs them into one white-alpha atlas PNG.
pub struct AtlasBuilder {
    key: AtlasKey,
    role_baselines: [f32; 4],
    shapes: ShapeMetrics,
    pad: u32,
    entries: Vec<PendingSprite>,
}

impl AtlasBuilder {
    pub fn new(key: AtlasKey, role_baselines: [f32; 4], shapes: ShapeMetrics) -> Self {
        let zoom = key.zoom.max(1);
        let pad = (zoom - 1).max(1);
        Self {
            key: AtlasKey { zoom, ..key },
            role_baselines,
            shapes,
            pad,
            entries: Vec::with_capacity(80),
        }
    }

    pub fn add_glyph(
        &mut self,
        font: HudFont,
        text: &str,
        size: (u32, u32),
        offset: (i32, i32),
        alpha: Vec<u8>,
    ) {
        self.push_entry(SpriteKind::Glyph(font as u8, text.to_owned()), size, offset, alpha);
    }

    pub fn add_shape(
        &mut self,
        kind: ShapeSlot,
        size: (u32, u32),
        offset: (i32, i32),
        alpha: Vec<u8>,
    ) {
        self.push_entry(SpriteKind::Shape(kind), size, offset, alpha);
    }

    fn push_entry(
        &mut self,
        kind: SpriteKind,
        (gw, gh): (u32, u32),
        (off_x, off_y): (i32, i32),
        alpha: Vec<u8>,
    ) {
        if gw == 0 || gh == 0 || alpha.len() != (gw * gh) as usize {
            return;
        }
        self.entries.push(PendingSprite {
            kind,
            gw,
            gh,
            off_x,
            off_y,
            alpha,
        });
    }

    /// Shelf-packs all sprites + built-in solid fill blocks into `512` or `1024` sheet width and
    /// writes the straight white-alpha RGBA PNG once to `path`.
    pub fn finish(mut self, path: PathBuf) -> Option<StaticAtlas> {
        let solid = 2 * self.key.zoom + 2;
        self.push_entry(
            SpriteKind::White,
            (solid, solid),
            (0, 0),
            vec![255; (solid * solid) as usize],
        );
        self.push_entry(
            SpriteKind::Bar,
            (self.shapes.bar_w.max(1), solid),
            (0, 0),
            vec![255; (self.shapes.bar_w.max(1) * solid) as usize],
        );

        let PackedAtlas { w: sw, h: sh, spots } = pack_atlas_shelves(&self.entries, self.pad)?;
        let mut rgba = vec![0u8; (sw * sh * 4) as usize];
        for (entry, &(gx, gy)) in self.entries.iter().zip(&spots) {
            for y in 0..entry.gh {
                let src = &entry.alpha[(y * entry.gw) as usize..][..entry.gw as usize];
                let dst = &mut rgba[((gy + y) * sw + gx) as usize * 4..][..entry.gw as usize * 4];
                for (o, &a) in dst.chunks_exact_mut(4).zip(src) {
                    if a != 0 {
                        o.copy_from_slice(&[255, 255, 255, a]);
                    }
                }
            }
        }
        let path_str = write_rgba_png(&path, (sw, sh), &rgba)?;

        let mut glyphs: [HashMap<String, Sprite>; 4] = std::array::from_fn(|_| HashMap::new());
        let (mut white, mut bar, mut dash, mut hair, mut arrow_up, mut arrow_down) =
            (None, None, None, None, None, None);
        let (mut hatch, mut cap_left, mut cap_right) = (None, None, None);
        for (entry, (gx, gy)) in self.entries.into_iter().zip(spots) {
            let sp = Sprite {
                gx,
                gy,
                gw: entry.gw,
                gh: entry.gh,
                off_x: entry.off_x,
                off_y: entry.off_y,
            };
            match entry.kind {
                SpriteKind::Glyph(f, t) => {
                    if let Some(map) = glyphs.get_mut(usize::from(f)) {
                        map.insert(t, sp);
                    }
                }
                SpriteKind::White => white = Some(sp),
                SpriteKind::Bar => bar = Some(sp),
                SpriteKind::Shape(ShapeSlot::Dash) => dash = Some(sp),
                SpriteKind::Shape(ShapeSlot::Hair) => hair = Some(sp),
                SpriteKind::Shape(ShapeSlot::ArrowUp) => arrow_up = Some(sp),
                SpriteKind::Shape(ShapeSlot::ArrowDown) => arrow_down = Some(sp),
                SpriteKind::Shape(ShapeSlot::Hatch) => hatch = Some(sp),
                SpriteKind::Shape(ShapeSlot::CapLeft) => cap_left = Some(sp),
                SpriteKind::Shape(ShapeSlot::CapRight) => cap_right = Some(sp),
            }
        }

        Some(StaticAtlas {
            key: self.key,
            path: path_str,
            zoom: self.key.zoom,
            role_baselines: self.role_baselines,
            shapes: self.shapes,
            glyphs,
            white: white?,
            bar: bar?,
            dash: dash?,
            hair: hair?,
            arrow_up: arrow_up?,
            arrow_down: arrow_down?,
            hatch,
            cap_left,
            cap_right,
        })
    }
}

struct PackedAtlas {
    w: u32,
    h: u32,
    spots: Vec<(u32, u32)>,
}

fn pack_atlas_shelves(entries: &[PendingSprite], pad: u32) -> Option<PackedAtlas> {
    let try_width = |sheet_w: u32, max_h: u32, min_h: u32| -> Option<PackedAtlas> {
        let (mut x, mut y, mut row_h) = (0u32, 0u32, 0u32);
        let mut spots = Vec::with_capacity(entries.len());
        for e in entries {
            let (cw, ch) = (e.gw + 2 * pad, e.gh + 2 * pad);
            if cw > sheet_w {
                return None;
            }
            if x + cw > sheet_w {
                x = 0;
                y = y.checked_add(row_h)?;
                row_h = 0;
            }
            spots.push((x + pad, y + pad));
            x += cw;
            row_h = row_h.max(ch);
        }
        let used_h = y.checked_add(row_h)?;
        (used_h <= max_h).then_some(PackedAtlas {
            w: sheet_w,
            h: used_h.max(min_h),
            spots,
        })
    };
    try_width(ATLAS_MID, ATLAS_MID, ATLAS_MIN)
        .or_else(|| try_width(ATLAS_MAX, ATLAS_MAX, ATLAS_MID))
}

/// Static white-alpha PNG atlas loaded once per `(scale, zoom, h_cap)` via a constant `<LI>` path.
/// Deleting the PNG on drop after [`release`] leaves zero orphaned cache files.
pub struct StaticAtlas {
    key: AtlasKey,
    path: String,
    zoom: u32,
    role_baselines: [f32; 4],
    shapes: ShapeMetrics,
    glyphs: [HashMap<String, Sprite>; 4],
    white: Sprite,
    bar: Sprite,
    dash: Sprite,
    hair: Sprite,
    arrow_up: Sprite,
    arrow_down: Sprite,
    hatch: Option<Sprite>,
    cap_left: Option<Sprite>,
    cap_right: Option<Sprite>,
}

impl Drop for StaticAtlas {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn ceil_div_i32(a: i32, z: i32) -> i32 {
    (a + z - 1).div_euclid(z)
}

/// Splits screen span `[p, p + len)` (`len >= z`) into `1..=3` zoomed strips `(t, d, s, span)`
/// sampling a solid `[g, g + 2*z + 2)` band bordered by at least `z - 1` transparent pixels.
fn axis_pieces(p: i32, len: u32, g: u32, solid_len: u32, z: u32) -> ([(i32, u32, u32, u32); 3], usize) {
    let mut out = [(0, 0, 0, 0); 3];
    let mut n = 0;
    let zi = z as i32;
    let first_cell = p.div_euclid(zi);
    let sub_l = (p - first_cell * zi) as u32;
    let end = p + len as i32;
    let last_cell = (end - 1).div_euclid(zi);
    let end_in_last = (end - last_cell * zi) as u32;
    let mid_start = if sub_l == 0 { first_cell } else { first_cell + 1 };
    let mid_end = if end_in_last == z { last_cell + 1 } else { last_cell };
    if sub_l > 0 {
        out[n] = (first_cell, 1, g - sub_l, z);
        n += 1;
    }
    if mid_end > mid_start {
        out[n] = (mid_start, (mid_end - mid_start) as u32, g + 1, solid_len - 2);
        n += 1;
    }
    if end_in_last < z {
        out[n] = (last_cell, 1, g + solid_len - end_in_last, z);
        n += 1;
    }
    (out, n)
}

impl StaticAtlas {
    pub fn key(&self) -> AtlasKey {
        self.key
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// Replays `frame` anchored at `(at.0, at.1)` screen pixels using static `<LI>` sprites.
    /// Returns `None` when a required shape/glyph is missing (triggering safe tiled fallback).
    pub fn compose(&self, frame: &HudFrame, at: (i32, i32)) -> Option<String> {
        let mut out = String::with_capacity(frame.cmds.len() * 48 + 128);
        let _ = write!(out, "<LI=\"{}\">", self.path);
        let z = self.zoom;
        let zi = z as i32;
        let solid = 2 * z + 2;
        let mut cur_argb: Option<u32> = None;
        let mut layer = 0usize;
        let mut hatch_emitted = false;

        let set_color = |out: &mut String, cur_argb: &mut Option<u32>, rgba: u32| -> bool {
            if rgba & 0xFF == 0 {
                return false;
            }
            let argb = rgba.rotate_right(8);
            if *cur_argb != Some(argb) {
                let _ = write!(out, "<C={argb:08X}>");
                *cur_argb = Some(argb);
            }
            true
        };

        let emit_tag = |out: &mut String,
                        layer: &mut usize,
                        tx: i32,
                        ty: i32,
                        dw: u32,
                        dh: u32,
                        sx: u32,
                        sy: u32,
                        sw: u32,
                        sh: u32| {
            let lid = LAYER_IDS[*layer & 1];
            *layer = layer.wrapping_add(1);
            let _ = write!(
                out,
                "<P0><M={tx},{ty},0,0><L{lid}><I={dw},{dh},{sx},{sy},{sw},{sh}>"
            );
        };

        let emit_sprite = |out: &mut String, layer: &mut usize, sx: i32, sy: i32, sp: &Sprite| {
            let tx = sx.div_euclid(zi);
            let ty = sy.div_euclid(zi);
            let sub_x = (sx - tx * zi) as u32;
            let sub_y = (sy - ty * zi) as u32;
            let cw = (sub_x + sp.gw).div_ceil(z) * z;
            let ch = (sub_y + sp.gh).div_ceil(z) * z;
            emit_tag(
                out,
                layer,
                tx,
                ty,
                cw / z,
                ch / z,
                sp.gx - sub_x,
                sp.gy - sub_y,
                cw,
                ch,
            );
        };

        // Pass 1: non-text shapes in exact painter's order.
        for cmd in &frame.cmds {
            match *cmd {
                HudCmd::Capsule { x, y, w, h, rgba } => {
                    if !set_color(&mut out, &mut cur_argb, rgba) {
                        continue;
                    }
                    let (Some(cl), Some(cr)) = (&self.cap_left, &self.cap_right) else {
                        return None;
                    };
                    let (px, py) = (at.0 + x.round() as i32, at.1 + y.round() as i32);
                    let (rw, rh) = (w.round().max(0.0) as u32, h.round().max(0.0) as u32);
                    if self.key.h_cap == 0 || rh != self.key.h_cap || rw < rh {
                        return None;
                    }
                    let r = self.key.h_cap.div_ceil(2);
                    let split_l_cell = ceil_div_i32(px + r as i32, zi);
                    let end_x = px + rw as i32;
                    let split_r_cell = (end_x - r as i32).div_euclid(zi);
                    if split_r_cell < split_l_cell {
                        return None;
                    }
                    let top_cell = py.div_euclid(zi);
                    let sub_y = (py - top_cell * zi) as u32;
                    let cy = (sub_y + self.key.h_cap).div_ceil(z) * z;
                    let dh_cap = cy / z;

                    let left_cell = px.div_euclid(zi);
                    let sub_l = (px - left_cell * zi) as u32;
                    let dl = (split_l_cell - left_cell) as u32;
                    emit_tag(
                        &mut out,
                        &mut layer,
                        left_cell,
                        top_cell,
                        dl,
                        dh_cap,
                        cl.gx - sub_l,
                        cl.gy - sub_y,
                        dl * z,
                        cy,
                    );

                    if split_r_cell > split_l_cell {
                        let dw_mid = (split_r_cell - split_l_cell) as u32;
                        let (yp, yn) = axis_pieces(py, self.key.h_cap, self.white.gy, solid, z);
                        for &(ty, dh, sy, sh) in &yp[..yn] {
                            emit_tag(
                                &mut out,
                                &mut layer,
                                split_l_cell,
                                ty,
                                dw_mid,
                                dh,
                                self.white.gx + 1,
                                sy,
                                solid - 2,
                                sh,
                            );
                        }
                    }

                    let extra_r = ((end_x - r as i32) - split_r_cell * zi) as u32;
                    let right_end_cell = ceil_div_i32(end_x, zi);
                    let dr = (right_end_cell - split_r_cell) as u32;
                    emit_tag(
                        &mut out,
                        &mut layer,
                        split_r_cell,
                        top_cell,
                        dr,
                        dh_cap,
                        cr.gx + z - extra_r,
                        cr.gy - sub_y,
                        dr * z,
                        cy,
                    );
                }
                HudCmd::Rect { x, y, w, h, rgba } => {
                    if !set_color(&mut out, &mut cur_argb, rgba) {
                        continue;
                    }
                    let (px, py) = (at.0 + x.round() as i32, at.1 + y.round() as i32);
                    let (rw, rh) = (w.round().max(0.0) as u32, h.round().max(0.0) as u32);
                    if rw == 0 || rh == 0 {
                        continue;
                    }
                    if rw == self.dash.gw && rh == self.dash.gh {
                        emit_sprite(
                            &mut out,
                            &mut layer,
                            px + self.dash.off_x,
                            py + self.dash.off_y,
                            &self.dash,
                        );
                    } else if (rw == self.shapes.bar_w || (rw < z && rw.abs_diff(self.shapes.bar_w) <= 1))
                        && rh >= z
                    {
                        let tx = px.div_euclid(zi);
                        let sub_x = (px - tx * zi) as u32;
                        let cw = (sub_x + self.bar.gw).div_ceil(z) * z;
                        let (yp, yn) = axis_pieces(py, rh, self.bar.gy, solid, z);
                        for &(ty, dh, sy, sh) in &yp[..yn] {
                            emit_tag(
                                &mut out,
                                &mut layer,
                                tx,
                                ty,
                                cw / z,
                                dh,
                                self.bar.gx - sub_x,
                                sy,
                                cw,
                                sh,
                            );
                        }
                    } else if rw >= z && rh >= z {
                        let (xp, xn) = axis_pieces(px, rw, self.white.gx, solid, z);
                        let (yp, yn) = axis_pieces(py, rh, self.white.gy, solid, z);
                        for &(ty, dh, sy, sh) in &yp[..yn] {
                            for &(tx, dw, sx, sw) in &xp[..xn] {
                                emit_tag(&mut out, &mut layer, tx, ty, dw, dh, sx, sy, sw, sh);
                            }
                        }
                    } else if rw.abs_diff(self.dash.gw) <= 1 && rh.abs_diff(self.dash.gh) <= 1 {
                        emit_sprite(
                            &mut out,
                            &mut layer,
                            px + self.dash.off_x,
                            py + self.dash.off_y,
                            &self.dash,
                        );
                    } else {
                        return None;
                    }
                }
                HudCmd::Line { x0, y0, x1, y1, rgba, .. } => {
                    if !set_color(&mut out, &mut cur_argb, rgba) {
                        continue;
                    }
                    if (x0 - x1).abs() < 0.5 {
                        emit_sprite(
                            &mut out,
                            &mut layer,
                            at.0 + x0.round() as i32 + self.hair.off_x,
                            at.1 + y0.min(y1).round() as i32 + self.hair.off_y,
                            &self.hair,
                        );
                    } else if !hatch_emitted {
                        let h_sp = self.hatch.as_ref()?;
                        let hx = at.0 + frame.width.round() as i32 - self.shapes.hatch_w as i32;
                        emit_sprite(&mut out, &mut layer, hx + h_sp.off_x, at.1 + h_sp.off_y, h_sp);
                        hatch_emitted = true;
                    }
                }
                HudCmd::Tri { a, b, c, rgba } => {
                    if !set_color(&mut out, &mut cur_argb, rgba) {
                        continue;
                    }
                    let sp = if a[1] < b[1] && a[1] < c[1] {
                        &self.arrow_up
                    } else {
                        &self.arrow_down
                    };
                    let sx = at.0 + a[0].min(b[0]).min(c[0]).round() as i32 + sp.off_x;
                    let sy = at.1 + a[1].min(b[1]).min(c[1]).round() as i32 + sp.off_y;
                    emit_sprite(&mut out, &mut layer, sx, sy, sp);
                }
                HudCmd::Text { .. } => {}
            }
        }

        // Pass 2: all text shadows (single <C=...> switch).
        for cmd in &frame.cmds {
            let HudCmd::Text {
                x,
                baseline,
                font,
                rgba,
                start,
                len,
            } = *cmd
            else {
                continue;
            };
            if rgba != hud::SHADOW_RGBA || !set_color(&mut out, &mut cur_argb, rgba) {
                continue;
            }
            let slice = frame.text.get(usize::from(start)..usize::from(start) + usize::from(len))?;
            let sp = self.glyphs.get(font as usize)?.get(slice)?;
            let sy = at.1 + (baseline - self.role_baselines[font as usize]).floor() as i32 + sp.off_y;
            emit_sprite(&mut out, &mut layer, at.0 + x.round() as i32 + sp.off_x, sy, sp);
        }

        // Pass 3: foreground text grouped by color in first-seen order (minimizes <C> tags).
        let mut colors = [0u32; 8];
        let mut n_colors = 0usize;
        for cmd in &frame.cmds {
            if let HudCmd::Text { rgba, .. } = *cmd {
                if rgba == hud::SHADOW_RGBA || rgba & 0xFF == 0 {
                    continue;
                }
                if !colors[..n_colors].contains(&rgba) {
                    if n_colors == colors.len() {
                        break;
                    }
                    colors[n_colors] = rgba;
                    n_colors += 1;
                }
            }
        }
        for &target_rgba in &colors[..n_colors] {
            if !set_color(&mut out, &mut cur_argb, target_rgba) {
                continue;
            }
            for cmd in &frame.cmds {
                let HudCmd::Text {
                    x,
                    baseline,
                    font,
                    rgba,
                    start,
                    len,
                } = *cmd
                else {
                    continue;
                };
                if rgba != target_rgba {
                    continue;
                }
                let slice =
                    frame.text.get(usize::from(start)..usize::from(start) + usize::from(len))?;
                let sp = self.glyphs.get(font as usize)?.get(slice)?;
                let sy = at.1
                    + (baseline - self.role_baselines[font as usize]).floor() as i32
                    + sp.off_y;
                emit_sprite(&mut out, &mut layer, at.0 + x.round() as i32 + sp.off_x, sy, sp);
            }
        }
        // Any overflow beyond 8 distinct text colors renders cleanly in command order.
        if n_colors == colors.len() {
            for cmd in &frame.cmds {
                let HudCmd::Text {
                    x,
                    baseline,
                    font,
                    rgba,
                    start,
                    len,
                } = *cmd
                else {
                    continue;
                };
                if rgba == hud::SHADOW_RGBA || colors.contains(&rgba) || !set_color(&mut out, &mut cur_argb, rgba) {
                    continue;
                }
                let slice =
                    frame.text.get(usize::from(start)..usize::from(start) + usize::from(len))?;
                let sp = self.glyphs.get(font as usize)?.get(slice)?;
                let sy = at.1
                    + (baseline - self.role_baselines[font as usize]).floor() as i32
                    + sp.off_y;
                emit_sprite(&mut out, &mut layer, at.0 + x.round() as i32 + sp.off_x, sy, sp);
            }
        }

        Some(out)
    }
}

/// Writes the plate (premultiplied BGRA rows `stride` bytes apart, `w` x `h`) as a straight-alpha
/// PNG sheet of `p.sheet` with the plate tiled per `p`, in the temp folder. `alt` picks the second
/// of two names, so every new frame is a new path to RTSS. None when the path is not plain ASCII
/// (RTSS reads ANSI) or the write fails.
// ponytail: a transient cache image, not user data, so a plain file write rather than persist.rs.
pub fn write_plate(bgra: &[u8], stride: usize, (w, h): (u32, u32), p: &Placement, alt: bool) -> Option<String> {
    let path = rtss_dir().join(if alt { "plate-b.png" } else { "plate-a.png" });
    let rgba = pack_tiled_rgba(bgra, stride, (w as usize, h as usize), p)?;
    write_rgba_png(&path, p.sheet, &rgba)
}

/// Premultiplied BGRA rows (`w` x `h`) to a straight RGBA tiled sheet of `p.sheet`, placing the
/// plate at `p.pad` in the logical `p.size` canvas; None when `bgra` is shorter than the plate or
/// the plate does not fit `p`.
fn pack_tiled_rgba(bgra: &[u8], stride: usize, (w, h): (usize, usize), p: &Placement) -> Option<Vec<u8>> {
    let (pad_x, pad_y) = (p.pad.0 as usize, p.pad.1 as usize);
    let (cw, ch) = (p.size.0 as usize, p.size.1 as usize);
    let (sw, sh) = (p.sheet.0 as usize, p.sheet.1 as usize);
    let tile_w = p.tile_w as usize;
    let tiles = p.tiles as usize;
    let gutter = TILE_GUTTER as usize;
    if tile_w == 0
        || tiles == 0
        || sw < tile_w
        || stride < w * 4
        || bgra.len() < stride * h.saturating_sub(1) + w * 4
        || pad_x + w > cw
        || pad_y + h > ch
        || cw > tiles * tile_w
        || tiles * ch + tiles.saturating_sub(1) * gutter > sh
    {
        return None;
    }
    let mut out = vec![0u8; sw * sh * 4];
    for y in 0..h {
        let cy = pad_y + y;
        let src_row = &bgra[y * stride..][..w * 4];
        for tile in 0..tiles {
            let cx0 = pad_x.max(tile * tile_w);
            let cx1 = (pad_x + w).min((tile + 1) * tile_w);
            if cx0 >= cx1 {
                continue;
            }
            let sx0 = cx0 - pad_x;
            let count = cx1 - cx0;
            let tx0 = cx0 - tile * tile_w;
            let ty = tile * (ch + gutter) + cy;
            let dst = &mut out[(ty * sw + tx0) * 4..][..count * 4];
            let src = &src_row[sx0 * 4..][..count * 4];
            for (o, px) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                let a = u32::from(px[3]);
                let un = |c: u8| (u32::from(c) * 255 + a / 2).checked_div(a).map_or(0, |v| v.min(255) as u8);
                o.copy_from_slice(&[un(px[2]), un(px[1]), un(px[0]), px[3]]);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtss_pngs_live_outside_temp() {
        // CorePilot's hourly `clean_temp` empties %TEMP%; the cached atlas must outlive it.
        assert!(!rtss_dir().starts_with(std::env::temp_dir()));
    }

    #[test]
    fn unpremultiplies_swaps_and_tiles_to_rgba() {
        // Row 0: opaque red, half-alpha white (premultiplied 128), clear; 4 bytes of row padding.
        let bgra = [0, 0, 255, 255, 128, 128, 128, 128, 0, 0, 0, 0, 9, 9, 9, 9, 10, 20, 30, 255, 0, 0, 0, 0, 0, 0, 0, 0];
        let p = place((0, 0), (3, 2), 1).expect("fits");
        let out = pack_tiled_rgba(&bgra, 16, (3, 2), &p).expect("fits");
        assert_eq!(&out[..12], &[255, 0, 0, 255, 255, 255, 255, 128, 0, 0, 0, 0]);
        assert_eq!(&out[12..16], &[30, 20, 10, 255]);
        assert!(pack_tiled_rgba(&bgra, 16, (3, 3), &p).is_none(), "too short for 3 rows");
        let p_bad_pad = Placement { pad: (1, 0), ..place((0, 0), (3, 2), 1).unwrap() };
        assert!(pack_tiled_rgba(&bgra, 16, (3, 2), &p_bad_pad).is_none(), "does not fit the canvas");

        // On a 5 x 3 canvas at (2, 1): the first plate pixel is row 1, column 2; the rest is clear.
        let p_off = Placement {
            pad: (2, 1),
            size: (5, 3),
            tile_w: 5,
            tiles: 1,
            sheet: (5, 3),
            at: (0, 0),
            zoom: 1,
        };
        let out = pack_tiled_rgba(&bgra, 16, (3, 2), &p_off).expect("fits");
        assert_eq!(&out[(5 + 2) * 4..][..4], &[255, 0, 0, 255]);
        assert_eq!(&out[(2 * 5 + 2) * 4..][..4], &[30, 20, 10, 255]);
        assert!(out[..(5 + 2) * 4].iter().all(|&b| b == 0));

        // Multi-tile sheet: 10 x 2 plate with pad (1, 0) split into two 6-wide tiles stacked with 1px gutter.
        let mut wide = vec![0u8; 10 * 2 * 4];
        for y in 0..2u8 {
            for x in 0..10u8 {
                let i = (usize::from(y) * 10 + usize::from(x)) * 4;
                wide[i..i + 4].copy_from_slice(&[y * 10 + x + 1, 0x40, 0x80, 255]); // B, G, R, A
            }
        }
        let p_tile = Placement {
            pad: (1, 0),
            size: (11, 2),
            tile_w: 6,
            tiles: 2,
            sheet: (6, 5),
            at: (0, 0),
            zoom: 1,
        };
        let sheet = pack_tiled_rgba(&wide, 10 * 4, (10, 2), &p_tile).expect("fits");
        let px = |tx: usize, ty: usize| &sheet[(ty * 6 + tx) * 4..][..4];
        // Tile 0 holds canvas x = 0..6 at sheet rows 0..2: x=0 is pad, x=1..6 are src 0..5.
        assert_eq!(px(0, 0), &[0, 0, 0, 0]);
        assert_eq!(px(1, 0), &[0x80, 0x40, 1, 255]);
        assert_eq!(px(5, 0), &[0x80, 0x40, 5, 255]);
        assert_eq!(px(5, 1), &[0x80, 0x40, 15, 255]);
        // Gutter row 2 is completely transparent.
        assert!(sheet[2 * 6 * 4..3 * 6 * 4].iter().all(|&b| b == 0));
        // Tile 1 holds canvas x = 6..11 at sheet rows 3..5: src 5..10, tx=5 is trailing pad.
        assert_eq!(px(0, 3), &[0x80, 0x40, 6, 255]);
        assert_eq!(px(4, 3), &[0x80, 0x40, 10, 255]);
        assert_eq!(px(4, 4), &[0x80, 0x40, 20, 255]);
        assert_eq!(px(5, 3), &[0, 0, 0, 0]);
    }

    #[test]
    fn placement_lands_every_plate_pixel_on_one_screen_pixel() {
        // Narrow plate (<= 256 px): single tile, exact sheet size.
        let p = place((10, 20), (200, 50), 1).expect("narrow");
        assert_eq!((p.pad, p.size, p.tile_w, p.tiles, p.sheet), ((0, 0), (200, 50), 200, 1, (200, 50)));
        assert_eq!(
            hypertext(r"C:\T\plate-a.png", &p),
            r#"<LI="C:\T\plate-a.png"><C><P0><M=10,20,0,0><L254><I=200,50,0,0,200,50>"#
        );

        // Wide plate at zoom 1: split into 512-wide slices inside a 512x256 sheet.
        let p = place((1136, 22), (1573, 60), 1).expect("wide z1");
        assert_eq!((p.pad, p.size, p.tile_w, p.tiles, p.sheet), ((0, 0), (1573, 60), 512, 4, (512, 256)));

        // Typical wide plate at zoom 3: 4 tiles of 510 x 63 in a 510 x 256 sheet.
        let p = place((1136, 22), (1573, 60), 3).expect("wide z3");
        assert_eq!(
            (p.pad, p.size, p.at, p.tile_w, p.tiles, p.sheet),
            ((2, 1), (1575, 63), (378, 7), 510, 4, (510, 256))
        );
        let text = hypertext(r"C:\T\plate-a.png", &p);
        assert_eq!(
            text,
            concat!(
                r#"<LI="C:\T\plate-a.png"><C>"#,
                r#"<P0><M=378,7,0,0><L254><I=170,21,0,0,510,63>"#,
                r#"<P0><M=548,7,0,0><L255><I=170,21,0,64,510,63>"#,
                r#"<P0><M=718,7,0,0><L254><I=170,21,0,128,510,63>"#,
                r#"<P0><M=888,7,0,0><L255><I=15,21,0,192,45,63>"#,
            )
        );
        assert!(text.len() < OSD_TEXT_EX_LEN);
        // On screen (RTSS multiplies by zoom=3): spans (1134, 21)..(2709, 84) with plate origin at (1136, 22).
        assert_eq!((p.at.0 * 3, p.at.1 * 3), (1134, 21));
        assert_eq!((p.at.0 * 3 + p.pad.0 as i32, p.at.1 * 3 + p.pad.1 as i32), (1136, 22));
        assert_eq!(((p.at.0 + 525) * 3, (p.at.1 + 21) * 3), (2709, 84));

        // Negative origin (e.g., OLED shift near top-left edge) emits signed negative margins.
        let p_neg = place((-5, -2), (10, 4), 3).expect("negative origin");
        assert_eq!((p_neg.pad, p_neg.at, p_neg.size), ((1, 1), (-2, -1), (12, 6)));
        assert_eq!(
            hypertext(r"C:\T\plate-a.png", &p_neg),
            r#"<LI="C:\T\plate-a.png"><C><P0><M=-2,-1,0,0><L254><I=4,2,0,0,12,6>"#
        );

        // 4K-scale plate: exceeds 512x512 tier, promotes to 1024 atlas (1023 x 512).
        let p4k = place((0, 0), (2800, 120), 3).expect("4k");
        assert_eq!((p4k.size, p4k.tile_w, p4k.tiles, p4k.sheet), ((2802, 120), 1023, 3, (1023, 512)));

        // Vertical plate: narrow width, tall height fits single tile and forces 1024 atlas via height.
        let pv = place((0, 0), (220, 600), 2).expect("vertical");
        assert_eq!((pv.size, pv.tile_w, pv.tiles, pv.sheet), ((220, 600), 220, 1, (220, 600)));

        // Oversized and empty plates are rejected cleanly.
        assert!(place((0, 0), (10000, 500), 1).is_none());
        assert!(place((0, 0), (0, 10), 1).is_none());
        assert!(place((0, 0), (10, 0), 1).is_none());

        // A zoom of 0 counts as 1.
        assert_eq!(place((5, 5), (2, 2), 0), place((5, 5), (2, 2), 1));
    }

    #[test]
    fn block_protocol_claims_writes_and_frees_one_slot() {
        // A fake v2 block: 4 app entries of 400 B at 1024, then 3 OSD slots of the minimum size.
        let (apps, slots, slot_size) = (1024usize, 2624usize, OSD_TEXT_EX + OSD_TEXT_EX_LEN);
        let mut buf = vec![0u32; (slots + 3 * slot_size) / 4];
        for (at, v) in [
            (0, SIGNATURE), (4, 0x0002_0015), (8, 400), (12, apps as u32), (16, 4),
            (20, slot_size as u32), (24, slots as u32), (28, 3),
            // App 1 renders with D3D11 at zoom 2; app 2 is listed but renders nothing.
            (apps + 400, 4242), (apps + 400 + APP_FLAGS, 7), (apps + 400 + APP_FRAMES, 99),
            (apps + 400 + APP_OSD_PIXEL, 2), (apps + 400 + APP_OSD_FRAME, 7),
            (apps + 800, 5151),        ] {
            buf[at / 4] = v;
        }
        let slot = |i: usize| slots + i * slot_size;
        let bytes = buf.as_mut_ptr().cast::<u8>();
        let b = Block { base: bytes, len: buf.len() * 4 };
        unsafe {
            // Another client already owns slot 1; app 1 is a game RTSS knows by its full path.
            std::ptr::copy_nonoverlapping(b"Other".as_ptr(), bytes.add(slot(1) + OSD_OWNER), 5);
            let path = br"E:\DCS World\bin\DCS.exe";
            std::ptr::copy_nonoverlapping(path.as_ptr(), bytes.add(apps + 400 + APP_NAME), path.len());
            let read = |at: usize, n: usize| std::slice::from_raw_parts(bytes.add(at), n).to_vec();
            assert!(b.valid());
            assert_eq!(
                b.app(4242),
                Some(Hooked {
                    owns_slot: false,
                    zoom: 2,
                    exe: b"DCS.exe".to_vec(),
                    osd_frame: 7,
                    frames: 99,
                    res: (0, 0),
                    api: 7,
                })
            );
            assert_eq!(b.app(5151), None, "listed but not rendering");            assert_eq!(b.app(1), None);

            // Neither contention nor a capacity failure may claim a slot or change the ID.
            b.atomic(H_BUSY).store(5, Ordering::Relaxed);
            assert_eq!(b.show("busy"), None);
            assert_eq!(read(slot(2) + OSD_OWNER, 1), [0]);
            assert_eq!(b.u32(H_BUSY), 5);
            b.atomic(H_BUSY).store(4, Ordering::Relaxed);
            assert_eq!(b.show(&"x".repeat(OSD_TEXT_EX_LEN)), None);
            assert_eq!(read(slot(2) + OSD_OWNER, 1), [0]);
            assert_eq!(b.u32(H_BUSY), 4);
            assert_eq!(b.show("<P=1,2>"), Some(1));
            assert_eq!(b.u32(H_BUSY), 4, "other flag bits are preserved");
            assert!(b.app(4242).unwrap().owns_slot);
            b.atomic(H_BUSY).store(0, Ordering::Relaxed);
            assert_eq!(cstr(&read(slot(2) + OSD_OWNER, 16)), OWNER, "first free third-party slot");
            assert_eq!(read(slot(2), 1), [0], "legacy szOSD stays NUL-terminated");
            assert_eq!(read(slot(2) + OSD_TEXT_EX, 8), b"<P=1,2>\0");
            assert_eq!(read(slot(0) + OSD_OWNER, 1), [0], "slot 0 is never taken");
            assert_eq!((b.u32(H_OSD_FRAME), b.u32(H_BUSY)), (1, 0), "frame bumped, lock released");

            // RTSS holds the lock: nothing is written, the next tick tries again.
            b.atomic(H_BUSY).store(1, Ordering::Relaxed);
            assert_eq!(b.show("x"), None);
            assert_eq!(read(slot(2) + OSD_TEXT_EX, 1), b"<");
            assert!(!b.release());
            assert_eq!(b.u32(H_OSD_FRAME), 1);
            assert_eq!(cstr(&read(slot(2) + OSD_OWNER, 16)), OWNER);
            b.atomic(H_BUSY).store(0, Ordering::Relaxed);

            assert!(b.release());
            assert!(!b.app(4242).unwrap().owns_slot);
            assert_eq!(read(slot(2) + OSD_OWNER, 1), [0]);
            assert_eq!(cstr(&read(slot(1) + OSD_OWNER, 16)), b"Other", "other clients keep theirs");
            assert_eq!(b.u32(H_OSD_FRAME), 2);

            // A header claiming more slots than the view holds stops at the view's end.
            *bytes.add(H_OSD_ARR_SIZE) = 100;
            assert_eq!(b.osd_slots().count(), 2);
        }
    }

    /// Against the installed RTSS, read only: the profile interface loads and reads the Global
    /// profile's `EnableOSD` (compare with `RTSS\Profiles\Global`) and `GetFlags`. Writes nothing.
    #[test]
    #[ignore]
    fn reads_the_global_osd_switch() {
        let h = Hooks::get().expect("RTSS installed with RTSSHooks64.dll");
        unsafe { (h.load)(s!("")) };
        let on = unsafe { h.prop(s!("EnableOSD")) };
        let space = unsafe { h.prop(s!("CoordinateSpace")) };
        let level = unsafe { h.prop(s!("AppDetectionLevel")) };
        println!("Global AppDetectionLevel = {level:?}");
        assert!(level.is_some(), "AppDetectionLevel is a property RTSS knows");
        let flags = unsafe { (h.get_flags)() };
        println!("Global EnableOSD = {on:?}, CoordinateSpace = {space:?}, GetFlags = {flags:#010x}");
        assert!(on.is_some(), "EnableOSD is a property RTSS knows");
        assert!(space.is_some(), "CoordinateSpace is a property RTSS knows");
    }

    #[test]
    fn block_protocol_writes_ex2_for_long_hypertext() {
        let slot_size = OSD_TEXT_EX2 + OSD_TEXT_EX2_LEN;
        let slots = 512usize;
        let mut buf = vec![0u8; slots + 2 * slot_size];
        let hdr = buf.as_mut_ptr().cast::<u32>();
        unsafe {
            hdr.write(SIGNATURE);
            hdr.add(H_VERSION / 4).write(MIN_RES_VERSION);
            hdr.add(H_APP_ENTRY_SIZE / 4).write(400);
            hdr.add(H_APP_ARR_OFFSET / 4).write(64);
            hdr.add(H_APP_ARR_SIZE / 4).write(0);
            hdr.add(H_OSD_ENTRY_SIZE / 4).write(slot_size as u32);
            hdr.add(H_OSD_ARR_OFFSET / 4).write(slots as u32);
            hdr.add(H_OSD_ARR_SIZE / 4).write(2);
            let b = Block { base: buf.as_mut_ptr(), len: buf.len() };
            let slot1 = buf.as_ptr().add(slots + slot_size);

            // Long string (> 4096, < 32768) goes to szOSDEx2 and keeps szOSD / szOSDEx NUL-terminated.
            let long = "x".repeat(5000);
            assert_eq!(b.show(&long), Some(1));
            assert_eq!(*slot1, 0);
            assert_eq!(*slot1.add(OSD_TEXT_EX), 0);
            assert_eq!(
                std::slice::from_raw_parts(slot1.add(OSD_TEXT_EX2), long.len() + 1),
                [long.as_bytes(), b"\0"].concat().as_slice()
            );

            // Subsequent short string moves back to szOSDEx and NUL-terminates szOSDEx2.
            assert_eq!(b.show("short"), Some(2));
            assert_eq!(*slot1, 0);
            assert_eq!(*slot1.add(OSD_TEXT_EX2), 0);
            assert_eq!(std::slice::from_raw_parts(slot1.add(OSD_TEXT_EX), 6), b"short\0");

            // Oversized string (>= 32768) returns None cleanly without truncating or holding lock.
            let too_long = "y".repeat(OSD_TEXT_EX2_LEN);
            assert_eq!(b.show(&too_long), None);
            assert_eq!(b.u32(H_BUSY), 0);
        }
    }

    #[test]
    fn axis_pieces_covers_exact_pixels_without_overlap_or_gap() {
        for z in 1..=4u32 {
            let solid = 2 * z + 2;
            let g = 100u32;
            let pad = (z - 1).max(1);
            for p in -10..=10i32 {
                for len in z..=30u32 {
                    let (pieces, n) = axis_pieces(p, len, g, solid, z);
                    assert!((1..=3).contains(&n));
                    let mut covered = vec![0u32; (len + 4 * z) as usize];
                    let base = pieces[0].0 * z as i32;
                    for &(t, d, s, span) in &pieces[..n] {
                        assert!(d > 0 && span > 0);
                        assert!(s >= g - pad && s + span <= g + solid + pad, "in pad bounds");
                        let screen_start = t * z as i32;
                        let screen_w = d * z;
                        for px_off in 0..screen_w {
                            let sx = s + (px_off * span) / screen_w;
                            let opaque = sx >= g && sx < g + solid;
                            if opaque {
                                let idx = (screen_start + px_off as i32 - base) as usize;
                                covered[idx] += 1;
                            }
                        }
                    }
                    let start_idx = (p - base) as usize;
                    assert!(covered[..start_idx].iter().all(|&c| c == 0));
                    assert!(covered[start_idx..start_idx + len as usize].iter().all(|&c| c == 1));
                    assert!(covered[start_idx + len as usize..].iter().all(|&c| c == 0));
                }
            }
        }
    }

    #[test]
    fn static_atlas_composes_hud_frame_with_static_li_and_alternating_layers() {
        let temp = std::env::temp_dir().join("CorePilot-rtss");
        let _ = std::fs::create_dir_all(&temp);
        let atlas_path = temp.join(format!("test-atlas-{}.png", std::process::id()));

        let mut shapes = hud::shape_metrics(1.0);
        shapes.bar_w = 3;
        shapes.dash = (7, 2);
        shapes.hair_h = 12;
        shapes.hatch_w = 12;

        // Exercise both horizontal capsule (z=3, odd h_cap=31) and vertical right-bar frames.
        for (h_cap, z) in [(31u32, 3u32), (0u32, 3u32), (28u32, 1u32), (31u32, 4u32)] {
            let mut b = AtlasBuilder::new(
                AtlasKey { scale_bits: 1.0f32.to_bits(), zoom: z, h_cap },
                [10.0; 4],
                shapes,
            );
            b.add_glyph(HudFont::Hero, "1", (8, 16), (0, 1), vec![255; 8 * 16]);
            b.add_glyph(HudFont::Value, "9", (6, 12), (0, 1), vec![200; 6 * 12]);
            b.add_glyph(HudFont::Label, "F", (5, 10), (0, 0), vec![220; 5 * 10]);
            b.add_glyph(HudFont::Unit, "%", (7, 10), (0, 0), vec![180; 7 * 10]);
            b.add_shape(ShapeSlot::Dash, (7, 2), (0, 0), vec![255; 7 * 2]);
            b.add_shape(ShapeSlot::Hair, (1, 12), (0, 0), vec![255; 12]);
            b.add_shape(ShapeSlot::ArrowUp, (6, 5), (0, 0), vec![255; 6 * 5]);
            b.add_shape(ShapeSlot::ArrowDown, (6, 5), (0, 0), vec![255; 6 * 5]);
            if h_cap > 0 {
                let r = h_cap.div_ceil(2);
                b.add_shape(ShapeSlot::Hatch, (12, h_cap), (0, 0), vec![128; 12 * h_cap as usize]);
                b.add_shape(ShapeSlot::CapLeft, (r + z, h_cap), (0, 0), vec![255; (r + z) as usize * h_cap as usize]);
                b.add_shape(ShapeSlot::CapRight, (r + z, h_cap), (0, 0), vec![255; (r + z) as usize * h_cap as usize]);
            }
            let atlas = b.finish(atlas_path.clone()).expect("fits in atlas");
            assert!(atlas.cap_left.is_some() == (h_cap > 0));

            // Decode PNG header to verify square-tier padding rules (<= 512 x <= 512).
            let raw = std::fs::read(&atlas.path).unwrap();
            let (pw, ph) = (
                u32::from_be_bytes(raw[16..20].try_into().unwrap()),
                u32::from_be_bytes(raw[20..24].try_into().unwrap()),
            );
            assert!(pw <= ATLAS_MAX && ph >= ATLAS_MIN && ph <= ATLAS_MAX);

            let mut frame = HudFrame {
                width: 120.0,
                height: if h_cap > 0 { h_cap as f32 } else { 64.0 },
                text: "19F%".to_owned(),
                cmds: vec![
                    if h_cap > 0 {
                        HudCmd::Capsule { x: 0.0, y: 0.0, w: 120.0, h: h_cap as f32, rgba: 0x1919_198C }
                    } else {
                        HudCmd::Rect { x: 0.0, y: 0.0, w: 120.0, h: 64.0, rgba: 0x1919_198C }
                    },
                    HudCmd::Rect { x: if h_cap > 0 { 16.0 } else { 117.0 }, y: 0.0, w: 3.0, h: if h_cap > 0 { h_cap as f32 } else { 64.0 }, rgba: 0xFFEE_00FF },
                    HudCmd::Rect { x: 50.0, y: 18.0, w: 7.0, h: 2.0, rgba: 0xE8E8_E896 },
                    HudCmd::Tri { a: [42.0, 12.0], b: [48.0, 17.0], c: [39.0, 17.0], rgba: 0xE8E8_E896 },
                    HudCmd::Text { x: 30.0, baseline: 21.0, font: HudFont::Hero, rgba: hud::SHADOW_RGBA, start: 0, len: 1 },
                    HudCmd::Text { x: 30.0, baseline: 20.0, font: HudFont::Hero, rgba: 0xEEEE_EEFF, start: 0, len: 1 },
                    HudCmd::Text { x: 60.0, baseline: 20.0, font: HudFont::Value, rgba: 0xFF76_00FF, start: 1, len: 1 },
                    HudCmd::Text { x: 70.0, baseline: 20.0, font: HudFont::Label, rgba: 0xE8E8_E896, start: 2, len: 1 },
                    HudCmd::Text { x: 80.0, baseline: 20.0, font: HudFont::Unit, rgba: 0xE8E8_E896, start: 3, len: 1 },
                ],
            };
            if h_cap > 0 {
                frame.cmds.push(HudCmd::Line { x0: 40.0, y0: 9.0, x1: 40.0, y1: 21.0, width: 1.0, rgba: 0xFFFF_FF1E });
                frame.cmds.push(HudCmd::Line { x0: 108.0, y0: 4.0, x1: 112.0, y1: 0.0, width: 1.0, rgba: 0xFFFF_FF1E });
            }

            let out = atlas.compose(&frame, (1136, 22)).expect("compose ok");
            assert_eq!(out.matches("<LI=").count(), 1);
            assert!(out.contains("<C=8C191919>"), "RRGGBBAA -> AARRGGBB");
            assert!(out.contains("<C=FFFFEE00>"));
            assert!(out.contains("<C=E0000000>"), "shadow batch before fg");
            assert!(out.contains("<C=FFFF7600>"));
            let shadow_pos = out.find("<C=E0000000>").unwrap();
            let fg_pos = out.find("<C=FFEEEEEE>").unwrap();
            assert!(shadow_pos < fg_pos, "shadows drawn before foreground text");
            // Layers strictly alternate between <L254> and <L255> across every sprite.
            let layers: Vec<&str> = out.match_indices("<L25").map(|(i, _)| &out[i..i + 6]).collect();
            assert!(layers.len() > 4);
            for (i, &l) in layers.iter().enumerate() {
                assert_eq!(l, if i & 1 == 0 { "<L254>" } else { "<L255>" });
            }
            if let Some(cr) = &atlas.cap_right {
                // Verify capsule right-cap crop formula stays strictly inside [cr.gx, cr.gx + cr.gw + pad].
                let r = h_cap.div_ceil(2);
                let end_x = 1136 + 120i32;
                let zi = z as i32;
                let split_r = (end_x - r as i32).div_euclid(zi);
                let extra_r = ((end_x - r as i32) - split_r * zi) as u32;
                let dr = (ceil_div_i32(end_x, zi) - split_r) as u32;
                let sx = cr.gx + z - extra_r;
                let pad = (z - 1).max(1);
                assert!(sx >= cr.gx && sx + dr * z <= cr.gx + cr.gw + pad);
            }
            drop(atlas);
            assert!(!atlas_path.exists(), "Drop cleans up atlas PNG");
        }
    }

    #[test]
    fn layout_offsets_match_the_header() {
        assert_eq!(SIGNATURE, 0x5254_5353);
        // dwProcessID, szName[260], then dwFlags .. dwOSDPixel: 15 DWORDs after dwFlags.
        assert_eq!(APP_FLAGS, 264);
        assert_eq!(APP_FRAMES, 276);
        assert_eq!(APP_OSD_PIXEL, 324);
        assert_eq!(APP_OSD_FRAME, 332);
        assert_eq!(OSD_TEXT_EX2, 0x41200);
        assert_eq!(APP_RES_X, 9224);
        assert_eq!(APP_RES_Y, 9228);
        assert_eq!(cstr(b"CorePilot\0junk"), OWNER);
    }
}
