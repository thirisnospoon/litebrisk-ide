//! The command line: `:` commands (`:help cmdline`) and the prompts of `/` and `?`.

use crate::command::{Op, Request};
use crate::go::compile;
use crate::key::{latin_name, Key};
use crate::pattern::{expand, Case, Pattern};
use crate::register::{Kind, Register, Taken};
use crate::{Done, Fail, Host, Mode, Notice, Shared, View, Vim, MAX_RUN};
use std::ops::Range;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    Command,
    Search { forward: bool },
}

/// The line being typed after `:`, `/` or `?`.
#[derive(Clone, Debug)]
pub struct Prompt {
    pub kind: PromptKind,
    pub text: String,
    /// The caret, in characters.
    pub caret: usize,
    /// The first match of the pattern typed so far, to show before Enter.
    pub found: Option<Range<usize>>,
    /// The place in the history, and the line that was typed before looking there.
    recall: Option<(usize, String)>,
}

/// How many command lines and searches are remembered.
const HISTORY: usize = 100;
/// How long looking for the match to show may hold up the next key.
const PREVIEW_TIME: Duration = Duration::from_millis(6);

impl Prompt {
    pub(crate) fn new(kind: PromptKind) -> Self {
        Self { kind, text: String::new(), caret: 0, found: None, recall: None }
    }

    pub fn sign(&self) -> char {
        match self.kind {
            PromptKind::Command => ':',
            PromptKind::Search { forward: true } => '/',
            PromptKind::Search { forward: false } => '?',
        }
    }

    /// The search pattern as typed so far, when it is a valid one.
    pub fn pattern(&self, case: Case) -> Option<Pattern> {
        (self.kind != PromptKind::Command && !self.text.is_empty()).then(|| Pattern::new(&self.text, case).ok()).flatten()
    }

    fn byte(&self, at: usize) -> usize {
        self.text.char_indices().nth(at).map_or(self.text.len(), |(i, _)| i)
    }

    pub(crate) fn insert(&mut self, s: &str) {
        let at = self.byte(self.caret);
        self.text.insert_str(at, s);
        self.caret += s.chars().count();
    }

    fn remove(&mut self, from: usize) {
        let r = self.byte(from)..self.byte(self.caret);
        self.text.replace_range(r, "");
        self.caret = from;
    }

    fn slot(&self) -> usize {
        usize::from(self.kind != PromptKind::Command)
    }

    /// Up and Down: the earlier lines that begin like what was typed.
    fn recall(&mut self, history: &[String], older: bool) {
        let (at, typed) = self.recall.clone().unwrap_or((history.len(), self.text.clone()));
        let found = if older {
            (0..at).rev().find(|&i| history[i].starts_with(&typed))
        } else {
            (at + 1..history.len()).find(|&i| history[i].starts_with(&typed))
        };
        match found {
            Some(i) => self.text = history[i].clone(),
            None if older => return,
            None => self.text = typed.clone(),
        }
        self.recall = Some((found.unwrap_or(history.len()), typed));
        self.caret = self.text.chars().count();
    }
}

/// The last `:s`, for `&`, `g&` and `:s` alone.
#[derive(Clone)]
pub struct Substitute {
    pattern: Pattern,
    with: String,
    flags: Flags,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Flags {
    all: bool,
    confirm: bool,
    count_only: bool,
    quiet: bool,
    case: Option<bool>,
}

/// `:s///c`: the places still to ask about.
pub struct Confirm {
    /// The matches and what each becomes, from the last to the first.
    left: Vec<(Range<usize>, String)>,
    /// How much longer the text got before the next match.
    moved: isize,
    done: usize,
    lines: Vec<usize>,
    undo: u64,
}

impl Confirm {
    /// The match that is asked about, and its replacement.
    pub fn current(&self) -> Option<(Range<usize>, &str)> {
        self.left.last().map(|(r, s)| (r.start.saturating_add_signed(self.moved)..r.end.saturating_add_signed(self.moved), s.as_str()))
    }
}

/// A command line read up to its command's name.
pub struct Ex<'a> {
    /// Lines, both included; None when none were given.
    range: Option<(usize, usize)>,
    name: String,
    bang: bool,
    args: &'a str,
}

/// The part of `s` up to an unescaped `sep`, and what follows it.
fn split_at_sep(s: &str, sep: char) -> (String, Option<&str>) {
    let mut out = String::new();
    let mut it = s.char_indices();
    while let Some((i, c)) = it.next() {
        if c == sep {
            return (out, Some(&s[i + c.len_utf8()..]));
        }
        out.push(c);
        if c == '\\' {
            if let Some((_, n)) = it.next() {
                if n == sep {
                    out.pop();
                }
                out.push(n);
            }
        }
    }
    (out, None)
}

/// Whether `name` is `full` cut to at least the letters before the `[`: `w[rite]`.
fn is(name: &str, spec: &str) -> bool {
    let (short, rest) = spec.split_once('[').unwrap_or((spec, ""));
    let full = format!("{short}{}", rest.trim_end_matches(']'));
    name.len() >= short.len() && full.starts_with(name)
}

impl Vim {
    /// A key while the command line or a search is typed.
    pub(crate) fn prompt_key(&mut self, key: Key, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let done = self.edit_prompt(key, host, shared);
        if let Some(p) = &mut self.prompt {
            p.found = match p.kind {
                PromptKind::Search { forward } if !p.text.is_empty() && shared.playing.is_empty() => p.pattern(shared.options.case).and_then(|re| {
                    let until = Instant::now() + PREVIEW_TIME;
                    re.find(&View::new(host.buffer()), self.cur, forward, Some(until)).map(|(m, _)| m)
                }),
                _ => None,
            };
        }
        done
    }

    fn edit_prompt(&mut self, key: Key, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let Some(p) = &mut self.prompt else { return Ok(()) };
        match key {
            Key::Char { typed, .. } => p.insert(typed.encode_utf8(&mut [0; 4])),
            Key::Tab => p.insert("\t"),
            Key::Left => p.caret = p.caret.saturating_sub(1),
            Key::Right => p.caret = (p.caret + 1).min(p.text.chars().count()),
            Key::Home | Key::Ctrl('b') => p.caret = 0,
            Key::End | Key::Ctrl('e') => p.caret = p.text.chars().count(),
            Key::Up | Key::Ctrl('p') => p.recall(&shared.history[p.slot()], true),
            Key::Down | Key::Ctrl('n') => p.recall(&shared.history[p.slot()], false),
            Key::Delete if p.caret < p.text.chars().count() => {
                p.caret += 1;
                p.remove(p.caret - 1);
            }
            Key::Ctrl('u') => p.remove(0),
            Key::Ctrl('w') => {
                let before: Vec<char> = p.text.chars().take(p.caret).collect();
                let end = before.iter().rposition(|c| !c.is_whitespace()).map_or(0, |i| i + 1);
                let word = |c: char| c.is_alphanumeric() || c == '_';
                let kind = end.checked_sub(1).map(|i| word(before[i]));
                let n = before[..end].iter().rev().take_while(|c| !c.is_whitespace() && Some(word(**c)) == kind).count();
                p.remove(end - n);
            }
            Key::Backspace | Key::Ctrl('h') if !p.text.is_empty() => {
                if p.caret > 0 {
                    p.remove(p.caret - 1);
                }
            }
            Key::Esc | Key::Backspace | Key::Ctrl('h' | 'c') => {
                self.prompt = None;
                self.pending.clear();
            }
            Key::Enter => return self.prompt_done(host, shared),
            _ => {}
        }
        Ok(())
    }

    fn prompt_done(&mut self, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let Some(p) = self.prompt.take() else { return Ok(()) };
        if !p.text.is_empty() {
            let h = &mut shared.history[p.slot()];
            h.retain(|x| *x != p.text);
            h.push(p.text.clone());
            if h.len() > HISTORY {
                h.remove(0);
            }
        }
        if p.kind == PromptKind::Command {
            shared.registers.set_special(':', &p.text);
            return self.command_line(&p.text, host, shared);
        }
        // The pattern goes on as keys of the command that asked for it.
        self.pending.extend(p.text.chars().map(Key::char).chain([Key::Enter]));
        let events = shared.events.len();
        self.advance(host, shared);
        if shared.events[events..].iter().any(|e| matches!(e, crate::Event::Tell(_))) {
            return Err(Fail);
        }
        Ok(())
    }

    /// Run one line of `:` commands as one undo step.
    fn command_line(&mut self, line: &str, host: &mut dyn Host, shared: &mut Shared) -> Done {
        host.buffer_mut().break_undo_group();
        let undo = host.buffer().undo_state();
        let r = self.ex(line, host, shared);
        if let Some(c) = &mut self.confirm {
            c.undo = undo;
        } else if self.session.is_none() {
            host.buffer_mut().merge_undo_since(undo);
            host.buffer_mut().break_undo_group();
        }
        r
    }

    /// One address of a range; None when there is none.
    fn address<'a>(&self, s: &'a str, from: usize, v: &View, shared: &mut Shared) -> Result<(Option<usize>, &'a str), Fail> {
        let s = s.trim_start();
        let mut it = s.chars();
        let c = it.next();
        let number = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (mut at, mut rest) = match c {
            Some('0'..='9') => {
                let n = number(s);
                // `:0` is before the first line: for `:m` and `:t` only, else it is line 1.
                (Some(s[..n].parse::<usize>().map_err(|_| Fail)?), &s[n..])
            }
            Some('.') => (Some(from + 1), it.as_str()),
            Some('$') => (Some(v.last_line() + 1), it.as_str()),
            Some('\'') => {
                let name = it.next().ok_or(Fail)?;
                let p = self.mark(name, v).ok_or_else(|| {
                    shared.tell(Notice::NoMark(name));
                    Fail
                })?;
                (Some(v.line_of(p) + 1), it.as_str())
            }
            Some(sep @ ('/' | '?')) => {
                let (pat, rest) = split_at_sep(it.as_str(), sep);
                let p = if pat.is_empty() { shared.search.as_ref().map(|(p, _)| p.clone()).ok_or(Fail)? } else { compile(&pat, shared)? };
                let forward = sep == '/';
                let start = if forward { v.eol(from) } else { v.start(from) };
                let (m, _) = p.find(v, start, forward, None).ok_or_else(|| {
                    shared.tell(Notice::NotFound(pat));
                    Fail
                })?;
                (Some(v.line_of(m.start) + 1), rest.unwrap_or(""))
            }
            _ => (None, s),
        };
        while let Some(sign @ ('+' | '-')) = rest.chars().next() {
            let n = number(&rest[1..]);
            let by = if n == 0 { 1 } else { rest[1..1 + n].parse::<usize>().map_err(|_| Fail)? };
            let base = at.unwrap_or(from + 1);
            at = Some(if sign == '+' { base.saturating_add(by) } else { base.checked_sub(by).ok_or(Fail)? });
            rest = &rest[1 + n..];
        }
        Ok((at, rest))
    }

    /// Lines are counted from 1 here; 0 is the place before the first.
    fn parse_ex<'a>(&self, line: &'a str, host: &dyn Host, shared: &mut Shared) -> Result<(Ex<'a>, Option<(usize, usize)>), Fail> {
        let v = View::new(host.buffer());
        let mut s = line.trim_start_matches([' ', '\t', ':']);
        let mut from = v.line_of(self.cur);
        let mut lines: Option<(usize, usize)> = None;
        if let Some(rest) = s.strip_prefix('%') {
            lines = Some((1, v.last_line() + 1));
            s = rest;
        } else {
            let (first, rest) = self.address(s, from, &v, shared)?;
            s = rest.trim_start();
            if let Some(a) = first {
                lines = Some((a, a));
            }
            while let Some(sep @ (',' | ';')) = s.chars().next() {
                let a = lines.map_or(from + 1, |l| l.1);
                if sep == ';' {
                    from = a.saturating_sub(1).min(v.last_line());
                }
                let (second, rest) = self.address(&s[1..], from, &v, shared)?;
                s = rest.trim_start();
                lines = Some((a, second.unwrap_or(from + 1)));
            }
        }
        if let Some((a, z)) = &mut lines {
            if *a > *z {
                std::mem::swap(a, z);
            }
            if *z > v.last_line() + 1 {
                return Err(self.tell(Notice::BadRange, shared));
            }
        }
        let s = s.trim_start();
        // A name is letters; `:s#a#b#`, `:&&`, `:>` are not separated from what follows.
        let word = s.len() - s.trim_start_matches(char::is_alphabetic).len();
        let mut n = if word == 0 { s.chars().next().map_or(0, char::len_utf8) } else { word };
        if s.starts_with("&&") {
            n = 2;
        }
        let name = latin_name(&s[..n]);
        let rest = &s[n..];
        // `:ka`: one letter commands with their argument joined.
        let (bang, args) = match rest.strip_prefix('!') {
            Some(r) if word > 0 => (true, r),
            _ => (false, rest),
        };
        let range = lines.map(|(a, z)| (a.max(1) - 1, z.max(1) - 1));
        Ok((Ex { range, name, bang, args: args.trim() }, lines))
    }

    fn tell(&self, n: Notice, shared: &mut Shared) -> Fail {
        shared.tell(n);
        Fail
    }

    /// Run one `:` command.
    fn ex(&mut self, line: &str, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let (cmd, given) = self.parse_ex(line, host, shared)?;
        let Ex { range, bang, args, .. } = cmd;
        let name = cmd.name.as_str();
        let v = View::new(host.buffer());
        let here = v.line_of(self.cur);
        let last = v.last_line();
        let (first, end) = range.unwrap_or((here, here));
        let to_line = |l: usize| v.first_nonblank(l.min(last));
        let mut ask = |r: Request| {
            shared.ask(r);
            Ok(())
        };
        match name {
            "" => {
                if given.is_some() {
                    let from = self.cur;
                    self.settle(to_line(end));
                    self.jump_from(from, self.cur, host, shared);
                }
                Ok(())
            }
            n if is(n, "w[rite]") || is(n, "up[date]") => {
                if !args.is_empty() || given.is_some_and(|g| g != (1, last + 1)) {
                    return Err(self.tell(Notice::Unsupported(line.trim().into()), shared));
                }
                ask(Request::Save)
            }
            n if is(n, "wq") || is(n, "x[it]") || is(n, "exi[t]") => {
                ask(Request::Save)?;
                ask(Request::Close { force: false })
            }
            n if is(n, "q[uit]") || is(n, "clo[se]") || is(n, "bd[elete]") => ask(Request::Close { force: bang }),
            n if is(n, "wa[ll]") => ask(Request::SaveAll),
            n if is(n, "qa[ll]") || is(n, "quita[ll]") => ask(Request::CloseAll { force: bang }),
            n if is(n, "wqa[ll]") || is(n, "xa[ll]") => {
                ask(Request::SaveAll)?;
                ask(Request::CloseAll { force: false })
            }
            n if (is(n, "e[dit]") || is(n, "tabe[dit]") || n == "tabnew") && !args.is_empty() => ask(Request::Open(args.into())),
            n if is(n, "vs[plit]") => ask(Request::SplitRight).and_then(|()| if args.is_empty() { Ok(()) } else { ask(Request::Open(args.into())) }),
            n if is(n, "sp[lit]") => ask(Request::SplitDown).and_then(|()| if args.is_empty() { Ok(()) } else { ask(Request::Open(args.into())) }),
            n if is(n, "on[ly]") => ask(Request::OnlySplit),
            n if is(n, "tabn[ext]") || is(n, "bn[ext]") => ask(args.parse().map_or(Request::NextTab, Request::Tab)),
            n if is(n, "tabp[revious]") || is(n, "tabN[ext]") || is(n, "bp[revious]") || is(n, "bN[ext]") => ask(Request::PreviousTab),
            n if is(n, "u[ndo]") => ask(Request::Undo(1)),
            n if is(n, "red[o]") => ask(Request::Redo(1)),
            n if is(n, "noh[lsearch]") => {
                shared.search_hidden = true;
                Ok(())
            }
            n if is(n, "se[t]") => self.set(args, shared),
            n if is(n, "s[ubstitute]") => self.substitute(args, range.unwrap_or((here, here)), host, shared),
            "&" => self.substitute(args, range.unwrap_or((here, here)), host, shared),
            "&&" => {
                let old = shared.substitute.clone().ok_or_else(|| self.tell(Notice::NoPattern, shared))?;
                self.run_substitute(old, (first, end), host, shared)
            }
            n if is(n, "g[lobal]") || is(n, "v[global]") => self.global(args, bang != n.starts_with('v'), range.unwrap_or((0, last)), host, shared),
            n if is(n, "norm[al]") => {
                let lines: Vec<usize> = if range.is_some() { (first..=end).collect() } else { vec![here] };
                let keys = Key::parse(args);
                if range.is_none() {
                    return self.normal(&keys, host, shared);
                }
                self.on_lines(lines, host, shared, |vim, host, shared| vim.normal(&keys, host, shared))
            }
            n if is(n, "d[elete]") || is(n, "y[ank]") => {
                // `:d x 3`: a register, and a number of lines from the last line of the range.
                let mut words = args.split_whitespace().peekable();
                let register = words.next_if(|w| w.len() == 1 && !w.starts_with(|c: char| c.is_ascii_digit())).and_then(|w| w.chars().next());
                let (first, end) = match words.next().map(str::parse::<usize>) {
                    Some(Ok(n)) if n > 0 => (end, (end + n - 1).min(last)),
                    Some(_) => return Err(self.tell(Notice::UnknownCommand(line.trim().into()), shared)),
                    None => (first, end),
                };
                let delete = n.starts_with('d');
                let caret = self.cur;
                self.lines_command(if delete { Op::Delete } else { Op::Yank }, (first, end), register, 1, host, shared)?;
                if !delete {
                    self.settle(caret);
                }
                Ok(())
            }
            n if is(n, "j[oin]") => {
                let r = if range.is_some_and(|(a, z)| z > a) { (first, end) } else { (end, (end + 1).min(last)) };
                self.join(r.0, r.1, !bang, host, shared)
            }
            ">" | "<" => {
                let more = args.chars().take_while(|c| *c == name.chars().next().unwrap_or('>')).count();
                self.lines_command(if name == ">" { Op::Indent } else { Op::Dedent }, (first, end), None, more + 1, host, shared)?;
                let v = View::new(host.buffer());
                self.settle(v.first_nonblank(end));
                Ok(())
            }
            n if is(n, "pu[t]") => {
                let reg = args.chars().next();
                let text = if shared.registers.is_clipboard(reg) { host.clipboard().map(|t| shared.registers.clipboard_register(t)) } else { shared.registers.get(reg).cloned() };
                let mut text = text.ok_or_else(|| self.tell(Notice::EmptyRegister(reg.unwrap_or('"')), shared))?.text;
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                let count = text.matches('\n').count();
                // `:0put` is before the first line.
                let at = if bang || given == Some((0, 0)) { first } else { end + 1 };
                self.put_lines(at, &text, false, host, shared)?;
                let v = View::new(host.buffer());
                self.settle(v.first_nonblank((at + count - 1).min(v.last_line())));
                Ok(())
            }
            n if is(n, "co[py]") || n == "t" || is(n, "m[ove]") => {
                let (to, rest) = self.address(args, here, &v, shared)?;
                let to = to.filter(|t| *t <= last + 1 && rest.trim().is_empty()).ok_or_else(|| self.tell(Notice::BadRange, shared))?;
                self.copy_or_move((first, end), to, n.starts_with('m'), host, shared)
            }
            "k" | "ma" | "mark" => match args.chars().next().filter(char::is_ascii_alphabetic) {
                Some(c) => {
                    self.marks.insert(c, v.start(end));
                    Ok(())
                }
                None => Err(self.tell(Notice::UnknownCommand(line.trim().into()), shared)),
            },
            n if is(n, "sor[t]") => self.sort(range.unwrap_or((0, last)), bang, args, host, shared),
            "!" | "sh" | "terminal" => Err(self.tell(Notice::Unsupported(line.trim().into()), shared)),
            _ => Err(self.tell(Notice::UnknownCommand(line.trim().into()), shared)),
        }
    }

    fn lines_command(&mut self, op: Op, (first, last): (usize, usize), register: Option<char>, times: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let start = View::new(host.buffer()).start(first);
        let taken = Taken { register, delete: op == Op::Delete, big: false };
        self.apply(op, crate::edit::Extent::Lines(first, last), None, taken, start, times, host, shared)
    }

    fn copy_or_move(&mut self, (first, last): (usize, usize), to: usize, cut: bool, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let v = View::new(host.buffer());
        let n = last - first + 1;
        let mut text = v.slice(v.start(first)..v.whole(last).end);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        if !cut {
            self.put_lines(to, &text, false, host, shared)?;
            let v = View::new(host.buffer());
            self.settle(v.first_nonblank(to + n - 1));
            return Ok(());
        }
        if (first + 1..=last).contains(&to) {
            return Err(self.tell(Notice::BadRange, shared));
        }
        if to == first || to == last + 1 {
            self.settle(v.first_nonblank(last));
            return Ok(());
        }
        // One edit over all the lines between: they change places.
        let (a, z) = (first.min(to), (last + 1).max(to) - 1);
        let r = v.start(a)..v.eol(z);
        let mut lines: Vec<String> = (a..=z).map(|l| v.line(l)).collect();
        if to < first {
            lines.rotate_right(n);
        } else {
            lines.rotate_left(n);
        }
        self.replace_lines(r, lines, host, shared)?;
        let v = View::new(host.buffer());
        self.settle(v.first_nonblank(if to < first { to + n - 1 } else { to - 1 }));
        Ok(())
    }

    fn replace_lines(&self, r: Range<usize>, lines: Vec<String>, host: &mut dyn Host, shared: &mut Shared) -> Done {
        if !host.editable() {
            return Err(self.tell(Notice::ReadOnly, shared));
        }
        host.buffer_mut().replace_ranges(vec![(r, lines.join("\n"))]);
        Ok(())
    }

    fn sort(&mut self, (first, last): (usize, usize), reverse: bool, args: &str, host: &mut dyn Host, shared: &mut Shared) -> Done {
        if !args.chars().all(|c| matches!(c, 'u' | 'i' | 'n' | ' ')) {
            return Err(self.tell(Notice::Unsupported(format!("sort {args}")), shared));
        }
        let v = View::new(host.buffer());
        let mut lines: Vec<String> = (first..=last).map(|l| v.line(l)).collect();
        let fold = args.contains('i');
        let key = |s: &String| if fold { s.to_lowercase() } else { s.clone() };
        if args.contains('n') {
            // By the first number of the line; lines without one come first.
            let number = |s: &String| {
                let at = s.find(|c: char| c.is_ascii_digit())?;
                let digits: String = s[at..].chars().take_while(char::is_ascii_digit).collect();
                let n = digits.parse::<i128>().ok()?;
                Some(if s[..at].ends_with('-') { -n } else { n })
            };
            lines.sort_by_cached_key(number);
        } else {
            lines.sort_by_cached_key(key);
        }
        if reverse {
            lines.reverse();
        }
        if args.contains('u') {
            lines.dedup_by_key(|s| key(s));
        }
        self.replace_lines(v.start(first)..v.eol(last), lines, host, shared)?;
        let v = View::new(host.buffer());
        self.settle(v.first_nonblank(first));
        Ok(())
    }

    fn set(&mut self, args: &str, shared: &mut Shared) -> Done {
        for word in args.split_whitespace() {
            let (name, ask) = match word.strip_suffix('?') {
                Some(n) => (n, true),
                None => (word, false),
            };
            let (name, value) = if let Some(n) = name.strip_prefix("no") { (n, Some(false)) } else { (name, Some(true)) };
            let (name, value) = match (name.strip_prefix("inv"), name.strip_suffix('!')) {
                (Some(n), _) | (_, Some(n)) => (n, None),
                _ => (name, value),
            };
            let mut case = shared.options.case;
            let flag = match name {
                "ignorecase" | "ic" => &mut case.ignore,
                "smartcase" | "scs" => &mut case.smart,
                "hlsearch" | "hls" => &mut shared.options.highlight,
                _ => {
                    let request = match (name, value) {
                        ("number" | "nu", Some(on)) => Request::LineNumbers(on),
                        ("relativenumber" | "rnu", Some(on)) => Request::RelativeNumbers(on),
                        ("wrap", Some(on)) => Request::SoftWrap(on),
                        _ => return Err(self.tell(Notice::UnknownOption(word.into()), shared)),
                    };
                    if ask {
                        return Err(self.tell(Notice::UnknownOption(word.into()), shared));
                    }
                    shared.ask(request);
                    continue;
                }
            };
            if ask {
                let text = format!("{}{name}", if *flag { "" } else { "no" });
                shared.tell(Notice::Option(text));
                continue;
            }
            *flag = value.unwrap_or(!*flag);
            if case != shared.options.case {
                shared.set_case(case);
            }
            shared.search_hidden = false;
        }
        Ok(())
    }

    /// Keys as typed in normal mode; an unfinished command or insert mode ends with them.
    fn normal(&mut self, keys: &[Key], host: &mut dyn Host, shared: &mut Shared) -> Done {
        // The steps go through the same door as a macro's: insert mode types by itself.
        let steps: std::rc::Rc<[crate::Step]> = keys.iter().map(|k| crate::Step::Key(*k)).collect();
        let outer = std::mem::replace(&mut shared.playing, vec![crate::Playing { steps, at: 0, left: 1 }]);
        let events = std::mem::take(&mut shared.events);
        self.pending.clear();
        let mut kept = Vec::new();
        while shared.is_playing() {
            self.play(host, shared);
            kept.append(&mut shared.events);
        }
        if self.mode.is_typing() || self.mode.is_visual() || self.has_pending() {
            shared.playing.clear();
            self.press(Key::Esc, host, shared);
            self.settle(self.cur);
        }
        shared.playing = outer;
        shared.events = events;
        shared.events.append(&mut kept);
        Ok(())
    }

    /// `:s/a/b/flags count`.
    fn substitute(&mut self, args: &str, lines: (usize, usize), host: &mut dyn Host, shared: &mut Shared) -> Done {
        let sep = args.chars().next().filter(|c| !c.is_alphanumeric() && !matches!(c, '"' | '|' | '\\' | '&') && !c.is_whitespace());
        let (mut sub, rest) = match sep {
            Some(sep) => {
                let (pat, rest) = split_at_sep(&args[sep.len_utf8()..], sep);
                let (with, flags) = rest.map_or((String::new(), None), |r| split_at_sep(r, sep));
                let pattern = if pat.is_empty() {
                    shared.search.as_ref().map(|(p, _)| p.clone()).ok_or_else(|| self.tell(Notice::NoPattern, shared))?
                } else {
                    compile(&pat, shared)?
                };
                (Substitute { pattern, with, flags: Flags::default() }, flags.unwrap_or(""))
            }
            // `:s` again without its flags.
            None => {
                let old = shared.substitute.clone().ok_or_else(|| self.tell(Notice::NoPattern, shared))?;
                (Substitute { flags: Flags::default(), ..old }, args)
            }
        };
        let digits = rest.trim_start_matches(|c: char| !c.is_ascii_digit());
        for c in rest[..rest.len() - digits.len()].chars() {
            match c {
                'g' => sub.flags.all = true,
                'c' => sub.flags.confirm = true,
                'n' => sub.flags.count_only = true,
                'i' => sub.flags.case = Some(true),
                'I' => sub.flags.case = Some(false),
                'e' => sub.flags.quiet = true,
                '&' => sub.flags = shared.substitute.as_ref().map_or(sub.flags, |s| s.flags),
                c if c.is_whitespace() => {}
                _ => return Err(self.tell(Notice::UnknownCommand(format!("s{args}")), shared)),
            }
        }
        if let Some(ignore) = sub.flags.case {
            let case = Case { ignore, smart: false };
            sub.pattern = Pattern::new(&sub.pattern.source, case).map_err(|p| self.tell(Notice::BadPattern(p), shared))?;
        }
        let lines = match digits.trim().parse::<usize>() {
            Ok(n) if n > 0 => (lines.1, (lines.1 + n - 1).min(View::new(host.buffer()).last_line())),
            _ => lines,
        };
        self.run_substitute(sub, lines, host, shared)
    }

    fn run_substitute(&mut self, sub: Substitute, (first, last): (usize, usize), host: &mut dyn Host, shared: &mut Shared) -> Done {
        let v = View::new(host.buffer());
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        let mut lines = Vec::new();
        for h in sub.pattern.hits(&v, first..last + 1) {
            let line = v.line_of(h.range.start);
            if lines.last() == Some(&line) {
                if !sub.flags.all {
                    continue;
                }
            } else {
                lines.push(line);
            }
            edits.push((h.range, expand(&sub.with, &h.groups)));
        }
        let (count, flags) = (edits.len(), sub.flags);
        shared.registers.set_special('/', &sub.pattern.source);
        let source = sub.pattern.source.clone();
        shared.search = Some((sub.pattern.clone(), true));
        shared.search_hidden = false;
        shared.substitute = Some(sub);
        if count == 0 {
            if flags.quiet {
                return Ok(());
            }
            return Err(self.tell(Notice::NotFound(source), shared));
        }
        if flags.count_only {
            shared.tell(Notice::Substituted { count, lines: lines.len() });
            return Ok(());
        }
        if !host.editable() {
            return Err(self.tell(Notice::ReadOnly, shared));
        }
        if flags.confirm && shared.playing.is_empty() {
            edits.reverse();
            let undo = host.buffer().undo_state();
            self.settle(edits[count - 1].0.start);
            self.confirm = Some(Confirm { left: edits, moved: 0, done: 0, lines: Vec::new(), undo });
            return Ok(());
        }
        // The caret goes to the last line that changed.
        let version = host.buffer().version();
        let end = edits[count - 1].0.end;
        host.buffer_mut().replace_ranges(edits);
        let b = host.buffer();
        let end = b.changes_since(version).map_or(end, |c| text::map_through(end, &c));
        let v = View::new(b);
        self.settle(v.first_nonblank(v.line_of(end)));
        if count > 2 && !self.in_global {
            shared.tell(Notice::Substituted { count, lines: lines.len() });
        }
        Ok(())
    }

    /// `&` and `g&`.
    pub(crate) fn repeat_substitute(&mut self, whole: bool, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let old = shared.substitute.clone().ok_or_else(|| self.tell(Notice::NoPattern, shared))?;
        let v = View::new(host.buffer());
        if whole {
            return self.run_substitute(old, (0, v.last_line()), host, shared);
        }
        let line = v.line_of(self.cur);
        self.run_substitute(Substitute { flags: Flags::default(), ..old }, (line, line), host, shared)
    }

    /// A key while `:s///c` asks: y, n, a (all), l (this and no more), q.
    pub(crate) fn answer(&mut self, key: Key, host: &mut dyn Host, shared: &mut Shared) {
        let Some(mut c) = self.confirm.take() else { return };
        let (yes, stop, all) = match key {
            Key::Char { cmd: 'y', .. } => (true, false, false),
            Key::Char { cmd: 'n', .. } => (false, false, false),
            Key::Char { cmd: 'a', .. } => (true, true, true),
            Key::Char { cmd: 'l', .. } => (true, true, false),
            Key::Char { cmd: 'q', .. } | Key::Esc => (false, true, false),
            _ => {
                self.confirm = Some(c);
                return;
            }
        };
        let take = if all { c.left.len() } else { 1 };
        let mut edits = Vec::new();
        let moved = c.moved;
        for (r, s) in c.left.split_off(c.left.len() - take) {
            if yes {
                c.done += 1;
                c.moved += s.chars().count() as isize - r.len() as isize;
                edits.push((r.start.saturating_add_signed(moved)..r.end.saturating_add_signed(moved), s));
            }
        }
        if let Some((r, _)) = edits.first() {
            self.cur = r.start;
        }
        if !edits.is_empty() {
            let v = View::new(host.buffer());
            c.lines.extend(edits.iter().map(|(r, _)| v.line_of(r.start)));
            let (len, end) = (v.len_chars(), edits[0].0.end);
            host.buffer_mut().replace_ranges(edits);
            if all {
                let v = View::new(host.buffer());
                self.cur = v.first_nonblank(v.line_of(end + v.len_chars() - len));
            }
        }
        if let (Some((r, _)), false) = (c.current(), stop) {
            self.settle(r.start);
            self.confirm = Some(c);
            return;
        }
        host.buffer_mut().merge_undo_since(c.undo);
        host.buffer_mut().break_undo_group();
        c.lines.sort_unstable();
        c.lines.dedup();
        shared.tell(Notice::Substituted { count: c.done, lines: c.lines.len() });
    }

    /// `:g/pattern/command`, `:v`.
    fn global(&mut self, args: &str, not: bool, (first, last): (usize, usize), host: &mut dyn Host, shared: &mut Shared) -> Done {
        let unknown = || Notice::UnknownCommand(format!("g{args}"));
        if self.in_global {
            // `:g` in `:g` is an error in Vim, too.
            return Err(self.tell(unknown(), shared));
        }
        let sep = args.chars().next().filter(|c| !c.is_alphanumeric() && !c.is_whitespace()).ok_or_else(|| self.tell(unknown(), shared))?;
        let (pat, rest) = split_at_sep(&args[sep.len_utf8()..], sep);
        let command = rest.unwrap_or("").trim();
        let p = if pat.is_empty() {
            shared.search.as_ref().map(|(p, _)| p.clone()).ok_or_else(|| self.tell(Notice::NoPattern, shared))?
        } else {
            compile(&pat, shared)?
        };
        let v = View::new(host.buffer());
        let lines: Vec<usize> = (first..=last).filter(|&l| p.is_match(&v, l) != not).collect();
        shared.search = Some((p, true));
        shared.search_hidden = false;
        if lines.is_empty() {
            return Err(self.tell(Notice::NotFound(pat), shared));
        }
        if command.is_empty() {
            // Vim prints the lines; here their matches are shown and counted.
            shared.tell(Notice::Substituted { count: lines.len(), lines: lines.len() });
            return Ok(());
        }
        if is(command, "d[elete]") {
            return self.delete_each(&lines, host, shared);
        }
        self.in_global = true;
        let command = command.to_string();
        let r = self.on_lines(lines, host, shared, |vim, host, shared| {
            // A line where the command finds nothing does not stop the others.
            let told = shared.events.len();
            if vim.ex(&command, host, shared).is_err() {
                let unknown = shared.events[told..].iter().any(|e| matches!(e, crate::Event::Tell(n) if !matches!(n, Notice::NotFound(_))));
                if unknown {
                    return Err(Fail);
                }
                shared.events.truncate(told);
            }
            Ok(())
        });
        self.in_global = false;
        r
    }

    /// `:g/x/d`: one edit however many lines there are.
    fn delete_each(&mut self, lines: &[usize], host: &mut dyn Host, shared: &mut Shared) -> Done {
        if !host.editable() {
            return Err(self.tell(Notice::ReadOnly, shared));
        }
        let v = View::new(host.buffer());
        let end = v.last_line();
        // The last line without a line break takes the one before it: from the first of the
        // deleted lines that end the text.
        let tail = lines.iter().rev().zip((0..=end).rev()).take_while(|(l, e)| **l == *e).count();
        let mut edits: Vec<_> = lines.iter().map(|&l| (v.whole(l), String::new())).collect();
        if tail > 0 && v.whole(end).end == v.len_chars() && v.ch(v.len_chars().saturating_sub(1)) != '\n' {
            let at = edits.len() - tail;
            if edits[at].0.start > 0 {
                for (r, _) in &mut edits[at..] {
                    r.start -= 1;
                    r.end = r.end.saturating_sub(1).max(r.start);
                }
                if let Some((r, _)) = edits.last_mut() {
                    r.end = v.len_chars();
                }
            }
        }
        let l = lines[lines.len() - 1];
        shared.registers.store(Register { text: v.line(l) + "\n", kind: Kind::Lines }, Taken { register: Some('"'), delete: true, big: false });
        let left = l + 1 - lines.len();
        host.buffer_mut().replace_ranges(edits);
        let v = View::new(host.buffer());
        self.settle(v.first_nonblank(left.min(v.last_line())));
        shared.tell(Notice::Lines { deleted: true, count: lines.len() });
        Ok(())
    }

    /// Run `f` with the caret at each of the lines, which move with the edits it makes.
    fn on_lines(&mut self, lines: Vec<usize>, host: &mut dyn Host, shared: &mut Shared, mut f: impl FnMut(&mut Self, &mut dyn Host, &mut Shared) -> Done) -> Done {
        let v = View::new(host.buffer());
        // From the last to the first: the next one is popped off the end.
        let mut places: Vec<usize> = lines.into_iter().rev().map(|l| v.start(l)).collect();
        // Edits before all the lines that are left move them together.
        let mut moved = 0isize;
        let until = Instant::now() + MAX_RUN;
        let undo = host.buffer().undo_state();
        while let Some(p) = places.pop() {
            let at = p.saturating_add_signed(moved);
            let v = View::new(host.buffer());
            if at > v.len_chars() {
                continue;
            }
            self.mode = Mode::Normal;
            self.settle(v.start(v.line_of(at)));
            let version = host.buffer().version();
            let r = f(self, host, shared);
            // At once: the buffer keeps only so many steps.
            host.buffer_mut().merge_undo_since(undo);
            r?;
            if Instant::now() > until {
                shared.tell(Notice::Stopped);
                return Err(Fail);
            }
            for (start, removed, inserted) in host.buffer().changes_since(version).unwrap_or_default() {
                let next = places.last().map(|p| p.saturating_add_signed(moved));
                let by = inserted as isize - removed as isize;
                if next.is_none_or(|n| start + removed <= n && (start < n || removed > 0 || inserted == 0)) {
                    moved += by;
                    continue;
                }
                // Somewhere among them: each on its own, and lines that are gone drop out.
                let end = start + removed;
                places.retain_mut(|p| {
                    let at = p.saturating_add_signed(moved);
                    if at >= start && at < end {
                        return false;
                    }
                    if at >= end {
                        *p = p.saturating_add_signed(by);
                    }
                    true
                });
            }
        }
        Ok(())
    }
}
