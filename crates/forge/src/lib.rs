//! The Pull Requests window's service: GitHub through `gh` (see `git::github`), or GitLab,
//! gitlab.com and own servers alike, through its REST API ([`gitlab`]). Both fill the types
//! of `git::github`, so there is one window for them.
//!
//! GitLab goes through the REST API with an access token and not through `glab`: nothing has
//! to be installed, own servers work in the same way, and the HTTPS client is in the program
//! already. The token is kept as database passwords are and is sent only to its own host.

mod detect;
#[cfg(any(test, feature = "local-server"))]
pub mod fake;
pub mod gitlab;

pub use detect::{detect, gitlab_hosts, remember_gitlab_host, Found};
use git::github::{Gh, MergeSettings, NewPr, PrDetail, PrFilter, PrSummary, ReviewComment, Service, ThreadState, Write};
pub use gitlab::GitLab;
use std::collections::HashMap;

/// The service of the project's repository, ready for calls.
#[derive(Clone, Debug)]
pub enum Forge {
    GitHub(Gh),
    GitLab(GitLab),
}

/// A [`Write`] that failed, and how many of a review's line comments were posted before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteError {
    pub text: String,
    pub posted: usize,
}

impl From<String> for WriteError {
    fn from(text: String) -> Self {
        Self { text, posted: 0 }
    }
}

impl Forge {
    pub fn service(&self) -> Service {
        match self {
            Forge::GitHub(_) => Service::GitHub,
            Forge::GitLab(_) => Service::GitLab,
        }
    }

    pub fn list(&self, filter: PrFilter, limit: usize) -> Result<Vec<PrSummary>, String> {
        match self {
            Forge::GitHub(g) => g.list(filter, limit),
            Forge::GitLab(g) => g.list(filter, limit),
        }
    }

    pub fn view(&self, number: u64) -> Result<PrDetail, String> {
        match self {
            Forge::GitHub(g) => g.view(number),
            Forge::GitLab(g) => g.view(number),
        }
    }

    pub fn review_comments(&self, number: u64) -> Result<Vec<ReviewComment>, String> {
        match self {
            Forge::GitHub(g) => g.review_comments(number),
            Forge::GitLab(g) => g.review_comments(number),
        }
    }

    /// Each changed file's path and its part of the diff.
    pub fn diff(&self, number: u64) -> Result<Vec<(String, String)>, String> {
        match self {
            Forge::GitHub(g) => g.diff(number),
            Forge::GitLab(g) => g.diff(number),
        }
    }

    pub fn thread_states(&self, number: u64) -> Result<HashMap<u64, ThreadState>, String> {
        match self {
            Forge::GitHub(g) => g.thread_states(number),
            Forge::GitLab(g) => g.thread_states(number),
        }
    }

    pub fn merge_settings(&self) -> Result<MergeSettings, String> {
        match self {
            Forge::GitHub(g) => g.merge_settings(),
            Forge::GitLab(g) => g.merge_settings(),
        }
    }

    pub fn default_branch(&self) -> Result<String, String> {
        match self {
            Forge::GitHub(g) => g.default_branch(),
            Forge::GitLab(g) => g.default_branch(),
        }
    }

    pub fn checkout(&self, number: u64) -> Result<String, String> {
        match self {
            Forge::GitHub(g) => g.checkout(number),
            Forge::GitLab(g) => g.checkout(number),
        }
    }

    /// Creates a request from the current branch; returns its URL.
    pub fn create(&self, pr: &NewPr) -> Result<String, String> {
        match self {
            Forge::GitHub(g) => g.create(pr),
            Forge::GitLab(g) => g.create(pr),
        }
    }

    pub fn write(&self, w: &Write) -> Result<(), WriteError> {
        match self {
            Forge::GitHub(g) => g.write(w).map(drop).map_err(WriteError::from),
            Forge::GitLab(g) => g.write(w),
        }
    }
}
