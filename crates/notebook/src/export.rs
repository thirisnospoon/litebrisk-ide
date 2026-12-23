//! A notebook in other formats: a page of HTML with its outputs and pictures in it, Markdown
//! with the pictures next to it, a Python file with `# %%` cells.
//!
//! What a notebook brings is not trusted: HTML of outputs loses everything that could run or
//! load something, SVG goes in as a picture (which runs no scripts).

use crate::model::{multiline, Cell, CellKind, Notebook};
use crate::output::{self, Shown};
use base64::Engine;
use markdown::html::{escape, sanitize, Writer};
use serde_json::Value;

/// A picture as an address that has it inside.
pub fn data_uri(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// The type of a picture by how it starts.
pub fn picture_type(b: &[u8]) -> Option<&'static str> {
    Some(match b {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => return None,
    })
}

/// What the page needs from outside.
pub struct Page<'a> {
    /// Code in a language as HTML, escaped and with its colors.
    pub code: &'a dyn Fn(&str, &str) -> String,
    /// A picture that a Markdown cell shows from a file, as a `data:` address; None if it
    /// cannot be in the page.
    pub picture: &'a dyn Fn(&str) -> Option<String>,
    /// Said of an output that has no form a page without scripts can show.
    pub unsupported: &'a str,
}

/// A picture pasted into a Markdown cell: `attachment:name.png`.
fn attachment(cell: &Cell, src: &str) -> Option<Vec<u8>> {
    let name = src.strip_prefix("attachment:")?;
    let data = cell.rest.get("attachments")?.get(name)?.as_object()?;
    data.values().find_map(|v| base64::engine::general_purpose::STANDARD.decode(multiline(v).split_whitespace().collect::<String>()).ok())
}

impl Page<'_> {
    /// The cells as HTML, for the body of a page.
    pub fn body(&self, nb: &Notebook) -> String {
        let language = nb.language();
        let mut out = String::new();
        for cell in &nb.cells {
            match cell.kind {
                CellKind::Markdown => {
                    out.push_str("<section class=\"text\">\n");
                    out.push_str(&self.markdown(&cell.source, Some(cell)));
                    out.push_str("</section>\n");
                }
                CellKind::Raw => out.push_str(&format!("<section class=\"cell\"><pre>{}</pre></section>\n", escape(&cell.source))),
                CellKind::Code => {
                    let count = cell.execution_count.map_or(" ".to_string(), |n| n.to_string());
                    out.push_str(&format!("<section class=\"cell\"><div class=\"count\">[{count}]</div>"));
                    out.push_str(&format!("<pre class=\"code\"><code>{}</code></pre>\n", (self.code)(&language, &cell.source)));
                    cell.outputs.iter().for_each(|o| out.push_str(&self.output(o)));
                    out.push_str("</section>\n");
                }
            }
        }
        out
    }

    fn markdown(&self, text: &str, cell: Option<&Cell>) -> String {
        let picture = |src: &str| match cell.and_then(|c| attachment(c, src)) {
            Some(b) => picture_type(&b).map(|t| data_uri(t, &b)),
            None => (self.picture)(src),
        };
        Writer { code: self.code, picture: &picture }.write(&markdown::parse(text))
    }

    fn output(&self, o: &Value) -> String {
        // A table of a DataFrame is better as HTML than as the text the IDE shows.
        let html = o.get("data").and_then(|d| d.get("text/html")).map(multiline).map(|h| sanitize(&h)).filter(|h| has_text(h));
        let img = |mime: &str, b: &[u8]| format!("<div class=\"output\"><img src=\"{}\" alt=\"\"></div>\n", data_uri(mime, b));
        match output::show(o) {
            Shown::Png(b) => img("image/png", &b),
            Shown::Jpeg(b) => img("image/jpeg", &b),
            Shown::Svg(b) => img("image/svg+xml", &b),
            Shown::Markdown(t) => format!("<div class=\"output\">{}</div>\n", self.markdown(&t, None)),
            _ if html.is_some() => format!("<div class=\"output\">{}</div>\n", html.unwrap_or_default()),
            Shown::Text { text, err } => {
                format!("<pre class=\"output{}\">{}</pre>\n", if err { " err" } else { "" }, escape(text.trim_end_matches('\n')))
            }
            Shown::Error { head, traceback } => {
                format!("<pre class=\"output err\">{}</pre>\n", escape(if traceback.is_empty() { &head } else { &traceback }))
            }
            Shown::Html(_) | Shown::Other(_) => format!("<p class=\"missing\">{}</p>\n", escape(self.unsupported)),
        }
    }
}

/// Whether anything is left between the tags.
fn has_text(html: &str) -> bool {
    let mut inside = false;
    html.chars().any(|c| {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            c => return !inside && !c.is_whitespace(),
        }
        false
    })
}

/// A fence longer than any in the text.
fn fenced(lang: &str, text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}{lang}\n{}\n{fence}\n", text.trim_end_matches('\n'))
}

/// The notebook as Markdown, and its pictures: their names in `folder`, a path relative to the
/// file, and their bytes.
pub fn to_markdown(nb: &Notebook, folder: &str, unsupported: &str) -> (String, Vec<(String, Vec<u8>)>) {
    let language = nb.language();
    let mut pictures: Vec<(String, Vec<u8>)> = Vec::new();
    let mut parts: Vec<String> = Vec::new();
    // Spaces and brackets of a folder's name would end the address.
    let address = |name: &str| format!("<{}/{name}>", folder.replace('>', "%3E").replace('<', "%3C"));
    for (i, cell) in nb.cells.iter().enumerate() {
        match cell.kind {
            CellKind::Markdown => {
                let mut text = cell.source.clone();
                let names = cell.rest.get("attachments").and_then(Value::as_object).into_iter().flatten().map(|(n, _)| n);
                for (k, n) in names.enumerate() {
                    let src = format!("attachment:{n}");
                    let Some(b) = attachment(cell, &src) else { continue };
                    let Some(kind) = picture_type(&b) else { continue };
                    let name = format!("cell_{}_attachment_{}.{}", i + 1, k + 1, kind.trim_start_matches("image/"));
                    text = text.replace(&format!("({src})"), &format!("({})", address(&name)));
                    pictures.push((name, b));
                }
                parts.push(format!("{}\n", text.trim_end()));
            }
            CellKind::Raw => parts.push(format!("{}\n", cell.source.trim_end())),
            CellKind::Code => {
                if !cell.source.trim().is_empty() {
                    parts.push(fenced(&language, &cell.source));
                }
                for (k, o) in cell.outputs.iter().enumerate() {
                    let mut picture = |ext: &str, b: Vec<u8>| {
                        let name = format!("cell_{}_output_{}.{ext}", i + 1, k + 1);
                        let link = format!("![]({})\n", address(&name));
                        pictures.push((name, b));
                        link
                    };
                    parts.push(match output::show(o) {
                        Shown::Png(b) => picture("png", b),
                        Shown::Jpeg(b) => picture("jpg", b),
                        Shown::Svg(b) => picture("svg", b),
                        Shown::Markdown(t) => format!("{}\n", t.trim_end()),
                        Shown::Text { text, .. } if text.trim().is_empty() => continue,
                        Shown::Text { text, .. } => fenced("text", &text),
                        Shown::Error { head, traceback } => fenced("text", if traceback.is_empty() { &head } else { &traceback }),
                        Shown::Html(h) => match sanitize(&h) {
                            // An empty line would end the HTML in Markdown.
                            h if has_text(&h) => h.lines().filter(|l| !l.trim().is_empty()).map(|l| format!("{l}\n")).collect(),
                            _ => format!("*{unsupported}*\n"),
                        },
                        Shown::Other(_) => format!("*{unsupported}*\n"),
                    });
                }
            }
        }
    }
    (parts.join("\n"), pictures)
}

/// Which lines of Python code begin inside a string of several lines.
fn inside_strings(source: &str) -> Vec<bool> {
    let mut open: Option<&str> = None;
    source
        .lines()
        .map(|line| {
            let began = open.is_some();
            let mut at = 0;
            while at < line.len() {
                let rest = &line[at..];
                let step = match open {
                    Some(q) if rest.starts_with(q) => {
                        open = None;
                        3
                    }
                    Some(_) if rest.starts_with('\\') => 2,
                    Some(_) => 1,
                    None if rest.starts_with('#') => break,
                    None if rest.starts_with("\"\"\"") || rest.starts_with("'''") => {
                        open = Some(if rest.starts_with('"') { "\"\"\"" } else { "'''" });
                        3
                    }
                    None if rest.starts_with(['"', '\'']) => {
                        // A string of one line.
                        let quote = rest.as_bytes()[0];
                        let b = rest.as_bytes();
                        let mut i = 1;
                        while i < b.len() && b[i] != quote {
                            i += if b[i] == b'\\' { 2 } else { 1 };
                        }
                        i + 1
                    }
                    None => 1,
                };
                at += step;
                while at < line.len() && !line.is_char_boundary(at) {
                    at += 1;
                }
            }
            began
        })
        .collect()
}

/// The notebook as a Python file of `# %%` cells. What only Jupyter understands (`%magic`,
/// `!command`, `name?`) becomes comments: the file is to be run by Python.
pub fn to_python(nb: &Notebook) -> String {
    let commented = |s: &str| s.lines().map(|l| if l.trim().is_empty() { "#".to_string() } else { format!("# {l}") }).collect::<Vec<_>>().join("\n");
    let mut out = String::new();
    for cell in &nb.cells {
        if !out.is_empty() {
            out.push('\n');
        }
        let source = cell.source.trim_end();
        match cell.kind {
            CellKind::Markdown => out.push_str(&format!("# %% [markdown]\n{}\n", commented(source))),
            CellKind::Raw => out.push_str(&format!("# %% [raw]\n{}\n", commented(source))),
            CellKind::Code if source.starts_with("%%") => out.push_str(&format!("# %%\n{}\n", commented(source))),
            CellKind::Code => {
                out.push_str("# %%\n");
                for (line, inside) in source.lines().zip(inside_strings(source)) {
                    let t = line.trim_start();
                    let help = t.ends_with('?') && !t.contains(['#', '"', '\'', ' ']);
                    if !inside && (t.starts_with(['%', '!', '?']) || help) {
                        // `pass` keeps an indented block that has nothing else.
                        let indent = &line[..line.len() - t.len()];
                        out.push_str(&format!("{indent}{}# {t}", if indent.is_empty() { "" } else { "pass  " }));
                    } else {
                        out.push_str(line);
                    }
                    out.push('\n');
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn notebook(cells: Value) -> Notebook {
        let v = json!({"cells": cells, "metadata": {"language_info": {"name": "python"}}, "nbformat": 4, "nbformat_minor": 5});
        Notebook::parse(&v.to_string()).unwrap()
    }

    fn code(source: &str, outputs: Value) -> Value {
        json!({"cell_type": "code", "execution_count": 3, "metadata": {}, "source": source, "outputs": outputs})
    }

    fn data(d: Value) -> Value {
        json!([{"output_type": "display_data", "metadata": {}, "data": d}])
    }

    const PNG: &str = "iVBORw0KGgo=";

    fn page(nb: &Notebook) -> String {
        Page { code: &|l, t| format!("{l}:{}", escape(t)), picture: &|s| (s == "a.png").then(|| "data:a".into()), unsupported: "cannot <show>" }.body(nb)
    }

    #[test]
    fn a_page_has_everything_and_nothing_that_runs() {
        let nb = notebook(json!([
            {"cell_type": "markdown", "metadata": {}, "source": "# T <script>x</script>\n![p](a.png) ![q](http://e/x.png) ![r](attachment:c.png)", "attachments": {"c.png": {"image/png": PNG}}},
            code("a < b", json!([{"output_type": "stream", "name": "stderr", "text": "w<\n"}])),
            code("x", data(json!({"text/html": "<table onclick=x><tr><td>1</td></tr></table><script>evil()</script>", "text/plain": "plain"}))),
            code("y", data(json!({"text/html": "<div id=p></div><script>plot()</script>", "text/plain": "Figure()"}))),
            code("z", data(json!({"text/html": "<script>plot()</script>"}))),
            code("s", data(json!({"image/svg+xml": "<svg onload='evil()'/>"}))),
            code("p", data(json!({"image/png": PNG}))),
            code("e", json!([{"output_type": "error", "ename": "E", "evalue": "<v>", "traceback": ["\u{1b}[31mT<\u{1b}[0m"]}])),
        ]));
        let h = page(&nb);
        for part in [
            "<img src=\"data:a\"",
            "[q]",
            "data:image/png;base64,iVBORw0KGgo=",
            "python:a &lt; b",
            "<pre class=\"output err\">w&lt;</pre>",
            "<table><tr><td>1</td></tr></table>",
            "Figure()",
            "cannot &lt;show&gt;",
            "data:image/svg+xml;base64,",
            "err\">T&lt;</pre>",
            "[3]",
        ] {
            assert!(h.contains(part), "{part} in {h}");
        }
        for bad in ["<script", "onclick", "evil()", "plot()", "http://e", "<svg"] {
            assert!(!h.contains(bad), "{bad} in {h}");
        }
        assert_eq!(page(&notebook(json!([]))), "");
    }

    #[test]
    fn markdown_with_pictures_beside_it() {
        let nb = notebook(json!([
            {"cell_type": "markdown", "metadata": {}, "source": "Hi ![r](attachment:c.png)", "attachments": {"c.png": {"image/png": PNG}}},
            code("s = '```'", data(json!({"image/png": PNG}))),
            code("", json!([{"output_type": "stream", "name": "stdout", "text": "out\n"}])),
            code("h", data(json!({"text/html": "<b>x</b>\n\n<script>1</script>"}))),
        ]));
        let (text, pictures) = to_markdown(&nb, "a b_files", "cannot show");
        assert_eq!(
            text,
            "Hi ![r](<a b_files/cell_1_attachment_1.png>)\n\n````python\ns = '```'\n````\n\n![](<a b_files/cell_2_output_1.png>)\n\n```text\nout\n```\n\n```python\nh\n```\n\n<b>x</b>\n"
        );
        assert_eq!(pictures.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["cell_1_attachment_1.png", "cell_2_output_1.png"]);
    }

    #[test]
    fn python_with_cells() {
        let nb = notebook(json!([
            {"cell_type": "markdown", "metadata": {}, "source": "# T\n\ntext"},
            code("%matplotlib inline\nx = 1\n!ls\nif x:\n    %time x\ndf?\ns = \"\"\"\n%not magic\n!nor this '''\n\"\"\"\n!last", json!([])),
            code("%%bash\nls\n\necho", json!([])),
            code("", json!([])),
        ]));
        assert_eq!(
            to_python(&nb),
            "# %% [markdown]\n# # T\n#\n# text\n\n# %%\n# %matplotlib inline\nx = 1\n# !ls\nif x:\n    pass  # %time x\n# df?\ns = \"\"\"\n%not magic\n!nor this '''\n\"\"\"\n# !last\n\
             \n# %%\n# %%bash\n# ls\n#\n# echo\n\n# %%\n"
        );
        assert_eq!(inside_strings("a = 'it\\'s \"\"\"' # '''\nb = r'''x\ny''' + \"é\"\nc"), [false, false, true, false]);
    }
}
