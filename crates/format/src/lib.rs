//! Reformat Code (`Ctrl+Alt+L`) for files that have no formatter in the project: JSON, JSONC,
//! JSON5 and JSON Lines, CSS / SCSS / Less, HTML / XML / SVG, SQL, TOML, YAML, Markdown,
//! `.env` and ini. Small formatters in the common default style; Python goes to ruff and JS / TS to Prettier or
//! TypeScript's server in the app. A text that does not parse is an error, never mangled.

mod css;
mod ini;
pub mod json;
mod markdown;
mod markup;
mod sql;
mod toml;
mod yaml;

use std::path::Path;

/// What a file is formatted as, from its extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Json,
    /// One record per line.
    JsonLines,
    Css,
    Html,
    Xml,
    Sql,
    Toml,
    Yaml,
    Markdown,
    Env,
    Ini,
}

impl Kind {
    pub fn of(path: &Path) -> Option<Kind> {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        // `.env`, `.env.local`, `prod.env`.
        if name == ".env" || name.starts_with(".env.") {
            return Some(Kind::Env);
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        Some(match ext.as_str() {
            "json" | "jsonc" | "json5" | "babelrc" | "eslintrc" | "prettierrc" | "geojson" | "webmanifest" | "har" => Kind::Json,
            "jsonl" | "ndjson" => Kind::JsonLines,
            "css" | "scss" | "less" | "pcss" | "postcss" => Kind::Css,
            "html" | "htm" | "xhtml" | "vue" | "svelte" => Kind::Html,
            "xml" | "svg" | "xsd" | "xsl" | "xslt" | "plist" | "csproj" | "props" | "targets" | "config" | "iml" | "wsdl" | "pom" => Kind::Xml,
            "sql" | "ddl" | "pgsql" | "mysql" => Kind::Sql,
            "toml" => Kind::Toml,
            "yaml" | "yml" => Kind::Yaml,
            "md" | "markdown" => Kind::Markdown,
            "env" => Kind::Env,
            "ini" | "cfg" => Kind::Ini,
            _ if matches!(name.as_str(), ".babelrc" | ".eslintrc" | ".prettierrc") => Kind::Json,
            _ if matches!(name.as_str(), ".editorconfig" | ".flake8" | ".pylintrc" | ".coveragerc" | ".npmrc") => Kind::Ini,
            _ => return None,
        })
    }
}

/// Formats `text` as `kind`, indenting with `indent` (the file's unit, `"    "` or `"\t"`).
pub fn format(kind: Kind, text: &str, indent: &str) -> Result<String, String> {
    let out = match kind {
        Kind::Json => json::format(text, json::Style::Pretty(indent.into()))?,
        Kind::JsonLines => json::format(text, json::Style::Lines)?,
        Kind::Css => css::format(text, indent)?,
        Kind::Html => markup::format(text, indent, true)?,
        Kind::Xml => markup::format(text, indent, false)?,
        Kind::Sql => sql::format(text, indent)?,
        Kind::Toml => toml::format(text, indent)?,
        Kind::Yaml => yaml::format(text, indent)?,
        Kind::Markdown => markdown::format(text),
        Kind::Env => ini::env(text)?,
        Kind::Ini => ini::ini(text)?,
    };
    // An empty file stays empty.
    Ok(if text.trim().is_empty() { text.to_string() } else { out })
}

/// The byte length of the character that starts at byte `i` of `text` (1 when `i` is not at
/// one), so a scan over bytes steps over whole characters and never slices inside one.
pub(crate) fn char_len(text: &str, i: usize) -> usize {
    text.get(i..).and_then(|t| t.chars().next()).map_or(1, char::len_utf8)
}

/// The output being built: lines at a depth, no trailing spaces.
pub(crate) struct Out<'a> {
    pub s: String,
    pub depth: usize,
    unit: &'a str,
}

impl<'a> Out<'a> {
    pub fn new(unit: &'a str) -> Self {
        Out { s: String::new(), depth: 0, unit }
    }

    /// Nothing but indentation on the current line.
    pub fn at_line_start(&self) -> bool {
        self.s.rsplit('\n').next().is_none_or(|l| l.trim().is_empty())
    }

    /// Ends the line (dropping its trailing spaces) and indents the next one.
    pub fn newline(&mut self) {
        let t = self.s.trim_end_matches([' ', '\t']).len();
        self.s.truncate(t);
        if self.s.is_empty() {
            return;
        }
        self.s.push('\n');
        for _ in 0..self.depth {
            self.s.push_str(self.unit);
        }
    }

    pub fn push_str(&mut self, t: &str) {
        self.s.push_str(t);
    }

    /// The text with one final line break.
    pub fn finish(self) -> String {
        let mut s = self.s.trim_end().to_string();
        s.push('\n');
        s
    }
}

#[cfg(test)]
mod testing {
    /// A small repeatable random source for the property tests (xorshift).
    pub struct Rng(u64);

    impl Rng {
        pub fn new(seed: u64) -> Self {
            Rng(seed * 2 + 1)
        }
        pub fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        for (name, want) in [
            ("a.JSON", Some(Kind::Json)),
            ("x.ndjson", Some(Kind::JsonLines)),
            (".env", Some(Kind::Env)),
            (".env.local", Some(Kind::Env)),
            ("setup.cfg", Some(Kind::Ini)),
            (".editorconfig", Some(Kind::Ini)),
            (".babelrc", Some(Kind::Json)),
            ("a.yml", Some(Kind::Yaml)),
            ("README.md", Some(Kind::Markdown)),
            ("Makefile", None),
            (".gitignore", None),
        ] {
            assert_eq!(Kind::of(Path::new(name)), want, "{name}");
        }
    }

    #[test]
    fn empty_and_formatted_again() {
        let samples = [
            (Kind::Json, "{\"a\":[1,{}]}"),
            (Kind::JsonLines, "{\"a\":1}\n[ ]"),
            (Kind::Css, "a{color:red;b:c}\n@media x{a{b:c}}"),
            (Kind::Html, "<div><p>x</p><br></div>"),
            (Kind::Xml, "<a><b c='1'/><d>x</d></a>"),
            (Kind::Sql, "select a,b from t where x=1;insert into t values(1,'x')"),
            (Kind::Toml, "[ a ]\nb=1"),
            (Kind::Yaml, "a:\n      - 1"),
            (Kind::Markdown, "#  A\nb"),
            (Kind::Env, "A = 1"),
            (Kind::Ini, "[a]\nb=1"),
        ];
        for (kind, text) in samples {
            assert_eq!(format(kind, "", "  ").unwrap(), "");
            assert_eq!(format(kind, " \n\n", "  ").unwrap(), " \n\n");
            let once = format(kind, text, "  ").unwrap();
            assert_ne!(once, text, "{kind:?}");
            assert_eq!(format(kind, &once, "  ").unwrap(), once, "{kind:?}");
        }
    }
}
