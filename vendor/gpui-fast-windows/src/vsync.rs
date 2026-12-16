use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use gpui::FrameRequestSource;
use gpui_util::ResultExt;
use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo},
    System::Performance::QueryPerformanceFrequency,
};

static QPC_TICKS_PER_SECOND: LazyLock<u64> = LazyLock::new(|| {
    let mut frequency = 0;
    // On systems that run Windows XP or later, the function will always succeed and
    // will thus never return zero.
    unsafe { QueryPerformanceFrequency(&mut frequency).unwrap() };
    frequency as u64
});

const VSYNC_INTERVAL_THRESHOLD: Duration = Duration::from_millis(1);
const DEFAULT_VSYNC_INTERVAL: Duration = Duration::from_micros(16_666); // ~60Hz
// CorePilot (2026-11-21): how many compositor waits in a row have to return early before the
// provider decides there is no compositor clock and sleeps instead. See `wait_for_vsync`.
const EARLY_RETURNS_BEFORE_SLEEP: u8 = 3;

pub(crate) struct VSyncProvider {
    interval: Duration,
    f: Box<dyn Fn() -> bool>,
    early_returns: std::cell::Cell<u8>,
}

impl VSyncProvider {
    pub(crate) fn new() -> Self {
        let interval = get_dwm_interval()
            .context("Failed to get DWM interval")
            .log_err()
            .unwrap_or(DEFAULT_VSYNC_INTERVAL);
        let f = Box::new(|| unsafe { DwmFlush().is_ok() });
        Self {
            interval,
            f,
            early_returns: std::cell::Cell::new(0),
        }
    }

    pub(crate) fn wait_for_vsync(&self) -> FrameRequestSource {
        let vsync_start = Instant::now();
        let wait_succeeded = (self.f)();
        let elapsed = vsync_start.elapsed();
        // DwmFlush and DCompositionWaitForCompositorClock returns very early
        // instead of waiting until vblank when the monitor goes to sleep or is
        // unplugged (nothing to present due to desktop occlusion). We use 1ms as
        // a threshold for the duration of the wait functions and fallback to
        // Sleep() if it returns before that.
        //
        // CorePilot: one early return is not that. A wait that happens to begin in the last
        // millisecond before a tick returns early too, and that is one wait in six at 165 Hz
        // whenever the worker wakes from idle. As published, each of those slept a whole
        // interval on top (and `sleep` rounds up to the system timer, 15.6 ms unless something
        // holds it at 1 ms): a real tick was thrown away and the next frame came one to two
        // refreshes late. An early return is taken as the tick it is; only a run of them
        // (a sleeping or unplugged display returns at once every time) falls back to sleeping.
        if !wait_succeeded {
            self.early_returns.set(0);
            std::thread::sleep(self.interval);
            return FrameRequestSource::LocalSchedule;
        }
        if elapsed >= VSYNC_INTERVAL_THRESHOLD {
            self.early_returns.set(0);
            return FrameRequestSource::NativeCallback;
        }
        let run = self.early_returns.get().saturating_add(1);
        self.early_returns.set(run);
        if run < EARLY_RETURNS_BEFORE_SLEEP {
            return FrameRequestSource::NativeCallback;
        }
        log::trace!("VSyncProvider::wait_for_vsync() took less time than expected");
        std::thread::sleep(self.interval);
        FrameRequestSource::LocalSchedule
    }
}

fn get_dwm_interval() -> Result<Duration> {
    let mut timing_info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing_info) }?;
    let interval = retrieve_duration(timing_info.qpcRefreshPeriod, *QPC_TICKS_PER_SECOND);
    // Check for interval values that are impossibly low. A 29 microsecond
    // interval was seen (from a qpcRefreshPeriod of 60).
    if interval < VSYNC_INTERVAL_THRESHOLD {
        Ok(retrieve_duration(
            timing_info.rateRefresh.uiDenominator as u64,
            timing_info.rateRefresh.uiNumerator as u64,
        ))
    } else {
        Ok(interval)
    }
}

#[inline]
fn retrieve_duration(counts: u64, ticks_per_second: u64) -> Duration {
    let ticks_per_microsecond = ticks_per_second / 1_000_000;
    Duration::from_micros(counts / ticks_per_microsecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successful_compositor_wait_reports_native_callback() {
        let provider = VSyncProvider {
            interval: Duration::ZERO,
            f: Box::new(|| {
                std::thread::sleep(VSYNC_INTERVAL_THRESHOLD * 2);
                true
            }),
            early_returns: std::cell::Cell::new(0),
        };

        assert_eq!(
            provider.wait_for_vsync(),
            FrameRequestSource::NativeCallback
        );
    }

    #[test]
    fn failed_compositor_wait_reports_local_schedule_even_after_threshold() {
        let provider = VSyncProvider {
            interval: Duration::ZERO,
            f: Box::new(|| {
                std::thread::sleep(VSYNC_INTERVAL_THRESHOLD * 2);
                false
            }),
            early_returns: std::cell::Cell::new(0),
        };

        assert_eq!(provider.wait_for_vsync(), FrameRequestSource::LocalSchedule);
    }

    // CorePilot: one early return is a tick; only a run of them means there is no clock.
    #[test]
    fn a_single_early_return_is_a_tick_and_a_run_of_them_falls_back_to_sleeping() {
        let provider = VSyncProvider {
            interval: Duration::ZERO,
            f: Box::new(|| true),
            early_returns: std::cell::Cell::new(0),
        };

        for _ in 1..EARLY_RETURNS_BEFORE_SLEEP {
            assert_eq!(
                provider.wait_for_vsync(),
                FrameRequestSource::NativeCallback
            );
        }
        assert_eq!(provider.wait_for_vsync(), FrameRequestSource::LocalSchedule);
        assert_eq!(provider.wait_for_vsync(), FrameRequestSource::LocalSchedule);
    }
}
