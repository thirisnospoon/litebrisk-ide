//! Colour literals in code, for the swatches in the editor: where they are on a line, and the
//! same literal written with another colour. CSS is read by its values, the other languages by
//! their strings. A `#` with digits is often something else (an issue, an element's id), so in a
//! string a literal that could be read both ways needs a word about colours beside it.

use crate::css::{self, Color};
use crate::Lang;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// A colour and its bytes in the line.
#[derive(Clone, Debug, PartialEq)]
pub struct Literal {
    pub range: Range<usize>,
    pub color: Color,
}

/// More on a line than a reader looks at (a minified file).
const MAX_PER_LINE: usize = 32;
/// Longer lines are data.
const MAX_LINE: usize = 4_000;

/// Words that say a line is about colours, looked for in its lower case.
const CONTEXT: &[&str] = &[
    "color", "colour", "background", "foreground", "fill", "stroke", "border", "outline", "shadow", "gradient", "palette", "theme", "tint", "bg", "fg", "accent", "rgb",
];

/// Whether files of this language are read for colours: those with strings that name them.
pub fn can_hold(lang: Lang) -> bool {
    !matches!(lang, Lang::Markdown | Lang::Shell)
}

/// The colours on the line that starts at byte `start` of the text. `stylesheet`: a file of CSS
/// or a language like it, read without a tree too.
pub fn on_line(lang: Option<Lang>, stylesheet: bool, tree: Option<&Tree>, line: &str, start: usize) -> Vec<Literal> {
    if line.len() > MAX_LINE || !(stylesheet || line.contains('#') || line.contains("rgb") || line.contains("hsl")) {
        return Vec::new();
    }
    let node = |r: &Range<usize>| tree.and_then(|t| t.root_node().descendant_for_byte_range(start + r.start, start + r.end.max(r.start + 1) - 1));
    let found = css::colors(line).into_iter();
    let keep: Vec<_> = if stylesheet {
        found.filter(|(r, _)| in_css_value(line, r, node(r))).collect()
    } else if lang.is_some_and(can_hold) {
        // Names of colours are ordinary words in strings.
        found.filter(|(r, _)| !line.as_bytes()[r.start].is_ascii_alphabetic() || line[r.clone()].ends_with(')')).filter(|(r, _)| node(r).is_some_and(|n| in_string(line, r, n))).collect()
    } else {
        Vec::new()
    };
    keep.into_iter().take(MAX_PER_LINE).map(|(range, color)| Literal { range, color }).collect()
}

fn ancestors<'t>(node: Node<'t>) -> impl Iterator<Item = Node<'t>> {
    std::iter::successors(Some(node), |n| n.parent())
}

/// A value of a declaration, not a selector (`#add { … }`), a comment, or a name.
fn in_css_value(line: &str, r: &Range<usize>, node: Option<Node>) -> bool {
    for n in node.into_iter().flat_map(ancestors) {
        match n.kind() {
            "declaration" | "color_value" => return true,
            "selectors" | "id_selector" | "class_selector" | "tag_name" | "string_value" => return false,
            k if k.ends_with("comment") => return false,
            _ => {}
        }
    }
    // No tree, or one that does not know this language (SCSS variables, nested rules).
    let rest = &line[r.end..];
    let stop = rest.find([';', '{', '}']).map(|i| rest.as_bytes()[i]);
    let before = &line[..r.start];
    let declared = before.rfind([';', '{', '}']).map_or(before, |i| &before[i + 1..]).contains(':');
    stop != Some(b'{') && (declared || stop.is_none() && !before.trim().is_empty() && before.contains(['(', ',']))
}

/// Attributes whose value can hold a colour; `href="#fade"` and `id` cannot.
fn color_attribute(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("color") || n.contains("background") || matches!(n.as_str(), "style" | "fill" | "stroke" | "content" | "value")
}

fn in_string(line: &str, r: &Range<usize>, node: Node) -> bool {
    let hex = line.as_bytes()[r.start] == b'#';
    for n in ancestors(node) {
        match n.kind() {
            k if k.ends_with("comment") => return false,
            // An expression inside an f-string or a template is code again.
            "interpolation" | "template_substitution" => return false,
            "attribute_value" | "quoted_attribute_value" => {
                let name = n.parent().and_then(|a| if a.kind() == "attribute" { a.child(0) } else { a.parent().and_then(|a| a.child(0)) });
                // The name can be on another line, where only its length is known: read it when it is here.
                let here = name.filter(|name| name.start_position().row == node.start_position().row);
                return here.and_then(|name| line.get(name.start_position().column..name.end_position().column)).is_none_or(color_attribute);
            }
            // CSS in `<style>`; a script's strings are found by their quotes.
            "raw_text" => {
                let script = n.parent().is_some_and(|p| p.kind() == "script_element");
                return if script { quoted(line, r) && (!hex || clear_hex(line, r, line)) } else { in_css_value(line, r, None) };
            }
            "string" | "template_string" | "string_literal" | "double_quote_scalar" | "single_quote_scalar" | "block_scalar" | "plain_scalar" => {
                // `{"accent": "#123", "issue": "#456"}`: only its own key says what a value is.
                let pair = ancestors(n).take_while(|p| p.start_position().row == node.start_position().row).find(|p| p.kind() == "pair");
                let own = pair.and_then(|p| line.get(p.start_position().column..p.end_position().column.min(line.len())));
                // What follows the string (a comment) does not name it.
                let end = if n.end_position().row == node.start_position().row { n.end_position().column.min(line.len()) } else { line.len() };
                return !hex || clear_hex(line, r, own.or_else(|| line.get(..end)).unwrap_or(line));
            }
            _ => {}
        }
    }
    false
}

fn quoted(line: &str, r: &Range<usize>) -> bool {
    let quotes = |s: &str| s.bytes().filter(|c| matches!(c, b'"' | b'\'' | b'`')).count();
    quotes(&line[..r.start]) % 2 == 1 && quotes(&line[r.end..]) > 0
}

/// Whether `#…` in a string is a colour and nothing else; `context` is the part of the line that
/// can name it.
fn clear_hex(line: &str, r: &Range<usize>, context: &str) -> bool {
    let digits = &line[r.start + 1..r.end];
    let before = &line[..r.start];
    // A selector of the DOM: `querySelector('#add')`, `$("#fade")`.
    let call = before.trim_end_matches(['"', '\'', '`']);
    let callee = call.strip_suffix('(').unwrap_or("").rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).next().unwrap_or("");
    if matches!(callee, "querySelector" | "querySelectorAll" | "closest" | "matches" | "$" | "jQuery" | "locator" | "select" | "select_one") {
        return false;
    }
    let lower = context.to_ascii_lowercase();
    if CONTEXT.iter().any(|w| has_word(&lower, w)) {
        return true;
    }
    // The whole string, and not a number or a word: `#1e90ff`, `#fff`, but not `#123` or `#facade`.
    let whole = before.ends_with(['"', '\'', '`']) && line[r.end..].starts_with(['"', '\'', '`']);
    let same = digits.bytes().all(|c| c.eq_ignore_ascii_case(&digits.as_bytes()[0]));
    let letters = digits.bytes().any(|c| c.is_ascii_alphabetic());
    let numbers = digits.bytes().any(|c| c.is_ascii_digit());
    whole && ((letters && numbers) || (same && (letters || digits.starts_with('0'))))
}

/// `word` in `line`, as a part of a name too (`BG_COLOR`, `bgColor`); the two-letter ones only
/// as a part of their own.
fn has_word(line: &str, word: &str) -> bool {
    if word.len() > 2 {
        return line.contains(word);
    }
    line.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == word)
}

/// The colour `text` is, when it is one and nothing else.
pub fn parse(text: &str) -> Option<Color> {
    let text = text.trim();
    let line = format!("color: {text}");
    let found = css::colors(&line);
    found.first().filter(|(r, _)| line.len() - r.len() == "color: ".len()).map(|(_, c)| *c)
}

/// `literal` with the colour `to`, in the notation it is written in: the length and the case of
/// a hex one, the separators, percents and angles of a function. A name becomes hex.
pub fn rewrite(literal: &str, to: Color) -> String {
    match literal.strip_prefix('#') {
        Some(digits) => hex(digits, to),
        None if literal.ends_with(')') => function(literal, to).unwrap_or_else(|| hex("", to)),
        None => hex("", to),
    }
}

fn byte(v: f32) -> u8 {
    (v.clamp(0., 1.) * 255.).round() as u8
}

fn hex(old: &str, to: Color) -> String {
    let c = [byte(to.r), byte(to.g), byte(to.b), byte(to.a)];
    let n = if matches!(old.len(), 4 | 8) || c[3] != 255 { 4 } else { 3 };
    let short = matches!(old.len(), 3 | 4) && c[..n].iter().all(|v| v >> 4 == v & 15);
    let upper = old.contains(|c: char| c.is_ascii_uppercase());
    let digits: String = c[..n].iter().map(|v| if short { format!("{:x}", v & 15) } else { format!("{v:02x}") }).collect();
    format!("#{}", if upper { digits.to_ascii_uppercase() } else { digits })
}

/// A number with at most `places` digits after the point, without idle zeros.
fn number(v: f32, places: usize) -> String {
    let s = format!("{v:.places$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    if s == "-0" { "0".into() } else { s.into() }
}

fn function(literal: &str, to: Color) -> Option<String> {
    let open = literal.find('(')?;
    let (name, args) = (&literal[..open], &literal[open + 1..literal.len() - 1]);
    let mut parts: Vec<Range<usize>> = Vec::new();
    let mut from = None;
    for (i, c) in args.char_indices().chain([(args.len(), ' ')]) {
        let gap = c == ',' || c == '/' || c.is_whitespace();
        match (gap, from) {
            (false, None) => from = Some(i),
            (true, Some(f)) => {
                parts.push(f..i);
                from = None;
            }
            _ => {}
        }
    }
    let percent = |i: usize| args[parts[i].clone()].ends_with('%');
    let share = |i: usize, v: f32, scale: f32| if percent(i) { format!("{}%", number(v * 100., 1)) } else { number(v * scale, 0) };
    if parts.len() < 3 {
        return None;
    }
    let mut new = if name.to_ascii_lowercase().starts_with("hsl") {
        let (h, s, l) = to.to_hsl();
        // Grey has no hue: the one that was written stays, for a colour picked later.
        let hue = &args[parts[0].clone()];
        let unit = if hue.ends_with("deg") { "deg" } else { "" };
        let hue = if s == 0. { hue.to_string() } else { format!("{}{unit}", number(h, 0)) };
        let part = |v: f32| format!("{}%", number(v * 100., 1));
        vec![hue, part(s), part(l)]
    } else {
        vec![share(0, to.r, 255.), share(1, to.g, 255.), share(2, to.b, 255.)]
    };
    let mut out = String::new();
    let mut name = name.to_string();
    let mut tail = String::new();
    match parts.get(3) {
        Some(_) => new.push(if percent(3) { format!("{}%", number(to.a * 100., 1)) } else { number(to.a, 3) }),
        // An opaque one gets a place for the opacity, in its own syntax.
        None if to.a < 1. => {
            if args.contains(',') {
                if !name.ends_with(['a', 'A']) {
                    name.push('a');
                }
                let gap = if args.contains(", ") { ", " } else { "," };
                tail = format!("{gap}{}", number(to.a, 3));
            } else {
                tail = format!(" / {}", number(to.a, 3));
            }
        }
        None => {}
    }
    let mut at = 0;
    for (r, v) in parts.iter().zip(&new) {
        out.push_str(&args[at..r.start]);
        out.push_str(v);
        if r.end == parts[parts.len().min(4) - 1].end {
            out.push_str(&tail);
        }
        at = r.end;
    }
    out.push_str(&args[at..]);
    Some(format!("{name}({out})"))
}

impl Color {
    /// Hue 0..360, saturation and lightness 0..=1.
    pub fn to_hsl(self) -> (f32, f32, f32) {
        let (max, min) = (self.r.max(self.g).max(self.b), self.r.min(self.g).min(self.b));
        let (l, d) = ((max + min) / 2., max - min);
        if d < 1e-6 {
            return (0., 0., l);
        }
        (self.hue(max, d), d / (1. - (2. * l - 1.).abs()), l)
    }

    /// Hue 0..360, saturation and value 0..=1: the axes of a colour field.
    pub fn to_hsv(self) -> (f32, f32, f32) {
        let (max, min) = (self.r.max(self.g).max(self.b), self.r.min(self.g).min(self.b));
        let d = max - min;
        if d < 1e-6 {
            return (0., 0., max);
        }
        (self.hue(max, d), d / max, max)
    }

    pub fn from_hsv(h: f32, s: f32, v: f32, a: f32) -> Self {
        let l = v * (1. - s / 2.);
        let sl = if l <= 0. || l >= 1. { 0. } else { (v - l) / l.min(1. - l) };
        let (r, g, b) = css::hsl_to_rgb(h, sl, l);
        Color { r, g, b, a }
    }

    fn hue(self, max: f32, d: f32) -> f32 {
        let h = if max == self.r {
            (self.g - self.b) / d
        } else if max == self.g {
            (self.b - self.r) / d + 2.
        } else {
            (self.r - self.g) / d + 4.
        };
        (h * 60.).rem_euclid(360.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_colors() {
        assert_eq!(parse(" #ff0000 "), Some(Color { r: 1., g: 0., b: 0., a: 1. }));
        assert_eq!(parse("rgb(0, 0, 255)"), Some(Color { r: 0., g: 0., b: 1., a: 1. }));
        assert_eq!(parse("red"), Some(Color { r: 1., g: 0., b: 0., a: 1. }));
        for no in ["", "#", "#12", "#fff;", "red blue", "rgb(1,2", "#fff #000"] {
            assert_eq!(parse(no), None, "{no}");
        }
    }

    /// The literals of every line of `text`.
    fn all(lang: Lang, text: &str) -> Vec<String> {
        let tree = crate::parse_full(lang, text, None).unwrap();
        let mut at = 0;
        let mut out = Vec::new();
        for l in text.split_inclusive('\n') {
            out.extend(on_line(Some(lang), lang == Lang::Css, Some(&tree), l, at).into_iter().map(|c| l[c.range].to_string()));
            at += l.len();
        }
        out
    }

    #[test]
    fn css_values_not_selectors() {
        let css = "#add { color: #fff; background: rgb(1, 2, 3) }\n/* #123456 */\n.red > #fade, #bad {\n  border: 1px solid tan;\n  background: linear-gradient(\n    #abc,\n    hsl(120 100% 50% / 50%));\n}\n";
        assert_eq!(all(Lang::Css, css), ["#fff", "rgb(1, 2, 3)", "tan", "#abc", "hsl(120 100% 50% / 50%)"]);
    }

    #[test]
    fn scss_without_a_tree() {
        let on = |l: &str| on_line(None, true, None, l, 0).len();
        assert_eq!(on("$main: #ff0000;"), 1);
        assert_eq!(on("  color: darken(#ff0000, 10%);"), 1);
        assert_eq!(on("#fade {"), 0);
        assert_eq!(on("  &:hover #bad {"), 0);
        assert_eq!(on("// #fff"), 0);
    }

    #[test]
    fn python_strings() {
        let py = "x = '#1e90ff'  # '#aabbcc'\ny = '#123'  # a color\nBG_COLOR = '#123'\nz = 'see #456 and #abc1'\nsoup.select('#a1b2c3')\nw = 'rgb(10%, 20%, 30%)'\nrgb(1, 2, 3)\ns = 'color: #333; margin: 0'\nq = '#facade'\nb = '#000'\nf = f'{x:#fff} #fff'\nurl = 'page#ffffff'\n";
        assert_eq!(all(Lang::Python, py), ["#1e90ff", "#123", "rgb(10%, 20%, 30%)", "#333", "#000"]);
        // Letters beside the literal, and no strings that end.
        assert!(all(Lang::Python, "x = 'Привет #fffя'\ny = '#ff").is_empty());
    }

    #[test]
    fn html_js_and_data() {
        let html = "<a href=\"#fade\" id=\"add\" style=\"color: #fff\">#abc</a>\n<rect fill=\"#0af\"/>\n<style>\n#bad { color: #1a2b3c }\n</style>\n<script>\nx = '#1a2b3d'; // #aaa\n</script>\n";
        assert_eq!(all(Lang::Html, html), ["#fff", "#0af", "#1a2b3c", "#1a2b3d"]);
        assert_eq!(all(Lang::JavaScript, "const c = `#fff`;\n$('#a1b2c3');\nid = '#abc';\nfill = '#abc';\n"), ["#fff", "#abc"]);
        assert_eq!(all(Lang::Json, "{\"accent\": \"#abcdef\", \"issue\": \"#1234\"}"), ["#abcdef"], "beside an accent");
        assert_eq!(all(Lang::Yaml, "color: '#abc'\nn: 1 # #fff\n"), ["#abc"]);
        assert!(all(Lang::Markdown, "color #fff\n").is_empty());
    }

    #[test]
    fn notation_stays() {
        let c = |r: u8, g: u8, b: u8, a: f32| Color { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a };
        let (red, odd) = (c(255, 0, 0, 1.), c(18, 52, 87, 1.));
        assert_eq!(rewrite("#fff", red), "#f00");
        assert_eq!(rewrite("#fff", odd), "#123457");
        assert_eq!(rewrite("#FFFFFF", c(255, 0, 171, 1.)), "#FF00AB");
        assert_eq!(rewrite("#ffffff", c(255, 0, 0, 0.5)), "#ff000080");
        assert_eq!(rewrite("#ffff", red), "#f00f");
        assert_eq!(rewrite("tan", red), "#ff0000");
        assert_eq!(rewrite("rgb(1, 2, 3)", odd), "rgb(18, 52, 87)");
        assert_eq!(rewrite("rgb(1,2,3)", c(18, 52, 87, 0.5)), "rgba(18,52,87,0.5)");
        assert_eq!(rewrite("rgb(1 2 3)", c(18, 52, 87, 0.25)), "rgb(18 52 87 / 0.25)");
        assert_eq!(rewrite("rgb(1 2 3 / 50%)", red), "rgb(255 0 0 / 100%)");
        assert_eq!(rewrite("rgba( 10%, 20%, 30%, .5 )", c(255, 0, 51, 0.5)), "rgba( 100%, 0%, 20%, 0.5 )");
        assert_eq!(rewrite("hsl(10deg, 20%, 30%)", c(0, 255, 0, 1.)), "hsl(120deg, 100%, 50%)");
        assert_eq!(rewrite("hsl(10, 20%, 30%)", c(128, 128, 128, 1.)), "hsl(10, 0%, 50.2%)");
    }

    #[test]
    fn hsv_round_trip() {
        for (r, g, b) in [(0., 0., 0.), (1., 1., 1.), (1., 0., 0.), (0.2, 0.4, 0.6), (0.5, 0.5, 0.5), (0.9, 0.1, 0.8)] {
            let c = Color { r, g, b, a: 1. };
            let (h, s, v) = c.to_hsv();
            let d = Color::from_hsv(h, s, v, 1.);
            assert!((c.r - d.r).abs() < 0.002 && (c.g - d.g).abs() < 0.002 && (c.b - d.b).abs() < 0.002, "{c:?} {d:?}");
        }
    }
}
