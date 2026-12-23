//! GitLab's JSON as the window's types.

use git::github::{
    diff_rows, Check, CheckState, Comment, DiffRow, LineNote, MergeMethod, MergeSettings, PrDetail, PrState, PrSummary, Review, ReviewComment, ThreadState,
};
use i18n::{tr, trf};
use serde_json::{json, Value};

pub fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

pub fn number(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(Value::as_u64)
}

fn yes(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn items(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

fn user(v: &Value) -> String {
    v.get("author").or_else(|| v.get("user")).map(|u| text(u, "username")).filter(|n| !n.is_empty()).unwrap_or_else(|| "ghost".into())
}

pub fn summary(v: &Value) -> PrSummary {
    PrSummary {
        number: number(v, "iid").unwrap_or(0),
        title: text(v, "title"),
        author: user(v),
        head: text(v, "source_branch"),
        base: text(v, "target_branch"),
        state: match text(v, "state").as_str() {
            "merged" => PrState::Merged,
            "closed" => PrState::Closed,
            // "locked" is the moment of merging.
            _ => PrState::Open,
        },
        draft: yes(v, "draft") || yes(v, "work_in_progress"),
        updated: text(v, "updated_at"),
        review: String::new(),
    }
}

/// `GET merge_requests/:iid`, without what other calls give.
pub fn detail(v: &Value) -> PrDetail {
    let (mergeable, merge_state, merge_note) = merge_state(v);
    PrDetail {
        summary: summary(v),
        body: text(v, "description"),
        url: text(v, "web_url"),
        created: text(v, "created_at"),
        additions: 0,
        deletions: 0,
        files: Vec::new(),
        reviews: Vec::new(),
        comments: Vec::new(),
        checks: Vec::new(),
        head_oid: text(v, "sha"),
        mergeable: mergeable.into(),
        merge_state: merge_state.into(),
        merge_note,
    }
}

/// GitLab's merge status in GitHub's words, and its reason where it blocks.
fn merge_state(v: &Value) -> (&'static str, &'static str, String) {
    let blocked = |why: &str| ("MERGEABLE", "BLOCKED", why.to_string());
    let detailed = text(v, "detailed_merge_status");
    match detailed.as_str() {
        _ if yes(v, "has_conflicts") => ("CONFLICTING", "DIRTY", String::new()),
        // Servers before 15.6 know only this much.
        "" => match text(v, "merge_status").as_str() {
            "can_be_merged" => ("MERGEABLE", "CLEAN", String::new()),
            "cannot_be_merged" => ("CONFLICTING", "DIRTY", String::new()),
            _ => ("UNKNOWN", "UNKNOWN", String::new()),
        },
        "mergeable" => ("MERGEABLE", "CLEAN", String::new()),
        "conflict" | "broken_status" => ("CONFLICTING", "DIRTY", String::new()),
        "draft_status" => ("MERGEABLE", "DRAFT", String::new()),
        "checking" | "unchecked" | "preparing" | "approvals_syncing" => ("UNKNOWN", "UNKNOWN", String::new()),
        "not_open" => ("MERGEABLE", "CLEAN", String::new()),
        "ci_must_pass" => blocked(tr("The pipeline must succeed first")),
        "ci_still_running" => blocked(tr("The pipeline must finish first")),
        "not_approved" => blocked(tr("It needs more approvals")),
        "requested_changes" => blocked(tr("A reviewer requested changes")),
        "discussions_not_resolved" => blocked(tr("All threads must be resolved first")),
        "need_rebase" => blocked(tr("The branch must be rebased first")),
        "merge_request_blocked" => blocked(tr("Another merge request must be merged first")),
        other => blocked(&trf("GitLab does not allow it: {reason}", &[("reason", &other.replace('_', " "))])),
    }
}

/// A note of the conversation; None for the system's and for those on lines.
pub fn comment(v: &Value) -> Option<Comment> {
    let general = !yes(v, "system") && v.get("position").is_none_or(Value::is_null);
    general.then(|| Comment { author: user(v), body: text(v, "body"), created: text(v, "created_at") })
}

pub fn add_approvals(d: &mut PrDetail, v: &Value) {
    let by = v.get("approved_by").map(items).unwrap_or_default();
    d.summary.review = if number(v, "approvals_left").is_some_and(|n| n > 0) {
        "REVIEW_REQUIRED".into()
    } else if by.is_empty() {
        String::new()
    } else {
        "APPROVED".into()
    };
    d.reviews = by.iter().map(|a| Review { author: user(a), state: "APPROVED".into(), body: String::new(), submitted: text(a, "approved_at") }).collect();
}

/// The jobs of the pipeline, or the pipeline itself when they cannot be read.
pub fn checks(pipeline: &Value, jobs: &[Value]) -> Vec<Check> {
    let state = |v: &Value| match text(v, "status").as_str() {
        "success" => CheckState::Pass,
        "failed" if yes(v, "allow_failure") => CheckState::Skipped,
        "failed" => CheckState::Fail,
        "manual" | "skipped" | "canceled" | "canceling" => CheckState::Skipped,
        _ => CheckState::Pending,
    };
    if jobs.is_empty() {
        let name = trf("Pipeline #{id}", &[("id", &number(pipeline, "id").unwrap_or(0).to_string())]);
        return vec![Check { name, workflow: String::new(), state: state(pipeline), url: text(pipeline, "web_url") }];
    }
    let mut out: Vec<Check> =
        jobs.iter().map(|j| Check { name: text(j, "name"), workflow: text(j, "stage"), state: state(j), url: text(j, "web_url") }).collect();
    // Failures first, then running, then the rest, as GitHub's checks are.
    let rank = |c: &Check| [CheckState::Fail, CheckState::Pending, CheckState::Pass, CheckState::Skipped].iter().position(|s| *s == c.state);
    out.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    out
}

fn notes(discussion: &Value) -> Vec<Value> {
    discussion.get("notes").map(items).unwrap_or_default().into_iter().filter(|n| !yes(n, "system")).collect()
}

/// A discussion on a line as review comments; nothing for one in the conversation.
pub fn thread(discussion: &Value) -> Vec<ReviewComment> {
    let notes = notes(discussion);
    let Some(position) = notes.first().and_then(|n| n.get("position")).filter(|p| p.is_object()) else { return Vec::new() };
    let first = number(&notes[0], "id").unwrap_or(0);
    let path = Some(text(position, "new_path")).filter(|p| !p.is_empty()).unwrap_or_else(|| text(position, "old_path"));
    // A comment on a removed line has only the old number, which is no line of the new file.
    let line = number(position, "new_line").and_then(|l| u32::try_from(l).ok());
    notes
        .iter()
        .enumerate()
        .map(|(i, n)| ReviewComment {
            id: number(n, "id").unwrap_or(0),
            path: path.clone(),
            line,
            author: user(n),
            body: text(n, "body"),
            created: text(n, "created_at"),
            reply_to: (i > 0).then_some(first),
        })
        .collect()
}

/// A discussion on a line by its first note.
pub fn thread_state(discussion: &Value) -> Option<(u64, ThreadState)> {
    let notes = notes(discussion);
    notes.first()?.get("position").filter(|p| p.is_object())?;
    let resolvable: Vec<&Value> = notes.iter().filter(|n| yes(n, "resolvable")).collect();
    let resolved = !resolvable.is_empty() && resolvable.iter().all(|n| yes(n, "resolved"));
    Some((number(&notes[0], "id")?, ThreadState { id: text(discussion, "id"), resolved }))
}

/// A changed file's path and its diff as Git writes it.
pub fn file_diff(v: &Value) -> (String, String) {
    let (old, new) = (text(v, "old_path"), text(v, "new_path"));
    let (added, deleted) = (yes(v, "new_file"), yes(v, "deleted_file"));
    let mut out = format!("diff --git a/{old} b/{new}\n");
    if added {
        out += &format!("new file mode {}\n", text(v, "b_mode"));
    } else if deleted {
        out += &format!("deleted file mode {}\n", text(v, "a_mode"));
    } else if yes(v, "renamed_file") {
        out += &format!("rename from {old}\nrename to {new}\n");
    }
    let diff = text(v, "diff");
    if diff.is_empty() {
        if yes(v, "too_large") || yes(v, "collapsed") {
            out += "Binary files and very large changes are not shown: open the merge request on GitLab\n";
        }
    } else {
        out += &format!("--- {}\n", if added { "/dev/null".into() } else { format!("a/{old}") });
        out += &format!("+++ {}\n", if deleted { "/dev/null".into() } else { format!("b/{new}") });
        out += &diff;
    }
    (if deleted { old } else { new }, out)
}

/// Where a comment goes, as GitLab wants it: an added line by its new number, a removed one by
/// its old number, an unchanged one by both.
pub fn position(note: &LineNote, refs: &Value, changes: &[Value]) -> Result<Value, String> {
    let gone = || trf("{path}:{line} is not in the diff any more: refresh", &[("path", &note.path), ("line", &note.line.to_string())]);
    let file = changes.iter().find(|c| file_diff(c).0 == note.path).ok_or_else(gone)?;
    let numbers = diff_rows(&file_diff(file).1, &[]).into_iter().find_map(|r| match r {
        DiffRow::Line { kind, old, new, .. } if (note.left && kind == '-' && old == Some(note.line)) || (!note.left && kind != '-' && new == Some(note.line)) => {
            Some((old, new))
        }
        _ => None,
    });
    let (old, new) = numbers.ok_or_else(gone)?;
    let mut p = json!({
        "position_type": "text",
        "base_sha": text(refs, "base_sha"),
        "start_sha": text(refs, "start_sha"),
        "head_sha": text(refs, "head_sha"),
        "old_path": text(file, "old_path"),
        "new_path": text(file, "new_path"),
    });
    if let Some(n) = old {
        p["old_line"] = n.into();
    }
    if let Some(n) = new {
        p["new_line"] = n.into();
    }
    Ok(p)
}

/// What the project allows when merging. GitLab's method (merge commit, rebase, fast-forward)
/// is the project's own; squashing is the choice left.
pub fn merge_settings(project: &Value) -> MergeSettings {
    use MergeMethod::{Merge, Squash};
    let methods = match text(project, "squash_option").as_str() {
        "never" => vec![Merge],
        "always" => vec![Squash],
        "default_on" => vec![Squash, Merge],
        _ => vec![Merge, Squash],
    };
    MergeSettings { methods, delete_branch: yes(project, "remove_source_branch_after_merge") }
}
