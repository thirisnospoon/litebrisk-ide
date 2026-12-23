//! The code that reads a data file dropped into a Python file: with the libraries the project
//! has, else with the standard library.

use crate::signature::{imports, Edit};
use std::path::Path;
use tree_sitter::Tree;

/// A kind of file there is code for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Csv,
    Tsv,
    Json,
    JsonLines,
    Excel,
    Parquet,
    Sqlite,
    Image,
    Text,
}

/// The code for one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reader {
    /// The package that reads it; `None`: Python itself.
    pub library: Option<&'static str>,
    import: Import,
    /// `{m}` is the module as the file calls it, `{path}` the file's literal, `{v}` the name.
    code: &'static str,
    name: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Import {
    /// `import module as alias` (the alias can be the module itself).
    Module(&'static str, &'static str),
    From(&'static str, &'static str),
}

impl Kind {
    pub fn of(path: &Path) -> Option<Kind> {
        Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "csv" => Kind::Csv,
            "tsv" => Kind::Tsv,
            "json" | "geojson" => Kind::Json,
            "jsonl" | "ndjson" => Kind::JsonLines,
            "xlsx" | "xls" | "xlsm" => Kind::Excel,
            "parquet" => Kind::Parquet,
            "sqlite" | "sqlite3" | "db" | "db3" => Kind::Sqlite,
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff" => Kind::Image,
            "txt" | "md" | "log" | "rst" => Kind::Text,
            _ => return None,
        })
    }

    /// The packages that read it, the preferred one first; what the file imports already wins.
    fn libraries(self) -> &'static [(&'static str, Import, &'static str, &'static str)] {
        use Import::{From, Module};
        const PD: Import = Module("pandas", "pd");
        const PL: Import = Module("polars", "pl");
        match self {
            Kind::Csv => &[("pandas", PD, "{v} = {m}.read_csv({path})", "df"), ("polars", PL, "{v} = {m}.read_csv({path})", "df")],
            Kind::Tsv => &[("pandas", PD, "{v} = {m}.read_csv({path}, sep=\"\\t\")", "df"), ("polars", PL, "{v} = {m}.read_csv({path}, separator=\"\\t\")", "df")],
            Kind::JsonLines => &[("pandas", PD, "{v} = {m}.read_json({path}, lines=True)", "df"), ("polars", PL, "{v} = {m}.read_ndjson({path})", "df")],
            Kind::Excel => &[
                ("pandas", PD, "{v} = {m}.read_excel({path})", "df"),
                ("polars", PL, "{v} = {m}.read_excel({path})", "df"),
                ("openpyxl", From("openpyxl", "load_workbook"), "{v} = load_workbook({path}, read_only=True)", "workbook"),
            ],
            Kind::Parquet => &[
                ("pandas", PD, "{v} = {m}.read_parquet({path})", "df"),
                ("polars", PL, "{v} = {m}.read_parquet({path})", "df"),
                ("pyarrow", Module("pyarrow.parquet", "pq"), "{v} = {m}.read_table({path})", "table"),
            ],
            Kind::Image => &[("pillow", From("PIL", "Image"), "{v} = Image.open({path})", "image"), ("opencv-python", Module("cv2", "cv2"), "{v} = {m}.imread({path})", "image")],
            Kind::Json | Kind::Sqlite | Kind::Text => &[],
        }
    }

    fn standard(self) -> Option<(Import, &'static str, &'static str)> {
        use Import::{From, Module};
        const READ_ROWS: &str = "with open({path}, newline=\"\", encoding=\"utf-8\") as f:\n    {v} = list(csv.DictReader(f))";
        Some(match self {
            Kind::Csv => (Module("csv", "csv"), READ_ROWS, "rows"),
            Kind::Tsv => (Module("csv", "csv"), "with open({path}, newline=\"\", encoding=\"utf-8\") as f:\n    {v} = list({m}.DictReader(f, delimiter=\"\\t\"))", "rows"),
            Kind::Json => (Module("json", "json"), "with open({path}, encoding=\"utf-8\") as f:\n    {v} = {m}.load(f)", "data"),
            Kind::JsonLines => (Module("json", "json"), "with open({path}, encoding=\"utf-8\") as f:\n    {v} = [{m}.loads(line) for line in f if line.strip()]", "rows"),
            Kind::Sqlite => (Module("sqlite3", "sqlite3"), "{v} = {m}.connect({path})", "connection"),
            Kind::Image => (From("pathlib", "Path"), "{v} = Path({path}).read_bytes()", "image"),
            Kind::Text => (From("pathlib", "Path"), "{v} = Path({path}).read_text(encoding=\"utf-8\")", "text"),
            Kind::Excel | Kind::Parquet => return None,
        })
    }

    /// The code for this kind of file in a project with the packages `installed` says yes to.
    /// `None`: Python cannot read it by itself and none of the packages is there.
    pub fn reader(self, tree: &Tree, text: &str, installed: &dyn Fn(&str) -> bool) -> Option<Reader> {
        let have = imports(tree, text);
        let imported = |i: &Import| {
            let module = match i {
                Import::Module(m, _) | Import::From(m, _) => *m,
            };
            have.iter().any(|h| h.from.as_deref() == Some(module) || h.names.iter().any(|(_, what)| h.from.is_none() && what == module))
        };
        let libs = self.libraries();
        let found = libs.iter().find(|l| imported(&l.1)).or_else(|| libs.iter().find(|l| installed(l.0)));
        if let Some((library, import, code, name)) = found {
            return Some(Reader { library: Some(library), import: import.clone(), code, name });
        }
        let (import, code, name) = self.standard()?;
        Some(Reader { library: None, import, code, name })
    }

    /// The packages one of which it needs, when Python cannot read it by itself.
    pub fn needs(self) -> String {
        self.libraries().iter().map(|l| l.0).collect::<Vec<_>>().join(", ")
    }
}

/// `path` as a Python string.
fn literal(path: &str) -> String {
    format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The edits that read `path` (as it should stand in the code) at byte `at`, and its import
/// placed by `place`. They are in order and do not overlap.
pub fn insertion(tree: &Tree, text: &str, at: usize, path: &str, reader: &Reader, place: &dyn Fn(&str) -> Edit) -> Vec<Edit> {
    let have = imports(tree, text);
    let (module, import) = match &reader.import {
        Import::Module(m, alias) => {
            let bound = have.iter().filter(|i| i.from.is_none()).flat_map(|i| &i.names).find(|(bound, what)| what == m && (!m.contains('.') || bound != "pyarrow"));
            match bound {
                Some((bound, _)) => (bound.clone(), None),
                None if m == alias => (m.to_string(), Some(format!("import {m}"))),
                None => (alias.to_string(), Some(format!("import {m} as {alias}"))),
            }
        }
        Import::From(m, name) => {
            let bound = have.iter().filter(|i| i.from.as_deref() == Some(m)).flat_map(|i| &i.names).any(|(bound, what)| what == name && bound == name);
            (String::new(), (!bound).then(|| format!("from {m} import {name}")))
        }
    };
    let words: std::collections::HashSet<&str> = text.split(|c: char| !(c.is_alphanumeric() || c == '_')).collect();
    let name = (1..).map(|i| if i == 1 { reader.name.to_string() } else { format!("{}{i}", reader.name) }).find(|n| !words.contains(n.as_str())).unwrap_or_default();
    let code = reader.code.replace("{m}", &module).replace("{v}", &name).replace("{path}", &literal(path));
    let (range, indent) = place_statement(tree, text, at);
    let mut block: String = code.lines().map(|l| format!("{indent}{l}\n")).collect();
    if range.start > 0 && !text[..range.start].ends_with('\n') {
        block.insert(0, '\n');
    }
    let Some(import) = import else { return vec![(range, block)] };
    let (import_at, line) = place(&import);
    if range.start <= import_at.start {
        // Above the imports (or in an empty file) there is no name to use yet.
        let gap = if text[import_at.end..].trim().is_empty() { "" } else { "\n" };
        let block = code.lines().map(|l| format!("{l}\n")).collect::<String>();
        return vec![(import_at, format!("{}\n\n{block}{gap}", line.trim_end_matches('\n')))];
    }
    vec![(import_at, line), (range, block)]
}

/// Where a statement dropped at byte `at` goes: a blank line it replaces, or the place after the
/// statement there; and its indentation.
fn place_statement(tree: &Tree, text: &str, at: usize) -> (std::ops::Range<usize>, String) {
    let line_start = |b: usize| text[..b].rfind('\n').map_or(0, |i| i + 1);
    let line_end = |b: usize| text[b..].find('\n').map_or(text.len(), |i| b + i + 1);
    let indent_at = |b: usize| {
        let l = &text[line_start(b)..];
        l[..l.len() - l.trim_start_matches([' ', '\t']).len()].to_string()
    };
    let start = line_start(at);
    let line = text[start..line_end(at)].trim();
    let first = if line.is_empty() { at } else { start + indent_at(at).len() };
    // The innermost statement around the place.
    let node = tree.root_node().descendant_for_byte_range(first, first);
    let in_block = |n: &tree_sitter::Node| n.parent().is_some_and(|p| matches!(p.kind(), "module" | "block"));
    let around = std::iter::successors(node, |n| n.parent()).filter(|n| n.is_named() && n.kind() != "block").find(in_block).filter(|n| n.start_byte() <= first && first < n.end_byte());
    if let Some(n) = around {
        let inner = n.child_by_field_name("definition").unwrap_or(n);
        match inner.child_by_field_name("body").or_else(|| inner.child_by_field_name("consequence")).filter(|b| b.start_position().row > n.start_position().row) {
            // The first line of a `def`, an `if`: into its block, after the docstring.
            Some(b) if first < b.start_byte() => {
                let doc = b.named_child(0).filter(|d| d.kind() == "expression_statement" && d.named_child(0).is_some_and(|s| s.kind() == "string"));
                let to = doc.map_or_else(|| line_start(b.start_byte()), |d| line_end(d.end_byte()));
                return (to..to, indent_at(b.start_byte()));
            }
            // Between the statements of its block: a blank line, treated below.
            Some(_) => {}
            None => {
                let to = line_end(n.end_byte().max(at));
                return (to..to, indent_at(n.start_byte()));
            }
        }
    }
    if !line.is_empty() {
        let to = line_end(at);
        return (to..to, indent_at(at));
    }
    let before = text[..start].trim_end();
    let after = text[start..].trim_start();
    let own = if before.is_empty() { String::new() } else { indent_at(before.len()) };
    // Right under a line it belongs to it; after a gap, to what comes next.
    let near = text[before.len()..start].matches('\n').count() <= 1;
    let next = if after.is_empty() { String::new() } else { indent_at(text.len() - after.len()) };
    let indent = if before.ends_with(':') { format!("{own}    ") } else if near || next.len() > own.len() { own } else { next };
    let end = line_end(at);
    (start..end, indent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_full, Lang};

    /// The text after a file is dropped at `|`.
    fn drop(file: &str, text: &str, installed: &[&str]) -> String {
        let at = text.find('|').unwrap();
        let mut text = text.replacen('|', "", 1);
        let tree = parse_full(Lang::Python, &text, None).unwrap();
        let reader = Kind::of(Path::new(file)).unwrap().reader(&tree, &text, &|p| installed.contains(&p)).unwrap();
        let place = |line: &str| {
            let at = text.rfind("import ").map_or(0, |i| text[i..].find('\n').map_or(text.len(), |n| i + n + 1));
            (at..at, format!("{line}\n"))
        };
        let edits = insertion(&tree, &text, at, file, &reader, &place);
        assert!(edits.windows(2).all(|w| w[0].0.end <= w[1].0.start));
        for (r, new) in edits.into_iter().rev() {
            text.replace_range(r, &new);
        }
        assert!(!parse_full(Lang::Python, &text, None).unwrap().root_node().has_error(), "{text}");
        text
    }

    #[test]
    fn libraries() {
        assert_eq!(drop("data/a.csv", "|", &["pandas"]), "import pandas as pd\n\ndf = pd.read_csv(\"data/a.csv\")\n");
        assert_eq!(drop("a.csv", "import polars as pl\nx = 1|\n", &["pandas"]), "import polars as pl\nx = 1\ndf = pl.read_csv(\"a.csv\")\n");
        assert_eq!(drop("a.tsv", "import pandas\ndf = 1|", &[]), "import pandas\ndf = 1\ndf2 = pandas.read_csv(\"a.tsv\", sep=\"\\t\")\n");
        assert_eq!(drop("a.csv", "|", &[]), "import csv\n\nwith open(\"a.csv\", newline=\"\", encoding=\"utf-8\") as f:\n    rows = list(csv.DictReader(f))\n");
        assert_eq!(drop("A.PNG", "|", &["pillow"]), "from PIL import Image\n\nimage = Image.open(\"A.PNG\")\n");
        assert_eq!(drop("дані/п \"1\".txt", "|", &[]), "from pathlib import Path\n\ntext = Path(\"дані/п \\\"1\\\".txt\").read_text(encoding=\"utf-8\")\n");
        assert!(drop("a.json", "|", &["pandas"]).contains("data = json.load(f)"));
        assert!(drop("a.parquet", "|", &["pyarrow"]).contains("import pyarrow.parquet as pq\n\ntable = pq.read_table("));
        assert!(drop("a.db", "|", &[]).contains("connection = sqlite3.connect(\"a.db\")"));
        assert!(drop("a.jsonl", "|", &[]).contains("rows = [json.loads(line)"));
        let tree = parse_full(Lang::Python, "", None).unwrap();
        assert_eq!(Kind::Excel.reader(&tree, "", &|_| false), None);
        assert_eq!(Kind::Excel.needs(), "pandas, polars, openpyxl");
        assert_eq!(Kind::of(Path::new("ruff.toml")), None);
    }

    #[test]
    fn places() {
        let p = |t: &str| drop("a.txt", &format!("from pathlib import Path\n{t}"), &[]).replace("text = Path(\"a.txt\").read_text(encoding=\"utf-8\")", "NEW")["from pathlib import Path\n".len()..].to_string();
        assert_eq!(p("def f():\n    x = |(\n        1,\n    )\n    return x\n"), "def f():\n    x = (\n        1,\n    )\n    NEW\n    return x\n");
        assert_eq!(p("x = [\n  1,\n|\n]\ny = 2\n"), "x = [\n  1,\n\n]\nNEW\ny = 2\n");
        assert_eq!(p("def f|():\n    \"\"\"D.\"\"\"\n    return 1\n"), "def f():\n    \"\"\"D.\"\"\"\n    NEW\n    return 1\n");
        assert_eq!(p("def f():\n    a = 1\n|\n    return 1\n"), "def f():\n    a = 1\n    NEW\n    return 1\n");
        assert_eq!(p("def f():\n    a = 1\n\n|\n\nb = 1\n"), "def f():\n    a = 1\n\nNEW\n\nb = 1\n");
        assert_eq!(p("if a:\n    b\n|"), "if a:\n    b\n    NEW\n");
        assert_eq!(p("if a:\n    b  # c|\nelse:\n    d\n"), "if a:\n    b  # c\n    NEW\nelse:\n    d\n");
        // Above the imports.
        assert_eq!(drop("a.json", "|# doc\nimport os\nx = 1\n", &[]), "# doc\nimport os\nimport json\n\nwith open(\"a.json\", encoding=\"utf-8\") as f:\n    data = json.load(f)\n\nx = 1\n");
    }
}
