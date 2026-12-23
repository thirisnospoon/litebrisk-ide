//! Run icons in the gutter: `if __name__ == "__main__":`, pytest tests and
//! `Test*` classes in test files, and `def main` when the file has no `__main__` block;
//! `package.json` scripts; Compose services and a Dockerfile's `FROM`; the `describe` /
//! `test` / `it` blocks of a JS / TS test file in a package with Vitest or Jest.
//! A click asks the workspace for the Run / Debug menu; pytest results color the icon.
//! Handlers of web routes get an endpoint icon in the same column (from the workspace's
//! route index), whose menu goes to requests for the route.

use super::Editor;
use gpui::{px, Pixels, Point};
use run::TestStatus;
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunTarget {
    /// The whole file as a script.
    Script,
    /// A pytest node inside the file: `["TestA", "test_b"]`.
    Test(Vec<String>),
    /// A script of `package.json`.
    Npm(String),
    /// `docker compose up` of a Compose file, or `docker build` of a Dockerfile.
    Docker(run::devcontainer::DockerMark),
    /// A request of an `.http` / `.rest` file (sent by the HTTP Client).
    Http,
    /// A hook of `.pre-commit-config.yaml`, or all of them.
    Hook(run::hooks::ConfigMark),
    /// A route of a `.mock.http` file (served by its mock server).
    Mock,
    /// The version of an OpenAPI schema (requests are made from it).
    Schema,
    /// A `# %%` cell of a script: runs in the Python Console.
    Cell,
    /// A command in a code block of a Markdown file, or all of a block's on its fence.
    Shell(Box<markdown::shell::ShellBlock>),
    /// A workflow of GitHub Actions: how its last run ended.
    Workflow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunMark {
    pub line: usize,
    pub target: RunTarget,
}

/// The key of a workflow's last run among the test results.
pub const WORKFLOW: &str = "";

/// Width of the icon column right of the line numbers (Python editors only).
pub const SLOT: f32 = 16.;

fn ident(s: &str) -> &str {
    let end = s.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(s.len());
    &s[..end]
}

fn is_main_guard(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.starts_with("if__name__==\"__main__\":")
        || compact.starts_with("if__name__=='__main__':")
        || compact.starts_with("if\"__main__\"==__name__:")
        || compact.starts_with("if'__main__'==__name__:")
}

/// Whether `line` starts a cell of a script: `# %%`, `# %% Title`, or the `# In[3]:` that
/// notebooks exported as scripts have.
pub fn is_cell_mark(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('#').map(str::trim_start) else { return false };
    if rest.starts_with("%%") {
        return true;
    }
    let number = rest.strip_prefix("In[").and_then(|r| r.split_once(']')).map(|(n, _)| n.trim());
    number.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
}

/// The lines of the cell `line` is in; the lines before the first mark are a cell too. None
/// in a file without marks.
pub fn cell_lines(text: &str, line: usize) -> Option<std::ops::Range<usize>> {
    let marks: Vec<usize> = text.lines().enumerate().filter(|(_, l)| is_cell_mark(l)).map(|(n, _)| n).collect();
    if marks.is_empty() {
        return None;
    }
    let next = marks.partition_point(|&m| m <= line);
    let start = if next == 0 { 0 } else { marks[next - 1] };
    Some(start..marks.get(next).copied().unwrap_or_else(|| text.lines().count()))
}

/// The run targets of a Python file's text.
pub fn run_marks(text: &str, test_file: bool) -> Vec<RunMark> {
    let mut out = Vec::new();
    let mut main_def = None;
    let mut has_guard = false;
    // The top-level class the following indented lines belong to: (name, is a test class).
    let mut class: Option<(String, bool)> = None;
    for (n, line) in text.lines().enumerate() {
        let t = line.trim_start();
        // A Markdown cell (`# %% [markdown]`) has nothing to run.
        if is_cell_mark(line) && !line.contains("[markdown]") {
            out.push(RunMark { line: n, target: RunTarget::Cell });
        }
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let indent = line.len() - t.len();
        let def = t.strip_prefix("async def ").or_else(|| t.strip_prefix("def ")).map(|r| ident(r.trim_start()));
        if indent == 0 {
            class = None;
            if is_main_guard(t) {
                has_guard = true;
                out.push(RunMark { line: n, target: RunTarget::Script });
                continue;
            }
            if let Some(rest) = t.strip_prefix("class ") {
                let name = ident(rest.trim_start()).to_string();
                let test = test_file && name.starts_with("Test");
                if test {
                    out.push(RunMark { line: n, target: RunTarget::Test(vec![name.clone()]) });
                }
                class = Some((name, test));
                continue;
            }
            match def {
                Some(name) if test_file && name.starts_with("test") => out.push(RunMark { line: n, target: RunTarget::Test(vec![name.to_string()]) }),
                Some("main") if main_def.is_none() => main_def = Some(n),
                _ => {}
            }
        } else if let (Some((cls, true)), Some(name)) = (&class, def) {
            if name.starts_with("test") {
                out.push(RunMark { line: n, target: RunTarget::Test(vec![cls.clone(), name.to_string()]) });
            }
        }
    }
    if let (Some(n), false) = (main_def, has_guard) {
        out.push(RunMark { line: n, target: RunTarget::Script });
        out.sort_by_key(|m| m.line);
    }
    out
}

/// The marks of the file `name`: `package.json` scripts, Compose services, a Dockerfile's
/// build, a JS test file's blocks (`js`), else Python's.
fn marks_for(text: &str, test_file: bool, name: &str, js: bool, workflow: bool) -> Vec<RunMark> {
    if js {
        return run::jstest::blocks(text).into_iter().map(|b| RunMark { line: b.line, target: RunTarget::Test(b.scope) }).collect();
    }
    if http_client::mock::is_mock_path(Path::new(name)) {
        return http_client::mock::parse_file(text).routes.into_iter().map(|r| RunMark { line: r.line, target: RunTarget::Mock }).collect();
    }
    if http_client::is_http_path(Path::new(name)) {
        return http_client::parse(text).requests.into_iter().map(|r| RunMark { line: r.line, target: RunTarget::Http }).collect();
    }
    if is_docker_name(name) {
        return run::devcontainer::docker_marks(name, text).into_iter().map(|(line, m)| RunMark { line, target: RunTarget::Docker(m) }).collect();
    }
    if is_markdown_name(name) {
        return shell_marks(text);
    }
    if name == run::hooks::CONFIG {
        return run::hooks::config_marks(text).into_iter().map(|(line, m)| RunMark { line, target: RunTarget::Hook(m) }).collect();
    }
    if workflow {
        // Before `name:` is typed there is nothing to mark.
        if text.trim().is_empty() {
            return Vec::new();
        }
        return vec![RunMark { line: hub::workflow::Definition::parse(text).line, target: RunTarget::Workflow }];
    }
    if name == "package.json" {
        run::node::scripts(text).into_iter().map(|s| RunMark { line: s.line, target: RunTarget::Npm(s.name) }).collect()
    } else if may_be_schema(Path::new(name)) {
        http_client::openapi::schema_line(text).map(|line| RunMark { line, target: RunTarget::Schema }).into_iter().collect()
    } else {
        run_marks(text, test_file)
    }
}

fn is_markdown_name(name: &str) -> bool {
    crate::workspace::is_markdown_path(std::path::Path::new(name))
}

/// One mark for each command and, where a block has several, one for all on its fence.
fn shell_marks(text: &str) -> Vec<RunMark> {
    let mut out = Vec::new();
    for block in markdown::shell::blocks(text) {
        let one = |c: &markdown::shell::ShellCommand| markdown::shell::ShellBlock { line: block.line, commands: vec![c.clone()] };
        let commands: Vec<RunMark> = block.commands.iter().map(|c| RunMark { line: c.line, target: RunTarget::Shell(Box::new(one(c))) }).collect();
        if commands.len() > 1 {
            out.push(RunMark { line: block.line, target: RunTarget::Shell(Box::new(block)) });
        }
        out.extend(commands);
    }
    out
}

fn is_docker_name(name: &str) -> bool {
    run::devcontainer::is_compose_file(name) || run::devcontainer::is_dockerfile(name)
}

/// JSON and YAML files that can hold an OpenAPI schema.
pub fn may_be_schema(p: &Path) -> bool {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    matches!(ext.as_str(), "json" | "yaml" | "yml") && name != "package.json" && name != "package-lock.json" && !is_docker_name(name)
}

/// The node key of a test result: `TestA::test_b` (parametrize ids dropped).
pub fn scope_key(scope: &[String]) -> String {
    scope.join("::")
}

impl Editor {
    /// The column of the run icons and color swatches.
    pub fn run_slot(&self) -> Pixels {
        if self.gutter_shown() && !self.is_field && self.path.is_some() && (self.can_run() || self.can_have_colors() || self.is_schema()) {
            px(SLOT)
        } else {
            px(0.)
        }
    }

    #[cfg(feature = "smoke")]
    pub fn workflow_result(&self) -> Option<TestStatus> {
        self.test_status(&RunTarget::Workflow)
    }

    pub fn is_workflow(&self) -> bool {
        self.path.as_deref().is_some_and(|p| hub::workflow::of_path(p).is_some())
    }

    /// A kind of file that can have run icons.
    fn can_run(&self) -> bool {
        self.is_python()
            || matches!(self.file_name().as_str(), n if n == "package.json" || n == run::hooks::CONFIG || is_docker_name(n) || http_client::is_http_path(std::path::Path::new(n)))
            || (settings::doc_commands() && is_markdown_name(&self.file_name()))
            || self.is_js_test()
            || (settings::actions() && self.is_workflow())
    }
    /// Is there something to look for marks in?
    fn marks_wanted(&self) -> bool {
        (self.can_run() && self.run_slot() != px(0.)) || self.schema_wanted()
    }

    /// Could it be an OpenAPI schema? Its marks tell.
    fn schema_wanted(&self) -> bool {
        settings::openapi_mark() && self.gutter_shown() && !self.is_field && self.path.as_deref().is_some_and(may_be_schema)
    }

    /// An OpenAPI schema: only then a JSON or YAML file has the column of icons.
    fn is_schema(&self) -> bool {
        matches!(self.run_cache.1.first(), Some(RunMark { target: RunTarget::Schema, .. })) && self.schema_wanted()
    }

    /// A JS / TS test file of a package with Vitest or Jest.
    pub fn is_js_test(&self) -> bool {
        self.path.as_deref().filter(|p| run::jstest::is_test_file(p)).and_then(|p| p.parent()).is_some_and(|d| run::jstest::detect_cached(d).is_some())
    }

    /// CSS, SCSS, Less.
    pub fn is_stylesheet(&self) -> bool {
        self.path
            .as_deref()
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "css" | "scss" | "sass" | "less"))
    }

    fn file_name(&self) -> String {
        self.path.as_deref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The marks of the current text (cached by buffer version).
    pub fn run_marks(&mut self) -> Vec<RunMark> {
        if !self.marks_wanted() {
            return Vec::new();
        }
        let v = self.buffer.version();
        if self.run_cache.0 != v {
            let test = self.path.as_deref().is_some_and(run::is_test_file);
            self.text();
            let js = self.is_js_test();
            self.run_cache = (v, marks_for(&self.text_cache.1, test, &self.file_name(), js, self.is_workflow()));
        }
        self.run_cache.1.clone()
    }

    /// Prepaint: keep the marks current. A long file recomputes them on a background thread
    /// once typing pauses; meanwhile the old marks stay (a click still recomputes them).
    pub(super) fn refresh_run_marks(&mut self, cx: &mut gpui::Context<Self>) {
        let v = self.buffer.version();
        if self.run_cache.0 == v || !self.marks_wanted() {
            return;
        }
        // A long file: computed in the background, the first time too (opening a 30k-line
        // file must not wait for them; the gutter slot has its width already).
        if self.buffer.len_lines() < super::big::LAZY_FOLD_LINES {
            self.run_marks();
            return;
        }
        if self.big.marks_for == Some(v) {
            return;
        }
        self.big.marks_for = Some(v);
        // The first marks of a file come at once; after an edit, once typing pauses.
        let debounce = self.run_cache.0 != u64::MAX;
        cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor().timer(super::big::FOLD_DEBOUNCE).await;
            }
            let job = this
                .update(cx, |e, cx| {
                    if e.buffer.version() != v {
                        return None;
                    }
                    let test = e.path.as_deref().is_some_and(run::is_test_file);
                    let name = e.file_name();
                    let (js, workflow) = (e.is_js_test(), e.is_workflow());
                    let text = e.text().to_string();
                    Some(cx.background_executor().spawn(async move { marks_for(&text, test, &name, js, workflow) }))
                })
                .ok()
                .flatten();
            let Some(job) = job else { return };
            let marks = job.await;
            let _ = this.update(cx, |e, cx| {
                if e.buffer.version() == v {
                    e.run_cache = (v, marks);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The marks as last computed (paint must not mutate); a long file keeps showing the
    /// previous ones until the recompute lands.
    pub(super) fn run_marks_now(&self) -> &[RunMark] {
        if self.run_slot() == px(0.) {
            return &[];
        }
        if self.run_cache.0 == self.buffer.version() || (self.run_cache.0 != u64::MAX && self.buffer.len_lines() >= super::big::LAZY_FOLD_LINES) {
            &self.run_cache.1
        } else {
            &[]
        }
    }

    /// pytest results for this file, by node key (`TestA::test_b`).
    pub fn set_test_results(&mut self, results: HashMap<String, TestStatus>) {
        self.test_results = results;
    }

    pub fn test_status(&self, target: &RunTarget) -> Option<TestStatus> {
        match target {
            RunTarget::Test(scope) => self.test_results.get(&scope_key(scope)).copied(),
            RunTarget::Workflow => self.test_results.get(WORKFLOW).copied(),
            RunTarget::Script | RunTarget::Npm(_) | RunTarget::Docker(_) | RunTarget::Http | RunTarget::Mock | RunTarget::Schema => None,
            RunTarget::Hook(_) | RunTarget::Cell | RunTarget::Shell(_) => None,
        }
    }

    /// Window position (logical pixels) of the icon of `line`, if it is on screen.
    #[cfg(feature = "smoke")]
    pub fn run_icon_point(&self, line: usize) -> Option<(f32, f32)> {
        let l = self.layout.as_ref()?;
        if !self.run_marks_now().iter().any(|m| m.line == line) && self.route_lines.binary_search(&line).is_err() {
            return None;
        }
        let lh = super::line_height();
        let y = l.bounds.top() + px(self.row_of(line) as f32 * lh - self.scroll_y + lh / 2.);
        let x = l.text_left - px(31.) - self.run_slot() / 2.;
        Some((f32::from(x), f32::from(y)))
    }

    /// What the icon of `line` runs.
    pub fn run_target(&self, line: usize) -> Option<&RunTarget> {
        self.run_marks_now().iter().find(|m| m.line == line).map(|m| &m.target)
    }

    /// The line at a height in the window.
    pub fn line_at_y(&self, y: Pixels) -> Option<usize> {
        let y = f32::from(y - self.layout.as_ref()?.bounds.top()) + self.scroll_y;
        Some(self.line_of_row((y / super::line_height()).floor().max(0.0) as usize))
    }

    /// Where a menu about `line` opens: below it, at the edge of the text.
    pub fn gutter_point(&self, line: usize) -> Option<Point<Pixels>> {
        let l = self.layout.as_ref()?;
        let y = (self.row_of(line) + 1) as f32 * super::line_height() - self.scroll_y;
        Some(gpui::point(l.text_left, l.bounds.top() + px(y.clamp(0.0, f32::from(l.bounds.size.height)))))
    }

    /// A click on a run icon: its line.
    pub(super) fn run_mark_at(&self, p: Point<Pixels>) -> Option<usize> {
        self.slot_line_at(p).filter(|&line| self.has_run_icon(line))
    }

    /// Whether `line` shows a run icon: its own or that of a route's handler.
    pub(super) fn has_run_icon(&self, line: usize) -> bool {
        self.run_marks_now().iter().any(|m| m.line == line) || self.route_lines.binary_search(&line).is_ok()
    }

    /// The line whose place in the column of run icons is under `p`.
    pub(super) fn slot_line_at(&self, p: Point<Pixels>) -> Option<usize> {
        let l = self.layout.as_ref()?;
        let slot = self.run_slot();
        if slot == px(0.) {
            return None;
        }
        let right = l.text_left - px(31.);
        if p.x < right - slot - px(2.) || p.x >= right {
            return None;
        }
        let y = f32::from(p.y - l.bounds.top()) + self.scroll_y;
        Some(self.line_of_row((y / super::line_height()).floor().max(0.0) as usize))
    }

    /// The lines of route handlers in this file (sorted), from the workspace's route index.
    pub fn set_route_lines(&mut self, lines: Vec<usize>) -> bool {
        if self.route_lines == lines {
            return false;
        }
        self.route_lines = lines;
        true
    }

    /// Whether `line` has a route handler's icon and no run icon.
    pub fn is_route_line(&self, line: usize) -> bool {
        self.route_lines.binary_search(&line).is_ok() && !self.run_marks_now().iter().any(|m| m.line == line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells() {
        for (l, yes) in [("# %%", true), ("#%% Load", true), ("# In[3]:", true), ("# In[ ]:", true), ("# In[x]", false), ("# 100%%", false), ("x = 1  # %%", false), ("    # %%", false)] {
            assert_eq!(is_cell_mark(l), yes, "{l}");
        }
        let src = "import os\n\n# %% Load\nx = 1\n\n# %% [markdown]\n# Text\n# %%\nprint(x)\n";
        assert_eq!(lines(&run_marks(src, false)), vec![(3, RunTarget::Cell), (8, RunTarget::Cell)]);
        assert_eq!(cell_lines(src, 0), Some(0..2));
        assert_eq!(cell_lines(src, 2), Some(2..5));
        assert_eq!(cell_lines(src, 4), Some(2..5));
        assert_eq!(cell_lines(src, 8), Some(7..9));
        assert_eq!(cell_lines("x = 1\n", 0), None);
    }

    fn lines(m: &[RunMark]) -> Vec<(usize, RunTarget)> {
        m.iter().map(|m| (m.line + 1, m.target.clone())).collect()
    }

    #[test]
    fn scripts() {
        let src = "import sys\n\ndef main():\n    pass\n\nif __name__ == '__main__':\n    main()\n";
        assert_eq!(lines(&run_marks(src, false)), vec![(6, RunTarget::Script)]);
        // No guard: def main gets the icon.
        assert_eq!(lines(&run_marks("def main():\n    pass\n", false)), vec![(1, RunTarget::Script)]);
        assert_eq!(lines(&run_marks("if __name__==\"__main__\" :\n    run()\n", false)), vec![(1, RunTarget::Script)]);
        // Tests are only tests in test files; nested `def main` is not the entry point.
        assert!(run_marks("def test_x():\n    pass\nclass A:\n    def main(self):\n        pass\n", false).is_empty());
    }

    #[test]
    fn tests_and_classes() {
        let src = "import pytest\n\ndef test_add():\n    assert 1\n\nasync def test_io():\n    pass\n\nclass TestMath:\n    def helper(self):\n        pass\n\n    def test_mul(self):\n        pass\n\n    @pytest.mark.slow\n    def test_div(self):\n        pass\n\nclass Helper:\n    def test_not_collected(self):\n        pass\n\ndef util():\n    def test_inner():\n        pass\n";
        let t = |v: &[&str]| RunTarget::Test(v.iter().map(|s| s.to_string()).collect());
        assert_eq!(
            lines(&run_marks(src, true)),
            vec![(3, t(&["test_add"])), (6, t(&["test_io"])), (9, t(&["TestMath"])), (13, t(&["TestMath", "test_mul"])), (17, t(&["TestMath", "test_div"]))]
        );
    }
}
