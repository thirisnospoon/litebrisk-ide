//! Which inspections run and how loud each one is: the list of those Litebrisk IDE knows by
//! name, what the user changed about them, and the additional ruff and ty rules for projects
//! that have no configuration of their own for that tool.

use crate::doubt::{is_doubtful, wants_text};
use crate::{command, run, Diagnostic, Severity};
use i18n::mark;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Ruff,
    Ty,
    /// Litebrisk IDE's own, on the syntax tree (`syntax::inspections`).
    Own,
}

/// An inspection with a name in the interface.
#[derive(Clone, Copy, Debug)]
pub struct Inspection {
    pub code: &'static str,
    /// English, for `i18n::tr`.
    pub name: &'static str,
    pub tool: Tool,
    /// `None`: off until it is switched on.
    pub level: Option<Severity>,
}

const fn ruff(code: &'static str, name: &'static str, level: Severity) -> Inspection {
    Inspection { code, name, tool: Tool::Ruff, level: Some(level) }
}

const fn ty(code: &'static str, name: &'static str, level: Severity) -> Inspection {
    Inspection { code, name, tool: Tool::Ty, level: Some(level) }
}

const fn own(code: &'static str, name: &'static str, level: Severity) -> Inspection {
    Inspection { code, name, tool: Tool::Own, level: Some(level) }
}

use Severity::{Error, Warning, Weak};

/// The own checks, and the rules of ruff and ty that they run without being asked by the
/// project. Everything else a tool reports can be switched off by its code too.
pub const INSPECTIONS: &[Inspection] = &[
    ruff("E711", mark("Comparison with None by '=='"), Warning),
    ruff("E712", mark("Comparison with True or False by '=='"), Warning),
    ruff("E713", mark("'not x in y' instead of 'x not in y'"), Warning),
    ruff("E714", mark("'not x is y' instead of 'x is not y'"), Warning),
    ruff("E721", mark("Types compared by '=='"), Warning),
    ruff("E731", mark("Lambda assigned to a name"), Weak),
    ruff("E741", mark("Name that looks like a digit"), Weak),
    ruff("E401", mark("Several imports on one line"), Weak),
    ruff("E402", mark("Import below other code"), Weak),
    ruff("E703", mark("Needless semicolon"), Weak),
    ruff("E101", mark("Tabs mixed with spaces in the indentation"), Warning),
    ruff("A001", mark("Variable hides a built-in name"), Weak),
    ruff("A002", mark("Parameter hides a built-in name"), Weak),
    ruff("A004", mark("Import hides a built-in name"), Weak),
    ruff("N801", mark("Class name not in CapWords"), Weak),
    ruff("N802", mark("Function name not in lower case"), Weak),
    ruff("N803", mark("Parameter name not in lower case"), Weak),
    ruff("N804", mark("First parameter of a class method is not 'cls'"), Weak),
    ruff("N805", mark("First parameter of a method is not 'self'"), Weak),
    ruff("B015", mark("Comparison without effect"), Warning),
    ruff("B018", mark("Expression without effect"), Weak),
    ruff("B034", mark("Count or flags given to 're' by position"), Warning),
    ruff("RET502", mark("Bare 'return' in a function that returns a value"), Weak),
    ruff("RET503", mark("Function returns a value on some paths only"), Weak),
    // Right about style, but packages use the private names of their own modules all the time.
    Inspection { level: None, ..ruff("SLF001", mark("Private member used from outside"), Weak) },
    ruff("BLE001", mark("Every exception caught"), Weak),
    ty("possibly-unresolved-reference", mark("Name that may not be defined yet"), Weak),
    ty("division-by-zero", mark("Division by zero"), Warning),
    ty("disjoint-cast", mark("Cast to a type the value cannot have"), Weak),
    ty("missing-union-attribute", mark("Attribute that one of the possible types lacks"), Warning),
    ty("incompatible-method-override", mark("Override that takes other arguments than the base class"), Warning),
    ty("lost-keyword-for-regular-parameter", mark("Parameter renamed in an override"), Weak),
    ty("incompatible-mutable-override", mark("Attribute with a narrower type than in the base class"), Weak),
    ty("invalid-implicit-return-in-function-with-stub-body", mark("Function without a body that promises a value"), Weak),
    ty("possibly-missing-submodule", mark("Submodule that may not be imported yet"), Weak),
    ty("redundant-condition", mark("Condition that is always true or always false"), Weak),
    ty("truthiness-test-of-iterable", mark("Iterable tested for being empty by its truth"), Weak),
    own("abstract-methods", mark("Class leaves abstract methods open"), Weak),
    own("attribute-outside-init", mark("Attribute first set outside '__init__'"), Weak),
    own("django-unknown-field", mark("Django query names a field that the model lacks"), Weak),
    own("except-order", mark("'except' that an earlier one makes unreachable"), Warning),
    own("fixture-not-requested", mark("Pytest fixture used without being a parameter"), Warning),
    own("loop-variable-reused", mark("Inner loop overwrites the variable of the outer one"), Warning),
    own("missing-super-init", mark("'__init__' of the base class is not called"), Weak),
    own("misplaced-regex-flag", mark("Regular expression flag given as a position"), Warning),
    own("mock-patch-arguments", mark("Fewer parameters than patched objects"), Warning),
    own("no-self-parameter", mark("Method without parameters"), Warning),
    own("none-result", mark("Result of a method that returns nothing is used"), Warning),
    own("parametrize-names", mark("Names or values of 'parametrize' that do not fit"), Warning),
    own("undeclared-dependency", mark("Imported package missing in the requirements"), Weak),
    own("unhashable-item", mark("Unhashable value in a set or as a dictionary key"), Error),
];

/// ruff's rules of [`INSPECTIONS`] that its defaults leave out.
const RUFF_EXTRA: &[&str] = &[
    "E711", "E712", "E713", "E714", "E721", "E731", "E741", "E401", "E402", "E703", "E101", "A001", "A002", "A004", "N801", "N802", "N803", "N804", "N805", "B015", "B018", "B034", "RET502", "RET503",
    "SLF001",
];

/// ty's rules of [`INSPECTIONS`], off in ty itself.
pub const TY_EXTRA: &[&str] = &["possibly-unresolved-reference", "division-by-zero", "disjoint-cast"];

/// ty's rules of [`INSPECTIONS`] that it calls errors. In released libraries, which work, they
/// are among the most frequent findings: a type is wider than the code knows, or a signature
/// differs in a way no caller meets. ty is asked to warn, and the level is the one above.
const TY_QUIETER: &[&str] =
    &["missing-union-attribute", "incompatible-method-override", "lost-keyword-for-regular-parameter", "incompatible-mutable-override", "invalid-implicit-return-in-function-with-stub-body"];

pub fn inspection(code: &str) -> Option<&'static Inspection> {
    INSPECTIONS.iter().find(|i| i.code == code)
}

pub fn is_own_code(code: &str) -> bool {
    inspection(code).is_some_and(|i| i.tool == Tool::Own)
}

/// What the user changed: codes with their level, `None` for switched off.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile(pub BTreeMap<String, Option<Severity>>);

impl Profile {
    /// The level of `code`, which its tool reported as `found`; `None`: not shown.
    pub fn level(&self, code: &str, found: Severity) -> Option<Severity> {
        // Code that does not parse is no inspection.
        if code == "invalid-syntax" {
            return Some(found);
        }
        if let Some(l) = self.0.get(code) {
            return *l;
        }
        // ty is asked to warn, so another level is the project's own choice; and so is a rule
        // that is off here.
        Some(inspection(code).filter(|i| i.tool != Tool::Ty || found == Warning).and_then(|i| i.level).unwrap_or(found))
    }

    /// Whether to ask a tool for `code`.
    pub fn is_on(&self, code: &str) -> bool {
        self.0.get(code).map_or(inspection(code).is_none_or(|i| i.level.is_some()), Option::is_some)
    }

    /// Gives `found` the levels chosen for them and drops those switched off.
    pub fn apply(&self, found: Vec<Diagnostic>) -> Vec<Diagnostic> {
        found.into_iter().filter_map(|d| Some(Diagnostic { severity: self.level(&d.code, d.severity)?, ..d })).collect()
    }
}

/// Whether the text of a `pyproject.toml` configures `tool`.
fn configures(pyproject: &str, tool: &str) -> bool {
    let mut in_tool = false;
    pyproject.lines().any(|l| {
        let l: String = l.split('#').next().unwrap_or("").chars().filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\'')).collect();
        let key = |rest: &str| rest.strip_prefix(tool).is_some_and(|r| r.starts_with(['.', ']', '=']));
        if let Some(header) = l.trim_start_matches('[').strip_prefix("tool").filter(|_| l.starts_with('[')) {
            in_tool = header == "]";
            return header.strip_prefix('.').is_some_and(key);
        }
        in_tool &= !l.starts_with('[');
        in_tool && key(&l) || l.strip_prefix("tool.").is_some_and(key)
    })
}

/// Whether `dir` has a configuration of `tool` (`ruff`, `ty`).
fn has_config(dir: &Path, tool: &str) -> bool {
    dir.join(format!("{tool}.toml")).is_file()
        || dir.join(format!(".{tool}.toml")).is_file()
        || std::fs::read_to_string(dir.join("pyproject.toml")).is_ok_and(|t| configures(&t, tool))
}

/// The per-user configuration folder of `tool`.
fn user_config(tool: &str) -> Option<PathBuf> {
    let base = platform::dirs::roaming_app_data().or_else(|| match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(x) => Some(x.into()),
        None => Some(platform::dirs::home()?.join(".config")),
    });
    Some(base?.join(tool))
}

/// Whether files in `dir` follow a configuration of `tool`: in the folder, in one above it,
/// or the user's own. Then the project says which rules run.
pub fn is_configured(dir: &Path, tool: &str) -> bool {
    dir.ancestors().any(|d| has_config(d, tool)) || user_config(tool).is_some_and(|d| has_config(&d, tool))
}

#[derive(Deserialize)]
struct JRule {
    /// Newer rules have only a name.
    code: Option<String>,
    #[serde(default)]
    preview: bool,
    #[serde(default)]
    status: serde_json::Value,
}

/// The rules `ruff rule --all` lists that can be selected.
fn selectable(json: &str) -> Result<HashSet<String>, String> {
    let all: Vec<JRule> = serde_json::from_str(json).map_err(|e| format!("unexpected ruff output: {e}"))?;
    let gone = |r: &JRule| ["Removed", "Deprecated", "Preview"].iter().any(|s| r.status.get(s).is_some() || r.status.as_str() == Some(*s));
    Ok(all.into_iter().filter(|r| !r.preview && !gone(r)).filter_map(|r| r.code).collect())
}

type Known = HashMap<(PathBuf, Option<SystemTime>), Arc<HashSet<String>>>;

/// The rules this ruff knows, asked once for each executable: an unknown one in `--select`
/// ends it with an error. None when it does not say.
fn known_rules(ruff: &Path) -> Arc<HashSet<String>> {
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let key = (ruff.to_path_buf(), std::fs::metadata(ruff).and_then(|m| m.modified()).ok());
    // Held while ruff answers: the files opened at start ask together.
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = known.get_or_insert_with(HashMap::new);
    known
        .entry(key)
        .or_insert_with(|| {
            let mut c = command(ruff, ruff.parent().unwrap_or(Path::new(".")));
            c.args(["rule", "--all", "--output-format", "json"]);
            Arc::new(run(c, None).and_then(|json| selectable(&json)).unwrap_or_default())
        })
        .clone()
}

/// The additional rules for files in `dir`, as the value of `--extend-select`.
pub(crate) fn ruff_extra(ruff: &Path, dir: &Path, profile: &Profile) -> Option<String> {
    if is_configured(dir, "ruff") {
        return None;
    }
    let known = known_rules(ruff);
    let codes: Vec<&str> = RUFF_EXTRA.iter().copied().filter(|c| known.contains(*c) && profile.is_on(c)).collect();
    (!codes.is_empty()).then(|| codes.join(","))
}

/// How ty runs for a project that has no configuration of its own for it; with one, nothing
/// here is asked for or hidden.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TyOptions {
    /// Whether the project leaves ty to Litebrisk IDE.
    pub ours: bool,
    /// Rules reported as warnings.
    pub warn: Vec<&'static str>,
    /// Functions without annotations: work out what they return, also for their callers.
    pub infer_returns: bool,
}

impl TyOptions {
    /// Runs `ty` once to ask its version.
    pub fn of(ty: &Path, root: &Path, profile: &Profile) -> TyOptions {
        if is_configured(root, "ty") {
            return TyOptions::default();
        }
        let warn = TY_EXTRA.iter().chain(TY_QUIETER).copied().filter(|c| profile.is_on(c)).collect();
        TyOptions { ours: true, warn, infer_returns: infers_returns(ty) }
    }

    /// The same for `ty check`.
    pub fn args(&self) -> Vec<String> {
        let mut args: Vec<String> = self.warn.iter().flat_map(|rule| ["--warn".into(), rule.to_string()]).collect();
        if self.infer_returns {
            args.extend(["--config".into(), "analysis.return-type-inference='always'".into()]);
        }
        args
    }

    /// `found` by ty in a file with `text`, as it is shown. `comments`: whether those for other
    /// type checkers count.
    pub fn shown(&self, found: Vec<Diagnostic>, text: &str, comments: bool) -> Vec<Diagnostic> {
        if self.ours { crate::typed::shown(found, text, comments) } else { found }
    }

    /// The same for findings in many files.
    pub fn shown_in_files(&self, found: Vec<Diagnostic>, comments: bool) -> Vec<Diagnostic> {
        if self.ours { crate::typed::shown_in_files(found, comments) } else { found }
    }
}

/// Whether this ty has the option for return types. One that does not know an option ignores
/// all of them, so a project's older ty is not sent it.
fn infers_returns(ty: &Path) -> bool {
    let mut c = command(ty, ty.parent().unwrap_or(Path::new(".")));
    c.arg("--version");
    run(c, None).is_ok_and(|v| version(&v).is_some_and(|v| v >= [0, 0, 105]))
}

/// `ty 1.5.0 (0942e1bcb 2026-12-17)`.
fn version(said: &str) -> Option<[u32; 3]> {
    let mut parts = said.split_whitespace().nth(1)?.split(['.', '-', '+']).map(|p| p.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

/// `found` by ruff as it is shown. `text`: of the file, when they are all of one. `theirs`:
/// files with a configuration of their own.
pub(crate) fn finish(root: &Path, profile: &Profile, mut found: Vec<Diagnostic>, text: Option<&str>, theirs: &HashSet<PathBuf>) -> Vec<Diagnostic> {
    let mut lines: (PathBuf, Vec<String>) = Default::default();
    found.retain(|d| {
        if !RUFF_EXTRA.contains(&d.code.as_str()) || theirs.contains(&d.file) {
            return true;
        }
        if wants_text(&d.code) && lines.0 != d.file {
            let split = |t: &str| t.lines().map(str::to_string).collect();
            let of_file = || std::fs::read(&d.file).map(|b| split(&String::from_utf8_lossy(&b))).unwrap_or_default();
            lines = (d.file.clone(), text.map_or_else(of_file, split));
        }
        !is_doubtful(d, root, &lines.1)
    });
    profile.apply(found)
}

/// Files of `found` that have an additional rule's finding though a configuration below the
/// checked folder is theirs.
pub(crate) fn configured_below(found: &[Diagnostic]) -> HashSet<PathBuf> {
    let mut dirs: HashMap<&Path, bool> = HashMap::new();
    let extra = found.iter().filter(|d| RUFF_EXTRA.contains(&d.code.as_str()));
    let theirs = extra.filter(|d| d.file.parent().is_some_and(|dir| *dirs.entry(dir).or_insert_with(|| is_configured(dir, "ruff"))));
    theirs.map(|d| d.file.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(code: &str, severity: Severity) -> Diagnostic {
        Diagnostic { file: "a.py".into(), code: code.into(), message: String::new(), severity, start: Default::default(), end: Default::default(), fix: None, noqa_line: None }
    }

    #[test]
    fn levels() {
        let p = Profile([("E711".to_string(), None), ("F401".into(), Some(Severity::Error)), ("invalid-syntax".into(), None)].into());
        let all = ["E711", "F401", "A001", "F821", "invalid-syntax"].map(|c| found(c, Severity::Warning));
        let shown: Vec<_> = p.apply(all.to_vec()).into_iter().map(|d| (d.code, d.severity)).collect();
        assert_eq!(
            shown,
            [("F401".to_string(), Severity::Error), ("A001".into(), Severity::Weak), ("F821".into(), Severity::Warning), ("invalid-syntax".into(), Severity::Warning)]
        );
        // ty says the level itself: the project may have set it.
        assert_eq!(p.level("division-by-zero", Severity::Error), Some(Severity::Error));
        assert_eq!(p.level("possibly-unresolved-reference", Severity::Warning), Some(Severity::Weak));
        assert_eq!(p.level("none-result", Severity::Error), Some(Severity::Warning));
        // Off here, but shown to a project that selects it.
        assert!(!p.is_on("SLF001") && !p.is_on("E711") && p.is_on("A001") && p.is_on("F401"));
        assert_eq!(p.level("SLF001", Severity::Warning), Some(Severity::Warning));
        assert!(Profile([("SLF001".to_string(), Some(Severity::Weak))].into()).is_on("SLF001"));
    }

    #[test]
    fn lists_agree() {
        for c in RUFF_EXTRA {
            assert_eq!(inspection(c).map(|i| i.tool), Some(Tool::Ruff), "{c}");
        }
        assert!(TY_EXTRA.iter().chain(TY_QUIETER).all(|c| inspection(c).is_some_and(|i| i.tool == Tool::Ty)));
        let codes: HashSet<_> = INSPECTIONS.iter().map(|i| i.code).collect();
        assert_eq!(codes.len(), INSPECTIONS.len());
    }

    #[test]
    fn configurations() {
        let ruff = |t: &str| configures(t, "ruff");
        assert!(ruff("[project]\nname = 'x'\n[tool.ruff]\nline-length = 100\n"));
        assert!(ruff("[tool.ruff.lint]\r\nselect = []\r\n") && ruff("[ tool . \"ruff\" ] # x\n") && ruff("[[tool.ruff.x]]"));
        assert!(ruff("[tool]\nruff = {line-length = 9}\n") && ruff("[tool]\nruff.line-length = 9\n") && ruff("tool.ruff.line-length = 9"));
        assert!(!ruff("[tool.ruffian]\n[tool.black]\nruff = 1\n") && !ruff("# [tool.ruff]\n") && !ruff("[tool]\nx = 1\n[y]\nruff = 1\n") && !ruff(""));
        assert!(!ruff("[tool.poetry.dependencies]\nruff = '*'\n") && !ruff("[project]\ndependencies = ['ruff']\n"));

        let root = std::env::temp_dir().join(format!("litebrisk-rules-{}", std::process::id()));
        let inner = root.join("app").join("тест");
        std::fs::create_dir_all(&inner).unwrap();
        assert!(!has_config(&inner, "ruff"));
        std::fs::write(root.join("app").join(".ruff.toml"), "").unwrap();
        assert!(is_configured(&inner, "ruff") && has_config(&root.join("app"), "ruff") && !has_config(&root, "ruff"));
        assert_eq!(configured_below(&[Diagnostic { file: inner.join("a.py"), ..found("E711", Severity::Warning) }, Diagnostic { file: inner.join("b.py"), ..found("F401", Severity::Warning) }]), [inner.join("a.py")].into());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn options_of_ty() {
        assert_eq!((version("ty 1.5.0 (0942e1bcb 2026-12-17)\n"), version("ty 0.0.105"), version("ty 1.6.0-beta.1")), (Some([1, 5, 0]), Some([0, 0, 105]), Some([1, 6, 0])));
        assert_eq!((version(""), version("ty"), version("ty dev")), (None, None, None));
        let o = TyOptions { ours: true, warn: vec!["disjoint-cast"], infer_returns: true };
        assert_eq!(o.args(), ["--warn", "disjoint-cast", "--config", "analysis.return-type-inference='always'"]);
        assert!(TyOptions::default().args().is_empty());

        let root = std::env::temp_dir().join(format!("litebrisk-ty-options-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("ty.toml"), "").unwrap();
        assert_eq!(TyOptions::of(Path::new("no-such-ty"), &root, &Profile::default()), TyOptions::default());
        std::fs::remove_file(root.join("ty.toml")).unwrap();
        // The user's own configuration of this machine would count too.
        if !is_configured(&root, "ty") {
            let off = Profile([("disjoint-cast".to_string(), None)].into());
            let o = TyOptions::of(Path::new("no-such-ty"), &root, &off);
            assert!(o.ours && !o.infer_returns && o.warn.contains(&"missing-union-attribute") && !o.warn.contains(&"disjoint-cast"));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rules_of_a_version() {
        let json = r#"[{"code": "E711", "preview": false, "status": {"Stable": {"since": "1"}}}, {"code": "E999", "preview": false, "status": {"Removed": {}}}, {"code": "E111", "preview": true}, {"code": "F401"}, {"code": null, "name": "new-rule", "preview": false}]"#;
        assert_eq!(selectable(json).unwrap(), ["E711".to_string(), "F401".into()].into());
        assert!(selectable("error").is_err());
    }
}
