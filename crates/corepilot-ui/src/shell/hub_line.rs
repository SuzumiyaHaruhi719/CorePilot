//! The hub's production line (`design-system/pages/52-hub-line.md`, L2): the pure state behind the
//! moving conveyors, every unit's working motion and the core's arrival pulse. No GPUI types; the
//! hub view steps it once per drawn frame and paints from it. The line is generic over its number
//! of units, so the performance page's stage runs one of six (`21-perf-stage.md` P2); what both
//! views need to count their frames (LC5) lives here too.
//!
//! Units are in module-index order (the hub's: 0 cpu, 1 gpu, 2 disk, 3 thermal).

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Units of the hub's line.
pub(crate) const UNITS: usize = 4;
/// Longest time one step may cover: a frame that comes late does not make the line jump.
pub(crate) const MAX_STEP_S: f32 = 0.1;
/// How long the core stays lit after a product arrives.
pub(crate) const PULSE_S: f32 = 0.40;
/// Output of a unit with no load at all, as a share of its full output.
pub(crate) const RATE_FLOOR: f32 = 0.2;

/// Most slots one conveyor can carry: one bit of `Belt::occ` per slot.
const MAX_SLOTS: u8 = u8::BITS as u8;

/// Running time after which the frame count is written out (LC5).
pub(crate) const STATS_WINDOW: Duration = Duration::from_secs(2);

/// The line's timings, taken from the manifest.
pub(crate) struct LineSpec<const N: usize> {
    pub belt_loop_s: f32,
    pub core_loop_s: f32,
    pub unit_loop_s: [f32; N],
    pub travel_s: [f32; N],
    pub slots: [u8; N],
}

/// The hub's line.
pub(crate) type HubLine = Line<UNITS>;
/// The timings of the hub's line.
pub(crate) type HubLineSpec = LineSpec<UNITS>;

/// One conveyor.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Belt {
    /// How far the newest slot has moved toward the next slot's place (0..1).
    head: f32,
    /// Bit `j` set: slot `j` (0 = newest) carries a product.
    occ: u8,
    /// Output not yet shipped.
    acc: f32,
}

impl Belt {
    /// Moves the conveyor on by `dt`; returns how many products reached the core.
    ///
    /// Out of range (`slots` 0 or above 8, `slot_s` not above 0) the conveyor does not move.
    fn advance(&mut self, dt: f32, slot_s: f32, slots: u8, rate: f32) -> u8 {
        if slots == 0 || slots > MAX_SLOTS || slot_s.is_nan() || slot_s <= 0.0 {
            return 0;
        }
        let last = 1u8 << (slots - 1);
        let full = u8::MAX >> (MAX_SLOTS - slots);
        let mut arrived = 0u8;
        self.head += dt / slot_s;
        while self.head >= 1.0 {
            self.head -= 1.0;
            if self.occ & last != 0 {
                arrived = arrived.saturating_add(1);
            }
            self.occ = (self.occ << 1) & full;
            self.acc += rate;
            if self.acc >= 1.0 {
                self.acc -= 1.0;
                self.occ |= 1;
            }
        }
        arrived
    }
}

/// The line's state: the phases of every working motion, the `N` conveyors and the pulse.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Line<const N: usize> {
    pub belt_phase: f32,
    pub core_phase: f32,
    pub unit_phase: [f32; N],
    belts: [Belt; N],
    pulse_age: f32,
}

impl<const N: usize> Line<N> {
    /// Every phase 0; the conveyors start empty, each ships a product on its first slot, and
    /// they do not tick together (`stagger`); no pulse.
    pub(crate) fn new() -> Self {
        let belt = |head| Belt {
            head,
            occ: 0,
            acc: 1.0,
        };
        Self {
            belt_phase: 0.0,
            core_phase: 0.0,
            unit_phase: [0.0; N],
            belts: std::array::from_fn(|i| belt(stagger(i))),
            pulse_age: PULSE_S,
        }
    }

    /// Moves the line on by `dt` (already limited to `MAX_STEP_S` by the caller) under the units'
    /// `loads`.
    pub(crate) fn step(&mut self, dt: f32, loads: [f32; N], spec: &LineSpec<N>) {
        self.belt_phase = (self.belt_phase + dt / spec.belt_loop_s).fract();
        self.core_phase = (self.core_phase + dt / spec.core_loop_s).fract();
        let mut arrived = 0u32;
        for (u, &load) in loads.iter().enumerate() {
            let r = rate(load);
            self.unit_phase[u] = (self.unit_phase[u] + dt * r / spec.unit_loop_s[u]).fract();
            let slots = spec.slots[u];
            let slot_s = spec.travel_s[u] / f32::from(slots);
            arrived += u32::from(self.belts[u].advance(dt, slot_s, slots, r));
        }
        self.pulse_age += dt;
        if arrived > 0 {
            self.pulse_age = 0.0;
        }
    }

    /// Brightness of the core's pulse: 1 right after a product arrives, 0 from `PULSE_S` on.
    pub(crate) fn pulse(&self) -> f32 {
        (1.0 - self.pulse_age / PULSE_S).max(0.0).powi(2)
    }

    /// The `t` (0..1 along its path) of every product on the conveyor of `unit`, oldest first.
    pub(crate) fn products(&self, unit: usize, slots: u8) -> impl Iterator<Item = f32> {
        let Belt { head, occ, .. } = self.belts[unit];
        let n = f32::from(slots);
        (0..slots.min(MAX_SLOTS))
            .rev()
            .filter(move |&j| occ & (1u8 << j) != 0)
            .map(move |j| (head + f32::from(j)) / n)
    }
}

/// Where conveyor `i` starts in its slot, so that no two of the first eight tick together:
/// 0, 1/2, 1/4, 3/4, 1/8, 5/8, 3/8, 7/8 (the bits of `i` mirrored about the binary point).
fn stagger(i: usize) -> f32 {
    let (mut x, mut f, mut k) = (0.0, 0.5, i);
    while k > 0 {
        if k & 1 == 1 {
            x += f;
        }
        f *= 0.5;
        k >>= 1;
    }
    x
}

/// Output of a unit under `load`, as a share of its full output; a NaN load counts as 0.
pub(crate) fn rate(load: f32) -> f32 {
    let load = if load.is_nan() {
        0.0
    } else {
        load.clamp(0.0, 1.0)
    };
    RATE_FLOOR + (1.0 - RATE_FLOOR) * load
}

/// Seconds a relay link's light takes from mast to core at full load, its size in px, and the share
/// of its path over which it fades in and out (the hub and the performance stage alike).
pub(crate) const LINK_LOOP_S: f32 = 1.8;
pub(crate) const LINK_DOT: f32 = 4.0;
pub(crate) const LINK_EDGE: f32 = 0.12;

/// Opacity of a link light at `phase` of its path: fading in over the first `LINK_EDGE`, out over
/// the last.
pub(crate) fn link_alpha(phase: f32) -> f32 {
    (phase.min(1.0 - phase) / LINK_EDGE).clamp(0.0, 1.0)
}

/// Atlas frame of a motion at `phase` (0..1); never `frames`.
pub(crate) fn frame(phase: f32, frames: u32) -> u32 {
    ((phase * frames as f32).floor() as u32).min(frames.saturating_sub(1))
}

/// Whether the line runs this frame.
pub(crate) fn running(
    motion_on: bool,
    deployed: bool,
    retracting: bool,
    overlay_open: bool,
    active: bool,
    occluded: bool,
) -> bool {
    motion_on && deployed && !retracting && !overlay_open && active && !occluded
}

/// True while the capture tool runs (`COREPILOT_CAPTURE` set): its window is never the active one,
/// so the line counts it as active (L4). Read once.
pub(crate) fn capture_running() -> bool {
    static CAPTURE: OnceLock<bool> = OnceLock::new();
    *CAPTURE.get_or_init(|| std::env::var_os("COREPILOT_CAPTURE").is_some())
}

/// The file `COREPILOT_LINE_STATS` names, if it is set (LC5). Read once.
pub(crate) fn stats_path() -> Option<&'static PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| std::env::var_os("COREPILOT_LINE_STATS").map(PathBuf::from))
        .as_ref()
}

/// The stats file's one line (LC5): frames rendered and seconds elapsed in one window.
pub(crate) fn stats_line(frames: u32, seconds: f32) -> String {
    format!("{frames} {seconds:.3}")
}

/// Running frames counted since the start of the current stats window, and that start (LC5).
#[derive(Default)]
pub(crate) struct FrameStats(Option<(u32, Instant)>);

impl FrameStats {
    /// Counts a running frame drawn at `now`. After `STATS_WINDOW` of running it starts a new
    /// window and returns the line to write for the one that ended.
    pub(crate) fn count(&mut self, now: Instant) -> Option<String> {
        let (frames, since) = match self.0 {
            Some((frames, since)) => (frames + 1, since),
            None => (0, now),
        };
        let elapsed = now.saturating_duration_since(since);
        if elapsed >= STATS_WINDOW {
            self.0 = Some((0, now));
            Some(stats_line(frames, elapsed.as_secs_f32()))
        } else {
            self.0 = Some((frames, since));
            None
        }
    }

    /// The line rests: the window is dropped.
    pub(crate) fn reset(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    fn spec(travel_s: f32, slots: u8) -> HubLineSpec {
        HubLineSpec {
            belt_loop_s: 0.36,
            core_loop_s: 1.6,
            unit_loop_s: [0.64, 0.2, 1.2, 0.2],
            travel_s: [travel_s; UNITS],
            slots: [slots; UNITS],
        }
    }

    #[test]
    fn hub_line_rate_1_ships_every_slot() {
        // 8 steps per slot time, each an exact eighth, so the slot times are counted exactly.
        let slot_s = 0.5;
        for slots in [1u8, 2, 5, 8] {
            let mut belt = Belt {
                head: 0.0,
                occ: 0,
                acc: 1.0,
            };
            let mut arrived = 0u32;
            for _ in 0..(u32::from(slots) + 3) * 8 {
                arrived += u32::from(belt.advance(slot_s / 8.0, slot_s, slots, 1.0));
            }
            assert_eq!(arrived, 3, "slots {slots}");
            assert_eq!(
                belt.occ,
                u8::MAX >> (8 - slots),
                "slots {slots}: the conveyor is full"
            );
        }
    }

    #[test]
    fn hub_line_rate_floor_ships_a_fifth() {
        let mut belt = Belt {
            head: 0.0,
            occ: 0,
            acc: 0.0,
        };
        let mut arrived = 0u32;
        for _ in 0..50 {
            arrived += u32::from(belt.advance(0.5, 0.5, 2, 0.2));
        }
        let shipped = arrived + belt.occ.count_ones();
        assert!((9..=10).contains(&shipped), "{shipped} shipped");
    }

    #[test]
    fn hub_line_advance_out_of_range_does_not_move() {
        let start = Belt {
            head: 0.5,
            occ: 0b1,
            acc: 0.5,
        };
        for (slot_s, slots) in [(0.0, 2u8), (-1.0, 2), (f32::NAN, 2), (0.5, 0), (0.5, 9)] {
            let mut belt = start;
            assert_eq!(belt.advance(0.1, slot_s, slots, 1.0), 0);
            assert_eq!(belt, start, "slot_s {slot_s}, slots {slots}");
        }
    }

    #[test]
    fn hub_line_starts_still_and_empty() {
        let line = HubLine::new();
        assert_eq!(
            (line.belt_phase, line.core_phase, line.unit_phase),
            (0.0, 0.0, [0.0; UNITS])
        );
        let heads: Vec<f32> = line.belts.iter().map(|b| b.head).collect();
        assert_eq!(heads, [0.0, 0.5, 0.25, 0.75]);
        assert!(line.belts.iter().all(|b| b.occ == 0 && b.acc == 1.0));
        assert!((0..UNITS).all(|u| line.products(u, 2).next().is_none()));
        assert_eq!(line.pulse(), 0.0);
    }

    #[test]
    fn hub_line_zero_step_changes_nothing() {
        let spec = spec(1.2, 2);
        let mut line = HubLine::new();
        for _ in 0..37 {
            line.step(0.03, [0.9, 0.1, 0.5, 0.0], &spec);
        }
        let before = line.clone();
        line.step(0.0, [1.0; UNITS], &spec);
        assert_eq!(line, before);
    }

    #[test]
    fn hub_line_products_lie_on_the_path_oldest_first() {
        for slots in [2u8, 5] {
            let spec = spec(1.2, slots);
            let mut line = HubLine::new();
            let mut seen = 0usize;
            for i in 0..900 {
                let dt = if i % 7 == 0 { MAX_STEP_S } else { 1.0 / 60.0 };
                line.step(dt, [1.0, 0.6, 0.2, f32::NAN], &spec);
                for u in 0..UNITS {
                    let ts: Vec<f32> = line.products(u, slots).collect();
                    assert!(ts.iter().all(|t| (0.0..1.0).contains(t)), "{ts:?}");
                    assert!(ts.windows(2).all(|w| w[0] > w[1]), "oldest first: {ts:?}");
                    seen += ts.len();
                }
            }
            assert!(seen > 0, "slots {slots}: products ride the conveyors");
        }
    }

    #[test]
    fn hub_line_frame_never_returns_frames() {
        for frames in 1..=12u32 {
            assert_eq!(frame(0.0, frames), 0);
            assert_eq!(frame(1.0, frames), frames - 1);
            assert_eq!(frame(1.0 - f32::EPSILON / 2.0, frames), frames - 1);
            assert!((0..=1000).all(|i| frame(i as f32 / 1000.0, frames) < frames));
        }
        assert_eq!(frame(0.5, 8), 4);
    }

    #[test]
    fn hub_line_rate_has_a_floor_and_a_cap() {
        assert_eq!(rate(0.0), RATE_FLOOR);
        assert_eq!(rate(f32::NAN), RATE_FLOOR);
        assert_eq!(rate(-3.0), RATE_FLOOR);
        assert_eq!(rate(1.0), 1.0);
        assert_eq!(rate(7.0), 1.0);
        assert!(close(rate(0.5), 0.6));
    }

    #[test]
    fn hub_line_runs_for_exactly_one_input() {
        let on = (0..64u32)
            .filter(|&i| {
                let b = |k: u32| i & (1 << k) != 0;
                running(b(0), b(1), b(2), b(3), b(4), b(5))
            })
            .count();
        assert_eq!(on, 1);
        assert!(running(true, true, false, false, true, false));
    }

    #[test]
    fn hub_line_pulse_fades_over_pulse_s() {
        // Slot time 1 s: after the arrival no conveyor delivers again within PULSE_S.
        let spec = spec(2.0, 2);
        let mut line = HubLine::new();
        line.belts[0] = Belt {
            head: 0.95,
            occ: 0b10,
            acc: 0.0,
        };
        line.step(MAX_STEP_S, [0.0; UNITS], &spec);
        assert_eq!(line.pulse(), 1.0, "right after an arrival");
        for _ in 0..2 {
            line.step(MAX_STEP_S, [0.0; UNITS], &spec);
        }
        assert!(close(line.pulse(), 0.25), "{} half way", line.pulse());
        for _ in 0..2 {
            line.step(MAX_STEP_S, [0.0; UNITS], &spec);
        }
        assert!(close(line.pulse(), 0.0), "{} after PULSE_S", line.pulse());
    }

    #[test]
    fn hub_line_stagger_mirrors_the_bits_of_i() {
        let heads: Vec<f32> = (0..8).map(stagger).collect();
        assert_eq!(heads, [0.0, 0.5, 0.25, 0.75, 0.125, 0.625, 0.375, 0.875]);
    }

    #[test]
    fn hub_line_of_six_starts_empty_and_ships_on_all_six() {
        let spec = LineSpec::<6> {
            belt_loop_s: 0.36,
            core_loop_s: 1.6,
            unit_loop_s: [0.64, 0.2, 0.8, 1.2, 0.6, 1.2],
            travel_s: [1.2; 6],
            slots: [3; 6],
        };
        let mut line = Line::<6>::new();
        let heads: Vec<f32> = line.belts.iter().map(|b| b.head).collect();
        let staggered: Vec<f32> = (0..6).map(stagger).collect();
        assert_eq!(heads, staggered);
        assert!(line.belts.iter().all(|b| b.occ == 0 && b.acc == 1.0));
        assert!((0..6).all(|u| line.products(u, 3).next().is_none()));
        // Slot time 0.4 s: within one second every conveyor has ticked at least twice.
        for _ in 0..60 {
            line.step(1.0 / 60.0, [1.0; 6], &spec);
        }
        for u in 0..6 {
            assert!(line.products(u, 3).next().is_some(), "conveyor {u} ships");
        }
    }

    #[test]
    fn hub_line_frame_stats_write_one_line_per_window() {
        let line = |frames| Some(stats_line(frames, STATS_WINDOW.as_secs_f32()));
        let t0 = Instant::now();
        let tick = Duration::from_millis(100);
        let mut stats = FrameStats::default();
        // The first frame opens the window with 0 frames; no line before `STATS_WINDOW`.
        assert_eq!(stats.count(t0), None);
        for k in 1..20 {
            assert_eq!(stats.count(t0 + tick * k), None, "frame {k}");
        }
        // The 20 frames counted after the first, over exactly one window.
        let end = t0 + STATS_WINDOW;
        assert_eq!(stats.count(end), line(20));
        // The next window starts at `end` with 0 frames.
        assert_eq!(stats.count(end + tick), None);
        assert_eq!(stats.count(end + STATS_WINDOW), line(2));
        // After a rest the next frame opens a new window instead of closing the dropped one.
        stats.reset();
        let back = end + STATS_WINDOW * 5;
        assert_eq!(stats.count(back), None);
        assert_eq!(stats.count(back + STATS_WINDOW), line(1));
    }

    #[test]
    fn hub_lens_stats_line_is_frames_then_seconds() {
        assert_eq!(stats_line(240, 2.0), "240 2.000");
        assert_eq!(stats_line(487, 2.0083), "487 2.008");
        assert_eq!(stats_line(0, 0.0), "0 0.000");
    }
}
