//! What a project's hosting service has besides pull requests: the runs of its pipelines
//! (GitHub Actions) and its issues. The windows know the [`Service`] only; [`github`] is the
//! one there is, through the `gh` command as the Pull Requests window. Nothing here draws or
//! keeps a thread: calls block and belong on a background one.

pub mod github;
pub mod graph;
pub mod issues;
#[cfg(test)]
mod live_tests;
pub mod log;
pub mod poll;
pub mod runs;
pub mod trends;
pub mod workflow;
mod yaml;

use issues::{Issue, IssueDetail, IssueQuery, IssueWrite, Label};
use poll::Budget;
use runs::{Act, Annotation, Artifact, Job, Run, RunQuery, Workflow};
use std::path::Path;

/// A call that did not work.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Failure {
    pub text: String,
    /// The service said how it stands with the calls that are left.
    pub budget: Budget,
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Failure { text, budget: Budget::default() }
    }
}

/// What a call that is repeated gave: `value` is None when nothing changed since the answer
/// that had the tag `known`.
#[derive(Clone, Debug)]
pub struct Fresh<T> {
    pub value: Option<T>,
    pub tag: Option<String>,
    pub budget: Budget,
}

pub type Reply<T> = Result<T, Failure>;

/// The pipelines and issues of one repository.
pub trait Service: Send + Sync {
    /// Newest first, a page (from 1) of [`runs::PAGE`].
    fn runs(&self, query: &RunQuery, page: usize, known: Option<&str>) -> Reply<Fresh<Vec<Run>>>;
    fn run(&self, id: u64) -> Reply<Run>;
    fn workflows(&self) -> Reply<Vec<Workflow>>;
    /// The jobs of the run's last attempt.
    fn jobs(&self, run: u64, known: Option<&str>) -> Reply<Fresh<Vec<Job>>>;
    /// A finished job's log as the service keeps it, times and colours included.
    fn log(&self, job: u64) -> Reply<String>;
    fn annotations(&self, job: u64) -> Reply<Vec<Annotation>>;
    fn artifacts(&self, run: u64) -> Reply<Vec<Artifact>>;
    /// A file's text at a commit, branch or tag, for a workflow that is not in the local repository.
    fn file(&self, path: &str, rev: &str) -> Reply<String>;
    fn act(&self, act: &Act) -> Reply<()>;
    /// Writes the artifact (a zip archive) to `to`.
    fn download(&self, artifact: u64, to: &Path) -> Reply<()>;
    /// The name of the account that is signed in.
    fn me(&self) -> Reply<String>;

    fn issues(&self, query: &IssueQuery) -> Reply<Vec<Issue>>;
    fn issue(&self, number: u64) -> Reply<IssueDetail>;
    fn labels(&self) -> Reply<Vec<Label>>;
    /// The names of the people an issue can be given to.
    fn assignees(&self) -> Reply<Vec<String>>;
    /// Sends `write`; the address of the issue it made, or of the one it changed.
    fn write(&self, write: &IssueWrite) -> Reply<String>;
}
