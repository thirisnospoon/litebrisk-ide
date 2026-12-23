//! Reads runs, logs and issues of a real repository through the signed-in `gh`:
//! `LITEBRISK_IDE_TEST_GITHUB=owner/name`, skipped when unset. Nothing is written there and no
//! artifact is downloaded.

use crate::issues::{IssueQuery, IssueState};
use crate::log::Log;
use crate::runs::{RunQuery, State, StatusFilter, PAGE};
use crate::workflow::Definition;
use crate::{github::GitHub, graph, Service};

#[test]
#[ignore]
fn github_is_read() {
    let Ok(repo) = std::env::var("LITEBRISK_IDE_TEST_GITHUB") else {
        eprintln!("LITEBRISK_IDE_TEST_GITHUB not set");
        return;
    };
    let hub = GitHub::new(git::github::Gh::find(&std::env::temp_dir()).unwrap().on_repo(&repo));
    let first = hub.runs(&RunQuery::default(), 1, None).unwrap();
    eprintln!("calls left: {:?}", first.budget);
    assert!(first.budget.remaining.is_some() && first.tag.is_some());
    let runs = first.value.unwrap();
    assert!(!runs.is_empty() && runs.len() <= PAGE);
    assert!(runs.iter().all(|r| r.id > 0 && !r.sha.is_empty() && crate::runs::time(&r.created).is_some() && !r.path.is_empty()), "{runs:#?}");
    // Most of the time nothing changed: then the answer is empty.
    let again = hub.runs(&RunQuery::default(), 1, first.tag.as_deref()).unwrap();
    eprintln!("asked again with the tag: {}", if again.value.is_none() { "not changed" } else { "changed" });
    for status in StatusFilter::ALL {
        let of = hub.runs(&RunQuery { status: Some(status), ..RunQuery::default() }, 1, None).unwrap().value.unwrap();
        eprintln!("{status:?}: {}", of.len());
        match status {
            StatusFilter::Failed => assert!(of.iter().all(|r| r.state.failed()), "{of:#?}"),
            StatusFilter::Passed => assert!(of.iter().all(|r| r.state == State::Success), "{of:#?}"),
            StatusFilter::Cancelled => assert!(of.iter().all(|r| r.state == State::Cancelled), "{of:#?}"),
            StatusFilter::Running | StatusFilter::Queued => {}
        }
    }
    let workflows = hub.workflows().unwrap();
    assert!(!workflows.is_empty());

    // The graph, the logs and the notes of a failed run and of one that passed.
    for status in [StatusFilter::Failed, StatusFilter::Passed] {
        let of = hub.runs(&RunQuery { status: Some(status), ..RunQuery::default() }, 1, None).unwrap().value.unwrap();
        let Some(run) = of.first() else { continue };
        let same = hub.run(run.id).unwrap();
        assert_eq!((same.id, &same.sha), (run.id, &run.sha));
        let jobs = hub.jobs(run.id, None).unwrap().value.unwrap();
        // A workflow GitHub adds by itself has no file.
        let defs = hub.file(&run.path, &run.sha).map(|t| Definition::parse(&t).jobs);
        let nodes = graph::build(defs.as_deref().unwrap_or_default(), &jobs, false);
        eprintln!("{status:?} #{} {}: {} jobs, {} nodes, file: {:?}", run.number, run.workflow_name, jobs.len(), nodes.len(), defs.as_ref().map(Vec::len).map_err(|e| &e.text));
        assert_eq!(nodes.is_empty(), jobs.is_empty() && defs.as_ref().map_or(0, Vec::len) == 0);
        let job = jobs.iter().find(|j| j.state.failed()).or(jobs.iter().find(|j| j.state == State::Success));
        if let Some(job) = job {
            assert!(!job.steps.is_empty() && job.span(0).is_some(), "{job:#?}");
            match hub.log(job.id) {
                Ok(raw) => {
                    let log = Log::parse(&raw, &job.steps);
                    let ran = job.steps.iter().filter(|s| s.span(0).is_some()).count();
                    let begun = (0..job.steps.len()).filter(|s| log.step_start(*s).is_some()).count();
                    eprintln!("log of {}: {} KB, {} lines, {} errors, {begun} of {ran} steps", job.name, raw.len() >> 10, log.len(), log.errors().len());
                    assert!(!log.is_empty() && begun > 0);
                    assert!((0..log.len()).all(|i| !log.line(i).contains('\u{1b}')), "escape sequences are not text");
                }
                Err(e) => eprintln!("no log of {}: {}", job.name, e.text),
            }
            let notes = hub.annotations(job.id).unwrap();
            eprintln!("notes: {:?}", notes.iter().map(|a| format!("{}:{} {:?}", a.path, a.line, a.level)).collect::<Vec<_>>());
        }
        eprintln!("artifacts: {:?}", hub.artifacts(run.id).unwrap());
    }

    let open = hub.issues(&IssueQuery::default()).unwrap();
    assert!(open.iter().all(|i| i.open && !i.title.is_empty()));
    let closed = hub.issues(&IssueQuery { state: IssueState::Closed, ..IssueQuery::default() }).unwrap();
    assert!(closed.iter().all(|i| !i.open));
    let labels = hub.labels().unwrap();
    eprintln!("{} open and {} closed issues, {} labels", open.len(), closed.len(), labels.len());
    for i in open.iter().take(1).chain(closed.first()) {
        let d = hub.issue(i.number).unwrap();
        assert_eq!((d.issue.number, &d.issue.title, d.issue.open), (i.number, &i.title, i.open));
        eprintln!("#{}: {} comments, {} linked pull requests", i.number, d.comments.len(), d.pulls.len());
    }
    assert!(hub.run(1).unwrap_err().text.contains("Not Found"));
}
