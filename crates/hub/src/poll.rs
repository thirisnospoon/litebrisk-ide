//! How often the service is asked while a window shows runs. A quick look while something
//! runs, a slow one otherwise, slower as the calls of the hour run out, and not at all before
//! the time the service named.

use std::time::Duration;

/// The calls that are left, from the headers of the last answer. All None: not known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    pub limit: Option<u64>,
    pub remaining: Option<u64>,
    /// Seconds since the epoch.
    pub reset: Option<u64>,
    /// Seconds the service asked to wait.
    pub retry_after: Option<u64>,
}

pub const BUSY: Duration = Duration::from_secs(5);
pub const IDLE: Duration = Duration::from_secs(60);
const MAX_ERROR: u64 = 300;
/// Below this share of the hour's calls the interval grows.
const LOW: f64 = 0.25;

/// The pause before the next look. `active`: something runs or waits to; `failures`: calls in
/// a row that did not work.
pub fn next(active: bool, failures: u32, budget: Budget, now: u64) -> Duration {
    if let Some(s) = budget.retry_after {
        return Duration::from_secs(s.clamp(1, 3600));
    }
    let until_reset = budget.reset.map(|r| r.saturating_sub(now) + 1);
    if budget.remaining == Some(0) {
        return Duration::from_secs(until_reset.unwrap_or(MAX_ERROR).clamp(1, 3600));
    }
    let base = if active { BUSY } else { IDLE };
    if failures > 0 {
        return Duration::from_secs((base.as_secs() << failures.min(6)).min(MAX_ERROR));
    }
    let (Some(limit), Some(remaining)) = (budget.limit.filter(|l| *l > 0), budget.remaining) else { return base };
    if remaining as f64 / limit as f64 >= LOW {
        return base;
    }
    // Half of what is left is for this window, spread over the time to the reset; a look is
    // up to two calls.
    let per_look = until_reset.unwrap_or(3600) as f64 / (remaining as f64 / 4.).max(1.);
    base.max(Duration::from_secs_f64(per_look.min(900.)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(remaining: u64) -> Budget {
        Budget { limit: Some(5000), remaining: Some(remaining), reset: Some(1000 + 1800), retry_after: None }
    }

    #[test]
    fn intervals() {
        assert_eq!(next(true, 0, Budget::default(), 0), BUSY);
        assert_eq!(next(false, 0, left(4999), 1000), IDLE);
        assert_eq!(next(true, 0, left(4000), 1000), BUSY);
        let (some, few) = (next(true, 0, left(1000), 1000), next(true, 0, left(40), 1000));
        assert!(some > BUSY && few > some, "{some:?} {few:?}");
        assert!(few <= Duration::from_secs(900));
    }

    #[test]
    fn waits_when_told_to() {
        assert_eq!(next(true, 0, left(0), 1000), Duration::from_secs(1801));
        // A reset in the past: at once, not never.
        assert_eq!(next(true, 0, left(0), 9000), Duration::from_secs(1));
        let b = Budget { retry_after: Some(90), ..left(4000) };
        assert_eq!(next(true, 3, b, 0), Duration::from_secs(90));
    }

    #[test]
    fn failures_back_off() {
        let at = |n| next(true, n, Budget::default(), 0).as_secs();
        assert_eq!([1, 2, 3, 9, 40].map(at), [10, 20, 40, 300, 300]);
    }
}
