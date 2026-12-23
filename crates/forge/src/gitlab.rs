//! Merge requests of a GitLab project through the REST API (version 4), in the types of the
//! Pull Requests window.

mod client;
mod parse;

use crate::detect::Found;
use crate::WriteError;
pub use client::Token;
use client::Client;
use git::github::{LineNote, MergeMethod, MergeSettings, NewPr, PrDetail, PrFilter, PrSummary, ReviewComment, ReviewEvent, ThreadState, Write};
use git::Repo;
use i18n::{tr, trf};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct GitLab {
    client: Client,
    /// `projects/<path>`, encoded.
    project: String,
    root: PathBuf,
    /// The Git remote that is the project.
    remote: String,
}

fn credential(host: &str) -> String {
    format!("gitlab:{host}")
}

/// The page of `host` where a token with the right scope is made.
pub fn token_page(host: &str) -> String {
    format!("{}/-/user_settings/personal_access_tokens?name=Litebrisk+IDE&scopes=api", client::site(host))
}

/// The saved token for `host`.
pub fn saved_token(host: &str) -> Option<Token> {
    platform::secrets::load_password(&credential(host)).map(Token::new)
}

/// Asks `host` who the token's user is, and keeps the token when it is good. Returns the
/// user's name.
pub fn sign_in(host: &str, token: Token) -> Result<String, String> {
    let user = Client::new(host, token.clone()).get("user")?;
    let name = parse::text(&user, "username");
    if name.is_empty() {
        return Err(trf("{host} does not answer as a GitLab server", &[("host", host)]));
    }
    platform::secrets::store_password(&credential(host), token.secret())
        .map_err(|e| trf("Cannot save the token: {error}", &[("error", &e.to_string())]))?;
    crate::remember_gitlab_host(host).map_err(|e| e.to_string())?;
    Ok(name)
}

pub fn sign_out(host: &str) {
    platform::secrets::forget_password(&credential(host));
}

impl GitLab {
    pub fn new(root: &Path, at: &Found, token: Token) -> Self {
        let project = format!("projects/{}", client::encode(&at.path));
        Self { client: Client::new(&at.host, token), project, root: root.to_path_buf(), remote: at.remote.clone() }
    }

    fn request(&self, number: u64) -> String {
        format!("{}/merge_requests/{number}", self.project)
    }

    pub fn list(&self, filter: PrFilter, limit: usize) -> Result<Vec<PrSummary>, String> {
        let state = match filter {
            PrFilter::Open => "opened",
            PrFilter::Closed => "closed",
            PrFilter::Merged => "merged",
            PrFilter::All => "all",
        };
        let path = format!("{}/merge_requests?state={state}&order_by=updated_at&sort=desc&per_page={}", self.project, limit.min(100));
        Ok(parse::items(&self.client.get(&path)?).iter().map(parse::summary).collect())
    }

    pub fn view(&self, number: u64) -> Result<PrDetail, String> {
        let request = self.request(number);
        let mr = self.client.get(&request)?;
        let mut d = parse::detail(&mr);
        d.comments = self.client.get_all(&format!("{request}/notes?sort=asc&order_by=created_at"))?.iter().filter_map(parse::comment).collect();
        // Approvals and jobs may be out of the token's reach: the rest is worth showing alone.
        if let Ok(approvals) = self.client.get(&format!("{request}/approvals")) {
            parse::add_approvals(&mut d, &approvals);
        }
        if let Some(pipeline) = mr.get("head_pipeline").filter(|p| p.is_object()) {
            let jobs = parse::number(pipeline, "project_id")
                .zip(parse::number(pipeline, "id"))
                .and_then(|(project, id)| self.client.get_all(&format!("projects/{project}/pipelines/{id}/jobs")).ok());
            d.checks = parse::checks(pipeline, &jobs.unwrap_or_default());
        }
        Ok(d)
    }

    fn discussions(&self, number: u64) -> Result<Vec<Value>, String> {
        Ok(self.client.get_all(&format!("{}/discussions", self.request(number)))?)
    }

    pub fn review_comments(&self, number: u64) -> Result<Vec<ReviewComment>, String> {
        Ok(self.discussions(number)?.iter().flat_map(parse::thread).collect())
    }

    pub fn thread_states(&self, number: u64) -> Result<HashMap<u64, ThreadState>, String> {
        Ok(self.discussions(number)?.iter().filter_map(parse::thread_state).collect())
    }

    fn changes(&self, number: u64) -> Result<Vec<Value>, String> {
        match self.client.get_all(&format!("{}/diffs", self.request(number))) {
            // Servers before 15.7 have only the older call.
            Err(e) if e.status == 404 => {
                let v = self.client.get(&format!("{}/changes", self.request(number)))?;
                Ok(v.get("changes").map(parse::items).unwrap_or_default())
            }
            r => Ok(r?),
        }
    }

    pub fn diff(&self, number: u64) -> Result<Vec<(String, String)>, String> {
        Ok(self.changes(number)?.iter().map(parse::file_diff).collect())
    }

    pub fn merge_settings(&self) -> Result<MergeSettings, String> {
        Ok(parse::merge_settings(&self.client.get(&self.project)?))
    }

    pub fn default_branch(&self) -> Result<String, String> {
        Ok(parse::text(&self.client.get(&self.project)?, "default_branch"))
    }

    /// Fetches the request's branch and switches to it. From a fork, which is no remote here,
    /// the request's own ref goes to a branch `mr-<number>`.
    pub fn checkout(&self, number: u64) -> Result<String, String> {
        // Git runs the repository's hooks and filters.
        if platform::trust::restricted() {
            return Err(tr("Restricted mode: trust the project to check out merge requests").into());
        }
        let mr = self.client.get(&self.request(number))?;
        let repo = Repo::discover(&self.root).ok_or_else(|| tr("The project is not a Git repository").to_string())?;
        let own = parse::number(&mr, "source_project_id") == parse::number(&mr, "target_project_id");
        let branch = parse::text(&mr, "source_branch");
        let done = if own && !branch.is_empty() && mr.get("state").and_then(Value::as_str) == Some("opened") {
            repo.checkout_fetched(&self.remote, &format!("refs/heads/{branch}"), &branch, true)
        } else {
            repo.checkout_fetched(&self.remote, &format!("refs/merge-requests/{number}/head"), &format!("mr-{number}"), false)
        };
        done.map_err(|e| e.to_string())
    }

    /// The current branch's name on the remote: that of its upstream.
    fn source_branch(&self) -> Result<String, String> {
        let repo = Repo::discover(&self.root).ok_or_else(|| tr("The project is not a Git repository").to_string())?;
        let status = repo.status().map_err(|e| e.to_string())?;
        let upstream = status.upstream.as_deref().and_then(|u| u.strip_prefix(&self.remote)?.strip_prefix('/')).map(str::to_string);
        upstream.or(status.branch).ok_or_else(|| tr("No branch is checked out (detached HEAD)").into())
    }

    pub fn create(&self, pr: &NewPr) -> Result<String, String> {
        let target = if pr.base.trim().is_empty() { self.default_branch()? } else { pr.base.trim().to_string() };
        let title = if pr.draft { format!("Draft: {}", pr.title) } else { pr.title.clone() };
        let body = json!({"source_branch": self.source_branch()?, "target_branch": target, "title": title, "description": pr.body});
        let mr = self.client.send("POST", &format!("{}/merge_requests", self.project), Some(&body))?;
        Ok(parse::text(&mr, "web_url"))
    }

    pub fn write(&self, w: &Write) -> Result<(), WriteError> {
        let post = |path: String, body: Value| self.client.send("POST", &path, Some(&body)).map(drop);
        match w {
            Write::Comment { number, body } => post(format!("{}/notes", self.request(*number)), json!({"body": body}))?,
            Write::LineComment { number, commit, note } => self.line_notes(*number, commit, std::slice::from_ref(note))?,
            Write::Reply { number, to, body } => {
                let thread = self.thread_states(*number)?.remove(to).ok_or_else(|| tr("The thread is gone: refresh").to_string())?;
                post(format!("{}/discussions/{}/notes", self.request(*number), client::encode(&thread.id)), json!({"body": body}))?;
            }
            Write::Resolve { number, thread, resolve } => {
                let path = format!("{}/discussions/{}?resolved={resolve}", self.request(*number), client::encode(thread));
                self.client.send("PUT", &path, None)?;
            }
            Write::Review { number, commit, event, body, notes } => {
                if *event == ReviewEvent::RequestChanges {
                    return Err(tr("GitLab has no \"Request changes\" here: send a comment instead").to_string().into());
                }
                self.line_notes(*number, commit, notes)?;
                let after = |e: client::Error| WriteError { text: e.to_string(), posted: notes.len() };
                // Before the text: an approval is refused more often (one's own request), and the
                // text would be posted again by the next try.
                if *event == ReviewEvent::Approve {
                    // With the commit that was looked at: a newer one is not approved unseen.
                    post(format!("{}/approve", self.request(*number)), json!({"sha": commit})).map_err(after)?;
                }
                if !body.trim().is_empty() {
                    post(format!("{}/notes", self.request(*number)), json!({"body": body})).map_err(after)?;
                }
            }
            Write::Merge { number, commit, method, delete_branch } => {
                let body = json!({"sha": commit, "squash": *method == MergeMethod::Squash, "should_remove_source_branch": delete_branch});
                self.client.send("PUT", &format!("{}/merge", self.request(*number)), Some(&body)).map_err(merge_error)?;
            }
        }
        Ok(())
    }

    /// Posts comments on lines of the diff, each as a thread of its own.
    fn line_notes(&self, number: u64, commit: &str, notes: &[LineNote]) -> Result<(), WriteError> {
        if notes.is_empty() {
            return Ok(());
        }
        let mr = self.client.get(&self.request(number))?;
        let refs = mr.get("diff_refs").filter(|r| r.is_object()).ok_or_else(|| tr("GitLab has no diff for this merge request yet").to_string())?;
        // The lines are those of the diff that is on the screen.
        if parse::text(refs, "head_sha") != commit {
            return Err(tr("New commits were pushed since the merge request was loaded: refresh, then comment").to_string().into());
        }
        let changes = self.changes(number)?;
        let positions: Vec<Value> = notes.iter().map(|n| parse::position(n, refs, &changes)).collect::<Result<_, _>>()?;
        for (posted, (note, position)) in notes.iter().zip(positions).enumerate() {
            let body = json!({"body": note.body, "position": position});
            self.client
                .send("POST", &format!("{}/discussions", self.request(number)), Some(&body))
                .map_err(|e| WriteError { text: format!("{}:{}: {e}", note.path, note.line), posted })?;
        }
        Ok(())
    }
}

fn merge_error(e: client::Error) -> String {
    match e.status {
        405 | 422 => trf("GitLab cannot merge it now: {error}", &[("error", &e.to_string())]),
        409 => tr("New commits were pushed since the merge request was loaded: refresh and look at them first").into(),
        _ => e.to_string(),
    }
}

#[cfg(test)]
mod tests;
