use std::{
    sync::{Condvar, LazyLock, Mutex, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use util::ResultExt;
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

/// litebrisk: how many frames in a row nothing may happen before the vsync thread rests. The
/// slack covers work that a message started and the paint that follows it.
const QUIET_FRAMES: u32 = 10;

/// litebrisk: how often a resting vsync thread still looks for a lost GPU device.
pub(crate) const REST_CHECK: Duration = Duration::from_secs(1);

/// litebrisk: lets the vsync thread rest while nothing happens in the program. A frame can only
/// be wanted after the main thread handled a message, drew, or asked for the next frame; each of
/// these reports [`FrameGate::activity`].
pub(crate) struct FrameGate {
    state: Mutex<GateState>,
    wake: Condvar,
}

struct GateState {
    active: bool,
    resting: bool,
}

pub(crate) static FRAME_GATE: FrameGate = FrameGate::new();

impl FrameGate {
    const fn new() -> Self {
        Self {
            state: Mutex::new(GateState { active: true, resting: false }),
            wake: Condvar::new(),
        }
    }

    pub(crate) fn activity(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.active = true;
        if state.resting {
            self.wake.notify_one();
        }
    }

    /// Counts a finished frame in `quiet`; true when the thread should rest.
    pub(crate) fn frame_done(&self, quiet: &mut u32) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        *quiet = if std::mem::take(&mut state.active) { 0 } else { *quiet + 1 };
        *quiet >= QUIET_FRAMES
    }

    /// Waits for activity, at most `timeout`; whether there was any.
    pub(crate) fn rest(&self, timeout: Duration) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.resting = true;
        let (mut state, _) = self
            .wake
            .wait_timeout_while(state, timeout, |state| !state.active)
            .unwrap_or_else(PoisonError::into_inner);
        state.resting = false;
        state.active
    }
}

pub(crate) struct VSyncProvider {
    interval: Duration,
    f: Box<dyn Fn() -> bool>,
}

impl VSyncProvider {
    pub(crate) fn new() -> Self {
        let interval = get_dwm_interval()
            .context("Failed to get DWM interval")
            .log_err()
            .unwrap_or(DEFAULT_VSYNC_INTERVAL);
        let f = Box::new(|| unsafe { DwmFlush().is_ok() });
        Self { interval, f }
    }

    pub(crate) fn wait_for_vsync(&self) {
        let vsync_start = Instant::now();
        let wait_succeeded = (self.f)();
        let elapsed = vsync_start.elapsed();
        // DwmFlush and DCompositionWaitForCompositorClock returns very early
        // instead of waiting until vblank when the monitor goes to sleep or is
        // unplugged (nothing to present due to desktop occlusion). We use 1ms as
        // a threshold for the duration of the wait functions and fallback to
        // Sleep() if it returns before that. This could happen during normal
        // operation for the first call after the vsync thread becomes non-idle,
        // but it shouldn't happen often.
        if !wait_succeeded || elapsed < VSYNC_INTERVAL_THRESHOLD {
            log::trace!("VSyncProvider::wait_for_vsync() took less time than expected");
            std::thread::sleep(self.interval);
        }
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
    use std::sync::Arc;

    #[test]
    fn rests_after_quiet_frames_only() {
        let gate = FrameGate::new();
        let mut quiet = 0;
        assert!(!gate.frame_done(&mut quiet));
        assert!((1..QUIET_FRAMES).all(|_| !gate.frame_done(&mut quiet)));
        gate.activity();
        assert!(!gate.frame_done(&mut quiet));
        assert_eq!(quiet, 0);
        assert!((1..QUIET_FRAMES).all(|_| !gate.frame_done(&mut quiet)));
        assert!(gate.frame_done(&mut quiet));
    }

    #[test]
    fn activity_wakes_a_resting_thread() {
        let gate = Arc::new(FrameGate::new());
        // Activity before the rest is not lost.
        assert!(gate.rest(Duration::ZERO));
        gate.frame_done(&mut 0);
        assert!(!gate.rest(Duration::from_millis(1)));
        let resting = std::thread::spawn({
            let gate = gate.clone();
            move || gate.rest(Duration::from_secs(60))
        });
        gate.activity();
        assert!(resting.join().unwrap());
    }
}
