use super::*;
use crate::fake::{Fake, HEAD, TOKEN};
use git::github::{diff_rows, merge_blockers, CheckState, DiffRow, Service};

fn setup() -> (Fake, GitLab) {
    static CONFIG: std::sync::Once = std::sync::Once::new();
    CONFIG.call_once(|| std::env::set_var("LITEBRISK_IDE_CONFIG_DIR", std::env::temp_dir().join(format!("forge-{}", std::process::id()))));
    let fake = Fake::start().unwrap();
    let at = Found { service: Some(Service::GitLab), remote: "origin".into(), host: fake.host.clone(), path: "team/app".into() };
    let lab = GitLab::new(Path::new("."), &at, Token::new(TOKEN.into()));
    (fake, lab)
}

fn note(line: u32, left: bool, body: &str) -> LineNote {
    LineNote { path: "app.py".into(), line, left, body: body.into() }
}

#[test]
fn reads_a_merge_request() {
    let (_fake, lab) = setup();
    let list = lab.list(PrFilter::Open, 100).unwrap();
    assert_eq!(list.iter().map(|p| (p.number, p.draft)).collect::<Vec<_>>(), [(7, false), (8, true)]);
    assert_eq!((list[0].title.as_str(), list[0].author.as_str(), list[0].head.as_str(), list[0].base.as_str()), ("Поиск по каталогу", "ana", "search", "main"));
    assert!(lab.list(PrFilter::Merged, 100).unwrap().is_empty());
    let d = lab.view(7).unwrap();
    assert_eq!(d.comments.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(), ["Ready for review", "Looks good"], "both pages, no system notes");
    assert_eq!((d.summary.review.as_str(), d.reviews[0].author.as_str()), ("REVIEW_REQUIRED", "bob"));
    assert_eq!(d.checks.iter().map(|c| (c.name.as_str(), c.state)).collect::<Vec<_>>(), [
        ("test", CheckState::Fail),
        ("lint", CheckState::Pass),
        ("deploy", CheckState::Skipped),
        ("docs", CheckState::Skipped),
    ]);
    let blockers = merge_blockers(&d, Service::GitLab);
    assert!(blockers.iter().any(|(t, hard)| t == "It needs more approvals" && *hard), "{blockers:?}");
    assert!(merge_blockers(&lab.view(8).unwrap(), Service::GitLab)[0].0.contains("GitLab"));
    let threads = git::github::threads(&lab.review_comments(7).unwrap());
    assert_eq!((threads.len(), threads[0].len(), threads[0][0].line, threads[0][1].reply_to), (1, 2, Some(2), Some(4)));
    assert_eq!(lab.thread_states(7).unwrap()[&4], ThreadState { id: "aa11".into(), resolved: false });
    let diff = lab.diff(7).unwrap();
    let mut counted = d.clone();
    counted.count_changes(&diff);
    assert_eq!((counted.files.len(), counted.additions, counted.deletions), (3, 1, 1));
    assert_eq!(diff.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["app.py", "пакет/b.py", "logo.png"]);
    let rows = diff_rows(&diff[0].1, &threads);
    assert!(rows.iter().any(|r| matches!(r, DiffRow::Line { kind: '+', new: Some(2), .. })) && rows.iter().any(|r| matches!(r, DiffRow::Comment { thread: 4, .. })));
    assert_eq!(diff_rows(&diff[1].1, &[]).len(), 2, "rename from and to");
    assert_eq!(lab.default_branch().unwrap(), "main");
    assert_eq!(lab.merge_settings().unwrap(), MergeSettings { methods: vec![MergeMethod::Squash, MergeMethod::Merge], delete_branch: true });
}

#[test]
fn comments_go_to_their_lines() {
    let (fake, lab) = setup();
    let commit = HEAD.to_string();
    // An added line by its new number, a removed one by its old, an unchanged one by both.
    let notes = vec![note(2, false, "a"), note(2, true, "b"), note(3, false, "c")];
    lab.write(&Write::Review { number: 7, commit: commit.clone(), event: ReviewEvent::Approve, body: "Fine".into(), notes }).unwrap();
    let w = fake.writes();
    let lines = |i: usize| (w[i].body["position"]["old_line"].as_u64(), w[i].body["position"]["new_line"].as_u64());
    assert_eq!([lines(0), lines(1), lines(2)], [(None, Some(2)), (Some(2), None), (Some(3), Some(3))]);
    assert_eq!(w[0].body["position"]["head_sha"], HEAD);
    assert_eq!((w[4].path.as_str(), w[4].body["body"].as_str()), ("projects/team%2Fapp/merge_requests/7/notes", Some("Fine")));
    assert_eq!((w[3].path.as_str(), w[3].body["sha"].as_str()), ("projects/team%2Fapp/merge_requests/7/approve", Some(HEAD)));
    lab.write(&Write::Reply { number: 7, to: 4, body: "Yes".into() }).unwrap();
    lab.write(&Write::Resolve { number: 7, thread: "aa11".into(), resolve: true }).unwrap();
    let w = fake.writes();
    assert_eq!(w[5].path, "projects/team%2Fapp/merge_requests/7/discussions/aa11/notes");
    assert_eq!((w[6].method.as_str(), w[6].path.as_str()), ("PUT", "projects/team%2Fapp/merge_requests/7/discussions/aa11?resolved=true"));
    assert!(lab.write(&Write::Reply { number: 7, to: 999, body: "?".into() }).is_err());
}

#[test]
fn a_review_says_how_much_of_it_was_posted() {
    let (fake, lab) = setup();
    let review = |commit: &str, notes: Vec<LineNote>| Write::Review { number: 7, commit: commit.into(), event: ReviewEvent::Comment, body: "x".into(), notes };
    let e = lab.write(&review(HEAD, vec![note(2, false, "a"), note(2, false, "refuse"), note(2, false, "b")])).unwrap_err();
    assert_eq!(e.posted, 1);
    assert!(e.text.contains("app.py:2") && e.text.contains("can't be blank"), "{}", e.text);
    assert_eq!(fake.writes().len(), 2, "nothing after the failure");
    // A line that is gone, or a newer commit: nothing is posted at all.
    assert_eq!(lab.write(&review(HEAD, vec![note(2, false, "a"), note(77, false, "b")])).unwrap_err().posted, 0);
    assert_eq!(lab.write(&review("older", vec![note(2, false, "a")])).unwrap_err().posted, 0);
    assert_eq!(fake.writes().len(), 2);
    let own = Write::Review { number: 8, commit: HEAD.into(), event: ReviewEvent::Approve, body: String::new(), notes: vec![] };
    assert!(lab.write(&own).unwrap_err().text.contains("your own"));
}

#[test]
fn merging() {
    let (fake, lab) = setup();
    let merge = |number, commit: &str| lab.write(&Write::Merge { number, commit: commit.into(), method: MergeMethod::Squash, delete_branch: true });
    merge(7, HEAD).unwrap();
    assert_eq!(fake.writes()[0].body, json!({"sha": HEAD, "squash": true, "should_remove_source_branch": true}));
    assert!(merge(7, "older").unwrap_err().text.contains("New commits"));
    assert!(merge(8, HEAD).unwrap_err().text.contains("cannot merge"));
}

#[test]
fn the_token_stays_with_its_host() {
    let (fake, _) = setup();
    let wrong = "glpat-very-secret";
    let e = sign_in(&fake.host, Token::parse(wrong).unwrap()).unwrap_err();
    assert!(!e.contains(wrong) && e.contains("does not accept"), "{e}");
    assert_eq!(saved_token(&fake.host), None, "a token that is refused is not kept");
    assert!(!format!("{:?}", Token::new(wrong.into())).contains(wrong));
    assert_eq!(client::site("gitlab.example.com:8443"), "https://gitlab.example.com:8443");
    assert_eq!(client::site("127.0.0.1.evil.example"), "https://127.0.0.1.evil.example");
    for bad in ["", "two words", "line\nbreak", "ключ"] {
        assert!(Token::parse(bad).is_err(), "{bad:?}");
    }
    // Nobody listens there.
    let at = Found { service: None, remote: "origin".into(), host: "127.0.0.1:1".into(), path: "a/b".into() };
    let e = GitLab::new(Path::new("."), &at, Token::new(wrong.into())).list(PrFilter::Open, 10).unwrap_err();
    assert!(e.contains("127.0.0.1:1") && !e.contains(wrong), "{e}");
}

#[test]
fn older_servers_and_odd_answers() {
    let state = |v: Value| {
        let d = parse::detail(&v);
        (d.mergeable, d.merge_state)
    };
    let is = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(state(json!({"merge_status": "can_be_merged"})), is("MERGEABLE", "CLEAN"));
    assert_eq!(state(json!({"merge_status": "cannot_be_merged"})), is("CONFLICTING", "DIRTY"));
    assert_eq!(state(json!({"detailed_merge_status": "mergeable", "has_conflicts": true})), is("CONFLICTING", "DIRTY"));
    assert_eq!(parse::detail(&json!({"detailed_merge_status": "security_policy_violations"})).merge_note, "GitLab does not allow it: security policy violations");
    assert_eq!(parse::summary(&Value::Null).author, "ghost");
    assert!(parse::thread(&json!({"notes": []})).is_empty());
    assert_eq!(parse::checks(&json!({"id": 5, "status": "running"}), &[])[0].state, CheckState::Pending);
}
