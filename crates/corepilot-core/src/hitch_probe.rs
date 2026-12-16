//! Hitch attribution: which of CorePilot's own jobs ran while the game in front took a long frame.
//!
//! The game's present times come from the ETW trace in `fps` (event time, FILETIME ticks). The
//! jobs that could hold a game up mark when they ran with [`Span`] or [`record`], read on the
//! precise system clock in the same 100 ns unit. The offset between the two clocks is the
//! smallest delay from a present's event time to its arrival in the ETW callback: ETW hands the
//! presents over about once a second, and the last one before a flush arrives within a fraction of
//! a millisecond of being made.
//!
//! Every [`REPORT`] while a presenting window other than CorePilot's is in front, one warn line
//! gives the frames, the long ones, and for each job how many long frames it overlapped next to
//! how often it overlaps an ordinary frame. A job that overlaps long frames far more often than
//! ordinary ones is what holds the game up.
//!
//! With a file named `hitch-ab` in the data folder the probe also turns jobs off in turn
//! ([`PHASES`], [`PHASE_LEN`] each) and reports the long-frame rate of every phase: the job whose
//! phase has the fewest long frames is the one that costs the game frames. Delete the file to stop.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// A job that might hold the game up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Src {
    Nvml,
    Sensord,
    Osd,
    Ui,
    Sampler,
    Recorder,
    Taskbar,
    Fan,
    Compositor,
}

const SRCS: [Src; 9] = [
    Src::Nvml,
    Src::Sensord,
    Src::Osd,
    Src::Ui,
    Src::Sampler,
    Src::Recorder,
    Src::Taskbar,
    Src::Fan,
    Src::Compositor,
];

impl Src {
    fn name(self) -> &'static str {
        match self {
            Src::Nvml => "nvml",
            Src::Sensord => "sensord",
            Src::Osd => "osd",
            Src::Ui => "ui",
            Src::Sampler => "sampler",
            Src::Recorder => "recorder",
            Src::Taskbar => "taskbar",
            Src::Fan => "fan",
            Src::Compositor => "compositor",
        }
    }
}

const TICKS_PER_MS: i64 = 10_000;
const TICKS_PER_S: i64 = 10_000_000;
/// Spans are kept this long (the present stamps in `fps` live 10 s).
const KEEP: i64 = 15 * TICKS_PER_S;
/// How often new frames are tallied.
const STEP: Duration = Duration::from_secs(5);
/// How often the tally is logged and cleared.
const REPORT: Duration = Duration::from_secs(30);
/// Frames this close to the newest present wait for the next step: the UI's spans arrive in
/// two-second batches.
const SETTLE: i64 = 3 * TICKS_PER_S;
/// Widening of every frame's window for the error of the clock offset.
const SLACK: i64 = TICKS_PER_MS;
/// Length of one A/B phase.
const PHASE_LEN: Duration = Duration::from_secs(20);
/// Frames this soon after a phase change are not counted: the change itself may cost one.
const PHASE_SETTLE: i64 = TICKS_PER_S;
/// The A/B phases in turn: everything on, then one job off.
const PHASES: [Option<Src>; 4] = [None, Some(Src::Osd), Some(Src::Nvml), Some(Src::Sampler)];

static SPANS: Mutex<VecDeque<(Src, i64, i64)>> = Mutex::new(VecDeque::new());
/// Smallest (arrival − event time) of a present since the last step, in ticks.
static MIN_DELAY: AtomicI64 = AtomicI64::new(i64::MAX);
/// The job turned off by the A/B phase: 0 none, else `Src as u8 + 1`.
static OFF: AtomicU8 = AtomicU8::new(0);

/// Precise system time in FILETIME ticks.
pub fn now_ft() -> i64 {
    let ft = unsafe { windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime() };
    (i64::from(ft.dwHighDateTime) << 32) | i64::from(ft.dwLowDateTime)
}

/// Marks that `src` ran from `start` to `end` (FILETIME ticks of [`now_ft`]).
pub fn record(src: Src, start: i64, end: i64) {
    let mut spans = SPANS.lock();
    spans.push_back((src, start, end));
    let cutoff = end - KEEP;
    while spans.front().is_some_and(|s| s.2 < cutoff) {
        spans.pop_front();
    }
}

/// Marks the time from its creation to its drop as a run of `src`.
pub struct Span(Src, i64);

impl Span {
    pub fn new(src: Src) -> Self {
        Self(src, now_ft())
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        record(self.0, self.1, now_ft());
    }
}

/// True while the A/B phase has `src` turned off.
pub fn off(src: Src) -> bool {
    OFF.load(Ordering::Relaxed) == src as u8 + 1
}

/// Called by the ETW callback with each present's event time.
pub(crate) fn note_present(event_ft: i64) {
    MIN_DELAY.fetch_min(now_ft() - event_ft, Ordering::Relaxed);
}

#[derive(Default)]
struct Tally {
    frames: u32,
    long: u32,
    /// Sum of the long frames' excess over the median, in ms.
    extra_ms: f64,
    /// Long frames with no job overlapping.
    alone: u32,
    on_long: [u32; SRCS.len()],
    on_frame: [u32; SRCS.len()],
}

struct Probe {
    pid: u32,
    exe: String,
    /// Newest present already tallied.
    done: i64,
    since: Instant,
    median_ms: f64,
    /// Smallest arrival delay of the last few steps: the clock offset.
    delays: VecDeque<i64>,
    /// Per phase of [`PHASES`] (only the first while A/B is off).
    tally: [Tally; PHASES.len()],
    /// Phase changes as (FILETIME of [`now_ft`], phase index), oldest first.
    phases: VecDeque<(i64, usize)>,
    phase: usize,
    phase_at: Instant,
    ab: bool,
}

impl Probe {
    fn new() -> Self {
        Self {
            pid: 0,
            exe: String::new(),
            done: 0,
            since: Instant::now(),
            median_ms: 0.0,
            delays: VecDeque::new(),
            tally: Default::default(),
            phases: VecDeque::new(),
            phase: 0,
            phase_at: Instant::now(),
            ab: false,
        }
    }

    fn set_phase(&mut self, phase: usize) {
        self.phase = phase;
        self.phase_at = Instant::now();
        self.phases.push_back((now_ft(), phase));
        while self.phases.len() > 16 {
            self.phases.pop_front();
        }
        OFF.store(PHASES[phase].map_or(0, |s| s as u8 + 1), Ordering::Relaxed);
    }

    /// Phase at span-clock time `t`, or `None` right after a change.
    fn phase_at(&self, t: i64) -> Option<usize> {
        if !self.ab {
            return Some(0);
        }
        let (at, phase) = *self.phases.iter().rev().find(|(at, _)| *at <= t)?;
        (t - at >= PHASE_SETTLE).then_some(phase)
    }

    fn step(&mut self) {
        let ab = crate::win_util::app_data_dir().join("hitch-ab").exists();
        if ab != self.ab {
            self.ab = ab;
            self.phases.clear();
            self.set_phase(0);
            tracing::warn!("hitch probe: A/B {}", if ab { "on" } else { "off" });
        } else if ab && self.phase_at.elapsed() >= PHASE_LEN {
            self.set_phase((self.phase + 1) % PHASES.len());
        }

        let delay = MIN_DELAY.swap(i64::MAX, Ordering::Relaxed);
        if delay != i64::MAX {
            self.delays.push_back(delay);
            if self.delays.len() > 6 {
                self.delays.pop_front();
            }
        }
        let Some(offset) = self.delays.iter().copied().min() else {
            return;
        };

        let fg = crate::fps::foreground_info_now();
        if fg.pid != self.pid {
            self.report();
            self.pid = fg.pid;
            self.exe = fg.exe.clone().unwrap_or_default();
            self.done = 0;
        }
        if fg.pid == 0 || fg.pid == std::process::id() {
            return;
        }
        let stamps = crate::fps::present_stamps(fg.pid);
        if stamps.len() < 300 {
            return;
        }
        let mut gaps: Vec<i64> = stamps.windows(2).map(|w| w[1] - w[0]).collect();
        gaps.sort_unstable();
        let median = gaps[gaps.len() / 2];
        if median <= 0 || median > 34 * TICKS_PER_MS {
            return;
        }
        self.median_ms = median as f64 / TICKS_PER_MS as f64;

        let newest = *stamps.last().unwrap_or(&0);
        let first = stamps.partition_point(|&s| s <= self.done.max(0)).max(1);
        let last = stamps.partition_point(|&s| s <= newest - SETTLE);
        if first >= last {
            return;
        }
        let spans: Vec<(Src, i64, i64)> = SPANS.lock().iter().copied().collect();
        let mut tally = std::mem::take(&mut self.tally);
        tally_frames(
            &stamps[first - 1..last],
            median,
            offset,
            &spans,
            |t| self.phase_at(t),
            &mut tally,
        );
        self.tally = tally;
        self.done = stamps[last - 1];
        if self.since.elapsed() >= REPORT {
            self.report();
        }
    }

    /// Logs the tally and clears it.
    fn report(&mut self) {
        let tallies = std::mem::take(&mut self.tally);
        self.since = Instant::now();
        let all = &tallies[0];
        if all.frames < 1000 {
            return;
        }
        let pct = |n: u32, of: u32| 100.0 * f64::from(n) / f64::from(of.max(1));
        let jobs: Vec<String> = SRCS
            .iter()
            .enumerate()
            .filter(|(k, _)| all.on_long[*k] + all.on_frame[*k] > 0)
            .map(|(k, src)| {
                format!(
                    "{} {}/{} ({:.0}%) vs {:.1}%",
                    src.name(),
                    all.on_long[k],
                    all.long,
                    pct(all.on_long[k], all.long),
                    pct(all.on_frame[k], all.frames - all.long)
                )
            })
            .collect();
        tracing::warn!(
            "hitch probe: {} median {:.2} ms; {} frames, {} long ({:.2}%, avg +{:.1} ms), {} with no job; \
             long/ordinary frames each job overlapped: {}",
            self.exe,
            self.median_ms,
            all.frames,
            all.long,
            pct(all.long, all.frames),
            all.extra_ms / f64::from(all.long.max(1)),
            all.alone,
            jobs.join(", ")
        );
        if self.ab {
            let phases: Vec<String> = PHASES
                .iter()
                .zip(&tallies)
                .map(|(off, t)| {
                    format!(
                        "{} {}/{} ({:.2}%)",
                        off.map_or("all on".to_string(), |s| format!("{} off", s.name())),
                        t.long,
                        t.frames,
                        pct(t.long, t.frames)
                    )
                })
                .collect();
            tracing::warn!("hitch probe A/B: {}", phases.join(", "));
        }
    }
}

/// Tallies the frames ending at `stamps[1..]` (ETW clock) into `tally[phase_of(t)]`: a frame is
/// long above 1.5 × `median` (and at least 2 ms over it), and a job overlaps it when one of its
/// `spans` (span clock, `offset` ahead of the ETW clock) touches the time from two frames before
/// the frame's start to its end, the stretch whose work its present waited on.
fn tally_frames(
    stamps: &[i64],
    median: i64,
    offset: i64,
    spans: &[(Src, i64, i64)],
    phase_of: impl Fn(i64) -> Option<usize>,
    tally: &mut [Tally],
) {
    let (Some(&head), Some(&tail)) = (stamps.first(), stamps.last()) else {
        return;
    };
    let long_at = (median * 3 / 2).max(median + 2 * TICKS_PER_MS);
    let lo = head - 2 * median + offset - SLACK;
    let hi = tail + offset + SLACK;
    // Per job, sorted by start, with the job's longest run: a window then looks back from the
    // last run starting before its end only as far as a run could reach into it.
    let mut runs: [Vec<(i64, i64)>; SRCS.len()] = std::array::from_fn(|_| Vec::new());
    for s in spans.iter().filter(|s| s.2 >= lo && s.1 <= hi) {
        runs[s.0 as usize].push((s.1, s.2));
    }
    let longest: [i64; SRCS.len()] =
        std::array::from_fn(|k| runs[k].iter().map(|r| r.1 - r.0).max().unwrap_or(0));
    for r in &mut runs {
        r.sort_unstable();
    }
    let overlaps = |k: usize, w0: i64, w1: i64| {
        let r = &runs[k];
        let mut j = r.partition_point(|s| s.0 <= w1);
        while j > 0 {
            j -= 1;
            if r[j].0 < w0 - longest[k] {
                return false;
            }
            if r[j].1 >= w0 {
                return true;
            }
        }
        false
    };

    for w in stamps.windows(2) {
        let (prev, now) = (w[0], w[1]);
        let Some(t) = phase_of(now + offset).and_then(|p| tally.get_mut(p)) else {
            continue;
        };
        let gap = now - prev;
        let long = gap > long_at;
        let (w0, w1) = (prev - 2 * median + offset - SLACK, now + offset + SLACK);
        let mut any = false;
        for k in 0..SRCS.len() {
            if overlaps(k, w0, w1) {
                any = true;
                if long {
                    t.on_long[k] += 1;
                } else {
                    t.on_frame[k] += 1;
                }
            }
        }
        t.frames += 1;
        if long {
            t.long += 1;
            t.extra_ms += (gap - median) as f64 / TICKS_PER_MS as f64;
            if !any {
                t.alone += 1;
            }
        }
    }
}

/// Starts the probe thread (idempotent).
pub fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("corepilot-hitch-probe".into())
            .spawn(|| {
                let mut probe = Probe::new();
                while !crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                    std::thread::sleep(STEP);
                    probe.step();
                }
                OFF.store(0, Ordering::Relaxed);
            });
        if let Err(e) = spawned {
            tracing::warn!("hitch probe not started: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_running_into_a_long_frame_is_counted_on_it() {
        const F: i64 = 6 * TICKS_PER_MS;
        // 100 frames of 6 ms, the 50th taking 12 ms; spans are 1 s ahead of the ETW clock.
        let mut stamps = vec![0];
        for i in 1..=100 {
            stamps.push(stamps[i - 1] + if i == 50 { 2 * F } else { F });
        }
        let offset = TICKS_PER_S;
        let long_end = stamps[50] + offset;
        let spans = [
            // NVML ran 3 ms inside the long frame.
            (Src::Nvml, long_end - 5 * TICKS_PER_MS, long_end - 2 * TICKS_PER_MS),
            // sensord ran 300 ms later, over ordinary frames only.
            (Src::Sensord, long_end + 300 * TICKS_PER_MS, long_end + 304 * TICKS_PER_MS),
        ];
        let mut tally = [Tally::default()];
        tally_frames(&stamps, F, offset, &spans, |_| Some(0), &mut tally);
        let t = &tally[0];
        assert_eq!((t.frames, t.long, t.alone), (100, 1, 0));
        assert_eq!(t.on_long[Src::Nvml as usize], 1);
        assert_eq!(t.on_long[Src::Sensord as usize], 0);
        assert!(t.on_frame[Src::Sensord as usize] >= 1);
        assert!((t.extra_ms - 6.0).abs() < 1e-9);
    }
}
