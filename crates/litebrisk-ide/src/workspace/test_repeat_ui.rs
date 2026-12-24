//! Unreliable tests: a test run many times, or until it fails, and tests in a random order
//! (the runner does both, see `run::pytest::Repeat`); the outcomes of every run go to the
//! history that marks tests which passed and failed on the same code (`run::flaky`).

use super::menu_ui::Entry;
use super::Workspace;
use crate::terminal_view::TestsOutcome;
use gpui::{Context, Pixels, Point, Window};
use i18n::{tr, trf};
use run::pytest::{Repeat, MAX_REPEATS};
use run::{RunConfig, RunKind};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

/// Small enough to read out and type.
const SEEDS: u32 = 10_000;

/// Whether our runners start its tests: they are what repeats and shuffles them.
fn repeats(kind: RunKind) -> bool {
    matches!(kind, RunKind::Pytest | RunKind::Unittest)
}

/// `cfg` with its tests repeated, under a name that says so.
fn repeated(mut cfg: RunConfig, r: Repeat) -> RunConfig {
    // The configuration may be of a run that was a repeated one itself.
    Repeat::forget(&mut cfg.env);
    cfg.env.extend(r.env());
    let base = [" ×", " ⤨"].iter().filter_map(|m| cfg.name.find(m)).min().unwrap_or(cfg.name.len());
    cfg.name.truncate(base);
    if r.until_failure {
        cfg.name += &format!(" ×{}", tr("until it fails"));
    } else if r.times > 1 {
        cfg.name += &format!(" ×{}", r.times);
    }
    if let Some(s) = r.seed {
        cfg.name += &format!(" ⤨{s}");
    }
    cfg.temporary = true;
    cfg
}

impl Workspace {
    /// The entries that repeat or shuffle what `cfg` runs; none for a run they do not fit.
    pub(super) fn repeat_entries(&self, cfg: &RunConfig) -> Vec<Entry> {
        if !repeats(cfg.kind) {
            return Vec::new();
        }
        let entry = |label: String, r: fn() -> Repeat| {
            let cfg = cfg.clone();
            Entry::Item { label, shortcut: String::new(), enabled: true, run: Rc::new(move |this, window, cx| this.run_config(repeated(cfg.clone(), r()), window, cx)) }
        };
        let times = |n: usize| trf("{n} Times", &[("n", &n.to_string())]);
        vec![
            Entry::Submenu {
                label: tr("Run Repeatedly").into(),
                entries: vec![
                    entry(times(10), || Repeat { times: 10, ..Default::default() }),
                    entry(times(100), || Repeat { times: 100, ..Default::default() }),
                    entry(times(1000), || Repeat { times: 1000, ..Default::default() }),
                    Entry::Separator,
                    entry(tr("Until It Fails").into(), || Repeat { times: MAX_REPEATS, until_failure: true, seed: None }),
                ],
            },
            entry(tr("Run in Random Order").into(), || {
                let seed = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(1, |d| d.subsec_micros() % SEEDS);
                Repeat { seed: Some(seed), ..Default::default() }
            }),
        ]
    }

    /// The `⋮` of the test tree: what concerns the whole run.
    pub(super) fn tests_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let mut entries = vec![
            self.action_entry(tr("Run Tests for Changes…"), keymap::Action::TestChanges, true, false),
            self.action_entry(tr("Run Tests on Several Pythons…"), keymap::Action::TestPythons, true, false),
            self.action_entry(tr("Slow Tests"), keymap::Action::SlowTests, true, false),
        ];
        if let Some((cfg, ..)) = self.runs.panel.as_ref().and_then(|p| p.read(cx).active_run()) {
            entries.push(Entry::Separator);
            entries.extend(self.repeat_entries(&cfg));
        }
        self.open_menu(at, entries, cx);
    }

    /// A configuration that runs the pytest test `id` `times` times (smoke tests).
    #[cfg(feature = "smoke")]
    pub(super) fn smoke_repeat_config(&self, id: &str, times: usize) -> RunConfig {
        let cfg = RunConfig {
            name: id.into(),
            kind: RunKind::Pytest,
            target: id.into(),
            working_directory: self.root.to_string_lossy().into_owned(),
            ..Default::default()
        };
        repeated(cfg, Repeat { times, ..Default::default() })
    }

    /// Run Test Repeatedly… of Find Action: the test selected in the Run window, or the one
    /// at the caret.
    pub(super) fn repeat_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.run_panel_focused(window, cx).then(|| self.runs.panel.as_ref()?.read(cx).selected_config()).flatten();
        let cfg = selected.or_else(|| self.context_config(window, cx));
        let entries = cfg.map(|c| self.repeat_entries(&c)).unwrap_or_default();
        if entries.is_empty() {
            self.status = tr("Put the caret on a pytest or unittest test to run it repeatedly").into();
            return cx.notify();
        }
        self.open_menu(gpui::point(gpui::px(60.), gpui::px(120.)), entries, cx);
    }

    /// The marks of unreliable tests, for a test tree that opens.
    pub(super) fn load_unreliable_tests(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.show_unreliable_tests(move || Ok(run::flaky::marks(&root)), cx);
    }

    /// A test run ended: its outcomes go to the history.
    pub(super) fn record_outcomes(&mut self, t: &TestsOutcome, took: Duration, cx: &mut Context<Self>) {
        let Some(python) = self.interpreter(cx).filter(|_| !t.outcomes.is_empty()) else { return };
        // A second to spare: the clock started after the process did.
        let started = SystemTime::now().checked_sub(took).unwrap_or(SystemTime::UNIX_EPOCH);
        let (root, outcomes, env) = (self.root.clone(), t.outcomes.clone(), t.env.clone());
        let repo = self.git(cx).map(|g| g.repo.clone());
        let record = move || {
            let commit = repo.and_then(|r| r.head_commit());
            run::good_run::record(&root, (&python.path, &python.version), &env, commit, started, &outcomes)?;
            run::flaky::record(&root, &python.path, started, &outcomes)
        };
        self.show_unreliable_tests(record, cx);
    }

    fn show_unreliable_tests(&mut self, read: impl FnOnce() -> std::io::Result<run::flaky::Marks> + Send + 'static, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move { read() });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match (res, &this.runs.panel) {
                (Ok(marks), Some(p)) => p.update(cx, |p, cx| {
                    p.unreliable = marks;
                    cx.notify();
                }),
                (Err(e), _) => {
                    this.status = trf("Cannot save the outcomes of the tests: {error}", &[("error", &e.to_string())]);
                    cx.notify();
                }
                (Ok(_), None) => {}
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_run_has_its_own_name_and_only_its_own_settings() {
        let cfg = RunConfig { name: "test_x".into(), kind: RunKind::Pytest, env: [("A".to_string(), "1".to_string())].into(), ..Default::default() };
        let ten = repeated(cfg.clone(), Repeat { times: 10, ..Default::default() });
        assert_eq!((ten.name.as_str(), ten.env.len()), ("test_x ×10", 2));
        let shuffled = repeated(ten, Repeat { seed: Some(7), ..Default::default() });
        assert_eq!(shuffled.name, "test_x ⤨7");
        assert_eq!(shuffled.env.keys().map(String::as_str).collect::<Vec<_>>(), ["A", "LITEBRISK_IDE_TESTS_SEED"]);
        let until = repeated(shuffled, Repeat { times: 9, until_failure: true, seed: None });
        assert_eq!((until.name.as_str(), until.env.len()), ("test_x ×until it fails", 3));
    }
}
