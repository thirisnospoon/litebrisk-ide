//! Profile (cProfile): the run goes through `python -m cProfile -o F`, then
//! a small pstats dump gives a row per function (calls, own time, total time).

use crate::{split_args, Command, RunConfig};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// `~` for built-ins (not openable).
    pub file: String,
    /// 1-based; 0 for built-ins.
    pub line: usize,
    pub func: String,
    pub calls: u64,
    /// Primitive (non-recursive) calls: shown as `calls/primitive` when they differ.
    pub primitive: u64,
    /// Seconds.
    pub own: f64,
    pub total: f64,
}

impl Row {
    /// `func (file:line)` as the Name column shows it.
    pub fn name(&self, root: &Path) -> String {
        if self.file == "~" {
            return self.func.clone();
        }
        let p = Path::new(&self.file);
        let shown = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
        format!("{} ({shown}:{})", self.func, self.line)
    }

    pub fn source(&self) -> Option<(PathBuf, usize)> {
        let p = PathBuf::from(&self.file);
        (self.file != "~" && p.is_file()).then_some((p, self.line))
    }
}

/// A dump of the stats.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    pub rows: Vec<Row>,
    /// Seconds.
    pub total: f64,
    /// (caller, called, how many times): places in `rows`.
    pub calls: Vec<(usize, usize, u64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Calls,
    Own,
    Total,
}

/// Sort rows; numbers descend first, names ascend first (`desc` flips either).
pub fn sort(rows: &mut [Row], by: SortBy, desc: bool, root: &Path) {
    rows.sort_by(|a, b| {
        let o = match by {
            SortBy::Name => a.name(root).to_lowercase().cmp(&b.name(root).to_lowercase()),
            SortBy::Calls => a.calls.cmp(&b.calls),
            SortBy::Own => a.own.total_cmp(&b.own),
            SortBy::Total => a.total.total_cmp(&b.total),
        };
        if desc {
            o.reverse()
        } else {
            o
        }
    });
}

/// What a function took, to show at its definition.
#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub func: String,
    /// 1-based, as Python counts it: the first decorator's line, or the `def`.
    pub line: usize,
    /// "1.2 s · 38%": with what it called, and the share of the whole run.
    pub text: String,
    /// What the function took itself: "340 ms".
    pub own: String,
    pub calls: u64,
}

/// Functions with less than this share of the run get no hint.
const HINT_SHARE: f64 = 0.01;

/// The functions worth a hint, by file. Lambdas, comprehensions and module bodies have no
/// definition to show it at.
pub fn hints(rows: &[Row], total: f64) -> HashMap<String, Vec<Hint>> {
    let mut out: HashMap<String, Vec<Hint>> = HashMap::new();
    for r in rows {
        let share = if total > 0. { (r.total / total).min(1.) } else { 0. };
        if share < HINT_SHARE || r.file == "~" || r.func.starts_with('<') {
            continue;
        }
        let text = format!("{} · {:.0}%", short_time(r.total), share * 100.);
        out.entry(r.file.clone()).or_default().push(Hint { func: r.func.clone(), line: r.line, text, own: short_time(r.own), calls: r.calls });
    }
    out
}

/// "12 s", "1.2 s", "340 ms", "0.4 ms".
fn short_time(seconds: f64) -> String {
    let ms = seconds * 1000.;
    // From 999.5 on, whole milliseconds would read "1000 ms".
    if ms >= 9950. {
        format!("{seconds:.0} s")
    } else if ms >= 999.5 {
        format!("{seconds:.1} s")
    } else if ms >= 9.95 {
        format!("{ms:.0} ms")
    } else {
        format!("{ms:.1} ms")
    }
}

/// The 0-based line of the `def` of `hint` in the text it was measured on: its own line, or
/// one below its decorators. None when the text there is another.
pub fn def_line(hint: &Hint, lines: usize, line: impl Fn(usize) -> String) -> Option<usize> {
    let first = hint.line.checked_sub(1)?;
    (first..lines.min(first + 50)).find(|&l| {
        let text = line(l);
        let text = text.trim_start();
        let def = text.strip_prefix("async").map_or(text, str::trim_start).strip_prefix("def ");
        def.and_then(|t| t.trim_start().strip_prefix(hint.func.as_str())).is_some_and(|t| t.trim_start().starts_with(['(', '[']))
    })
}

pub fn stats_file(root: &Path) -> PathBuf {
    project::state_file(root, "profile.pstats")
}

/// `python [opts] -m cProfile -o F <the rest>` (scripts, `-m module` and pytest).
pub fn wrap(cmd: &mut Command, cfg: &RunConfig, stats: &Path) {
    let at = split_args(&cfg.interpreter_options).len().min(cmd.args.len());
    let extra = ["-m".to_string(), "cProfile".into(), "-o".into(), stats.display().to_string()];
    cmd.args.splice(at..at, extra);
}

/// The pstats dump: `python -c DUMP <stats> <out.json>`; `-` prints it. (`/dev/stdout` is not
/// a way to ask for that: in WSL it is a pipe of root's, which cannot be opened again.)
pub const DUMP: &str = "import json, pstats, sys\n\
s = pstats.Stats(sys.argv[1])\n\
rows = [[f, l, n, nc, cc, tt, ct] for (f, l, n), (cc, nc, tt, ct, _) in s.stats.items()]\n\
at = {k: i for i, k in enumerate(s.stats)}\n\
calls = [[at[c], at[k], n[0]] for k, v in s.stats.items() for c, n in v[4].items() if c in at]\n\
json.dump({'total': s.total_tt, 'rows': rows, 'calls': calls}, sys.stdout if sys.argv[2] == '-' else open(sys.argv[2], 'w', encoding='utf-8'))\n";

/// The stats file of a run on an SSH interpreter, on the host.
pub fn remote_stats_file(remote_root: &str) -> String {
    crate::ssh::report_file(remote_root, "profile.pstats")
}

/// The shell script that prints the dump of a run's stats on the host, then removes them.
pub fn remote_dump_script(python: &str, stats: &str) -> String {
    use crate::ssh::quote;
    format!("{} -c {} {s} - && rm -f {s}", quote(python), quote(DUMP), s = quote(stats))
}

/// [`parse`] for a dump made on the host: functions in the project folder there point at the
/// project's files.
pub fn parse_remote(json: &str, root: &Path, remote_root: &str) -> Result<Profile, String> {
    let mut p = parse(json)?;
    for r in &mut p.rows {
        if let Some(p) = crate::ssh::remote_to_local(root, remote_root, &r.file) {
            r.file = p.display().to_string();
        }
    }
    Ok(p)
}

pub fn parse(json: &str) -> Result<Profile, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Bad profile dump: {e}"))?;
    let list = |key: &str| v[key].as_array().map(Vec::as_slice).unwrap_or_default();
    let row = |r: &serde_json::Value| {
        Some(Row {
            file: r[0].as_str()?.to_string(),
            line: r[1].as_u64()? as usize,
            func: r[2].as_str()?.to_string(),
            calls: r[3].as_u64()?,
            primitive: r[4].as_u64()?,
            own: r[5].as_f64()?,
            total: r[6].as_f64()?,
        })
    };
    // The calls name rows by their places: a row that is not one spoils all of them.
    let rows: Vec<Row> = list("rows").iter().map(row).collect::<Option<_>>().ok_or("Bad profile dump")?;
    let place = |v: &serde_json::Value| v.as_u64().map(|n| n as usize).filter(|&n| n < rows.len());
    let calls = list("calls").iter().filter_map(|c| Some((place(&c[0])?, place(&c[1])?, c[2].as_u64()?))).collect();
    Ok(Profile { calls, total: v["total"].as_f64().unwrap_or(0.0), rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_sort() {
        let json = r#"{"total": 0.5, "rows": [
            ["/p/app.py", 3, "slow", 1, 1, 0.4, 0.45],
            ["~", 0, "<built-in method builtins.len>", 1000, 1000, 0.01, 0.01],
            ["/p/app.py", 10, "fib", 177, 1, 0.04, 0.04]
        ], "calls": [[0, 2, 1], [2, 2, 176], [9, 0, 1]]}"#;
        let Profile { mut rows, total, calls } = parse(json).unwrap();
        assert_eq!(calls, [(0, 2, 1), (2, 2, 176)]);
        assert!(parse("[]").unwrap().rows.is_empty() && parse("{").is_err() && parse(r#"{"rows": [[1]]}"#).is_err());
        assert_eq!((rows.len(), total), (3, 0.5));
        let root = Path::new("/p");
        sort(&mut rows, SortBy::Own, true, root);
        assert_eq!(rows[0].func, "slow");
        assert_eq!(rows[0].name(root), "slow (app.py:3)");
        sort(&mut rows, SortBy::Calls, true, root);
        assert_eq!(rows[0].calls, 1000);
        assert_eq!(rows[0].name(root), "<built-in method builtins.len>");
        sort(&mut rows, SortBy::Name, false, root);
        assert_eq!(rows[0].func, "<built-in method builtins.len>");
        assert!(rows[0].source().is_none());
    }

    #[test]
    fn hints_for_the_functions_that_count() {
        let row = |file: &str, line, func: &str, total| Row { file: file.into(), line, func: func.into(), calls: 1, primitive: 1, own: 0., total };
        let rows = [
            row("a.py", 3, "slow", 1.234),
            row("a.py", 1, "<module>", 3.2),
            row("a.py", 9, "<lambda>", 1.),
            row("a.py", 20, "quick", 0.001),
            row("b.py", 7, "fib", 3.3),
            row("~", 0, "<built-in method time.sleep>", 3.),
        ];
        let h = hints(&rows, 3.25);
        assert_eq!(h.len(), 2);
        assert_eq!(h["a.py"], [Hint { func: "slow".into(), line: 3, text: "1.2 s · 38%".into(), own: "0.0 ms".into(), calls: 1 }]);
        // Never above the whole.
        assert_eq!(h["b.py"][0].text, "3.3 s · 100%");
        assert!(hints(&rows, 0.).is_empty());
        let times: Vec<String> = [0.0004, 0.0123, 0.9996, 9.96, 75.4].into_iter().map(short_time).collect();
        assert_eq!(times, ["0.4 ms", "12 ms", "1.0 s", "10 s", "75 s"]);
    }

    #[test]
    fn a_hint_stands_at_its_def() {
        let src: Vec<&str> = "@cache\n@route(\n    '/x',\n)\nasync  def load(x):\n    pass\ndef load_all():\n    pass\ndef gen[T](x: T): ...".lines().collect();
        let at = |func: &str, line| def_line(&Hint { func: func.into(), line, text: String::new(), own: String::new(), calls: 1 }, src.len(), |l| src[l].to_string());
        assert_eq!(at("load", 1), Some(4));
        assert_eq!(at("load_all", 7), Some(6));
        assert_eq!(at("gen", 9), Some(8));
        // The file is another one by now, or shorter.
        assert_eq!(at("load", 6), None);
        assert_eq!(at("load", 90), None);
        assert_eq!(at("load", 0), None);
    }

    #[test]
    fn remote_rows_point_at_the_project() {
        let json = r#"{"total": 0.1, "rows": [
            ["/home/u/litebrisk-projects/app/pkg/m.py", 3, "f", 1, 1, 0.1, 0.1],
            ["/usr/lib/python3.12/json/__init__.py", 1, "<module>", 1, 1, 0.0, 0.0]
        ]}"#;
        let root = std::env::temp_dir().join("app");
        let rows = parse_remote(json, &root, "/home/u/litebrisk-projects/app").unwrap().rows;
        assert_eq!(rows[0].file, root.join("pkg").join("m.py").display().to_string());
        assert_eq!(rows[1].file, "/usr/lib/python3.12/json/__init__.py");
        assert_eq!(rows[0].name(&root), "f (pkg/m.py:3)");
    }
}
