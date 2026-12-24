//! Create Test from This Crash, under a traceback in the Run window: a test that makes the call
//! that failed again. The hook in the program keeps the call ([`run::crash`]); a value that has
//! no code stays a marked place in the test.

use super::goto_test_ui::{test_place, Place};
use super::Workspace;
use crate::editor::secrets;
use gpui::{Context, Window};
use i18n::tr;
use run::as_code::Import;
use run::crash::Crash;
use std::path::Path;
use syntax::test_case::{self, Named};

/// The test of `call`.
struct Test {
    name: String,
    body: Vec<String>,
    /// The first marked place.
    select: Option<String>,
    imports: Vec<Named>,
}

impl Workspace {
    /// Makes the program `cmd` starts keep the arguments of a call that fails. The failures of
    /// tests are tests already.
    pub(super) fn keep_failed_calls(&self, cfg: &run::RunConfig, cmd: &mut run::Command) {
        if settings::current().crash_tests && !cfg.kind.is_tests() {
            if let Err(e) = run::crash::attach(cmd, &self.root) {
                eprintln!("litebrisk: the program cannot keep the calls that fail: {e}");
            }
        }
    }

    pub(super) fn has_failed_call(&self, cx: &gpui::App) -> bool {
        self.runs.panel.as_ref().and_then(|p| p.read(cx).error_source(None)).is_some_and(|s| s.crash.is_some())
    }

    pub(super) fn create_crash_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let crash = self.runs.panel.as_ref().and_then(|p| p.read(cx).error_source(None)).and_then(|s| s.crash);
        let Some(crash) = crash.map(|c| (*c).clone()) else {
            return self.show_toast(tr("The Run window shows no failed call of the project that a test can make").into(), false, cx);
        };
        let files = self.project_python_files(&self.root.clone());
        let (root, runner) = (self.root.clone(), self.runs.file.test_runner);
        let python = self.interpreter(cx).map(|i| i.path);
        let task = cx.background_executor().spawn(async move {
            let (file, _, style) = test_place(&root, Path::new(&crash.call.file), &files, runner, python);
            let main = Path::new(&crash.main);
            let module = lsp::module_name(&root, main).unwrap_or_else(|| "__main__".into());
            let runs = search::read_text(main).is_some_and(|t| !t.contains("__name__"));
            (file, style, test_of(&crash, &module, runs))
        });
        cx.spawn_in(window, async move |this, cx| {
            let (file, style, test) = task.await;
            let write = |old: &str, place: Place| test_case::write_body(&test.name, &test.body, test.select.as_deref(), &test.imports, style.unittest, old, place);
            let _ = this.update_in(cx, |this, window, cx| this.write_test(&file, &write, window, cx));
        })
        .detach();
    }
}

/// `module`: how the script that was run is imported; `runs`: that runs all of it.
fn test_of(crash: &Crash, module: &str, runs: bool) -> Test {
    let call = &crash.call;
    let (mut body, imports) = call.body(&crash.error, module);
    if runs && imports.iter().any(|Import(m, ..)| m == module) {
        body.insert(1, format!("# {module} has no `if __name__ == \"__main__\":`, so its import runs the whole script."));
    }
    // The hook leaves out what looks like a secret by its name; here by its look.
    let mut hidden = false;
    for line in &mut body {
        let masked: Vec<String> = line.split('\n').map(|l| secrets::masked(l, None, false)).collect();
        let masked = masked.join("\n");
        hidden |= masked != *line;
        *line = masked;
    }
    if hidden {
        body.insert(1, "# What looked like a secret is hidden: put a value for tests there.".into());
    }
    Test {
        name: format!("{}_{}", test_case::test_name(&call.name), test_case::snake(&crash.error)),
        select: call.todo.first().map(|t| t.name.clone()),
        body,
        imports: imports.into_iter().map(|Import(module, name, used)| Named { module, name: (!name.is_empty()).then_some(name), used }).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use run::crash::Call;

    #[test]
    fn the_test_says_what_is_not_as_it_was() {
        let text = |s: &str| s.to_string();
        let call = Call {
            name: "total".into(),
            class: None,
            subject: None,
            call: "total(cart=TODO_1, token='ghp_aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5')".into(),
            kind: String::new(),
            imports: vec![Import(text("__main__"), text("total"), text("total"))],
            todo: vec![run::as_code::Todo { name: "TODO_1".into(), kind: "Cart".into(), why: "its type has no code that is known to make it".into() }],
            changed: vec!["cart".into()],
            file: "C:/p/app.py".into(),
            line: 3,
        };
        let crash = Crash { error: "ZeroDivisionError".into(), main: "C:/p/app.py".into(), file: "C:/p/app.py".into(), line: 3, call };
        let t = test_of(&crash, "app", true);
        assert_eq!((t.name.as_str(), t.select.as_deref()), ("test_total_zero_division_error", Some("TODO_1")));
        assert_eq!(t.imports, [Named { module: "app".into(), name: Some("total".into()), used: "total".into() }]);
        let body = t.body.join("\n");
        for part in ["hidden", "app has no", "TODO_1: a value of type Cart", "another value to cart"] {
            assert!(body.contains(part), "{part}: {body}");
        }
        assert!(!body.contains("ghp_aB3d"), "{body}");
    }
}
