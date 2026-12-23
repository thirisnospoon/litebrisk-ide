//! Code tours: walks through the code of a project, a step per place, in the format of the
//! CodeTour extension (`.tours/*.tour`, JSON). What a tour has that is not known here is kept
//! when it is changed. The files are the project's, so nothing in them is trusted: a step's
//! path stays inside the project, and commands are text to be shown.

use regex::RegexBuilder;
use serde_json::{json, Map, Value};
use std::path::{Component, Path, PathBuf};

pub const FOLDER: &str = ".tours";
const EXTENSION: &str = "tour";
/// A project with more, or with bigger files, is not read further.
const MAX_TOURS: usize = 300;
const MAX_BYTES: u64 = 4 << 20;
/// Bytes a compiled `pattern` may take.
const MAX_PATTERN: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Tour {
    pub path: PathBuf,
    pub title: String,
    pub description: String,
    pub steps: Vec<Step>,
    /// `CT1` when the steps are marked in the code with `CT1.1`, `CT1.2`, …
    marker: String,
    /// The title of the tour that comes after it.
    pub next: Option<String>,
    raw: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub title: String,
    /// Markdown.
    pub text: String,
    /// Relative, with `/`. None for a step without a place, or one that is not in the project.
    pub file: Option<String>,
    /// 0-based.
    pub line: Option<usize>,
    pattern: Option<String>,
    /// Commands of the editor the tour was made in: shown, never run.
    pub commands: Vec<String>,
    raw: Map<String, Value>,
}

/// Where a step is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Line(usize),
    /// Its line is not there any more; the nearest one there is.
    Lost(usize),
}

impl Place {
    pub fn line(self) -> usize {
        match self {
            Place::Line(l) | Place::Lost(l) => l,
        }
    }
}

fn text(v: &Map<String, Value>, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// `path` as one inside the project, or None.
pub fn inside(path: &str) -> Option<String> {
    let p = path.replace('\\', "/");
    let p = p.trim_start_matches("./");
    // A drive or a stream of a file (`a:b`) is no path in a project.
    let ok = !p.is_empty() && !p.contains(':') && Path::new(p).components().all(|c| matches!(c, Component::Normal(_)));
    ok.then(|| p.to_string())
}

impl Step {
    fn of(v: &Value) -> Option<Step> {
        let raw = v.as_object()?.clone();
        let line = raw.get("line").and_then(Value::as_u64).or_else(|| raw.get("selection")?.get("start")?.get("line")?.as_u64());
        let named = Some(text(&raw, "title")).filter(|t| !t.is_empty()).unwrap_or_else(|| text(&raw, "markerTitle"));
        Some(Step {
            title: named,
            text: text(&raw, "description"),
            file: raw.get("file").and_then(Value::as_str).and_then(inside),
            line: line.map(|l| l.saturating_sub(1) as usize),
            pattern: raw.get("pattern").and_then(Value::as_str).map(str::to_string),
            commands: raw.get("commands").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
            raw,
        })
    }

    /// A new step at the 0-based `line` of a file with `code`. Its line is known by a pattern
    /// too when no other line is like it.
    pub fn new(file: String, line: usize, code: &str, words: String) -> Step {
        let mut s = Step { text: words, ..Step::default() };
        s.move_to(file, line, code);
        s
    }

    pub fn move_to(&mut self, file: String, line: usize, code: &str) {
        let here = code.lines().nth(line).unwrap_or_default().trim();
        let alone = here.chars().any(char::is_alphanumeric) && code.lines().filter(|l| l.trim() == here).count() == 1;
        self.pattern = alone.then(|| format!("^[^\\S\\n]*{}", regex::escape(here)));
        (self.file, self.line) = (Some(file), Some(line));
        for k in ["selection", "directory", "uri"] {
            self.raw.remove(k);
        }
    }

    /// What it is called: its title, a heading or the first words of the text.
    pub fn name(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }
        let first = self.text.lines().map(|l| l.trim().trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or_default();
        let plain: String = first.chars().filter(|c| !matches!(c, '*' | '`')).collect();
        match plain.char_indices().nth(80) {
            Some((i, _)) => format!("{}…", &plain[..i]),
            None => plain,
        }
    }

    /// An address the step names in place of a file.
    pub fn uri(&self) -> Option<&str> {
        self.raw.get("uri").and_then(Value::as_str)
    }

    fn json(&self) -> Value {
        let mut v = self.raw.clone();
        let mut set = |k: &str, x: Option<Value>| match x {
            Some(x) => {
                v.insert(k.into(), x);
            }
            None => {
                v.remove(k);
            }
        };
        if !self.raw.contains_key("markerTitle") || !self.title.is_empty() && self.raw.contains_key("title") {
            set("title", Some(self.title.clone()).filter(|t| !t.is_empty()).map(Value::from));
        }
        set("description", Some(self.text.clone().into()));
        // A path that leads out of the project is not opened, but it is not thrown away either.
        if let Some(f) = &self.file {
            set("file", Some(f.clone().into()));
        }
        if let Some(l) = self.line.filter(|_| !self.raw.contains_key("selection")) {
            set("line", Some((l + 1).into()));
        }
        set("pattern", self.pattern.clone().map(Value::from));
        Value::Object(v)
    }
}

impl Tour {
    /// A tour without steps, in a file of its own named after the title.
    pub fn new(root: &Path, title: &str) -> Tour {
        let words: Vec<String> = title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
        let name: String = words.join("-").chars().take(60).collect();
        let name = if name.is_empty() { "tour".to_string() } else { name };
        let folder = root.join(FOLDER);
        let path = (1..).map(|n| folder.join(if n == 1 { format!("{name}.{EXTENSION}") } else { format!("{name}-{n}.{EXTENSION}") })).find(|p| !p.exists());
        let mut raw = Map::new();
        raw.insert("$schema".into(), "https://aka.ms/codetour-schema".into());
        Tour { path: path.unwrap_or(folder), title: title.into(), description: String::new(), steps: Vec::new(), marker: String::new(), next: None, raw }
    }

    pub fn parse(path: &Path, source: &str) -> Result<Tour, String> {
        let v: Value = serde_json::from_str(source.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
        let raw = v.as_object().cloned().ok_or("not an object")?;
        let steps = raw.get("steps").and_then(Value::as_array).ok_or("no steps")?.iter().filter_map(Step::of).collect();
        let named = Some(text(&raw, "title")).filter(|t| !t.trim().is_empty());
        let title = named.unwrap_or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        Ok(Tour {
            path: path.into(),
            title,
            description: text(&raw, "description"),
            steps,
            marker: text(&raw, "stepMarker"),
            next: raw.get("nextTour").and_then(Value::as_str).map(str::to_string),
            raw,
        })
    }

    pub fn source(&self) -> String {
        let mut v = self.raw.clone();
        v.insert("title".into(), self.title.clone().into());
        v.insert("steps".into(), Value::Array(self.steps.iter().map(Step::json).collect()));
        let mut s = serde_json::to_string_pretty(&json!(v)).unwrap_or_default();
        s.push('\n');
        s
    }

    pub fn save(&self) -> std::io::Result<()> {
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        // Whole or not at all: the file is the project's, and may be all there is of the tour.
        let part = self.path.with_extension("tour.part");
        std::fs::write(&part, self.source())?;
        std::fs::rename(&part, &self.path)
    }

    /// Where step `i` is in `code`, the text of its file: by its pattern, then a marker in a
    /// comment, then the number it was written with.
    pub fn place(&self, i: usize, code: &str) -> Place {
        let Some(s) = self.steps.get(i) else { return Place::Lost(0) };
        let lines = code.lines().count().max(1);
        let pattern = s.pattern.as_deref().and_then(|p| RegexBuilder::new(p).multi_line(true).size_limit(MAX_PATTERN).build().ok());
        if let Some(re) = &pattern {
            let near = s.line.unwrap_or(0);
            let mut line = 0;
            let mut at = 0;
            // Several places match: the one nearest to where it was.
            let found = re.find_iter(code).map(|m| {
                line += code[at..m.start()].matches('\n').count();
                at = m.start();
                line
            });
            if let Some(l) = found.min_by_key(|l| l.abs_diff(near)) {
                return Place::Line(l);
            }
        }
        if !self.marker.is_empty() {
            let mark = format!("{}.{}", self.marker, i + 1);
            let is = |l: &str| l.match_indices(&mark).any(|(at, m)| !l[at + m.len()..].starts_with(|c: char| c.is_ascii_digit()));
            if let Some(l) = code.lines().position(is) {
                return Place::Line(l);
            }
        }
        match s.line {
            // Something said how to find it, and it is not there.
            Some(l) if pattern.is_some() || l >= lines => Place::Lost(l.min(lines - 1)),
            Some(l) => Place::Line(l),
            None if pattern.is_some() => Place::Lost(0),
            None => Place::Line(0),
        }
    }
}

/// The project's tours by title, and the files that are none with what is wrong. Blocks.
pub fn load(root: &Path) -> (Vec<Tour>, Vec<(PathBuf, String)>) {
    let mut files = Vec::new();
    let mut folders = vec![root.join(FOLDER)];
    while let Some(d) = folders.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            // A link could lead anywhere, or round in a circle.
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() && folders.len() < MAX_TOURS {
                folders.push(e.path());
            } else if kind.is_file() && is_tour(&e.path()) && files.len() < MAX_TOURS {
                files.push(e.path());
            }
        }
    }
    files.sort();
    let (mut tours, mut broken) = (Vec::new(), Vec::new());
    for p in files {
        let big = std::fs::metadata(&p).is_ok_and(|m| m.len() > MAX_BYTES);
        let read = if big { Err("too big".to_string()) } else { std::fs::read_to_string(&p).map_err(|e| e.to_string()) };
        match read.and_then(|t| Tour::parse(&p, &t)) {
            Ok(t) => tours.push(t),
            Err(e) => broken.push((p, e)),
        }
    }
    tours.sort_by_key(|t| t.title.to_lowercase());
    (tours, broken)
}

pub fn is_tour(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// Whether the project may have tours: one look, for the start.
pub fn has_folder(root: &Path) -> bool {
    root.join(FOLDER).is_dir()
}

/// The text of a step for the Markdown view: a link to a step (`[#2]`) becomes one to `step:2`,
/// a line of the shell (`>> pip install x`) code.
pub fn markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\r', '\n']);
        if bare.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        match bare.strip_prefix(">>").filter(|_| !fenced) {
            Some(cmd) => out.push_str(&format!("```sh\n{}\n```\n", cmd.trim())),
            None if fenced => out.push_str(line),
            None => step_links(line, &mut out),
        }
    }
    out
}

fn step_links(line: &str, out: &mut String) {
    let mut rest = line;
    while let Some(at) = rest.find("[#") {
        let (head, tail) = rest.split_at(at);
        out.push_str(head);
        let digits = tail[2..].bytes().take_while(u8::is_ascii_digit).count();
        let after = &tail[2 + digits..];
        if digits > 0 && after.starts_with(']') && !after.starts_with("](") {
            let n = &tail[2..2 + digits];
            out.push_str(&format!("[#{n}](step:{n})"));
            rest = &after[1..];
        } else {
            out.push_str("[#");
            rest = &tail[2..];
        }
    }
    out.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOUR: &str = r####"{
  "$schema": "https://aka.ms/codetour-schema", "title": "How a request goes", "ref": "main", "stepMarker": "CT",
  "steps": [
    { "title": "Start", "description": "Hello" },
    { "file": "app/main.py", "line": 4, "description": "### The *door*\nmore", "pattern": "^def handle", "commands": ["workbench.action.terminal.new"], "view": "explorer" },
    { "file": "app/main.py", "line": 2, "description": "By marker" },
    { "file": "../../secret.txt", "line": 1, "description": "Out" },
    { "file": "a.py", "selection": { "start": { "line": 7, "character": 1 }, "end": { "line": 9, "character": 1 } }, "description": "" }
  ] }"####;

    fn tour() -> Tour {
        Tour::parse(Path::new("x.tour"), TOUR).unwrap()
    }

    #[test]
    fn reads_the_format() {
        let t = tour();
        assert_eq!((t.title.as_str(), t.steps.len()), ("How a request goes", 5));
        assert_eq!(t.steps[1].name(), "The door");
        assert_eq!((t.steps[1].file.as_deref(), t.steps[1].line), (Some("app/main.py"), Some(3)));
        assert_eq!(t.steps[1].commands.len(), 1);
        assert_eq!(t.steps[3].file, None);
        assert_eq!(t.steps[4].line, Some(6));
        for bad in ["", "[]", "{}", "{\"steps\": 3}", "{\"steps\": [", "nonsense"] {
            assert!(Tour::parse(Path::new("x.tour"), bad).is_err(), "{bad}");
        }
        assert_eq!(Tour::parse(Path::new("a/my.tour"), "\u{feff}{\"steps\": [1, null]}").unwrap().title, "my");
    }

    #[test]
    fn keeps_what_it_does_not_know() {
        let mut t = tour();
        t.steps[1].text = "Привіт".into();
        let again = Tour::parse(Path::new("x.tour"), &t.source()).unwrap();
        let v: Value = serde_json::from_str(&t.source()).unwrap();
        assert_eq!((v["ref"].as_str(), v["steps"][1]["view"].as_str()), (Some("main"), Some("explorer")));
        assert_eq!(v["steps"][1]["description"], "Привіт");
        assert_eq!(v["steps"][3]["file"], "../../secret.txt");
        assert_eq!(v["steps"][4]["selection"]["start"]["line"], 7);
        assert_eq!(again.source(), t.source());
    }

    #[test]
    fn finds_steps_again() {
        let t = tour();
        assert_eq!(t.place(1, "x\n\n\n\n\ndef handle():\n"), Place::Line(5));
        // The nearest of two.
        assert_eq!(t.place(1, "def handle_a():\n\ndef handle():\n\n\n\n"), Place::Line(2));
        assert_eq!(t.place(1, "x\ny\n"), Place::Lost(1));
        assert_eq!(t.place(2, "a\nb\nc\n# CT.30\r\n# CT.3 here\r\n"), Place::Line(4));
        assert_eq!(t.place(2, "a\nb\n"), Place::Line(1));
        assert_eq!(t.place(2, ""), Place::Lost(0));
        assert_eq!(t.place(0, "a"), Place::Line(0));
        assert_eq!(t.place(99, "a"), Place::Lost(0));
    }

    #[test]
    fn a_new_step_knows_its_line() {
        let code = "def a(x):\n    return x[0]\n\ndef b(x):\n    pass\n    pass\n";
        let mut t = Tour::new(Path::new("nowhere"), "Огляд: the parts!");
        assert!(t.path.ends_with("огляд-the-parts.tour"));
        t.steps.push(Step::new("a.py".into(), 1, code, "Hi".into()));
        t.steps.push(Step::new("a.py".into(), 4, code, "Two like it".into()));
        assert_eq!(t.place(0, &format!("\n\n{code}")), Place::Line(3));
        assert_eq!(t.steps[1].pattern, None);
        assert_eq!(Tour::parse(&t.path, &t.source()).unwrap().place(0, code), Place::Line(1));
    }

    #[test]
    fn a_bad_pattern_does_no_harm() {
        let t = |p: &str| Tour::parse(Path::new("x"), &json!({ "steps": [{ "file": "a", "line": 2, "pattern": p }] }).to_string()).unwrap();
        assert_eq!(t("(").place(0, "a\nb\n"), Place::Line(1));
        assert_eq!(t("(a{1000}){1000}").place(0, "a\nb\n"), Place::Line(1));
        // It matches everywhere, also nothing.
        assert_eq!(t("").place(0, "a\nb\nc\n"), Place::Line(1));
    }

    #[test]
    fn texts() {
        assert_eq!(markdown("See [#2] and [#2](x) and [#a].\r\n>> pip install x\n"), "See [#2](step:2) and [#2](x) and [#a].\r\n```sh\npip install x\n```\n");
        assert_eq!(markdown("```\n>> a [#1]\n```\n"), "```\n>> a [#1]\n```\n");
    }

    #[test]
    fn a_folder_of_tours() {
        let d = std::env::temp_dir().join(format!("litebrisk-tours-{}", std::process::id()));
        std::fs::create_dir_all(d.join(FOLDER).join("sub")).unwrap();
        std::fs::write(d.join(FOLDER).join("b.tour"), "{\"title\":\"Б\",\"steps\":[]}").unwrap();
        std::fs::write(d.join(FOLDER).join("sub/a.tour"), "{\"title\":\"A\",\"steps\":[]}").unwrap();
        std::fs::write(d.join(FOLDER).join("bad.tour"), "{").unwrap();
        std::fs::write(d.join(FOLDER).join("note.md"), "x").unwrap();
        let (t, bad) = load(&d);
        assert_eq!((t.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), bad.len()), (vec!["A", "Б"], 1));
        let new = Tour::new(&d, "b");
        assert!(new.path.ends_with("b-2.tour"));
        new.save().unwrap();
        assert_eq!(load(&d).0.len(), 3);
        let _ = std::fs::remove_dir_all(&d);
    }
}
