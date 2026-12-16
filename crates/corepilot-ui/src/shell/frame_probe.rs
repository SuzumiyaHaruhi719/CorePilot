//! Frame cost in the log: what "the animation stutters" looks like in numbers.
//!
//! The UI framework's profiler times every frame the window draws: how long building, laying
//! out and painting took on the UI thread, how long handing it to the display took, how far
//! apart consecutive frames of a running animation reached the screen, and how long after the
//! compositor's tick the UI thread got to each frame. This module reads those timings off the
//! UI thread and writes one line to the warn log (the only one kept on disk) for
//! each two-second stretch in which an animation ran unevenly, plus one line per stretch naming
//! the work that held a late frame up. Nothing is logged while frames are on time or nothing
//! moves, and the reading itself costs the UI thread nothing.

use std::time::Duration;

use gpui_kit::App;
use gpui_kit::profiler::hang::{HangMonitorConfig, HangMonitorPoll};
use gpui_kit::profiler::journal::ForegroundEvent;
use gpui_kit::profiler::{self, FrameEvent, FrameTimingCollector};

/// How often the timings are read and summed up.
const WINDOW: Duration = Duration::from_secs(2);
/// A stretch with fewer animation frames than this says nothing about smoothness.
const MIN_FRAMES: usize = 24;
/// Frame-to-frame time above this many refresh intervals counts as a dropped frame.
const DROP_AT: f64 = 1.5;
/// Share of dropped frames from which a stretch is logged.
const LOG_SHARE: f64 = 0.03;
/// A single piece of UI-thread work this long is reported whatever the frame rate.
const HANG: Duration = Duration::from_millis(50);
/// UI-thread work this long delays a frame on any display the app meets.
const BUDGET: Duration = Duration::from_millis(12);

/// Starts the probe. Call once, after the app's globals exist.
pub fn start(cx: &mut App) {
    profiler::set_trace_enabled(true);
    let spawned = std::thread::Builder::new()
        .name("frame-probe".into())
        .spawn(|| {
            let mut frames = FrameTimingCollector::new();
            loop {
                std::thread::sleep(WINDOW);
                let events = frames.collect_unseen();
                mark_for_hitch_probe(&events);
                if let Some(line) = summarize(&events) {
                    tracing::warn!("frames: {line}");
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("frame probe not started: {e}");
    }
    let config = HangMonitorConfig {
        threshold: HANG,
        frame_budget: BUDGET,
        interval: WINDOW,
    };
    if let Err(e) = cx.start_hang_monitor(config, report_late) {
        tracing::warn!("late-frame monitor not started: {e}");
    }
}

/// Hands every drawn and presented frame to `hitch_probe` as a run of the UI on the precise system
/// clock. A presented frame's run is stretched by [`GPU_TAIL`]: the GPU draws it after the hand-off.
fn mark_for_hitch_probe(events: &[FrameEvent]) {
    use corepilot_core::hitch_probe::{now_ft, record, Src};
    const GPU_TAIL: i64 = 3 * 10_000;
    let (at, ft) = (std::time::Instant::now(), now_ft());
    let to_ft = |i: std::time::Instant| ft - (at.saturating_duration_since(i).as_nanos() / 100) as i64;
    for event in events {
        match event {
            FrameEvent::Draw(f) => record(Src::Ui, to_ft(f.draw_start), to_ft(f.draw_end)),
            FrameEvent::Present(p) => {
                record(Src::Ui, to_ft(p.present_start), to_ft(p.present_end) + GPU_TAIL)
            }
        }
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

/// `values` sorted in place; its value at fraction `q` (0..=1), 0 when empty.
fn quantile(values: &mut [f64], q: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    let last = values.len().saturating_sub(1);
    values
        .get((last as f64 * q).round() as usize)
        .copied()
        .unwrap_or(0.0)
}

/// One line for a stretch of frames, or `None` when it was too short or ran evenly.
fn summarize(events: &[FrameEvent]) -> Option<String> {
    let mut draw = Vec::new();
    let (mut layout, mut prepaint, mut paint) = (0.0, 0.0, 0.0);
    let mut refresh = None;
    let mut present = Vec::new();
    let mut gaps = Vec::new();
    let mut lag = Vec::new();
    // Time between the compositor ticks of consecutive frames: a long one with a short
    // tick-to-draw means the clock skipped a refresh, not the UI thread.
    let mut tick_gaps = Vec::new();
    let mut last_tick = None;
    for event in events {
        match event {
            FrameEvent::Draw(f) => {
                draw.push(ms(f.draw_end.duration_since(f.draw_start)));
                layout += ms(f.phases.request_layout);
                prepaint += ms(f.phases.prepaint);
                paint += ms(f.phases.paint);
                refresh = refresh.or(f.refresh_interval);
                lag.extend(f.signal_at.map(|at| ms(f.draw_start.saturating_duration_since(at))));
                if let Some(at) = f.signal_at {
                    tick_gaps.extend(last_tick.map(|last| ms(at.saturating_duration_since(last))));
                    last_tick = Some(at);
                }
            }
            FrameEvent::Present(p) => {
                present.push(ms(p.present_duration()));
                gaps.extend(p.animation_interval.map(ms));
            }
        }
    }
    if gaps.len() < MIN_FRAMES || draw.is_empty() {
        return None;
    }
    let refresh_ms = refresh.map_or(1000.0 / 60.0, ms);
    let dropped = gaps.iter().filter(|g| **g > refresh_ms * DROP_AT).count();
    let late_draws = draw.iter().filter(|d| **d > refresh_ms).count();
    if (dropped as f64) < gaps.len() as f64 * LOG_SHARE && late_draws == 0 {
        return None;
    }
    let n = draw.len() as f64;
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let late_ticks = tick_gaps.iter().filter(|g| **g > refresh_ms * DROP_AT).count();
    Some(format!(
        "{} animated, {dropped} dropped (gap > {:.1} ms); refresh {refresh_ms:.2} ms; \
         gap avg {:.1} p95 {:.1} max {:.1}; draw avg {:.2} p95 {:.2} max {:.2} \
         (layout {:.2} prepaint {:.2} paint {:.2}), {late_draws} over one refresh; \
         present avg {:.2} max {:.2}; tick to draw avg {:.2} p95 {:.2} max {:.2}; \
         {late_ticks} ticks a refresh or more late",
        gaps.len(),
        refresh_ms * DROP_AT,
        mean(&gaps),
        quantile(&mut gaps, 0.95),
        gaps.iter().copied().fold(0.0, f64::max),
        mean(&draw),
        quantile(&mut draw, 0.95),
        draw.iter().copied().fold(0.0, f64::max),
        layout / n,
        prepaint / n,
        paint / n,
        mean(&present),
        present.iter().copied().fold(0.0, f64::max),
        mean(&lag),
        quantile(&mut lag, 0.95),
        lag.iter().copied().fold(0.0, f64::max),
    ))
}

/// Last path segment of a type or file name: enough to find it, short enough for a log line.
fn short(name: &str) -> &str {
    name.rsplit(['\\', '/']).next().unwrap_or(name).rsplit("::").next().unwrap_or(name)
}

fn describe(event: &ForegroundEvent) -> String {
    let took = ms(event.duration());
    match event {
        ForegroundEvent::View(v) => format!(
            "view {} {:?} {took:.1} (own {:.1})",
            short(v.name),
            v.phase,
            ms(v.self_duration)
        ),
        ForegroundEvent::Draw(f) => format!(
            "draw {took:.1} (layout {:.1} prepaint {:.1} paint {:.1}, {} invalidations)",
            ms(f.phases.request_layout),
            ms(f.phases.prepaint),
            ms(f.phases.paint),
            f.invalidations
        ),
        ForegroundEvent::Present(_) => format!("present {took:.1}"),
        ForegroundEvent::TaskPoll(t) => {
            format!("task {}:{} {took:.1}", short(t.location.file()), t.location.line())
        }
        ForegroundEvent::Action(a) => format!("action {} {took:.1}", a.name),
        ForegroundEvent::Input(i) => format!("input {} {took:.1}", i.kind),
        ForegroundEvent::SmallPolls(_) => format!("small tasks {took:.1}"),
    }
}

/// One line per poll that saw late frames: how many, and what held the worst one up.
fn report_late(poll: HangMonitorPoll) {
    let worst = poll.incidents.iter().max_by(|a, b| {
        let longest = |i: &&gpui_kit::profiler::hang::HangIncident| {
            i.contributors.iter().map(|c| c.duration()).max().unwrap_or_default()
        };
        longest(a).cmp(&longest(b))
    });
    let Some(worst) = worst else {
        return;
    };
    let what: Vec<String> = worst.contributors.iter().take(6).map(describe).collect();
    tracing::warn!(
        "late frames: {} in {:.0} s; worst ({}): {} [ms]",
        poll.incidents.len(),
        WINDOW.as_secs_f64(),
        worst.trigger.as_str(),
        what.join("; ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantile_reads_the_sorted_values() {
        let mut v = [9.0, 1.0, 5.0, 3.0, 7.0];
        assert_eq!(quantile(&mut v, 0.0), 1.0);
        assert_eq!(quantile(&mut v, 0.5), 5.0);
        assert_eq!(quantile(&mut v, 1.0), 9.0);
        assert_eq!(quantile(&mut [], 0.95), 0.0);
    }

    #[test]
    fn names_are_cut_to_their_last_segment() {
        assert_eq!(short("corepilot::views::hw_fans::HwFansView"), "HwFansView");
        assert_eq!(short(r"crates\corepilot-ui\src\shell\root_shell.rs"), "root_shell.rs");
        assert_eq!(short("plain"), "plain");
    }

    #[test]
    fn a_short_or_empty_stretch_is_not_reported() {
        assert_eq!(summarize(&[]), None);
    }
}
