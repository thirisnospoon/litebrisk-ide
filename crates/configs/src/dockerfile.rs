//! Dockerfiles: their instructions, colours, completion, what names in them point at, and
//! common mistakes. Lines are read as Docker does: `\` (or the `# escape=` character) goes on
//! with the instruction, comment lines in between are skipped, `<<EOF` brings its own lines.

use std::ops::Range;
use syntax::{Highlight, Span};

/// Instructions and a line about each.
pub const INSTRUCTIONS: [(&str, &str); 18] = [
    ("FROM", "Starts a stage from an image: `FROM image:tag AS name`."),
    ("RUN", "Runs a command while the image is built and keeps what it changed."),
    ("COPY", "Copies files from the build context, or with `--from` from another stage."),
    ("CMD", "What a container runs by default. Only the last one counts."),
    ("ENTRYPOINT", "The command a container always runs; `CMD` then gives its arguments."),
    ("ENV", "Sets environment variables for the build and the container."),
    ("ARG", "A value given when building, `--build-arg NAME=value`. It is not there when the container runs."),
    ("WORKDIR", "The folder for the instructions after it and for the container. It is made when missing."),
    ("EXPOSE", "Tells which port the program listens on. It does not open the port: `docker run -p` does."),
    ("VOLUME", "Keeps a folder outside the container's own files."),
    ("USER", "The user for the instructions after it and for the container."),
    ("ADD", "Like `COPY`, but it also downloads addresses and unpacks local archives."),
    ("LABEL", "Data about the image, `key=value`."),
    ("HEALTHCHECK", "A command that tells whether the container works."),
    ("SHELL", "The shell for commands that are not written as a list."),
    ("STOPSIGNAL", "The signal that ends the container."),
    ("ONBUILD", "An instruction for images that are built from this one."),
    ("MAINTAINER", "Outdated: use `LABEL` with `org.opencontainers.image.authors`."),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instruction {
    /// In capitals.
    pub name: String,
    pub name_range: Range<usize>,
    /// Up to the end of its last line, heredocs included.
    pub range: Range<usize>,
    /// The words after the name; continuation marks and comment lines are no words.
    pub words: Vec<Range<usize>>,
    /// Lines of heredocs.
    heredoc: Option<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub name: Option<(String, Range<usize>)>,
    pub image: Range<usize>,
    /// Where its instructions begin.
    pub start: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub range: Range<usize>,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    UnknownInstruction(String),
    /// Something before the first `FROM`.
    BeforeFrom(String),
    /// A stage of this name comes later.
    StageLater(String),
    /// `--from=3` with fewer stages before it.
    NoStage(String),
    StageTwice(String),
    /// No tag, or `latest`.
    Latest(String),
    /// `['a', 'b']`: not a list for Docker, so a shell gets it.
    SingleQuotes,
    /// `CMD a b`: a shell runs it and keeps the stop signal for itself.
    ShellForm(String),
    /// `CMD ["$A"]`: nobody replaces the variable.
    NoVariables,
    /// `RUN cd x` and nothing else.
    LostCd,
    /// Another one follows in the same stage.
    OnlyLast(String),
}

fn escape_char(text: &str) -> char {
    for l in text.lines() {
        let Some(c) = l.trim().strip_prefix('#') else { break };
        let Some((k, v)) = c.split_once('=') else { break };
        if k.trim().eq_ignore_ascii_case("escape") {
            return if v.trim() == "`" { '`' } else { '\\' };
        }
    }
    '\\'
}

/// The names of the heredocs a line opens.
fn heredocs(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(i) = rest.find("<<") {
        let after = rest[i + 2..].trim_start_matches('-');
        let word = after.trim_start_matches(['"', '\'']);
        let end = word.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(word.len());
        // `<<<` and `1 << 2` are the shell's.
        if end > 0 && !word.starts_with(|c: char| c.is_ascii_digit()) && !after.starts_with('<') {
            out.push(word[..end].to_string());
        }
        rest = &rest[i + 2..];
    }
    out
}

pub fn parse(text: &str) -> Vec<Instruction> {
    let escape = escape_char(text);
    let mut out: Vec<Instruction> = Vec::new();
    let mut at = 0;
    // The instruction on the line before goes on here.
    let mut open = false;
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(raw) = lines.next() {
        let start = at;
        at += raw.len();
        let line = raw.trim_end();
        let t = line.trim_start();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let lead = start + line.len() - t.len();
        let goes_on = t.ends_with(escape);
        let body = if goes_on { t[..t.len() - 1].trim_end() } else { t };
        let mut from = 0;
        if !open {
            let end = body.find(char::is_whitespace).unwrap_or(body.len());
            out.push(Instruction { name: body[..end].to_ascii_uppercase(), name_range: lead..lead + end, range: lead..lead, words: Vec::new(), heredoc: None });
            from = end;
        }
        let Some(ins) = out.last_mut() else { continue };
        ins.words.extend(words(&body[from..]).into_iter().map(|w| lead + from + w.start..lead + from + w.end));
        ins.range.end = start + line.len();
        open = goes_on;
        if !goes_on && matches!(ins.name.as_str(), "RUN" | "COPY" | "ADD") {
            let docs = heredocs(&text[ins.range.clone()]);
            if !docs.is_empty() {
                let first = at;
                for name in docs {
                    for l in lines.by_ref() {
                        at += l.len();
                        if l.trim() == name {
                            break;
                        }
                    }
                }
                ins.heredoc = Some(first..at);
                ins.range.end = first + text[first..at].trim_end().len();
            }
        }
    }
    out
}

/// The words of a line; quotes keep spaces together.
fn words(s: &str) -> Vec<Range<usize>> {
    let (mut out, mut start, mut quote) = (Vec::new(), None, None);
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => {
                quote = Some(c);
                start.get_or_insert(i);
            }
            (None, c) if c.is_whitespace() => out.extend(start.take().map(|b| b..i)),
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    out.extend(start.map(|b| b..s.len()));
    out
}

pub fn stages(text: &str, all: &[Instruction]) -> Vec<Stage> {
    all.iter()
        .filter(|i| i.name == "FROM")
        .filter_map(|i| {
            let mut plain = i.words.iter().filter(|w| !text[(*w).clone()].starts_with("--"));
            let image = plain.next()?.clone();
            let named = plain.next().is_some_and(|w| text[w.clone()].eq_ignore_ascii_case("as"));
            let name = plain.next().filter(|_| named).map(|w| (text[w.clone()].to_string(), w.clone()));
            Some(Stage { name, image, start: i.range.start })
        })
        .collect()
}

/// The value of `--name=value` among the words before the arguments.
fn flag(text: &str, i: &Instruction, name: &str) -> Option<Range<usize>> {
    i.words.iter().map_while(|w| text[w.clone()].strip_prefix("--").map(|f| (w, f))).find_map(|(w, f)| {
        let v = f.strip_prefix(name)?.strip_prefix('=')?;
        Some(w.end - v.len()..w.end)
    })
}

/// Files of the build context that `COPY` and `ADD` take: where the path stands, and the path.
pub fn files(text: &str, all: &[Instruction]) -> Vec<(Range<usize>, String)> {
    let mut out = Vec::new();
    for i in all.iter().filter(|i| matches!(i.name.as_str(), "COPY" | "ADD") && flag(text, i, "from").is_none()) {
        let args: Vec<&Range<usize>> = i.words.iter().filter(|w| !text[(*w).clone()].starts_with("--")).collect();
        let list = args.first().is_some_and(|w| text[(*w).clone()].starts_with('['));
        for w in args.iter().take(args.len().saturating_sub(1)) {
            let raw = &text[(*w).clone()];
            let path = if list { raw.trim_matches(['[', ',']) } else { raw };
            let path = path.trim_matches(['"', '\'']);
            let known = !path.is_empty() && !path.contains(['$', '\\', '"']) && !path.contains("://") && !path.starts_with("git@") && !path.starts_with("<<");
            if known {
                let from = w.start + raw.find(path).unwrap_or(0);
                out.push((from..from + path.len(), path.to_string()));
            }
        }
    }
    out
}

/// The tag of an image name; `None` with a digest or a variable, which say enough.
fn tag(image: &str) -> Option<&str> {
    if image.contains(['@', '$']) || image == "scratch" {
        return None;
    }
    Some(image.rsplit('/').next().and_then(|n| n.split_once(':')).map_or("", |(_, t)| t))
}

pub fn check(text: &str) -> Vec<Problem> {
    let all = parse(text);
    let stages = stages(text, &all);
    let mut out = Vec::new();
    let mut add = |range: Range<usize>, what| out.push(Problem { range, what });
    let mut from_seen = false;
    // The last CMD and ENTRYPOINT of the stage.
    let mut last: [Option<Range<usize>>; 3] = [None, None, None];
    for i in &all {
        let name = i.name.as_str();
        if !INSTRUCTIONS.iter().any(|(n, _)| *n == name) {
            add(i.name_range.clone(), What::UnknownInstruction(text[i.name_range.clone()].to_string()));
            continue;
        }
        if !from_seen && !matches!(name, "FROM" | "ARG") {
            add(i.name_range.clone(), What::BeforeFrom(name.into()));
        }
        let args = i.words.first().zip(i.words.last()).map(|(a, z)| &text[a.start..z.end]).unwrap_or_default();
        let list = args.trim_start_matches(|c: char| c != '[').starts_with('[') && i.words.iter().find(|w| !text[(*w).clone()].starts_with("--")).is_some_and(|w| text[w.clone()].starts_with('['));
        if list && args.contains('\'') && !args.contains('"') {
            if let (Some(a), Some(z)) = (i.words.first(), i.words.last()) {
                add(a.start..z.end, What::SingleQuotes);
            }
        }
        match name {
            "FROM" => {
                from_seen = true;
                last = [None, None, None];
            }
            "CMD" | "ENTRYPOINT" | "HEALTHCHECK" => {
                let k = ["CMD", "ENTRYPOINT", "HEALTHCHECK"].iter().position(|n| *n == name).unwrap_or(0);
                if let Some(before) = last[k].replace(i.name_range.clone()) {
                    add(before, What::OnlyLast(name.into()));
                }
                if k < 2 && !args.is_empty() {
                    if !list {
                        add(i.name_range.clone(), What::ShellForm(name.into()));
                    } else if !["sh", "bash", "cmd", "powershell", "pwsh", "ash", "zsh"].iter().any(|s| args.contains(&format!("{s}\"")) || args.contains(&format!("{s}.exe\""))) {
                        if let Some(w) = i.words.iter().find(|w| text[(*w).clone()].contains('$')) {
                            add(w.clone(), What::NoVariables);
                        }
                    }
                }
            }
            "RUN" => {
                let alone = !args.contains(['&', ';', '|', '\n']);
                if let Some(w) = i.words.first().filter(|w| alone && i.heredoc.is_none() && &text[(*w).clone()] == "cd") {
                    add(w.start..i.words.last().map_or(w.end, |z| z.end), What::LostCd);
                }
            }
            "COPY" => {
                if let Some(v) = flag(text, i, "from") {
                    let before = stages.iter().filter(|s| s.start < i.range.start).count();
                    let named = |s: &Stage| s.name.as_ref().is_some_and(|n| n.0.eq_ignore_ascii_case(&text[v.clone()]));
                    // The stage it is in cannot copy from itself.
                    if let Ok(n) = text[v.clone()].parse::<usize>() {
                        if n + 1 >= before {
                            add(v.clone(), What::NoStage(n.to_string()));
                        }
                    } else if let Some(k) = stages.iter().position(named) {
                        if k + 1 >= before {
                            add(v.clone(), What::StageLater(text[v.clone()].into()));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for (k, s) in stages.iter().enumerate() {
        let image = &text[s.image.clone()];
        let earlier = |n: &str| stages[..k].iter().any(|o| o.name.as_ref().is_some_and(|o| o.0.eq_ignore_ascii_case(n)));
        let later = stages[k + 1..].iter().any(|o| o.name.as_ref().is_some_and(|o| o.0.eq_ignore_ascii_case(image)));
        if later && !earlier(image) {
            add(s.image.clone(), What::StageLater(image.into()));
        } else if !earlier(image) && tag(image).is_some_and(|t| t.is_empty() || t == "latest") {
            add(s.image.clone(), What::Latest(image.strip_suffix(":latest").unwrap_or(image).into()));
        }
        if let Some((n, r)) = &s.name {
            if earlier(n) {
                add(r.clone(), What::StageTwice(n.clone()));
            }
        }
    }
    out.sort_by_key(|p| p.range.start);
    out
}

// --- Completion ---------------------------------------------------------------------------

/// What can be typed at the caret, and the byte where the word begins.
#[derive(Clone, Debug, PartialEq)]
pub enum Wanted {
    Instruction,
    /// An image, or one of these stages.
    Image(Vec<String>),
    /// `--from=`: one of these stages, or an image.
    From(Vec<String>),
    /// `--…` of this instruction.
    Flag(String),
    /// A path in the build context: the folder typed so far (`src/`, or empty).
    File(String),
    /// `$NAME`.
    Variable(Vec<String>),
}

pub fn flags(instruction: &str) -> &'static [&'static str] {
    match instruction {
        "FROM" => &["--platform="],
        "COPY" => &["--from=", "--chown=", "--chmod=", "--link", "--parents", "--exclude="],
        "ADD" => &["--chown=", "--chmod=", "--checksum=", "--keep-git-dir=", "--link", "--exclude="],
        "RUN" => &["--mount=type=cache,target=", "--mount=type=secret,id=", "--mount=type=bind,", "--network=", "--security="],
        "HEALTHCHECK" => &["--interval=", "--timeout=", "--start-period=", "--start-interval=", "--retries="],
        _ => &[],
    }
}

/// `ARG` and `ENV` names set before `end`, and where.
fn variables(text: &str, all: &[Instruction], end: usize) -> Vec<(String, Range<usize>)> {
    let mut out = Vec::new();
    for i in all.iter().filter(|i| i.range.start < end && matches!(i.name.as_str(), "ARG" | "ENV")) {
        let old_form = i.name == "ENV" && i.words.first().is_some_and(|w| !text[w.clone()].contains('='));
        for w in i.words.iter().take(if old_form { 1 } else { usize::MAX }) {
            let name = text[w.clone()].split('=').next().unwrap_or_default();
            if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                out.push((name.to_string(), w.start..w.start + name.len()));
            }
        }
    }
    out
}

pub fn wanted(text: &str, byte: usize) -> Option<(Wanted, usize)> {
    let ls = text[..byte].rfind('\n').map_or(0, |i| i + 1);
    if text[ls..byte].trim_start().starts_with('#') {
        return None;
    }
    let all = parse(text);
    let i = all.iter().rev().find(|i| i.range.start <= byte);
    // On a line of its own, or after an instruction that ended.
    let own_line = i.is_none_or(|i| byte <= i.name_range.end || (byte > i.range.end && text[i.range.end..byte].contains('\n') && !text[..i.range.end].ends_with(escape_char(text))));
    if own_line {
        let word = text[ls..byte].trim_start();
        return word.chars().all(|c| c.is_ascii_alphabetic()).then(|| (Wanted::Instruction, byte - word.len()));
    }
    let i = i?;
    if i.heredoc.as_ref().is_some_and(|h| h.contains(&byte)) {
        return None;
    }
    let from = text[..byte].rfind(char::is_whitespace).map_or(0, |k| k + text[k..].chars().next().map_or(1, char::len_utf8));
    let word = &text[from.max(i.name_range.end)..byte];
    if let Some(d) = word.rfind('$') {
        let name = word[d + 1..].trim_start_matches('{');
        if name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            let mut names: Vec<String> = variables(text, &all, i.range.start).into_iter().map(|v| v.0).collect();
            names.sort();
            names.dedup();
            return Some((Wanted::Variable(names), byte - name.len()));
        }
    }
    let before: Vec<&Range<usize>> = i.words.iter().filter(|w| w.end <= from).collect();
    let plain = before.iter().filter(|w| !text[(**w).clone()].starts_with("--")).count();
    let stage_names = |before: usize| -> Vec<String> {
        let all = stages(text, &all);
        all.into_iter().filter(|s| s.start < before).filter_map(|s| s.name.map(|n| n.0)).collect()
    };
    let current = all.iter().rev().find(|f| f.name == "FROM" && f.range.start <= i.range.start).map_or(0, |f| f.range.start);
    if let Some(v) = word.strip_prefix("--from=").filter(|_| i.name == "COPY") {
        return Some((Wanted::From(stage_names(current)), byte - v.len()));
    }
    if word.starts_with("--") && !word.contains('=') && plain == 0 {
        return Some((Wanted::Flag(i.name.clone()), byte - word.len()));
    }
    match i.name.as_str() {
        "FROM" if plain == 0 => Some((Wanted::Image(stage_names(i.range.start)), byte - word.len())),
        "COPY" | "ADD" if before.iter().all(|w| !text[(**w).clone()].starts_with("--from=")) => {
            let path = word.trim_start_matches(['[', '"']);
            let dir = path.rfind('/').map_or("", |k| &path[..k + 1]);
            // The last word is a place in the image, but nobody knows yet which is the last.
            (!path.starts_with('/')).then(|| (Wanted::File(dir.to_string()), byte - (path.len() - dir.len())))
        }
        _ => None,
    }
}

// --- What a name points at ----------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Another place in the file.
    Here(Range<usize>),
    /// A path of the build context.
    File(String),
}

pub fn target(text: &str, byte: usize) -> Option<Target> {
    let all = parse(text);
    let on = |r: &Range<usize>| (r.start..=r.end).contains(&byte);
    let i = all.iter().find(|i| on(&i.range))?;
    let stages = stages(text, &all);
    let stage = |name: &str, before: usize| {
        let mut known = stages.iter().filter(|s| s.start < before);
        match name.parse::<usize>() {
            Ok(n) => known.nth(n).map(|s| s.image.clone()),
            Err(_) => known.filter_map(|s| s.name.as_ref()).find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, r)| r.clone()),
        }
    };
    if let Some(v) = flag(text, i, "from").filter(on) {
        return stage(&text[v], i.range.start).map(Target::Here);
    }
    if let Some(s) = stages.iter().find(|s| on(&s.image)) {
        if let Some(r) = stage(&text[s.image.clone()], s.start) {
            return Some(Target::Here(r));
        }
    }
    if let Some((_, p)) = files(text, &all).into_iter().find(|(r, _)| on(r)) {
        return Some(Target::File(p));
    }
    // `$NAME`, `${NAME:-x}`.
    let word = i.words.iter().find(|w| on(w))?;
    let t = &text[word.clone()];
    let at = byte - word.start;
    let (d, name) = t.match_indices('$').rev().find(|(d, _)| *d <= at).map(|(d, _)| {
        let rest = t[d + 1..].trim_start_matches('{');
        (d, &rest[..rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len())])
    })?;
    if name.is_empty() || at > d + 2 + name.len() {
        return None;
    }
    variables(text, &all, i.range.start).into_iter().rev().find(|(n, _)| n == name).map(|(_, r)| Target::Here(r))
}

/// The instruction whose name is at `byte`, and what it does.
pub fn describe(text: &str, byte: usize) -> Option<(&'static str, &'static str)> {
    let i = parse(text).into_iter().find(|i| (i.name_range.start..=i.name_range.end).contains(&byte))?;
    INSTRUCTIONS.iter().find(|(n, _)| *n == i.name).copied()
}

// --- Colours ------------------------------------------------------------------------------

/// The colours of `bytes`: instructions, flags, strings, variables, numbers, comments.
pub fn highlight(text: &str, bytes: Range<usize>) -> Vec<Span> {
    let mut out = Vec::new();
    let mut at = 0;
    let all = parse(text);
    let bodies: Vec<&Range<usize>> = all.iter().filter_map(|i| i.heredoc.as_ref()).collect();
    for raw in text.split_inclusive('\n') {
        let start = at;
        at += raw.len();
        if at <= bytes.start {
            continue;
        }
        if start >= bytes.end {
            break;
        }
        let t = raw.trim();
        if t.starts_with('#') && !bodies.iter().any(|b| b.contains(&start)) {
            let from = start + raw.len() - raw.trim_start().len();
            out.push(Span { range: from..from + t.len(), kind: Highlight::Comment });
        }
    }
    for i in all.iter().filter(|i| i.range.end > bytes.start && i.range.start < bytes.end) {
        if INSTRUCTIONS.iter().any(|(n, _)| *n == i.name) {
            out.push(Span { range: i.name_range.clone(), kind: Highlight::Keyword });
        }
        for w in &i.words {
            let t = &text[w.clone()];
            if i.name == "FROM" && t.eq_ignore_ascii_case("as") {
                out.push(Span { range: w.clone(), kind: Highlight::Keyword });
                continue;
            }
            if t.starts_with("--") && i.name != "RUN" || t.starts_with("--mount=") {
                let end = t.find('=').unwrap_or(t.len());
                out.push(Span { range: w.start..w.start + end, kind: Highlight::Property });
            } else if !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()) {
                out.push(Span { range: w.clone(), kind: Highlight::Number });
            }
            word_colors(t, w.start, &mut out);
        }
    }
    out.retain(|s| s.range.start < bytes.end && s.range.end > bytes.start);
    out.sort_by_key(|s| (s.range.start, std::cmp::Reverse(s.range.end)));
    out
}

/// Strings, and variables outside single quotes.
fn word_colors(t: &str, at: usize, out: &mut Vec<Span>) {
    let mut quote: Option<(char, usize)> = None;
    let mut vars = Vec::new();
    for (i, c) in t.char_indices() {
        match (quote, c) {
            (Some((q, from)), _) if c == q => {
                out.push(Span { range: at + from..at + i + 1, kind: Highlight::String });
                quote = None;
            }
            (None, '"' | '\'') => quote = Some((c, i)),
            (Some(('\'', _)), _) => {}
            (_, '$') => {
                let rest = &t[i + 1..];
                let braces = rest.starts_with('{');
                let len = if braces { rest.find('}').map(|e| e + 1) } else { None };
                let len = len.unwrap_or_else(|| rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len()));
                if len > 0 {
                    vars.push(Span { range: at + i..at + i + 1 + len, kind: Highlight::Constant });
                }
            }
            _ => {}
        }
    }
    out.extend(vars);
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "# syntax=docker/dockerfile:1\nARG PY=3.12\nFROM python:${PY} AS base\nENV A=1 \\\n    # note\n    B=\"x y\"\nWORKDIR /app\nCOPY --chown=1:1 req.txt src/ ./\nRUN <<EOF\npip install x\nFROM y\nEOF\n\nFROM base as run\nCOPY --from=base /app /app\nCMD [\"python\", \"-m\", \"app\"]\n";

    fn whats(t: &str) -> Vec<(String, What)> {
        check(t).into_iter().map(|p| (t[p.range].to_string(), p.what)).collect()
    }

    #[test]
    fn instructions() {
        let all = parse(DOC);
        assert_eq!(all.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["ARG", "FROM", "ENV", "WORKDIR", "COPY", "RUN", "FROM", "COPY", "CMD"]);
        assert_eq!(all[2].words.iter().map(|w| &DOC[w.clone()]).collect::<Vec<_>>(), ["A=1", "B=\"x y\""]);
        assert!(DOC[all[5].range.clone()].ends_with("EOF"));
        assert_eq!(files(DOC, &all).into_iter().map(|f| f.1).collect::<Vec<_>>(), ["req.txt", "src/"]);
        assert_eq!(whats(DOC), vec![]);
        // CRLF, and the other escape character.
        let t = "# escape=`\r\nFROM a:1\r\nRUN dir `\r\n  c:\\x\\\r\nCOPY [\"a b\", \"/x\"]\r\n";
        assert_eq!(parse(t).len(), 3);
        assert_eq!(files(t, &parse(t)), [(t.find("a b").unwrap()..t.find("a b").unwrap() + 3, "a b".to_string())]);
    }

    #[test]
    fn mistakes() {
        assert_eq!(whats("RUN x\nFROM a:1\nCOPPY a b\n"), [("RUN".into(), What::BeforeFrom("RUN".into())), ("COPPY".into(), What::UnknownInstruction("COPPY".into()))]);
        assert_eq!(whats("FROM python\nFROM r.io:5000/a:latest\nFROM scratch\nFROM a@sha256:1\nFROM $X\n"), [("python".into(), What::Latest("python".into())), ("r.io:5000/a:latest".into(), What::Latest("r.io:5000/a".into()))]);
        assert_eq!(
            whats("FROM a:1 AS one\nCOPY --from=two x y\nCOPY --from=1 x y\nCOPY --from=nginx:1 x y\nFROM b:1 AS two\nCOPY --from=0 x y\nFROM c:1 AS one\n"),
            [("two".into(), What::StageLater("two".into())), ("1".into(), What::NoStage("1".into())), ("one".into(), What::StageTwice("one".into()))]
        );
        assert_eq!(whats("FROM a:1\nCMD python app.py\nCMD ['a']\n"), [("CMD".into(), What::ShellForm("CMD".into())), ("CMD".into(), What::OnlyLast("CMD".into())), ("['a']".into(), What::SingleQuotes)]);
        assert_eq!(whats("FROM a:1\nENTRYPOINT [\"echo\", \"$HOME\"]\nCMD [\"sh\", \"-c\", \"echo $HOME\"]\n"), [("\"$HOME\"]".into(), What::NoVariables)]);
        assert_eq!(whats("FROM a:1\nRUN cd /app\nRUN cd /app && make\n"), [("cd /app".into(), What::LostCd)]);
        assert_eq!(whats(""), vec![]);
        assert_eq!(whats("# only a comment"), vec![]);
    }

    #[test]
    fn completion() {
        let at = |t: &str| {
            let b = t.find('¦').unwrap();
            wanted(&t.replace('¦', ""), b).map(|(w, s)| (w, t[s..b].to_string()))
        };
        assert_eq!(at("¦"), Some((Wanted::Instruction, "".into())));
        assert_eq!(at("FROM a\nCO¦"), Some((Wanted::Instruction, "CO".into())));
        assert_eq!(at("FROM a AS b\nFROM ¦"), Some((Wanted::Image(vec!["b".into()]), "".into())));
        assert_eq!(at("FROM a AS b\nFROM c AS d\nCOPY --from=¦"), Some((Wanted::From(vec!["b".into()]), "".into())));
        assert_eq!(at("FROM a\nCOPY --ch¦"), Some((Wanted::Flag("COPY".into()), "--ch".into())));
        assert_eq!(at("FROM a\nCOPY src/ma¦ /x"), Some((Wanted::File("src/".into()), "ma".into())));
        assert_eq!(at("FROM a\nCOPY a \\\n  b¦"), Some((Wanted::File("".into()), "b".into())));
        assert_eq!(at("ARG X=1\nFROM a:${¦}"), Some((Wanted::Variable(vec!["X".into()]), "".into())));
        assert_eq!(at("FROM a\nRUN ec¦"), None);
        assert_eq!(at("# FR¦"), None);
        assert_eq!(at("FROM a\nCOPY --from=b ¦"), None);
    }

    #[test]
    fn names_point_somewhere() {
        let at = |s: &str| match target(DOC, DOC.find(s).unwrap() + s.len()) {
            Some(Target::Here(r)) => DOC[r.start..].lines().next().unwrap().to_string(),
            Some(Target::File(f)) => format!("file {f}"),
            None => "-".into(),
        };
        assert_eq!(at("--from=ba"), "base");
        assert_eq!(at("\nFROM ba"), "base");
        assert_eq!(at("${P"), "PY=3.12");
        assert_eq!(at("req.t"), "file req.txt");
        assert_eq!(at("WORKDIR /a"), "-");
        assert_eq!(describe(DOC, DOC.find("WORKDIR").unwrap()).unwrap().0, "WORKDIR");
    }

    #[test]
    fn colours() {
        let t = "FROM a:$X as b\n# й\nENV A=\"q $B\"\nEXPOSE 80\n";
        let got: Vec<(&str, Highlight)> = highlight(t, 0..t.len()).into_iter().map(|s| (&t[s.range], s.kind)).collect();
        assert_eq!(
            got,
            [
                ("FROM", Highlight::Keyword),
                ("$X", Highlight::Constant),
                ("as", Highlight::Keyword),
                ("# й", Highlight::Comment),
                ("ENV", Highlight::Keyword),
                ("\"q $B\"", Highlight::String),
                ("$B", Highlight::Constant),
                ("EXPOSE", Highlight::Keyword),
                ("80", Highlight::Number)
            ]
        );
        assert!(highlight(t, 16..18).len() == 1);
    }

    #[test]
    fn odd_text_does_no_harm() {
        for t in ["FROM", "FROM \\", "COPY --from= ", "RUN <<", "RUN <<A\nx", "$", "FROM $", "\"", "CMD [", "é ü\n🙂", "ENV\nARG =", "COPY [ ] ["] {
            for b in (0..=t.len()).filter(|&b| t.is_char_boundary(b)) {
                let _ = (wanted(t, b), target(t, b), describe(t, b));
            }
            check(t);
            highlight(t, 0..t.len());
        }
    }
}
