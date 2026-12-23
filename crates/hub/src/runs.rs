//! Runs of pipelines, their jobs and steps, as the windows show them.

use i18n::{mark, tr, trf};

/// Runs a page of the list has.
pub const PAGE: usize = 50;

/// How a run, job or step stands. One value for what GitHub says with two (status, conclusion).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum State {
    #[default]
    Queued,
    /// Waits for an approval, or for a group of runs that go one after another.
    Waiting,
    Running,
    Success,
    Failure,
    TimedOut,
    Cancelled,
    Skipped,
    Neutral,
    ActionRequired,
}

impl State {
    pub fn parse(status: &str, conclusion: &str) -> State {
        match status {
            "in_progress" => State::Running,
            "waiting" | "pending" => State::Waiting,
            "queued" | "requested" => State::Queued,
            _ => match conclusion {
                "success" => State::Success,
                "failure" | "startup_failure" => State::Failure,
                "timed_out" => State::TimedOut,
                "cancelled" => State::Cancelled,
                "skipped" => State::Skipped,
                "action_required" => State::ActionRequired,
                _ => State::Neutral,
            },
        }
    }

    pub fn active(self) -> bool {
        matches!(self, State::Queued | State::Waiting | State::Running)
    }

    pub fn failed(self) -> bool {
        matches!(self, State::Failure | State::TimedOut)
    }

    pub fn label(self) -> &'static str {
        match self {
            State::Queued => mark("Queued"),
            State::Waiting => mark("Waiting"),
            State::Running => mark("Running"),
            State::Success => mark("Passed"),
            State::Failure => mark("Failed"),
            State::TimedOut => mark("Timed out"),
            State::Cancelled => mark("Cancelled"),
            State::Skipped => mark("Skipped"),
            State::Neutral => mark("Neutral"),
            State::ActionRequired => mark("Needs an action"),
        }
    }

    /// Of several jobs shown as one (a matrix): what matters most.
    pub fn of_all(states: impl IntoIterator<Item = State>) -> State {
        let rank = |s: State| match s {
            State::Failure => 9,
            State::TimedOut => 8,
            State::Running => 7,
            State::Waiting => 6,
            State::Queued => 5,
            State::ActionRequired => 4,
            State::Cancelled => 3,
            State::Success => 2,
            State::Neutral => 1,
            State::Skipped => 0,
        };
        states.into_iter().max_by_key(|s| rank(*s)).unwrap_or(State::Skipped)
    }
}

/// Which runs the list asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunQuery {
    pub workflow: Option<u64>,
    pub branch: Option<String>,
    pub status: Option<StatusFilter>,
    pub actor: Option<String>,
    /// Runs of this commit only.
    pub sha: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusFilter {
    Failed,
    Passed,
    Running,
    Queued,
    Cancelled,
}

impl StatusFilter {
    pub const ALL: [StatusFilter; 5] = [StatusFilter::Failed, StatusFilter::Passed, StatusFilter::Running, StatusFilter::Queued, StatusFilter::Cancelled];

    pub fn label(self) -> &'static str {
        match self {
            StatusFilter::Failed => mark("Failed"),
            StatusFilter::Passed => mark("Passed"),
            StatusFilter::Running => mark("Running"),
            StatusFilter::Queued => mark("Queued"),
            StatusFilter::Cancelled => mark("Cancelled"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub id: u64,
    pub number: u64,
    pub attempt: u64,
    pub workflow: u64,
    pub workflow_name: String,
    /// The workflow's file, `.github/workflows/ci.yml`.
    pub path: String,
    pub title: String,
    pub branch: String,
    pub sha: String,
    pub actor: String,
    pub event: String,
    pub state: State,
    /// ISO 8601, UTC.
    pub created: String,
    /// The start of this attempt.
    pub started: String,
    pub updated: String,
    pub url: String,
}

impl Run {
    /// Seconds it took, or takes so far.
    pub fn seconds(&self, now: u64) -> Option<u64> {
        if matches!(self.state, State::Queued | State::Waiting) {
            return None;
        }
        let end = if self.state.active() { now } else { time(&self.updated)? };
        Some(end.saturating_sub(time(&self.started)?))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Workflow {
    pub id: u64,
    pub name: String,
    pub path: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub state: State,
    pub started: String,
    pub completed: String,
    pub runner: String,
    pub labels: Vec<String>,
    pub url: String,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub number: u64,
    pub name: String,
    pub state: State,
    pub started: String,
    pub completed: String,
}

/// Start and end in seconds since the epoch; a running one ends now.
fn span(state: State, started: &str, completed: &str, now: u64) -> Option<(u64, u64)> {
    if matches!(state, State::Queued | State::Waiting | State::Skipped) {
        return None;
    }
    let start = time(started)?;
    let end = if state == State::Running { now } else { time(completed)? };
    Some((start, end.max(start)))
}

impl Job {
    pub fn span(&self, now: u64) -> Option<(u64, u64)> {
        span(self.state, &self.started, &self.completed, now)
    }
}

impl Step {
    pub fn span(&self, now: u64) -> Option<(u64, u64)> {
        span(self.state, &self.started, &self.completed, now)
    }
}

/// An error or warning a job left at a line of a file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Annotation {
    pub path: String,
    /// 1-based.
    pub line: usize,
    pub end_line: usize,
    pub level: Level,
    pub title: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Level {
    #[default]
    Notice,
    Warning,
    Error,
}

impl Level {
    /// Higher is worse.
    pub fn rank(self) -> u8 {
        self as u8
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Artifact {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub expired: bool,
}

/// What is sent to the service, each after a question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    RerunAll { run: u64, number: u64, debug: bool },
    RerunFailed { run: u64, number: u64, debug: bool },
    RerunJob { job: u64, name: String, debug: bool },
    Cancel { run: u64, number: u64 },
    Start { workflow: u64, name: String, branch: String, inputs: Vec<(String, String)> },
}

impl Act {
    pub fn question(&self) -> String {
        let n = |n: &u64| n.to_string();
        match self {
            Act::RerunAll { number, debug: false, .. } => trf("Run all jobs of #{number} again?", &[("number", &n(number))]),
            Act::RerunAll { number, .. } => trf("Run all jobs of #{number} again with debug logging?", &[("number", &n(number))]),
            Act::RerunFailed { number, debug: false, .. } => trf("Run the failed jobs of #{number} again?", &[("number", &n(number))]),
            Act::RerunFailed { number, .. } => trf("Run the failed jobs of #{number} again with debug logging?", &[("number", &n(number))]),
            Act::RerunJob { name, debug: false, .. } => trf("Run the job “{name}” again, and the ones that need it?", &[("name", name)]),
            Act::RerunJob { name, .. } => trf("Run the job “{name}” again with debug logging, and the ones that need it?", &[("name", name)]),
            Act::Cancel { number, .. } => trf("Cancel run #{number}?", &[("number", &n(number))]),
            Act::Start { name, branch, .. } => trf("Run “{name}” on {branch}?", &[("name", name), ("branch", branch)]),
        }
    }

    /// The button that sends it.
    pub fn button(&self) -> &'static str {
        tr(match self {
            Act::RerunAll { .. } | Act::RerunFailed { .. } | Act::RerunJob { .. } => "Run Again",
            Act::Cancel { .. } => "Cancel Run",
            Act::Start { .. } => "Run",
        })
    }

    pub fn done(&self) -> String {
        match self {
            Act::RerunAll { number, .. } | Act::RerunFailed { number, .. } => trf("#{number} runs again", &[("number", &number.to_string())]),
            Act::RerunJob { name, .. } => trf("“{name}” runs again", &[("name", name)]),
            Act::Cancel { number, .. } => trf("Asked to cancel #{number}", &[("number", &number.to_string())]),
            Act::Start { name, branch, .. } => trf("Started “{name}” on {branch}", &[("name", name), ("branch", branch)]),
        }
    }
}

pub fn time(iso: &str) -> Option<u64> {
    git::github::parse_iso(iso)
}

/// "48s", "3m 07s", "1h 12m".
pub fn duration(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// "812 B", "3.4 MB".
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64 / 1024.;
    let mut unit = 0;
    while v >= 999.5 && unit + 1 < UNITS.len() {
        v /= 1024.;
        unit += 1;
    }
    if v < 9.95 {
        format!("{v:.1} {}", UNITS[unit])
    } else {
        format!("{v:.0} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states() {
        assert_eq!(State::parse("completed", "success"), State::Success);
        assert_eq!(State::parse("completed", "startup_failure"), State::Failure);
        assert_eq!(State::parse("in_progress", ""), State::Running);
        assert_eq!(State::parse("completed", "something new"), State::Neutral);
        assert_eq!(State::of_all([State::Success, State::Running, State::Skipped]), State::Running);
        assert_eq!(State::of_all([State::Running, State::Failure]), State::Failure);
        assert_eq!(State::of_all([]), State::Skipped);
    }

    #[test]
    fn times() {
        let mut run = Run { state: State::Success, started: "2026-12-01T10:00:00Z".into(), updated: "2026-12-01T10:02:05Z".into(), ..Run::default() };
        assert_eq!(run.seconds(0), Some(125));
        run.state = State::Running;
        assert_eq!(run.seconds(time("2026-12-01T10:00:30Z").unwrap()), Some(30));
        // A clock behind the service's is not a negative time.
        assert_eq!(run.seconds(0), Some(0));
        run.state = State::Queued;
        assert_eq!(run.seconds(9), None);
        run.state = State::Success;
        run.started.clear();
        assert_eq!(run.seconds(9), None);
        assert_eq!([0, 59, 60, 187, 3600, 4350].map(duration), ["0s", "59s", "1m 00s", "3m 07s", "1h 00m", "1h 12m"]);
    }

    #[test]
    fn sizes() {
        assert_eq!([0, 1023, 1024, 3_565_158, 52_428_800, 1_073_741_824].map(size), ["0 B", "1023 B", "1.0 KB", "3.4 MB", "50 MB", "1.0 GB"]);
        assert_eq!(size(1_048_575), "1.0 MB");
    }
}
