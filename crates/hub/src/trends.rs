//! Is a workflow getting slower, and how often does it fail: from its last finished runs.

use crate::runs::{Run, State};

/// One finished run in the chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub run: u64,
    pub number: u64,
    pub seconds: u64,
    pub state: State,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trend {
    /// Oldest first.
    pub points: Vec<Point>,
    /// The middle duration of the passed runs: the older half, the newer half.
    pub before: Option<u64>,
    pub now: Option<u64>,
    pub failed: usize,
    /// Runs that passed or failed; cancelled and skipped ones say nothing.
    pub counted: usize,
}

/// Passed runs each half needs before the halves are compared.
const HALF: usize = 4;

impl Trend {
    pub fn of(runs: &[Run]) -> Trend {
        let mut runs: Vec<&Run> = runs.iter().filter(|r| r.state == State::Success || r.state.failed()).collect();
        runs.sort_by(|a, b| a.created.cmp(&b.created).then(a.id.cmp(&b.id)));
        let points: Vec<Point> = runs.iter().filter_map(|r| Some(Point { run: r.id, number: r.number, seconds: r.seconds(0)?, state: r.state })).collect();
        // A run that failed early says nothing about the speed.
        let passed: Vec<u64> = points.iter().filter(|p| p.state == State::Success).map(|p| p.seconds).collect();
        let (old, new) = passed.split_at(passed.len() / 2);
        let halves = old.len() >= HALF;
        Trend {
            before: halves.then(|| median(old)).flatten(),
            now: median(if halves { new } else { &passed }),
            failed: points.iter().filter(|p| p.state.failed()).count(),
            counted: points.len(),
            points,
        }
    }

    /// How much longer (or, below zero, shorter) the newer runs take, in percent. None when
    /// there are too few to tell.
    pub fn change(&self) -> Option<i64> {
        let (before, now) = (self.before.filter(|b| *b > 0)?, self.now?);
        Some(((now as f64 / before as f64 - 1.) * 100.).round() as i64)
    }

    pub fn failure_rate(&self) -> Option<u64> {
        (self.counted > 0).then(|| (self.failed as f64 * 100. / self.counted as f64).round() as u64)
    }
}

fn median(v: &[u64]) -> Option<u64> {
    let mut v = v.to_vec();
    v.sort_unstable();
    let mid = v.len() / 2;
    match v.len() {
        0 => None,
        n if n % 2 == 1 => Some(v[mid]),
        _ => Some((v[mid - 1] + v[mid]) / 2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: u64, seconds: u64, state: State) -> Run {
        let at = |s: u64| format!("2026-12-{:02}T10:{:02}:{:02}Z", id, s / 60, s % 60);
        Run { id, number: id, state, created: at(0), started: at(0), updated: at(seconds), ..Run::default() }
    }

    #[test]
    fn slower() {
        let mut runs: Vec<Run> = (1..=10).map(|i| run(i, if i <= 5 { 100 } else { 150 }, State::Success)).collect();
        runs.push(run(11, 7, State::Failure));
        runs.push(run(12, 1, State::Cancelled));
        runs.reverse();
        let t = Trend::of(&runs);
        assert_eq!((t.before, t.now, t.change()), (Some(100), Some(150), Some(50)));
        assert_eq!((t.failed, t.counted, t.failure_rate()), (1, 11, Some(9)));
        assert_eq!(t.points.first().map(|p| p.run), Some(1));
        assert_eq!(t.points.last().map(|p| p.run), Some(11));
    }

    #[test]
    fn too_few() {
        assert_eq!(Trend::of(&[]), Trend::default());
        let t = Trend::of(&[run(1, 60, State::Success), run(2, 80, State::Success)]);
        assert_eq!((t.now, t.change()), (Some(70), None));
        assert_eq!(Trend::of(&[run(1, 5, State::Failure)]).failure_rate(), Some(100));
        assert_eq!(Trend::of(&[]).failure_rate(), None);
    }
}
