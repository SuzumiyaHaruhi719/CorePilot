//! NVAPI-based GPU clock offsets, V/F curve undervolting, and core voltage
//! telemetry/control — the real Afterburner-style tuning that NVML cannot do.
//!
//! NVML can only *lock/cap* clocks (and a range-lock cripples GeForce to its
//! minimum); NVAPI's `pstate20` interface applies +/- MHz offsets, while the
//! client V/F curve interface (`ClockClientClkVfPoints*`) reads and shapes
//! individual voltage-frequency points so we can flatten the top of the curve
//! at a target voltage cap (undervolting) without sacrificing idle downclocking.
//!
//! Loads `nvapi64.dll` (ships with the NVIDIA driver). Requires admin (the app
//! runs elevated). Everything degrades gracefully: if NVAPI is unavailable or
//! there's no NVIDIA GPU, calls return `Err`/false/`None` and never panic.

use std::sync::OnceLock;

use nvapi::sys::handles::NvPhysicalGpuHandle;
use nvapi::sys::nvapi::nvapi_QueryInterface;
use nvapi::sys::status_result;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// NVAPI is initialized once per process (it's a global library).
static NVAPI_OK: Lazy<bool> = Lazy::new(|| nvapi::initialize().is_ok());

/// Serialize all NVAPI mutations and multi-step V/F reads across background threads.
static NVAPI_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

/// Cached V/F curve snapshot so 1 Hz polling never re-reads the 88 KB VFP curve.
static VF_CACHE: Lazy<Mutex<Option<VfCurveSnapshot>>> = Lazy::new(|| Mutex::new(None));

/// Safe-ish offset bounds (MHz). The GPU/driver clamps further; these keep the
/// UI sane. Negative = underclock (efficiency), positive = overclock.
pub const CORE_MIN: i32 = -500;
pub const CORE_MAX: i32 = 1000;
pub const MEM_MIN: i32 = -2000;
pub const MEM_MAX: i32 = 3000;

/// Sensible voltage-cap UI bounds (mV) intersected with hardware V/F points.
const VOLT_CAP_FLOOR_MV: u32 = 750;
const VOLT_CAP_CEIL_MV: u32 = 1200;

// Undocumented NVAPI function IDs queried via `nvapi_QueryInterface`.
const ID_GET_CURRENT_VOLTAGE: u32 = 0x465F_9BCF;
const ID_GET_CORE_VOLTAGE_BOOST_PCT: u32 = 0x9DF2_3CA1;
const ID_SET_CORE_VOLTAGE_BOOST_PCT: u32 = 0xB930_6D9B;
const ID_GET_CLOCK_BOOST_MASK: u32 = 0x507B_4B59;
const ID_GET_VFP_CURVE: u32 = 0x2153_7AD4;
const ID_GET_CLOCK_BOOST_TABLE: u32 = 0x23F1_B133;
const ID_SET_CLOCK_BOOST_TABLE: u32 = 0x0733_E009;
const ID_GET_CLOCK_BOOST_RANGES: u32 = 0x64B4_3A6A;

const MAX_VFP_POINTS: usize = 255;

const SIZE_CURRENT_VOLTAGE: usize = 0x4C;
const SIZE_VOLT_BOOST_PCT: usize = 0x28;
const SIZE_CLOCK_MASK: usize = 0x182C;
const SIZE_CLOCK_TABLE: usize = 0x2420;
const SIZE_VFP_V1: usize = 0x1C28;
const SIZE_VFP_V3: usize = 0x15B0C;
const SIZE_CLOCK_RANGES: usize = 2344;

const _: () = assert!(
    std::mem::size_of::<NvPhysicalGpuHandle>() == std::mem::size_of::<*const std::ffi::c_void>()
);

type NvGpuBufFn = unsafe extern "C" fn(*const std::ffi::c_void, *mut u8) -> i32;

/// One editable core point on the GPU's Voltage-Frequency (V/F) curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VfPoint {
    pub index: u16,
    pub voltage_mv: u32,
    pub base_mhz: u32,
    pub delta_mhz: i32,
}

/// Cached snapshot of the GPU's V/F curve, hardware cap bounds, and voltage boost.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VfCurveSnapshot {
    pub supported: bool,
    pub supports_voltage_boost: bool,
    pub voltage_boost_pct: u32,
    pub cap_min_mv: u32,
    pub cap_max_mv: u32,
    pub delta_min_khz: i32,
    pub delta_max_khz: i32,
    pub active_core_offset_mhz: i32,
    pub active_voltage_cap_mv: Option<u32>,
    pub points: Vec<VfPoint>,
}

const fn nv_ver(ver: u32, size: usize) -> u32 {
    (ver << 16) | (size as u32)
}

fn clamp(v: i32, lo: i32, hi: i32) -> i32 {
    v.clamp(lo, hi)
}

fn round_up_5(v: u32) -> u32 {
    v.div_ceil(5) * 5
}

fn round_down_5(v: u32) -> u32 {
    (v / 5) * 5
}

fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn read_i32_le(buf: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn write_u32_le(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

fn write_i32_le(buf: &mut [u8], off: usize, val: i32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

fn mask_bit(mask: &[u8], idx: usize) -> bool {
    let byte = idx / 8;
    let bit = idx % 8;
    mask.get(byte).is_some_and(|b| (b & (1 << bit)) != 0)
}

fn query_gpu_buf_fn(slot: &OnceLock<Option<NvGpuBufFn>>, id: u32) -> Result<NvGpuBufFn, String> {
    let fn_opt = *slot.get_or_init(|| {
        nvapi_QueryInterface(id)
            .ok()
            .filter(|&ptr| ptr != 0)
            .map(|ptr| unsafe { std::mem::transmute::<usize, NvGpuBufFn>(ptr) })
    });
    fn_opt.ok_or_else(|| format!("NVAPI function 0x{id:08x} unavailable"))
}

fn call_nv_buf(
    handle: NvPhysicalGpuHandle,
    slot: &OnceLock<Option<NvGpuBufFn>>,
    id: u32,
    ver: u32,
    buf: &mut [u8],
) -> Result<(), String> {
    let func = query_gpu_buf_fn(slot, id)?;
    write_u32_le(buf, 0, nv_ver(ver, buf.len()));
    let raw_handle: *const std::ffi::c_void = unsafe { std::mem::transmute(handle) };
    let rc = unsafe { func(raw_handle, buf.as_mut_ptr()) };
    status_result(rc).map_err(|e| format!("NVAPI 0x{id:08x} failed: {e}"))
}

fn fn_get_current_voltage() -> &'static OnceLock<Option<NvGpuBufFn>> {
    static SLOT: OnceLock<Option<NvGpuBufFn>> = OnceLock::new();
    &SLOT
}

fn fn_get_volt_boost() -> &'static OnceLock<Option<NvGpuBufFn>> {
    static SLOT: OnceLock<Option<NvGpuBufFn>> = OnceLock::new();
    &SLOT
}

fn fn_set_volt_boost() -> &'static OnceLock<Option<NvGpuBufFn>> {
    static SLOT: OnceLock<Option<NvGpuBufFn>> = OnceLock::new();
    &SLOT
}

fn fn_get_clock_mask() -> &'static OnceLock<Option<NvGpuBufFn>> {
    static SLOT: OnceLock<Option<NvGpuBufFn>> = OnceLock::new();
    &SLOT
}

fn fn_get_vfp_curve() -> &'static OnceLock<Option<NvGpuBufFn>> {
    static SLOT: OnceLock<Option<NvGpuBufFn>> = OnceLock::new();
    &SLOT
}

fn fn_get_clock_table() -> &'static OnceLock<Option<NvGpuBufFn>> {
    static SLOT: OnceLock<Option<NvGpuBufFn>> = OnceLock::new();
    &SLOT
}

fn fn_set_clock_table() -> &'static OnceLock<Option<NvGpuBufFn>> {
    static SLOT: OnceLock<Option<NvGpuBufFn>> = OnceLock::new();
    &SLOT
}

fn fn_get_clock_ranges() -> &'static OnceLock<Option<NvGpuBufFn>> {
    static SLOT: OnceLock<Option<NvGpuBufFn>> = OnceLock::new();
    &SLOT
}

/// Whether NVAPI overclocking is available on this machine.
pub fn available() -> bool {
    *NVAPI_OK
}

/// `(core_min, core_max, mem_min, mem_max)` offset bounds in MHz.
pub fn ranges() -> (i32, i32, i32, i32) {
    (CORE_MIN, CORE_MAX, MEM_MIN, MEM_MAX)
}

fn first_gpu() -> Result<nvapi::PhysicalGpu, String> {
    if !*NVAPI_OK {
        return Err("NVAPI unavailable".into());
    }
    nvapi::PhysicalGpu::enumerate()
        .map_err(|e| format!("NVAPI enumerate failed: {e:?}"))?
        .into_iter()
        .next()
        .ok_or_else(|| "no NVIDIA GPU".into())
}

/// Derive safe 5 mV-stepped voltage-cap slider bounds from the V/F curve.
pub fn derive_cap_bounds(points: &[VfPoint]) -> (u32, u32) {
    let Some(first) = points.first() else {
        return (VOLT_CAP_FLOOR_MV, 1150);
    };
    let Some(last) = points.last() else {
        return (VOLT_CAP_FLOOR_MV, 1150);
    };
    let v_lo = first.voltage_mv;
    let v_hi = last.voltage_mv.max(v_lo);
    let min_mv = round_up_5(v_lo.max(VOLT_CAP_FLOOR_MV)).min(round_down_5(v_hi));
    let max_mv = round_down_5(v_hi.min(VOLT_CAP_CEIL_MV)).max(min_mv + 5);
    (min_mv, max_mv)
}

/// Compute per-point `(table_index, delta_khz)` values to either apply a uniform
/// core offset (`voltage_cap_mv == None`) or flatten the V/F curve at `cap_mv`.
pub fn compute_vf_deltas(
    points: &[VfPoint],
    core_offset_mhz: i32,
    voltage_cap_mv: Option<u32>,
    delta_min_khz: i32,
    delta_max_khz: i32,
) -> Vec<(usize, i32)> {
    if points.is_empty() {
        return Vec::new();
    }
    let lo_khz = i64::from(delta_min_khz.min(delta_max_khz));
    let hi_khz = i64::from(delta_min_khz.max(delta_max_khz));
    let off_khz = i64::from(core_offset_mhz) * 1000;

    let Some(cap_mv) = voltage_cap_mv else {
        let uniform = off_khz.clamp(lo_khz, hi_khz) as i32;
        return points
            .iter()
            .map(|p| (usize::from(p.index), uniform))
            .collect();
    };

    let anchor = points
        .iter()
        .rfind(|p| p.voltage_mv <= cap_mv)
        .unwrap_or(&points[0]);
    let target_khz = (i64::from(anchor.base_mhz) * 1000 + off_khz).max(0);

    points
        .iter()
        .map(|p| {
            let base_khz = i64::from(p.base_mhz) * 1000;
            let raw_delta = if p.voltage_mv <= cap_mv {
                let eff = (base_khz + off_khz).min(target_khz);
                eff - base_khz
            } else {
                target_khz - base_khz
            };
            let clamped = raw_delta.clamp(lo_khz, hi_khz) as i32;
            (usize::from(p.index), clamped)
        })
        .collect()
}

/// Estimate `(effective_peak_mhz, stock_mhz_at_cap)` for a draft offset + cap.
pub fn preview_peak_mhz(
    points: &[VfPoint],
    core_offset_mhz: i32,
    voltage_cap_mv: u32,
) -> Option<(u32, u32)> {
    let anchor = points
        .iter()
        .rfind(|p| p.voltage_mv <= voltage_cap_mv)
        .or_else(|| points.first())?;
    let stock_mhz = anchor.base_mhz;
    let eff_mhz = (i64::from(stock_mhz) + i64::from(core_offset_mhz)).max(0) as u32;
    Some((eff_mhz, stock_mhz))
}

/// Infer `(baseline_core_offset_mhz, active_voltage_cap_mv)` from an existing
/// live V/F curve. Assumes `points` are sorted by ascending `voltage_mv`.
pub fn infer_active_curve_state(points: &[VfPoint]) -> (i32, Option<u32>) {
    let Some(first) = points.first() else {
        return (0, None);
    };
    let baseline = first.delta_mhz;
    let Some(drop_idx) = points.iter().position(|p| p.delta_mhz < baseline - 10) else {
        return (baseline, None);
    };
    if drop_idx == 0 {
        return (baseline, None);
    }
    let knee = points[drop_idx - 1];
    let knee_eff = knee.base_mhz as i32 + knee.delta_mhz;
    let is_plateau = points[drop_idx..].iter().all(|p| {
        let eff = p.base_mhz as i32 + p.delta_mhz;
        p.delta_mhz < baseline - 10 && ((eff - knee_eff).abs() <= 20 || p.delta_mhz <= -990)
    });
    if is_plateau {
        (baseline, Some(knee.voltage_mv))
    } else {
        (baseline, None)
    }
}

/// Lightweight 1 Hz read of live GPU core voltage in millivolts (`mV`).
pub fn current_voltage_mv() -> Option<u32> {
    if !*NVAPI_OK {
        return None;
    }
    let _guard = NVAPI_LOCK.lock();
    let gpu = first_gpu().ok()?;
    let handle = *gpu.handle();
    let mut buf = [0u8; SIZE_CURRENT_VOLTAGE];
    call_nv_buf(
        handle,
        fn_get_current_voltage(),
        ID_GET_CURRENT_VOLTAGE,
        1,
        &mut buf,
    )
    .ok()?;
    let uv = read_u32_le(&buf, 0x28);
    (100_000..=2_000_000)
        .contains(&uv)
        .then_some((uv + 500) / 1000)
}

fn read_voltage_boost_pct(handle: NvPhysicalGpuHandle) -> Option<u32> {
    let mut buf = [0u8; SIZE_VOLT_BOOST_PCT];
    call_nv_buf(
        handle,
        fn_get_volt_boost(),
        ID_GET_CORE_VOLTAGE_BOOST_PCT,
        1,
        &mut buf,
    )
    .ok()?;
    Some(read_u32_le(&buf, 0x04).min(100))
}

fn read_clock_boost_ranges(handle: NvPhysicalGpuHandle) -> (i32, i32) {
    let fallback = (CORE_MIN * 1000, CORE_MAX * 1000);
    let mut buf = vec![0u8; SIZE_CLOCK_RANGES];
    if call_nv_buf(
        handle,
        fn_get_clock_ranges(),
        ID_GET_CLOCK_BOOST_RANGES,
        1,
        &mut buf,
    )
    .is_err()
    {
        return fallback;
    }
    let num = read_u32_le(&buf, 4).min(32) as usize;
    for i in 0..num {
        let off = 40 + i * 72;
        if off + 48 > buf.len() {
            break;
        }
        let clk_type = read_u32_le(&buf, off + 4);
        let range_max = read_i32_le(&buf, off + 40);
        let range_min = read_i32_le(&buf, off + 44);
        if clk_type == 0 && range_max > range_min {
            return (range_min, range_max);
        }
    }
    fallback
}

struct RawVfData {
    mask_bytes: [u8; 32],
    editable_core: Vec<usize>,
    table_buf: Vec<u8>,
    delta_min_khz: i32,
    delta_max_khz: i32,
    points: Vec<VfPoint>,
}

fn read_raw_vf_locked(handle: NvPhysicalGpuHandle) -> Result<RawVfData, String> {
    let mut mask_buf = vec![0u8; SIZE_CLOCK_MASK];
    call_nv_buf(
        handle,
        fn_get_clock_mask(),
        ID_GET_CLOCK_BOOST_MASK,
        1,
        &mut mask_buf,
    )?;

    let mut mask_bytes = [0u8; 32];
    mask_bytes.copy_from_slice(&mask_buf[4..36]);

    let mut editable_core = Vec::with_capacity(128);
    for i in 0..MAX_VFP_POINTS {
        if !mask_bit(&mask_bytes, i) {
            continue;
        }
        let off = 68 + i * 24;
        let u0 = read_u32_le(&mask_buf, off);
        let u1 = read_u32_le(&mask_buf, off + 4);
        let u5 = read_u32_le(&mask_buf, off + 20);
        // Turing/Ampere/Ada/Blackwell mark editable core points with u0==0 && u1==1;
        // Pascal marks them with u0==0 && u5==1. Memory entries have u0==1 or u1==u5==0.
        if u0 == 0 && (u1 == 1 || u5 == 1) {
            editable_core.push(i);
        }
    }
    if editable_core.is_empty() {
        return Err("no editable core V/F points reported by NVAPI".into());
    }

    let mut table_buf = vec![0u8; SIZE_CLOCK_TABLE];
    table_buf[4..36].copy_from_slice(&mask_bytes);
    call_nv_buf(
        handle,
        fn_get_clock_table(),
        ID_GET_CLOCK_BOOST_TABLE,
        1,
        &mut table_buf,
    )?;

    let mut vfp_v3 = vec![0u8; SIZE_VFP_V3];
    vfp_v3[4..36].copy_from_slice(&mask_bytes);
    let mut points = Vec::with_capacity(editable_core.len());

    if call_nv_buf(handle, fn_get_vfp_curve(), ID_GET_VFP_CURVE, 3, &mut vfp_v3).is_ok() {
        for &idx in &editable_core {
            let voff = 0x68 + idx * 348;
            let toff = 68 + idx * 36;
            let typ = read_u32_le(&vfp_v3, voff);
            let volt_uv = read_u32_le(&vfp_v3, voff + 8);
            let base_khz = read_u32_le(&vfp_v3, voff + 12);
            let delta_khz = read_i32_le(&table_buf, toff + 20);
            if typ == 0 && volt_uv > 0 && base_khz > 0 {
                points.push(VfPoint {
                    index: idx as u16,
                    voltage_mv: (volt_uv + 500) / 1000,
                    base_mhz: (base_khz + 500) / 1000,
                    delta_mhz: (delta_khz + if delta_khz >= 0 { 500 } else { -500 }) / 1000,
                });
            }
        }
    } else {
        let mut vfp_v1 = vec![0u8; SIZE_VFP_V1];
        vfp_v1[4..36].copy_from_slice(&mask_bytes);
        call_nv_buf(handle, fn_get_vfp_curve(), ID_GET_VFP_CURVE, 1, &mut vfp_v1)?;
        for &idx in &editable_core {
            let voff = 68 + idx * 28;
            let toff = 68 + idx * 36;
            let typ = read_u32_le(&vfp_v1, voff);
            let nom_khz = read_u32_le(&vfp_v1, voff + 4);
            let volt_uv = read_u32_le(&vfp_v1, voff + 8);
            let delta_khz = read_i32_le(&table_buf, toff + 20);
            let base_khz = (i64::from(nom_khz) - i64::from(delta_khz)).max(0) as u32;
            if typ == 0 && volt_uv > 0 && base_khz > 0 {
                points.push(VfPoint {
                    index: idx as u16,
                    voltage_mv: (volt_uv + 500) / 1000,
                    base_mhz: (base_khz + 500) / 1000,
                    delta_mhz: (delta_khz + if delta_khz >= 0 { 500 } else { -500 }) / 1000,
                });
            }
        }
    }

    if points.is_empty() {
        return Err("V/F curve contained no valid core voltage points".into());
    }
    points.sort_by_key(|p| (p.voltage_mv, p.index));

    let (delta_min_khz, delta_max_khz) = read_clock_boost_ranges(handle);

    Ok(RawVfData {
        mask_bytes,
        editable_core,
        table_buf,
        delta_min_khz,
        delta_max_khz,
        points,
    })
}

fn build_snapshot_from_raw(handle: NvPhysicalGpuHandle, raw: Option<RawVfData>) -> VfCurveSnapshot {
    let volt_boost = read_voltage_boost_pct(handle);
    let mut snap = VfCurveSnapshot {
        supports_voltage_boost: volt_boost.is_some(),
        voltage_boost_pct: volt_boost.unwrap_or(0),
        ..Default::default()
    };
    if let Some(raw) = raw {
        let (cap_min_mv, cap_max_mv) = derive_cap_bounds(&raw.points);
        let (active_core_offset_mhz, active_voltage_cap_mv) = infer_active_curve_state(&raw.points);
        snap.supported = true;
        snap.cap_min_mv = cap_min_mv;
        snap.cap_max_mv = cap_max_mv;
        snap.delta_min_khz = raw.delta_min_khz;
        snap.delta_max_khz = raw.delta_max_khz;
        snap.active_core_offset_mhz = active_core_offset_mhz;
        snap.active_voltage_cap_mv = active_voltage_cap_mv;
        snap.points = raw.points;
    }
    snap
}

/// Return the cached V/F curve snapshot, querying hardware lazily on first call.
pub fn vf_curve_snapshot() -> VfCurveSnapshot {
    if let Some(cached) = VF_CACHE.lock().clone() {
        return cached;
    }
    refresh_vf_curve_snapshot()
}

/// Re-read the GPU's V/F curve and voltage boost status from hardware and update cache.
pub fn refresh_vf_curve_snapshot() -> VfCurveSnapshot {
    if !*NVAPI_OK {
        let empty = VfCurveSnapshot::default();
        *VF_CACHE.lock() = Some(empty.clone());
        return empty;
    }
    let snap = {
        let _guard = NVAPI_LOCK.lock();
        match first_gpu() {
            Ok(gpu) => {
                let handle = *gpu.handle();
                let raw = read_raw_vf_locked(handle).ok();
                build_snapshot_from_raw(handle, raw)
            }
            Err(_) => VfCurveSnapshot::default(),
        }
    };
    *VF_CACHE.lock() = Some(snap.clone());
    snap
}

/// Clear the cached V/F snapshot (e.g. after NVML/driver re-initialization).
pub fn invalidate_vf_cache() {
    *VF_CACHE.lock() = None;
}

/// Apply core voltage boost percentage (`0..=100`).
pub fn set_voltage_boost_pct(pct: u32) -> Result<(), String> {
    let clamped = pct.min(100);
    {
        let _guard = NVAPI_LOCK.lock();
        let gpu = first_gpu()?;
        let handle = *gpu.handle();
        let mut buf = [0u8; SIZE_VOLT_BOOST_PCT];
        write_u32_le(&mut buf, 4, clamped);
        call_nv_buf(
            handle,
            fn_set_volt_boost(),
            ID_SET_CORE_VOLTAGE_BOOST_PCT,
            1,
            &mut buf,
        )?;
    }
    if let Some(cached) = VF_CACHE.lock().as_mut() {
        cached.voltage_boost_pct = clamped;
        cached.supports_voltage_boost = true;
    }
    Ok(())
}

fn set_core_offset_locked(gpu: &nvapi::PhysicalGpu, mhz: i32) -> Result<(), String> {
    let delta = nvapi::KilohertzDelta(clamp(mhz, CORE_MIN, CORE_MAX) * 1000);
    gpu.set_pstates(std::iter::once((
        nvapi::PState::P0,
        nvapi::ClockDomain::Graphics,
        delta,
    )))
    .map_err(|e| format!("set core offset failed: {e:?}"))
}

fn set_mem_offset_locked(gpu: &nvapi::PhysicalGpu, mhz: i32) -> Result<(), String> {
    let delta = nvapi::KilohertzDelta(clamp(mhz, MEM_MIN, MEM_MAX) * 1000);
    gpu.set_pstates(std::iter::once((
        nvapi::PState::P0,
        nvapi::ClockDomain::Memory,
        delta,
    )))
    .map_err(|e| format!("set mem offset failed: {e:?}"))
}

/// Apply a core (graphics) clock offset in MHz on the P0 performance state.
pub fn set_core_offset(mhz: i32) -> Result<(), String> {
    {
        let _guard = NVAPI_LOCK.lock();
        let gpu = first_gpu()?;
        set_core_offset_locked(&gpu, mhz)?;
    }
    let _ = refresh_vf_curve_snapshot();
    Ok(())
}

/// Apply a memory clock offset in MHz on the P0 performance state.
pub fn set_mem_offset(mhz: i32) -> Result<(), String> {
    {
        let _guard = NVAPI_LOCK.lock();
        let gpu = first_gpu()?;
        set_mem_offset_locked(&gpu, mhz)?;
    }
    let _ = refresh_vf_curve_snapshot();
    Ok(())
}

/// Apply core clock offset and/or V/F curve voltage cap cleanly.
///
/// When `voltage_cap_mv` is `Some(cap_mv)`, flattens the core V/F curve above
/// `cap_mv` via Read-Modify-Write on `SetClockBoostTable`. Leaving
/// `core_offset_mhz == None` preserves the current baseline offset below `cap_mv`.
/// When `voltage_cap_mv` is `None` and `core_offset_mhz` is `Some(off)`, uses
/// `SetPstates20` which cleanly removes any previous V/F plateau.
pub fn apply_core_vf(core_offset_mhz: Option<i32>, voltage_cap_mv: Option<u32>) -> Result<(), String> {
    if core_offset_mhz.is_none() && voltage_cap_mv.is_none() {
        return Ok(());
    }
    {
        let _guard = NVAPI_LOCK.lock();
        let gpu = first_gpu()?;
        let handle = *gpu.handle();
        if let Some(cap_mv) = voltage_cap_mv {
            let mut raw = read_raw_vf_locked(handle)?;
            let eff_offset = core_offset_mhz.unwrap_or_else(|| {
                raw.points
                    .first()
                    .map_or(0, |p| p.delta_mhz)
                    .clamp(CORE_MIN, CORE_MAX)
            });
            let (min_mv, max_mv) = derive_cap_bounds(&raw.points);
            let clamped_cap = cap_mv.clamp(min_mv, max_mv);
            let deltas = compute_vf_deltas(
                &raw.points,
                eff_offset,
                Some(clamped_cap),
                raw.delta_min_khz,
                raw.delta_max_khz,
            );
            raw.table_buf[4..36].copy_from_slice(&raw.mask_bytes);
            for (idx, delta_khz) in deltas {
                if idx >= MAX_VFP_POINTS || !raw.editable_core.contains(&idx) {
                    continue;
                }
                let off = 68 + idx * 36;
                if read_u32_le(&raw.table_buf, off) == 0 {
                    write_i32_le(&mut raw.table_buf, off + 20, delta_khz);
                }
            }
            call_nv_buf(
                handle,
                fn_set_clock_table(),
                ID_SET_CLOCK_BOOST_TABLE,
                1,
                &mut raw.table_buf,
            )?;
        } else if let Some(off) = core_offset_mhz {
            set_core_offset_locked(&gpu, off)?;
        }
    }
    let _ = refresh_vf_curve_snapshot();
    Ok(())
}

/// Reset core voltage boost, V/F curve offsets, and P0 core/memory offsets to stock.
pub fn reset_voltage_and_vf() -> Result<(), String> {
    let core_res = {
        let _guard = NVAPI_LOCK.lock();
        let gpu = first_gpu()?;
        let handle = *gpu.handle();

        // Best-effort reset of voltage boost % to 0 when supported.
        let mut vb_buf = [0u8; SIZE_VOLT_BOOST_PCT];
        write_u32_le(&mut vb_buf, 4, 0);
        let _ = call_nv_buf(
            handle,
            fn_set_volt_boost(),
            ID_SET_CORE_VOLTAGE_BOOST_PCT,
            1,
            &mut vb_buf,
        );

        // Zero all editable core points on the V/F table via Read-Modify-Write.
        if let Ok(mut raw) = read_raw_vf_locked(handle) {
            raw.table_buf[4..36].copy_from_slice(&raw.mask_bytes);
            for &idx in &raw.editable_core {
                let off = 68 + idx * 36;
                if read_u32_le(&raw.table_buf, off) == 0 {
                    write_i32_le(&mut raw.table_buf, off + 20, 0);
                }
            }
            let _ = call_nv_buf(
                handle,
                fn_set_clock_table(),
                ID_SET_CLOCK_BOOST_TABLE,
                1,
                &mut raw.table_buf,
            );
        }

        let core_res = set_core_offset_locked(&gpu, 0);
        let _ = set_mem_offset_locked(&gpu, 0);
        core_res
    };
    let _ = refresh_vf_curve_snapshot();
    core_res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rtx4090_curve() -> Vec<VfPoint> {
        // 127 points spanning 450 mV .. 1240 mV, 255 MHz .. 2925 MHz (15 MHz / ~6.2 mV steps).
        (0..127)
            .map(|i| {
                let voltage_mv = 450 + ((i as u32) * 790) / 126;
                let base_mhz = 255 + ((i as u32) * 2670) / 126;
                VfPoint {
                    index: i as u16,
                    voltage_mv,
                    base_mhz,
                    delta_mhz: 0,
                }
            })
            .collect()
    }

    #[test]
    fn cap_bounds_clamp_to_sane_5mv_range_and_handle_narrow_curves() {
        let pts = sample_rtx4090_curve();
        assert_eq!(derive_cap_bounds(&pts), (750, 1200));

        let narrow = vec![
            VfPoint {
                index: 0,
                voltage_mv: 612,
                base_mhz: 1000,
                delta_mhz: 0,
            },
            VfPoint {
                index: 1,
                voltage_mv: 698,
                base_mhz: 1400,
                delta_mhz: 0,
            },
        ];
        let (lo, hi) = derive_cap_bounds(&narrow);
        assert!(lo < hi);
        assert!(lo.is_multiple_of(5));
        assert!(hi.is_multiple_of(5));
    }

    #[test]
    fn compute_vf_deltas_uniform_and_flattened_undervolt() {
        let pts = sample_rtx4090_curve();
        let uniform = compute_vf_deltas(&pts, 150, None, -1_000_000, 1_000_000);
        assert_eq!(uniform.len(), 127);
        assert!(uniform.iter().all(|&(_, d)| d == 150_000));

        let uv = compute_vf_deltas(&pts, 180, Some(950), -1_000_000, 1_000_000);
        assert_eq!(uv.len(), 127);
        let anchor = pts.iter().rfind(|p| p.voltage_mv <= 950).unwrap();
        let target_khz = (anchor.base_mhz as i32 + 180) * 1000;
        for (p, &(_, delta_khz)) in pts.iter().zip(&uv) {
            let eff_khz = p.base_mhz as i32 * 1000 + delta_khz;
            if p.voltage_mv <= 950 {
                assert_eq!(delta_khz, 180_000);
            } else {
                assert_eq!(eff_khz, target_khz);
                assert!(delta_khz <= 180_000);
            }
            assert!((-1_000_000..=1_000_000).contains(&delta_khz));
        }

        // Verify hardware clamping when a very aggressive drop would exceed rangeMin.
        let extreme = compute_vf_deltas(&pts, -400, Some(750), -1_000_000, 1_000_000);
        assert!(extreme.iter().all(|&(_, d)| (-1_000_000..=1_000_000).contains(&d)));
        assert_eq!(extreme.last().unwrap().1, -1_000_000);
    }

    #[test]
    fn preview_peak_mhz_tracks_anchor_point() {
        let pts = sample_rtx4090_curve();
        let anchor = pts.iter().rfind(|p| p.voltage_mv <= 950).unwrap();
        let (eff, stock) = preview_peak_mhz(&pts, 180, 950).unwrap();
        assert_eq!(stock, anchor.base_mhz);
        assert_eq!(eff, anchor.base_mhz + 180);
    }

    #[test]
    fn infer_active_curve_state_distinguishes_stock_uniform_and_undervolt() {
        let mut pts = sample_rtx4090_curve();
        assert_eq!(infer_active_curve_state(&pts), (0, None));

        for p in &mut pts {
            p.delta_mhz = 120;
        }
        assert_eq!(infer_active_curve_state(&pts), (120, None));

        let deltas = compute_vf_deltas(&pts, 180, Some(950), -1_000_000, 1_000_000);
        for (p, &(_, d_khz)) in pts.iter_mut().zip(&deltas) {
            p.delta_mhz = d_khz / 1000;
        }
        let anchor_mv = pts.iter().rfind(|p| p.voltage_mv <= 950).unwrap().voltage_mv;
        assert_eq!(infer_active_curve_state(&pts), (180, Some(anchor_mv)));
    }
}
