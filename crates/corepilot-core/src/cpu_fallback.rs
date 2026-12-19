//! Driver-free CPU package power and temperature, for machines where the
//! `sensord` sidecar cannot supply them: a laptop without the .NET 8 runtime
//! (sensord's apphost exits at once with 0x80008083), or without the PawnIO
//! driver (LibreHardwareMonitor then reports `cpuPower: 0, cpuTemp: 0`).
//!
//! Nothing here runs where sensord works. Each reading has its own gate, which
//! opens only while sensord has NEVER delivered that reading in this process
//! and either sensord keeps failing to start ([`START_FAILURES_TO_OPEN`]) or it
//! has sent [`BAD_LINES_TO_OPEN`] sample lines without it. The first real
//! reading from sensord closes that gate for the rest of the session, so a
//! sensord value is never replaced by, mixed with or reordered behind one of
//! these. While both gates are closed, [`apply`] is two atomic loads and no PDH
//! query is ever opened.
//!
//! Sources, both Windows' own (no driver of ours, no elevation needed):
//! * power: `\Energy Meter(rapl_package<N>_pkg)\Power`, in mW. The RAPL
//!   package-energy counter LibreHardwareMonitor's "Package" sensor reads,
//!   exposed by Windows' Energy Metering Interface.
//! * temperature: `\Thermal Zone Information(*)\High Precision Temperature`, in
//!   tenths of a kelvin. The ACPI thermal zone, which on a laptop is the
//!   embedded controller's CPU reading. Without one it stays `None` ("—").
//!
//! The fan engine keeps reading sensord only (`sensors::latest_readings`).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::Value;

use windows::core::PCWSTR;
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA,
};

/// Sample lines without a reading, counted from the first line, before its gate
/// opens (about 7 s at sensord's 1.4 s cadence). On a working desktop sensord
/// sends package power and Tctl from its first line.
const BAD_LINES_TO_OPEN: u32 = 5;
/// Consecutive failed sensord starts before both gates open (the second comes
/// about 1.5 s after the first; see `sidecar::BACKOFF_MIN`).
const START_FAILURES_TO_OPEN: u32 = 2;

/// PDH success return code (`ERROR_SUCCESS`).
const PDH_SUCCESS: u32 = 0;

/// One reading's gate: whether sensord ever delivered it this session, and how
/// many sample lines came without it before it did.
struct Gate {
    ever: AtomicBool,
    bad_lines: AtomicU32,
}

impl Gate {
    const fn new() -> Self {
        Self {
            ever: AtomicBool::new(false),
            bad_lines: AtomicU32::new(0),
        }
    }

    fn note(&self, delivered: bool) {
        if delivered {
            self.ever.store(true, Ordering::Relaxed);
        } else if !self.ever.load(Ordering::Relaxed)
            && self.bad_lines.load(Ordering::Relaxed) < BAD_LINES_TO_OPEN
        {
            self.bad_lines.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn open(&self, start_failures: u32) -> bool {
        gate_open(
            self.ever.load(Ordering::Relaxed),
            self.bad_lines.load(Ordering::Relaxed),
            start_failures,
        )
    }
}

static POWER: Gate = Gate::new();
static TEMP: Gate = Gate::new();
/// Set once the fallback has been used, so it says so in the log once.
static ANNOUNCED: AtomicBool = AtomicBool::new(false);

fn gate_open(ever: bool, bad_lines: u32, start_failures: u32) -> bool {
    !ever && (bad_lines >= BAD_LINES_TO_OPEN || start_failures >= START_FAILURES_TO_OPEN)
}

/// LibreHardwareMonitor without ring-0 access (no PawnIO driver) reports the
/// package power and Tctl as exactly 0 W and 0 °C; no running CPU reads both.
/// Every other MSR / SMN / SMU sensor of that line is made up as well.
pub(crate) fn line_without_driver(json: &Value) -> bool {
    let num = |key: &str| json.get(key).and_then(Value::as_f64);
    num("cpuPower") == Some(0.0) && num("cpuTemp") == Some(0.0)
}

/// What one sensord line delivered: `None` for a line that is not a sample (an
/// `smu` reply), else `(package power, package temperature)`.
fn delivered(json: &Value) -> Option<(bool, bool)> {
    json.get("temps")?;
    if line_without_driver(json) {
        return Some((false, false));
    }
    let positive = |key: &str| {
        json.get(key)
            .and_then(Value::as_f64)
            .is_some_and(|v| v.is_finite() && v > 0.0)
    };
    Some((positive("cpuPower"), positive("cpuTemp")))
}

/// Called for every line sensord sends (`sensors::ingest`).
pub(crate) fn note_sidecar_line(json: &Value) {
    if let Some((power, temp)) = delivered(json) {
        POWER.note(power);
        TEMP.note(temp);
    }
}

/// Replace the sensord package power / temperature by the driver-free readings,
/// each only while its gate is open (see the module docs). A source that is
/// missing gives `None`, never sensord's made-up 0.
pub(crate) fn apply(cpu_power: &mut Option<f32>, cpu_temp: &mut Option<f32>) {
    if POWER.ever.load(Ordering::Relaxed) && TEMP.ever.load(Ordering::Relaxed) {
        return;
    }
    let failures = crate::sidecar::start_failures();
    let (want_power, want_temp) = (POWER.open(failures), TEMP.open(failures));
    if !want_power && !want_temp {
        return;
    }
    let (power, temp) = READER.lock().get_or_insert_with(Reader::open).sample();
    if want_power {
        *cpu_power = power;
    }
    if want_temp {
        *cpu_temp = temp;
    }
    if !ANNOUNCED.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            sensord_start_failures = failures,
            "sensord cannot supply CPU {}; reading Windows' own counters instead \
             (package power from the Energy Meter: {power:?} W, temperature from the \
             ACPI thermal zone: {temp:?} °C)",
            match (want_power, want_temp) {
                (true, true) => "package power or temperature",
                (true, false) => "package power",
                _ => "temperature",
            },
        );
    }
}

/// The PDH query behind the fallback, opened on the first `apply` that needs it.
struct Reader {
    /// Null when neither counter could be added (then every sample is `None`).
    query: PDH_HQUERY,
    energy: Option<PDH_HCOUNTER>, // \Energy Meter(*)\Power
    zones: Option<PDH_HCOUNTER>,  // \Thermal Zone Information(*)\High Precision Temperature
}

// SAFETY: the PDH handles are raw pointers; `Reader` only lives behind `READER`'s
// mutex, and PDH queries are usable from any thread when externally synchronized.
unsafe impl Send for Reader {}

static READER: Lazy<Mutex<Option<Reader>>> = Lazy::new(|| Mutex::new(None));

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

impl Reader {
    fn open() -> Reader {
        let mut reader = Reader {
            query: PDH_HQUERY::default(),
            energy: None,
            zones: None,
        };
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != PDH_SUCCESS {
                return reader;
            }
            let add = |path: &str| -> Option<PDH_HCOUNTER> {
                let buf = wide(path);
                let mut counter = PDH_HCOUNTER::default();
                (PdhAddEnglishCounterW(query, PCWSTR(buf.as_ptr()), 0, &mut counter)
                    == PDH_SUCCESS)
                    .then_some(counter)
            };
            reader.energy = add(r"\Energy Meter(*)\Power");
            reader.zones = add(r"\Thermal Zone Information(*)\High Precision Temperature");
            if reader.energy.is_none() && reader.zones.is_none() {
                let _ = PdhCloseQuery(query);
                return reader;
            }
            // Prime the query so a rate-type counter has a baseline next time.
            let _ = PdhCollectQueryData(query);
            reader.query = query;
        }
        reader
    }

    /// (package power W, CPU temperature °C) from one fresh collect.
    fn sample(&mut self) -> (Option<f32>, Option<f32>) {
        if self.query.is_invalid() {
            return (None, None);
        }
        unsafe {
            if PdhCollectQueryData(self.query) != PDH_SUCCESS {
                return (None, None);
            }
            let power = self
                .energy
                .and_then(|c| read_named_array(c))
                .and_then(|v| package_power_w(&v));
            let temp = self
                .zones
                .and_then(|c| read_named_array(c))
                .and_then(|v| cpu_temp_c(&v));
            (power, temp)
        }
    }
}

/// Every instance of a wildcard counter as `(instance name, value)`; instances
/// without valid data are skipped.
unsafe fn read_named_array(counter: PDH_HCOUNTER) -> Option<Vec<(String, f64)>> {
    let mut size: u32 = 0;
    let mut count: u32 = 0;
    let rc = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
    if rc != PDH_MORE_DATA || size == 0 {
        return None;
    }
    // u64 backing keeps the item array (pointers + doubles) 8-byte aligned.
    let mut buf = vec![0u64; (size as usize).div_ceil(8)];
    let items_ptr = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
    let rc = PdhGetFormattedCounterArrayW(
        counter,
        PDH_FMT_DOUBLE,
        &mut size,
        &mut count,
        Some(items_ptr),
    );
    if rc != PDH_SUCCESS {
        return None;
    }
    let items = std::slice::from_raw_parts(items_ptr, count as usize);
    Some(
        items
            .iter()
            .filter(|item| item.FmtValue.CStatus == PDH_SUCCESS)
            .map(|item| {
                (
                    item.szName.to_string().unwrap_or_default(),
                    item.FmtValue.Anonymous.doubleValue,
                )
            })
            .collect(),
    )
}

/// Package power in W from `\Energy Meter(*)\Power` (mW): the sum of the
/// `rapl_package<N>_pkg` instances (one per socket). `None` without one.
fn package_power_w(instances: &[(String, f64)]) -> Option<f32> {
    let mut total_mw = 0.0;
    let mut found = false;
    for (name, mw) in instances {
        let name = name.to_ascii_lowercase();
        if name.starts_with("rapl_package") && name.ends_with("_pkg") && mw.is_finite() {
            total_mw += mw.max(0.0);
            found = true;
        }
    }
    let watts = total_mw / 1000.0;
    (found && watts > 0.0 && watts < 2000.0).then_some(watts as f32)
}

/// CPU temperature in °C from the ACPI thermal zones (tenths of a kelvin): a
/// zone named for the CPU if there is one, else the hottest zone. Readings
/// outside 5..125 °C (unpopulated or placeholder zones) are ignored.
fn cpu_temp_c(zones: &[(String, f64)]) -> Option<f32> {
    let plausible: Vec<(bool, f64)> = zones
        .iter()
        .filter_map(|(name, deci_kelvin)| {
            let c = deci_kelvin / 10.0 - 273.15;
            (c.is_finite() && c > 5.0 && c < 125.0)
                .then(|| (name.to_ascii_lowercase().contains("cpu"), c))
        })
        .collect();
    let hottest = |cpu_named_only: bool| {
        plausible
            .iter()
            .filter(|(cpu_named, _)| *cpu_named || !cpu_named_only)
            .map(|(_, c)| *c)
            .reduce(f64::max)
    };
    hottest(true).or_else(|| hottest(false)).map(|c| c as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real sensord lines from the 9950X3D desktop (PawnIO installed).
    const DESKTOP: &str = include_str!("testdata/sensord_desktop_9950x3d.jsonl");
    /// Real sensord lines from the HX 370 laptop with .NET but no PawnIO.
    const LAPTOP: &str = include_str!("testdata/sensord_laptop_hx370_no_pawnio.jsonl");
    /// sensord's `NullLine()` (its hardware failed to open).
    const NULL_LINE: &str = r#"{"cpuPower":null,"cpuTemp":null,"gpuPower":null,"gpuTemp":null,"fans":[],"temps":[],"controls":[],"cpu":[],"reopens":0,"updateMs":0}"#;
    const SMU_REPLY: &str = r#"{"smuReply":{"cmd":"ppt","ok":false,"detail":"out of range","id":3},"reopens":0,"updateMs":12}"#;

    fn lines(text: &str) -> Vec<Value> {
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("fixture line is JSON"))
            .collect()
    }

    fn line(power: &str, temp: &str) -> Value {
        serde_json::from_str(&format!(
            r#"{{"cpuPower":{power},"cpuTemp":{temp},"gpuPower":null,"gpuTemp":null,"fans":[],"temps":[],"controls":[],"cpu":[]}}"#
        ))
        .unwrap()
    }

    /// Feed lines through a fresh pair of gates; returns (power open, temp open).
    fn replay(lines: &[Value], start_failures: u32) -> (bool, bool) {
        let (p, t) = (Gate::new(), Gate::new());
        for json in lines {
            if let Some((dp, dt)) = delivered(json) {
                p.note(dp);
                t.note(dt);
            }
        }
        (p.open(start_failures), t.open(start_failures))
    }

    #[test]
    fn desktop_lines_deliver_both_readings_and_never_open_a_gate() {
        let desktop = lines(DESKTOP);
        assert!(!desktop.is_empty());
        for json in &desktop {
            assert_eq!(delivered(json), Some((true, true)));
            assert!(!line_without_driver(json));
        }
        // However long it runs, and even if sensord later fails to restart.
        let many: Vec<Value> = desktop.iter().cycle().take(500).cloned().collect();
        assert_eq!(replay(&many, 0), (false, false));
        assert_eq!(replay(&many, 99), (false, false));
    }

    #[test]
    fn desktop_startup_quirks_do_not_open_a_gate() {
        let desktop = lines(DESKTOP);
        // First update with no power yet (RAPL needs two samples), then normal.
        let mut seq = vec![line("null", "57.0")];
        seq.extend(desktop.iter().cloned());
        assert_eq!(replay(&seq, 0), (false, false));
        // A few NullLines while the driver comes up, then normal.
        let mut seq: Vec<Value> = (0..BAD_LINES_TO_OPEN - 1)
            .map(|_| serde_json::from_str(NULL_LINE).unwrap())
            .collect();
        seq.extend(desktop.iter().cloned());
        assert_eq!(replay(&seq, 0), (false, false));
        // smu replies are not sample lines and count for nothing.
        let seq: Vec<Value> = (0..50).map(|_| serde_json::from_str(SMU_REPLY).unwrap()).collect();
        assert_eq!(replay(&seq, 0), (false, false));
    }

    #[test]
    fn laptop_without_pawnio_opens_both_gates_after_the_threshold() {
        let laptop = lines(LAPTOP);
        assert!(!laptop.is_empty());
        for json in &laptop {
            assert!(line_without_driver(json));
            assert_eq!(delivered(json), Some((false, false)));
        }
        let few: Vec<Value> = laptop.iter().cycle().take(BAD_LINES_TO_OPEN as usize - 1).cloned().collect();
        assert_eq!(replay(&few, 0), (false, false));
        let enough: Vec<Value> = laptop.iter().cycle().take(BAD_LINES_TO_OPEN as usize).cloned().collect();
        assert_eq!(replay(&enough, 0), (true, true));
    }

    #[test]
    fn a_sidecar_that_cannot_start_opens_both_gates() {
        assert_eq!(replay(&[], START_FAILURES_TO_OPEN - 1), (false, false));
        assert_eq!(replay(&[], START_FAILURES_TO_OPEN), (true, true));
    }

    #[test]
    fn the_first_real_reading_closes_its_gate_for_good() {
        let laptop = lines(LAPTOP);
        let mut seq: Vec<Value> = laptop.iter().cycle().take(10).cloned().collect();
        // PawnIO gets installed and sensord restarts: a real temperature, no power yet.
        seq.push(line("null", "61.5"));
        assert_eq!(replay(&seq, 0), (true, false));
        seq.push(line("23.4", "61.0"));
        seq.extend(laptop.iter().cycle().take(10).cloned());
        assert_eq!(replay(&seq, 0), (false, false));
        assert_eq!(replay(&seq, 99), (false, false));
    }

    #[test]
    fn package_power_sums_the_rapl_package_instances_only() {
        // `\Energy Meter(*)\Power` as read on the HX 370 laptop (mW).
        let laptop = [
            ("apu power", 12696.15),
            ("cpu power", 4698.76),
            ("gpu power", 191.15),
            ("rapl_package0_core0_core", 44.03),
            ("rapl_package0_pkg", 12665.0),
            ("socket power", 12696.15),
            ("_total", 0.0),
        ]
        .map(|(n, v)| (n.to_string(), v));
        assert_eq!(package_power_w(&laptop), Some(12.665));
        // Intel spelling, two sockets.
        let intel = [("RAPL_Package0_PKG", 30000.0), ("RAPL_Package1_PKG", 20000.0), ("RAPL_Package0_PP0", 9.0)]
            .map(|(n, v)| (n.to_string(), v));
        assert_eq!(package_power_w(&intel), Some(50.0));
        let none = [("power meter (0)", 5.0)].map(|(n, v)| (n.to_string(), v));
        assert_eq!(package_power_w(&none), None);
        assert_eq!(package_power_w(&[]), None);
        let zero = [("rapl_package0_pkg", 0.0)].map(|(n, v)| (n.to_string(), v));
        assert_eq!(package_power_w(&zero), None);
    }

    #[test]
    fn cpu_temperature_prefers_a_cpu_zone_then_the_hottest_plausible_one() {
        let zones = |z: &[(&str, f64)]| z.iter().map(|(n, v)| (n.to_string(), *v)).collect::<Vec<_>>();
        // The laptop's only zone: 3392 dK = 66.05 °C.
        let t = cpu_temp_c(&zones(&[(r"\_tz.thrm", 3392.0)])).unwrap();
        assert!((t - 66.05).abs() < 0.01, "{t}");
        let t = cpu_temp_c(&zones(&[(r"\_tz.tz01", 3532.0), (r"\_tz.cpuz", 3332.0)])).unwrap();
        assert!((t - 60.05).abs() < 0.01, "{t}");
        let t = cpu_temp_c(&zones(&[(r"\_tz.tz00", 3132.0), (r"\_tz.tz01", 3432.0)])).unwrap();
        assert!((t - 70.05).abs() < 0.01, "{t}");
        // 0 K and 0 °C placeholders are not readings.
        assert_eq!(cpu_temp_c(&zones(&[(r"\_tz.tz00", 0.0), (r"\_tz.tz01", 2731.5)])), None);
        assert_eq!(cpu_temp_c(&[]), None);
    }

    /// Live read of the fallback sources on this machine, bypassing the gates:
    /// `cargo test -p corepilot-core --lib cpu_fallback::tests::live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_fallback_sources() {
        let mut reader = Reader::open();
        println!(
            "energy meter counter: {}, thermal zone counter: {}",
            reader.energy.is_some(),
            reader.zones.is_some()
        );
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let (p, t) = reader.sample();
            println!("package power {p:?} W, cpu temperature {t:?} °C");
        }
    }
}
