//! `LITEBRISK_IDE_SMOKE_TOUCHES=1` on an empty scratch folder: makes it a Git repository with one
//! commit and checks what the editor shows around the code: brackets by depth, marked
//! comments, problems and the caret line's author after the line, the selection in the status
//! bar, a web link under Ctrl, and Copy GitHub Link. Needs ruff and git. Exits with 1 on a
//! failure. `=hold` stays open with all of it on screen.

use super::git::{commit_as, sh};
use crate::theme::Theme;
use crate::workspace::{Tab, Workspace};
use gpui::{ClipboardItem, Context, Window};
use keymap::Action;
use settings::LineProblems;
use std::time::Duration;
use syntax::CommentMark;

const CODE: &str = "\
from dataclasses import dataclass

# ! Never call this twice for one order
# ? Is the discount applied before the tax
# TODO: read the rate from the settings
# The rules are on https://example.com/docs?page=2.


@dataclass
class Order:
    prices: dict[str, list[tuple[int, float]]]
    note: str = \"a (note) with [brackets]\"


def total(order, rates):
    rows = {name: [(n * p, rates[name]) for n, p in lines] for name, lines in order.prices.items()}
    checked = [round(sum((a * (1 + r)) for a, r in row), 2) for row in rows.values()]
    return missing(checked, [len(rows), (1, 2)])


limits = [
    10,
    20,
    30.5,
]
";

fn line_of(text: &str) -> usize {
    CODE.lines().position(|l| l.contains(text)).unwrap_or(0)
}

fn set(change: impl FnOnce(&mut settings::Settings)) {
    let mut s = settings::current();
    change(&mut s);
    settings::apply(&s);
}

impl Workspace {
    pub(in crate::workspace) fn touches_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_TOUCHES").as_deref() == Ok("hold");
        let root = self.root.clone();
        let file = root.join("touches.py");
        if root.join(".git").exists() {
            eprintln!("smoke-touches: FAIL {} is already a repository; run it on an empty folder", root.display());
            std::process::exit(1);
        }
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Smoke"],
            &["config", "user.email", "smoke@example.com"],
            &["config", "core.autocrlf", "false"],
            &["remote", "add", "origin", "https://user:s3cret@github.com/o/r.git"],
        ] {
            sh(&root, args);
        }
        let _ = std::fs::write(&file, CODE);
        commit_as(&root, "Alice", "2024-01-10T10:00:00", "Add the order totals");
        let head = sh(&root, &["rev-parse", "HEAD"]).trim().to_string();
        if let Some(repo) = git::Repo::discover(&root) {
            self.set_git(Some(crate::workspace::git_ui::Git::new(repo, cx)), cx);
            self.refresh_git(cx);
        }
        self.open_file(&file, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut failed = false;
            let mut check = |ok: bool, what: String| {
                eprintln!("smoke-touches: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let Ok(Some(ed)) = this.update(cx, |t, _| t.active_editor().cloned()) else {
                eprintln!("smoke-touches: FAIL no editor");
                std::process::exit(1);
            };
            let caret_to = |cx: &mut gpui::AsyncWindowContext, line: usize| {
                let _ = ed.update(cx, |e, cx| e.go_to_line(line, cx));
            };
            // The texts after a line, once `done` accepts them (up to 10 s).
            let ends = async |cx: &mut gpui::AsyncWindowContext, line: usize, done: &dyn Fn(&[String]) -> bool| {
                let mut got = None;
                for _ in 0..100 {
                    pause(100).await;
                    got = ed.read_with(cx, |e, _| e.line_ends_for_smoke(line)).ok().flatten();
                    if got.as_deref().is_some_and(done) {
                        break;
                    }
                }
                got
            };
            let is_problem = |t: &[String]| t.iter().any(|t| t.contains("missing"));
            let is_alice = |t: &[String]| t.iter().any(|t| t.starts_with("Alice, ") && t.ends_with("ago: Add the order totals"));
            let missing = line_of("missing");
            let plain = line_of("note: str");

            // One text after a line: the problem goes before the author.
            caret_to(cx, plain);
            let got = ends(cx, plain, &is_alice).await;
            check(got.as_deref().is_some_and(|t| t.len() == 1 && is_alice(t)), format!("the author of the caret's line: {got:?}"));
            caret_to(cx, missing);
            pause(1000).await;
            let got = ends(cx, missing, &is_problem).await;
            check(got.as_deref().is_some_and(|t| t.len() == 1 && is_problem(t)), format!("a problem instead of the author: {got:?}"));
            if hold {
                eprintln!("smoke-touches: holding");
                return;
            }
            let colors = |cx: &mut gpui::AsyncWindowContext, line| ed.read_with(cx, |e, _| e.tints_for_smoke(line)).unwrap_or_default();
            let shown = |t: &[(String, gpui::Hsla)]| t.iter().map(|t| t.0.as_str()).collect::<String>();
            let got = colors(cx, missing);
            let depths: Vec<_> = got.iter().map(|t| (0..6).position(|d| Theme::bracket(d) == t.1)).collect();
            check(shown(&got) == "([()()])" && depths == [0, 1, 2, 2, 2, 2, 1, 0].map(Some), format!("brackets {:?} at depths {depths:?}", shown(&got)));
            let got = colors(cx, plain);
            check(got.is_empty(), format!("brackets in a string: {:?}", shown(&got)));
            for (text, mark) in [("# !", CommentMark::Important), ("# ?", CommentMark::Question), ("# TODO", CommentMark::Todo)] {
                let got = colors(cx, line_of(text));
                check(got.len() == 1 && got[0].0.starts_with(text) && got[0].1 == Theme::comment_mark(mark), format!("comment {got:?}"));
            }

            // Typing on the line leaves the text alone until it rests.
            let before = ed.read_with(cx, |e, _| e.line_ends_for_smoke(missing)).ok().flatten();
            let mut changed = Vec::new();
            for c in "  # x".chars() {
                let _ = ed.update(cx, |e, cx| {
                    let end = e.buffer.line_end(missing);
                    e.buffer.set_caret(end, false);
                    e.type_for_smoke(&c.to_string(), cx);
                });
                pause(120).await;
                let now = ed.read_with(cx, |e, _| e.line_ends_for_smoke(missing)).ok().flatten();
                changed.extend((now != before).then_some(now));
            }
            check(changed.is_empty() && before.is_some(), format!("typing on the line: {before:?} became {changed:?}"));
            set(|s| s.line_problems = LineProblems::Off);
            let _ = ed.update(cx, |_, cx| cx.notify());
            let mine = |t: &[String]| t == ["You, not committed yet"];
            let got = ends(cx, missing, &mine).await;
            check(got.as_deref().is_some_and(mine), format!("a changed line: {got:?}"));
            set(|s| s.line_problems = LineProblems::All);

            // The settings.
            caret_to(cx, plain);
            let got = ends(cx, plain, &is_alice).await;
            check(got.as_deref().is_some_and(is_alice), format!("the author follows the caret: {got:?}"));
            set(|s| (s.line_problems, s.line_blame, s.rainbow_brackets, s.comment_marks) = (LineProblems::Caret, false, false, false));
            let _ = ed.update(cx, |_, cx| cx.notify());
            let got = (ends(cx, missing, &|t| t.is_empty()).await, ends(cx, plain, &|t| t.is_empty()).await);
            check(got == (Some(vec![]), Some(vec![])), format!("caret line only, no author: {got:?}"));
            let n = colors(cx, missing).len() + colors(cx, line_of("# TODO")).len();
            check(n == 0, format!("brackets and comments off: {n} coloured"));
            caret_to(cx, missing);
            let got = ends(cx, missing, &is_problem).await;
            check(got.as_deref().is_some_and(is_problem), format!("caret line only, on it: {got:?}"));
            set(|s| *s = settings::Settings::default());

            // The selection in the status bar.
            let from = line_of("    10,");
            let label = |cx: &mut gpui::AsyncWindowContext, l0: usize, c0: usize, l1: usize, c1: usize| {
                ed.update(cx, |e, cx| {
                    let (a, z) = (e.buffer.line_col_to_pos(l0, c0), e.buffer.line_col_to_pos(l1, c1));
                    e.buffer.set_caret(a, false);
                    e.buffer.set_caret(z, true);
                    cx.notify();
                    e.selection_label(cx)
                })
                .unwrap_or_default()
            };
            let got = label(cx, from, 0, from + 3, 0);
            check(got == "3 lines, 26 characters, sum 60.5", format!("three numbers: {got:?}"));
            let got = label(cx, from, 4, from, 6);
            check(got == "2 characters", format!("one number: {got:?}"));

            // A web link: Ctrl over it and over the text next to it, then Ctrl+Click.
            let l = line_of("https://");
            caret_to(cx, l);
            pause(300).await;
            let col = CODE.lines().nth(l).and_then(|t| t.find("https")).unwrap_or(0);
            let (link, beside) = ed
                .update(cx, |e, cx| {
                    let pos = e.buffer.line_col_to_pos(l, col + 10);
                    (e.ctrl_hover_for_smoke(pos, cx), e.ctrl_hover_for_smoke(pos - 15, cx))
                })
                .unwrap_or_default();
            let url = "https://example.com/docs?page=2";
            check(link.as_deref() == Some(url) && beside.is_none(), format!("Ctrl over a link {link:?}, beside it {beside:?}"));
            let _ = ed.update(cx, |e, cx| {
                let pos = e.buffer.line_col_to_pos(l, col + 10);
                cx.emit(crate::editor::EditorEvent::CtrlClick(pos));
            });
            pause(300).await;
            let opened = this.update(cx, |t, _| t.last_url.clone()).ok().flatten();
            check(opened.as_deref() == Some(url), format!("Ctrl+Click opens {opened:?}"));

            // Copy GitHub Link of two lines, from a file that differs and is not pushed.
            let old = this.update(cx, |_, cx| cx.read_from_clipboard()).ok().flatten();
            let _ = label(cx, plain - 1, 2, plain, 4);
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::CopyGitHubLink, window, cx));
            let want = format!("https://github.com/o/r/blob/{head}/touches.py#L{}-L{}", plain, plain + 1);
            let mut got = String::new();
            for _ in 0..50 {
                pause(100).await;
                got = this.update(cx, |_, cx| cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default()).unwrap_or_default();
                if got == want {
                    break;
                }
            }
            let status = this.update(cx, |t, _| t.status.clone()).unwrap_or_default();
            check(got == want && status.contains("pushed") && status.contains("changes"), format!("Copy GitHub Link -> {got}, status {status:?}"));
            let _ = this.update(cx, |_, cx| cx.write_to_clipboard(old.unwrap_or_else(|| ClipboardItem::new_string(String::new()))));

            // A click on the author opens the commit's diff.
            caret_to(cx, plain);
            let _ = ends(cx, plain, &is_alice).await;
            let clicked = ed.update(cx, |e, cx| e.click_blame_for_smoke(cx)).unwrap_or(false);
            let mut diff = false;
            for _ in 0..50 {
                pause(100).await;
                diff = this.update(cx, |t, _| t.active.is_some_and(|i| matches!(t.tabs.get(i), Some(Tab::Diff(_))))).unwrap_or(false);
                if diff {
                    break;
                }
            }
            check(clicked && diff, format!("a click on the author: clicked {clicked}, diff tab {diff}"));

            eprintln!("smoke-touches: {}", if failed { "FAILED" } else { "passed" });
            let _ = this.update(cx, |_, cx| cx.quit());
            if failed {
                std::process::exit(1);
            }
        })
        .detach();
    }
}
