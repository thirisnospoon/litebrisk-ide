//! What the window's taskbar button should show (`platform::taskbar` draws it): when the end
//! of a task is worth flashing for, and the progress of the test runs.

use platform::taskbar::Progress;
use std::time::Duration;

/// Shorter tasks end while the user still waits for them.
const LONG_TASK: Duration = Duration::from_secs(10);

/// Whether the button flashes for a task that ran for `took` and ended by itself.
pub fn worth_flashing(on: bool, window_active: bool, took: Duration) -> bool {
    on && !window_active && took >= LONG_TASK
}

/// The tests of one run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TestCount {
    pub done: u64,
    pub failed: u64,
    /// The tests known so far, and whether these are all of them.
    pub total: u64,
    pub all_known: bool,
}

struct TestRun {
    /// Its tab in the Run window.
    tab: u64,
    count: TestCount,
    ended: bool,
}

/// The test runs the button shows: those going on and, until [`TestRuns::release`], the ones
/// that ended with them. Several at once share one bar.
#[derive(Default)]
pub struct TestRuns(Vec<TestRun>);

impl TestRuns {
    /// The runs going on now. One that is missing here and has not ended lost its tab.
    pub fn running(&mut self, now: &[(u64, TestCount)]) {
        self.0.retain(|r| r.ended || now.iter().any(|(tab, _)| *tab == r.tab));
        for (tab, count) in now {
            self.set(TestRun { tab: *tab, count: *count, ended: false });
        }
    }

    /// A run ended; `None` when the user stopped it.
    pub fn ended(&mut self, tab: u64, count: Option<TestCount>) {
        match count.filter(|c| c.total > 0) {
            Some(count) => self.set(TestRun { tab, count, ended: true }),
            None => self.0.retain(|r| r.tab != tab),
        }
    }

    fn set(&mut self, run: TestRun) {
        if let Some(r) = self.0.iter_mut().find(|r| r.tab == run.tab) {
            *r = run;
            return;
        }
        // The first run after the others ended starts a new bar.
        if self.over() {
            self.0.clear();
        }
        self.0.push(run);
    }

    /// Everything ended: what is shown is the result.
    pub fn over(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(|r| r.ended)
    }

    /// The result was seen.
    pub fn release(&mut self) {
        if self.over() {
            self.0.clear();
        }
    }

    pub fn progress(&self) -> Progress {
        if self.0.is_empty() {
            return Progress::None;
        }
        let sum = |f: fn(&TestCount) -> u64| self.0.iter().map(|r| f(&r.count)).sum::<u64>();
        let (done, total) = (sum(|c| c.done), sum(|c| c.total));
        // A run that ended with tests left crashed.
        let failed = self.0.iter().any(|r| r.count.failed > 0 || r.ended && r.count.done < r.count.total);
        let known = total > 0 && self.0.iter().all(|r| r.ended || r.count.all_known);
        match (failed, known) {
            (true, true) => Progress::Failed { done, total },
            // The system has no red without a length.
            (true, false) => Progress::Failed { done: 1, total: 1 },
            (false, true) => Progress::Normal { done, total },
            (false, false) => Progress::Busy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(done: u64, failed: u64, total: u64) -> TestCount {
        TestCount { done, failed, total, all_known: true }
    }

    #[test]
    fn only_a_long_task_in_the_background_flashes() {
        let long = Duration::from_secs(10);
        assert!(worth_flashing(true, false, long));
        assert!(!worth_flashing(true, true, long));
        assert!(!worth_flashing(false, false, long));
        assert!(!worth_flashing(true, false, long - Duration::from_millis(1)));
    }

    #[test]
    fn a_passing_run_goes_from_busy_to_full() {
        let mut t = TestRuns::default();
        assert_eq!(t.progress(), Progress::None);
        t.running(&[(1, TestCount::default())]);
        assert_eq!(t.progress(), Progress::Busy);
        t.running(&[(1, count(0, 0, 4))]);
        assert_eq!(t.progress(), Progress::Normal { done: 0, total: 4 });
        t.running(&[(1, count(3, 0, 4))]);
        t.ended(1, Some(count(4, 0, 4)));
        assert_eq!(t.progress(), Progress::Normal { done: 4, total: 4 });
        // The panel has no running tests any more: the result stays until it is released.
        t.running(&[]);
        assert!(t.over());
        t.release();
        assert_eq!(t.progress(), Progress::None);
    }

    #[test]
    fn a_failure_stays_red() {
        let mut t = TestRuns::default();
        t.running(&[(1, count(1, 1, 4))]);
        assert_eq!(t.progress(), Progress::Failed { done: 1, total: 4 });
        t.running(&[(1, count(2, 1, 4))]);
        t.release();
        assert_eq!(t.progress(), Progress::Failed { done: 2, total: 4 }, "a run going on is not released");
        // The runner died with two tests left, none of them failed.
        t.ended(1, Some(count(2, 0, 4)));
        assert_eq!(t.progress(), Progress::Failed { done: 2, total: 4 });
    }

    #[test]
    fn a_growing_total_has_no_length() {
        let growing = |done, failed| TestCount { done, failed, total: done, all_known: false };
        let mut t = TestRuns::default();
        t.running(&[(1, growing(5, 0))]);
        assert_eq!(t.progress(), Progress::Busy);
        t.running(&[(1, growing(6, 1))]);
        assert_eq!(t.progress(), Progress::Failed { done: 1, total: 1 });
        t.ended(1, Some(growing(6, 0)));
        assert_eq!(t.progress(), Progress::Normal { done: 6, total: 6 });
    }

    #[test]
    fn nothing_is_left_of_a_stopped_closed_or_empty_run() {
        for end in [None, Some(TestCount::default())] {
            let mut t = TestRuns::default();
            t.running(&[(1, count(1, 1, 4))]);
            t.ended(1, end);
            assert_eq!(t.progress(), Progress::None);
        }
        let mut t = TestRuns::default();
        t.running(&[(1, count(1, 0, 4))]);
        t.running(&[]);
        assert_eq!(t.progress(), Progress::None);
    }

    #[test]
    fn runs_at_once_share_the_bar_and_a_later_one_starts_over() {
        let mut t = TestRuns::default();
        t.running(&[(1, count(1, 0, 4)), (2, count(0, 0, 6))]);
        assert_eq!(t.progress(), Progress::Normal { done: 1, total: 10 });
        t.ended(1, Some(count(4, 0, 4)));
        t.running(&[(2, count(1, 0, 6))]);
        assert_eq!(t.progress(), Progress::Normal { done: 5, total: 10 });
        t.ended(2, Some(count(6, 1, 6)));
        assert_eq!(t.progress(), Progress::Failed { done: 10, total: 10 });
        t.running(&[(3, count(0, 0, 2))]);
        assert_eq!(t.progress(), Progress::Normal { done: 0, total: 2 });
        // One that ended before it was ever seen running replaces an older result too.
        t.ended(3, Some(count(2, 0, 2)));
        t.ended(4, Some(count(1, 0, 1)));
        assert_eq!(t.progress(), Progress::Normal { done: 1, total: 1 });
    }
}
