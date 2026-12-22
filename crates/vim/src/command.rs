//! From keys to one command. The keys of a command are read again from the start at every key:
//! there is no state between them but the keys themselves.

use crate::key::Key;
use crate::motion::Span;
use crate::object::Object;

#[derive(Clone, Debug, PartialEq)]
pub enum Motion {
    Left,
    Right,
    Down,
    Up,
    /// Space and Backspace: over the line ends.
    Next,
    Prev,
    DisplayDown,
    DisplayUp,
    DisplayStart,
    DisplayEnd,
    LineStart,
    FirstNonblank,
    LineEnd,
    LastNonblank,
    /// `_`, Enter and `-`: the first non-blank `count - 1`, `count` lines down, `count` up.
    Here,
    LineDown,
    LineUp,
    Column,
    Word { big: bool },
    WordEnd { big: bool },
    WordBack { big: bool },
    WordEndBack { big: bool },
    /// `gg` and `G`.
    First,
    Last,
    Percent,
    Paragraph { back: bool },
    Sentence { back: bool },
    Find { c: char, forward: bool, till: bool },
    FindAgain { reverse: bool },
    WindowTop,
    WindowMiddle,
    WindowBottom,
    /// `/pattern`; an empty one is the last pattern again.
    Search { pattern: String, forward: bool },
    SearchAgain { reverse: bool },
    Star { forward: bool, whole: bool },
    Mark { name: char, line: bool },
    Unmatched(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Delete,
    Change,
    Yank,
    Indent,
    Dedent,
    Reindent,
    ToggleCase,
    Lower,
    Upper,
    Format,
    Comment,
    Surround,
    Join { spaces: bool },
    Replace(char),
}

/// What goes around a text: `(`, `)`, `"`, `<p class="x">`.
#[derive(Clone, Debug, PartialEq)]
pub enum Wrap {
    Char(char),
    Tag(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Motion(Motion),
    Object { object: Object, around: bool },
    /// `dd`, `yy`: `count` lines.
    Lines,
    /// `v`, `V` or Ctrl+V between the operator and the motion.
    Forced(Force, Motion),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Force {
    Chars,
    Lines,
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    Here,
    After,
    LineStart,
    Column0,
    LineEnd,
    /// `gi`.
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    /// `zz`, `zt`, `zb`; with the caret to the first non-blank (`z.`, `z<CR>`, `z-`).
    Middle,
    Top,
    Bottom,
    /// Lines, down when positive (Ctrl+E, Ctrl+Y).
    Lines(isize),
}

/// What only the IDE can do. The engine asks, the host acts between two keys.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Save,
    SaveAll,
    Close { force: bool },
    CloseAll { force: bool },
    Open(String),
    Declaration,
    Usages,
    Documentation,
    /// `gt`, `gT`; a number names the tab.
    NextTab,
    PreviousTab,
    Tab(usize),
    Back(usize),
    Forward(usize),
    LastEdit,
    /// The caret goes far: the place it leaves is one to come back to with Ctrl+O.
    Jump { from: usize },
    NextProblem,
    PreviousProblem,
    NextMethod,
    PreviousMethod,
    ToggleFold,
    OpenFold,
    CloseFold,
    OpenFolds,
    CloseFolds,
    Undo(usize),
    Redo(usize),
    SplitRight,
    SplitDown,
    NextSplit,
    OnlySplit,
    LineNumbers(bool),
    RelativeNumbers(bool),
    SoftWrap(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Insert(At),
    Open { above: bool },
    ReplaceMode,
    ToggleChar,
    Put { before: bool, after_text: bool },
    Join { spaces: bool },
    Repeat,
    Visual(Force),
    Reselect,
    SwapEnds { same_line: bool },
    BlockInsert { after: bool },
    Object { object: Object, around: bool },
    Add { up: bool, progressive: bool },
    SetMark(char),
    Record(char),
    Play(char),
    CommandLine,
    DeleteSurround(Wrap),
    ChangeSurround(Wrap, Wrap),
    HalfPage { down: bool },
    Page { down: bool },
    Scroll(Scroll, bool),
    RepeatSubstitute { whole: bool },
    FileInfo,
    Ask(Request),
    SaveAndClose,
    /// Ctrl+L: hides the search's highlighting.
    ClearSearch,
    Escape,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Move(Motion),
    Operate(Op, Target, Option<Wrap>),
    /// An operator on the selection of the visual mode; `lines`: on whole lines (`D`, `Y`).
    Selection { op: Op, lines: bool, wrap: Option<Wrap> },
    Act(Act),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub register: Option<char>,
    pub count: Option<usize>,
    pub what: What,
}

/// Why there is no command yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// It needs more keys.
    More,
    /// It needs a search pattern: `/` (true) or `?`.
    Pattern(bool),
    /// No command starts so.
    Unknown,
}

/// What a count is cut to: larger ones are typing accidents.
const MAX_COUNT: usize = 999_999;

struct Keys<'a> {
    keys: &'a [Key],
    at: usize,
}

type Parsed<T> = Result<T, Stop>;

impl Keys<'_> {
    fn next(&mut self) -> Parsed<Key> {
        let k = self.keys.get(self.at).copied().ok_or(Stop::More)?;
        self.at += 1;
        Ok(k)
    }

    /// A command's character.
    fn letter(&mut self) -> Parsed<char> {
        match self.next()? {
            Key::Char { cmd, .. } => Ok(cmd),
            _ => Err(Stop::Unknown),
        }
    }

    /// A character of the text, as typed.
    fn typed(&mut self) -> Parsed<char> {
        match self.next()? {
            Key::Char { typed, .. } => Ok(typed),
            Key::Tab => Ok('\t'),
            Key::Enter => Ok('\n'),
            _ => Err(Stop::Unknown),
        }
    }

    fn count(&mut self) -> Parsed<Option<usize>> {
        let mut n: Option<usize> = None;
        while let Some(Key::Char { cmd, .. }) = self.keys.get(self.at) {
            match cmd.to_digit(10) {
                Some(0) if n.is_none() => break,
                Some(d) => n = Some((n.unwrap_or(0) * 10 + d as usize).min(MAX_COUNT)),
                None => break,
            }
            self.at += 1;
        }
        if self.at == self.keys.len() {
            return Err(Stop::More);
        }
        Ok(n)
    }

    fn pattern(&mut self, forward: bool) -> Parsed<Motion> {
        let mut pattern = String::new();
        loop {
            match self.next().map_err(|_| Stop::Pattern(forward))? {
                Key::Enter => return Ok(Motion::Search { pattern, forward }),
                Key::Char { typed, .. } => pattern.push(typed),
                Key::Tab => pattern.push('\t'),
                _ => return Err(Stop::Unknown),
            }
        }
    }

    /// The argument of the surround commands; `target`: what is there already.
    fn wrap(&mut self, target: bool) -> Parsed<Wrap> {
        let c = match self.next()? {
            Key::Char { cmd, .. } => cmd,
            _ => return Err(Stop::Unknown),
        };
        Ok(match c {
            't' if target => Wrap::Tag(String::new()),
            't' | '<' if !target => {
                let mut tag = String::new();
                loop {
                    match self.typed()? {
                        '>' | '\n' => break,
                        c => tag.push(c),
                    }
                }
                if !tag.starts_with(|c: char| c.is_alphabetic()) {
                    return Err(Stop::Unknown);
                }
                Wrap::Tag(tag)
            }
            'b' => Wrap::Char(')'),
            'B' => Wrap::Char('}'),
            'r' => Wrap::Char(']'),
            'a' => Wrap::Char('>'),
            c if c.is_alphanumeric() || c.is_whitespace() => return Err(Stop::Unknown),
            c => Wrap::Char(c),
        })
    }

    /// A motion that starts with `k`; None when `k` starts something else.
    fn motion(&mut self, k: Key) -> Parsed<Option<Motion>> {
        use Motion::*;
        let c = match k {
            Key::Char { cmd, .. } => cmd,
            Key::Left => return Ok(Some(Left)),
            Key::Right => return Ok(Some(Right)),
            Key::Up | Key::Ctrl('p') => return Ok(Some(Up)),
            Key::Down | Key::Ctrl('n' | 'j') => return Ok(Some(Down)),
            Key::Home => return Ok(Some(LineStart)),
            Key::End => return Ok(Some(LineEnd)),
            Key::Enter | Key::Ctrl('m') => return Ok(Some(LineDown)),
            Key::Backspace | Key::Ctrl('h') => return Ok(Some(Prev)),
            Key::CtrlLeft => return Ok(Some(WordBack { big: true })),
            Key::CtrlRight => return Ok(Some(Word { big: true })),
            Key::CtrlHome => return Ok(Some(First)),
            Key::CtrlEnd => return Ok(Some(Last)),
            _ => return Ok(None),
        };
        Ok(Some(match c {
            'h' => Left,
            'l' => Right,
            'j' => Down,
            'k' => Up,
            ' ' => Next,
            '0' => LineStart,
            '^' => FirstNonblank,
            '$' => LineEnd,
            '_' => Here,
            '+' => LineDown,
            '-' => LineUp,
            '|' => Column,
            'w' | 'W' => Word { big: c == 'W' },
            'e' | 'E' => WordEnd { big: c == 'E' },
            'b' | 'B' => WordBack { big: c == 'B' },
            'G' => Last,
            '%' => Percent,
            '{' | '}' => Paragraph { back: c == '{' },
            '(' | ')' => Sentence { back: c == '(' },
            'f' | 'F' | 't' | 'T' => Find { c: self.typed()?, forward: c.is_lowercase(), till: matches!(c, 't' | 'T') },
            ';' | ',' => FindAgain { reverse: c == ',' },
            'H' => WindowTop,
            'M' => WindowMiddle,
            'L' => WindowBottom,
            '/' | '?' => self.pattern(c == '/')?,
            'n' | 'N' => SearchAgain { reverse: c == 'N' },
            '*' | '#' => Star { forward: c == '*', whole: true },
            '`' | '\'' => Mark { name: self.letter()?, line: c == '\'' },
            'g' => match self.keys.get(self.at) {
                None => return Err(Stop::More),
                Some(k) => {
                    let m = match k {
                        Key::Char { cmd, .. } => match cmd {
                            'g' => First,
                            'e' | 'E' => WordEndBack { big: *cmd == 'E' },
                            'j' => DisplayDown,
                            'k' => DisplayUp,
                            '0' | '^' => DisplayStart,
                            '$' => DisplayEnd,
                            '_' => LastNonblank,
                            '*' | '#' => Star { forward: *cmd == '*', whole: false },
                            _ => return Ok(None),
                        },
                        Key::Down => DisplayDown,
                        Key::Up => DisplayUp,
                        Key::Home => DisplayStart,
                        Key::End => DisplayEnd,
                        _ => return Ok(None),
                    };
                    self.at += 1;
                    m
                }
            },
            '[' | ']' => match self.keys.get(self.at) {
                None => return Err(Stop::More),
                Some(Key::Char { cmd: b @ ('(' | '{'), .. }) if c == '[' => {
                    self.at += 1;
                    Unmatched(*b)
                }
                Some(Key::Char { cmd: b @ (')' | '}'), .. }) if c == ']' => {
                    self.at += 1;
                    Unmatched(*b)
                }
                _ => return Ok(None),
            },
            _ => return Ok(None),
        }))
    }

    fn object(&mut self) -> Parsed<Object> {
        Ok(match self.letter()? {
            c @ ('w' | 'W') => Object::Word { big: c == 'W' },
            's' => Object::Sentence,
            'p' => Object::Paragraph,
            '(' | ')' | 'b' => Object::Bracket('('),
            '[' | ']' => Object::Bracket('['),
            '{' | '}' | 'B' => Object::Bracket('{'),
            '<' | '>' => Object::Bracket('<'),
            c @ ('"' | '\'' | '`') => Object::Quote(c),
            't' => Object::Tag,
            'a' => Object::Argument,
            c @ ('f' | 'c') => Object::Definition { class: c == 'c' },
            _ => return Err(Stop::Unknown),
        })
    }

    /// The rest of a command after its operator, which was typed as `keys`.
    fn operate(&mut self, op: Op, doubled: &[&str], count: Option<usize>) -> Parsed<(What, Option<usize>)> {
        let n = self.count()?;
        let count = match (count, n) {
            (Some(a), Some(b)) => Some((a * b).min(MAX_COUNT)),
            (a, b) => a.or(b),
        };
        let from = self.at;
        let mut target = None;
        for d in doubled {
            // As much of the doubled form as there are keys for.
            let mut typed = self.keys[from..].iter();
            let same = d.chars().zip(typed.by_ref()).all(|(c, k)| matches!(k, Key::Char { cmd, .. } if *cmd == c));
            if same && self.keys.len() - from >= d.len() {
                self.at = from + d.len();
                target = Some(Target::Lines);
                break;
            }
        }
        let target = match target {
            Some(t) => t,
            None => self.target()?,
        };
        let wrap = if op == Op::Surround { Some(self.wrap(false)?) } else { None };
        Ok((What::Operate(op, target, wrap), count))
    }

    fn target(&mut self) -> Parsed<Target> {
        let k = self.next()?;
        let force = match k {
            Key::Char { cmd: 'v', .. } => Some(Force::Chars),
            Key::Char { cmd: 'V', .. } => Some(Force::Lines),
            Key::Ctrl('v') => Some(Force::Block),
            _ => None,
        };
        if let Some(f) = force {
            let k = self.next()?;
            return Ok(Target::Forced(f, self.motion(k)?.ok_or(Stop::Unknown)?));
        }
        if let Key::Char { cmd: c @ ('i' | 'a'), .. } = k {
            return Ok(Target::Object { object: self.object()?, around: c == 'a' });
        }
        if let Some(object) = self.next_match(k) {
            return Ok(Target::Object { object, around: false });
        }
        match self.motion(k)? {
            Some(m) => Ok(Target::Motion(m)),
            None => Err(Stop::Unknown),
        }
    }

    /// `gn`, `gN`.
    fn next_match(&mut self, k: Key) -> Option<Object> {
        match (k, self.keys.get(self.at)) {
            (Key::Char { cmd: 'g', .. }, Some(Key::Char { cmd: c @ ('n' | 'N'), .. })) => {
                self.at += 1;
                Some(Object::Match { back: *c == 'N' })
            }
            _ => None,
        }
    }
}

fn ask(r: Request) -> What {
    What::Act(Act::Ask(r))
}

fn lines(op: Op) -> What {
    What::Operate(op, Target::Lines, None)
}

fn over(op: Op, m: Motion) -> What {
    What::Operate(op, Target::Motion(m), None)
}

/// Read one command. `visual`: with a selection. `recording`: `q` ends a macro.
pub fn parse(keys: &[Key], visual: bool, recording: bool) -> Result<Command, Stop> {
    let mut p = Keys { keys, at: 0 };
    let (mut register, mut count) = (None, None);
    loop {
        if let Some(n) = p.count()? {
            count = Some((count.unwrap_or(1) * n).min(MAX_COUNT));
        }
        if !matches!(keys[p.at], Key::Char { cmd: '"', .. }) {
            break;
        }
        p.at += 1;
        match p.letter()? {
            c if c.is_ascii_alphanumeric() || matches!(c, '"' | '-' | '_' | '+' | '*' | '/' | ':' | '.') => register = Some(c),
            _ => return Err(Stop::Unknown),
        }
    }
    let k = p.next()?;
    if let Some(object) = p.next_match(k) {
        let what = What::Act(Act::Object { object, around: false });
        return Ok(Command { register, count, what });
    }
    if let Some(m) = p.motion(k)? {
        return Ok(Command { register, count, what: What::Move(m) });
    }
    let (what, count) = if visual { visual_command(&mut p, k, count)? } else { normal_command(&mut p, k, count, recording)? };
    Ok(Command { register, count, what })
}

type Rest = (What, Option<usize>);

fn normal_command(p: &mut Keys, k: Key, count: Option<usize>, recording: bool) -> Parsed<Rest> {
    let act = |a| Ok((What::Act(a), count));
    let c = match k {
        Key::Char { cmd, .. } => cmd,
        Key::Delete => return Ok((over(Op::Delete, Motion::Right), count)),
        Key::Insert => return act(Act::Insert(At::Here)),
        k => return shared_key(p, k, count),
    };
    let what = match c {
        'd' => {
            // `ds(`: surround is spelled inside the delete operator.
            if matches!(p.keys.get(p.at), Some(Key::Char { cmd: 's', .. })) {
                p.at += 1;
                return act(Act::DeleteSurround(p.wrap(true)?));
            }
            return p.operate(Op::Delete, &["d"], count);
        }
        'c' => {
            if matches!(p.keys.get(p.at), Some(Key::Char { cmd: 's', .. })) {
                p.at += 1;
                let from = p.wrap(true)?;
                return act(Act::ChangeSurround(from, p.wrap(false)?));
            }
            return p.operate(Op::Change, &["c"], count);
        }
        'y' => {
            if matches!(p.keys.get(p.at), Some(Key::Char { cmd: 's', .. })) {
                p.at += 1;
                return p.operate(Op::Surround, &["s"], count);
            }
            return p.operate(Op::Yank, &["y"], count);
        }
        '>' => return p.operate(Op::Indent, &[">"], count),
        '<' => return p.operate(Op::Dedent, &["<"], count),
        '=' => return p.operate(Op::Reindent, &["="], count),
        'x' => over(Op::Delete, Motion::Right),
        'X' => over(Op::Delete, Motion::Left),
        'D' => over(Op::Delete, Motion::LineEnd),
        'C' => over(Op::Change, Motion::LineEnd),
        's' => over(Op::Change, Motion::Right),
        'S' => lines(Op::Change),
        'Y' => lines(Op::Yank),
        'i' => return act(Act::Insert(At::Here)),
        'a' => return act(Act::Insert(At::After)),
        'I' => return act(Act::Insert(At::LineStart)),
        'A' => return act(Act::Insert(At::LineEnd)),
        'o' | 'O' => return act(Act::Open { above: c == 'O' }),
        'r' => return Ok((What::Operate(Op::Replace(p.typed()?), Target::Motion(Motion::Right), None), count)),
        'R' => return act(Act::ReplaceMode),
        '~' => return act(Act::ToggleChar),
        'p' | 'P' => return act(Act::Put { before: c == 'P', after_text: false }),
        'J' => return act(Act::Join { spaces: true }),
        'u' => return Ok((ask(Request::Undo(count.unwrap_or(1))), None)),
        '.' => return act(Act::Repeat),
        '&' => return act(Act::RepeatSubstitute { whole: false }),
        'q' if recording => return act(Act::Record('q')),
        'q' => {
            let r = p.letter()?;
            if !r.is_ascii_alphanumeric() && r != '"' {
                return Err(Stop::Unknown);
            }
            return act(Act::Record(r));
        }
        'K' => ask(Request::Documentation),
        'Z' => match p.letter()? {
            'Z' => return act(Act::SaveAndClose),
            'Q' => return act(Act::Ask(Request::Close { force: true })),
            _ => return Err(Stop::Unknown),
        },
        'g' => match p.next()? {
            Key::Char { cmd, .. } => match cmd {
                'i' => return act(Act::Insert(At::Last)),
                'I' => return act(Act::Insert(At::Column0)),
                'J' => return act(Act::Join { spaces: false }),
                'p' | 'P' => return act(Act::Put { before: cmd == 'P', after_text: true }),
                '~' => return p.operate(Op::ToggleCase, &["~", "g~"], count),
                'u' => return p.operate(Op::Lower, &["u", "gu"], count),
                'U' => return p.operate(Op::Upper, &["U", "gU"], count),
                'q' => return p.operate(Op::Format, &["q", "gq"], count),
                'c' => return p.operate(Op::Comment, &["c", "gc"], count),
                '&' => return act(Act::RepeatSubstitute { whole: true }),
                c => return shared_g(c, count),
            },
            _ => return Err(Stop::Unknown),
        },
        _ => return shared_key(p, k, count),
    };
    Ok((what, count))
}

fn visual_command(p: &mut Keys, k: Key, count: Option<usize>) -> Parsed<Rest> {
    let act = |a| Ok((What::Act(a), count));
    let on = |op, lines| Ok((What::Selection { op, lines, wrap: None }, count));
    let c = match k {
        Key::Char { cmd, .. } => cmd,
        Key::Delete => return on(Op::Delete, false),
        Key::Esc => return act(Act::Escape),
        k => return shared_key(p, k, count),
    };
    match c {
        'd' | 'x' => on(Op::Delete, false),
        'D' | 'X' => on(Op::Delete, true),
        'y' => on(Op::Yank, false),
        'Y' => on(Op::Yank, true),
        'c' | 's' => on(Op::Change, false),
        'C' | 'R' => on(Op::Change, true),
        'S' => Ok((What::Selection { op: Op::Surround, lines: false, wrap: Some(p.wrap(false)?) }, count)),
        'r' => on(Op::Replace(p.typed()?), false),
        '>' => on(Op::Indent, false),
        '<' => on(Op::Dedent, false),
        '=' => on(Op::Reindent, false),
        '~' => on(Op::ToggleCase, false),
        'u' => on(Op::Lower, false),
        'U' => on(Op::Upper, false),
        'J' => on(Op::Join { spaces: true }, false),
        'p' | 'P' => act(Act::Put { before: c == 'P', after_text: false }),
        'o' | 'O' => act(Act::SwapEnds { same_line: c == 'O' }),
        'I' => act(Act::BlockInsert { after: false }),
        'A' => act(Act::BlockInsert { after: true }),
        'i' | 'a' => act(Act::Object { object: p.object()?, around: c == 'a' }),
        'K' => act(Act::Ask(Request::Documentation)),
        'g' => match p.next()? {
            Key::Char { cmd, .. } => match cmd {
                'J' => on(Op::Join { spaces: false }, false),
                '~' => on(Op::ToggleCase, false),
                'u' => on(Op::Lower, false),
                'U' => on(Op::Upper, false),
                'q' => on(Op::Format, false),
                'c' => on(Op::Comment, false),
                'p' | 'P' => act(Act::Put { before: cmd == 'P', after_text: true }),
                c => shared_g(c, count),
            },
            Key::Ctrl(c @ ('a' | 'x')) => act(Act::Add { up: c == 'a', progressive: true }),
            _ => Err(Stop::Unknown),
        },
        _ => shared_key(p, k, count),
    }
}

/// The commands that are the same with and without a selection.
fn shared_key(p: &mut Keys, k: Key, count: Option<usize>) -> Parsed<Rest> {
    let act = |a| Ok((What::Act(a), count));
    let n = count.unwrap_or(1);
    match k {
        Key::Char { cmd, .. } => match cmd {
            'v' => act(Act::Visual(Force::Chars)),
            'V' => act(Act::Visual(Force::Lines)),
            'm' => act(Act::SetMark(p.letter()?)),
            '@' => act(Act::Play(p.letter()?)),
            ':' => act(Act::CommandLine),
            'z' => shared_z(p, count),
            '[' | ']' => {
                let next = cmd == ']';
                act(Act::Ask(match p.letter()? {
                    'd' if next => Request::NextProblem,
                    'd' => Request::PreviousProblem,
                    'm' | 'M' | '[' | ']' if next => Request::NextMethod,
                    'm' | 'M' | '[' | ']' => Request::PreviousMethod,
                    _ => return Err(Stop::Unknown),
                }))
            }
            _ => Err(Stop::Unknown),
        },
        Key::PageDown => act(Act::Page { down: true }),
        Key::PageUp => act(Act::Page { down: false }),
        Key::Ctrl(c) => match c {
            'v' | 'q' => act(Act::Visual(Force::Block)),
            'd' | 'u' => act(Act::HalfPage { down: c == 'd' }),
            'f' | 'b' => act(Act::Page { down: c == 'f' }),
            'e' => act(Act::Scroll(Scroll::Lines(n as isize), false)),
            'y' => act(Act::Scroll(Scroll::Lines(-(n as isize)), false)),
            'r' => Ok((ask(Request::Redo(n)), None)),
            'a' | 'x' => act(Act::Add { up: c == 'a', progressive: false }),
            'o' => act(Act::Ask(Request::Back(n))),
            'i' => act(Act::Ask(Request::Forward(n))),
            'g' => act(Act::FileInfo),
            'l' => act(Act::ClearSearch),
            ']' => act(Act::Ask(Request::Declaration)),
            'w' => act(Act::Ask(match p.next()? {
                Key::Char { cmd: 'v', .. } | Key::Ctrl('v') => Request::SplitRight,
                Key::Char { cmd: 's' | 'S', .. } | Key::Ctrl('s') => Request::SplitDown,
                Key::Char { cmd: 'q' | 'c', .. } | Key::Ctrl('q') => Request::Close { force: false },
                Key::Char { cmd: 'o', .. } | Key::Ctrl('o') => Request::OnlySplit,
                Key::Char { cmd: 'w' | 'W' | 'p' | 'h' | 'j' | 'k' | 'l', .. }
                | Key::Ctrl('w' | 'p' | 'h' | 'j' | 'k' | 'l')
                | Key::Left
                | Key::Right
                | Key::Up
                | Key::Down => Request::NextSplit,
                _ => return Err(Stop::Unknown),
            })),
            _ => Err(Stop::Unknown),
        },
        _ => Err(Stop::Unknown),
    }
}

fn shared_g(c: char, count: Option<usize>) -> Parsed<Rest> {
    let what = match c {
        'v' => What::Act(Act::Reselect),
        'd' | 'D' => ask(Request::Declaration),
        'r' => ask(Request::Usages),
        'h' => ask(Request::Documentation),
        't' => ask(count.map_or(Request::NextTab, Request::Tab)),
        'T' => ask(Request::PreviousTab),
        ';' => ask(Request::LastEdit),
        _ => return Err(Stop::Unknown),
    };
    Ok((what, count))
}

fn shared_z(p: &mut Keys, count: Option<usize>) -> Parsed<Rest> {
    let act = match p.next()? {
        Key::Enter => Act::Scroll(Scroll::Top, true),
        Key::Char { cmd, .. } => match cmd {
            'z' => Act::Scroll(Scroll::Middle, false),
            't' => Act::Scroll(Scroll::Top, false),
            'b' => Act::Scroll(Scroll::Bottom, false),
            '.' => Act::Scroll(Scroll::Middle, true),
            '-' => Act::Scroll(Scroll::Bottom, true),
            'a' | 'A' => Act::Ask(Request::ToggleFold),
            'o' | 'O' => Act::Ask(Request::OpenFold),
            'c' | 'C' => Act::Ask(Request::CloseFold),
            'R' => Act::Ask(Request::OpenFolds),
            'M' => Act::Ask(Request::CloseFolds),
            _ => return Err(Stop::Unknown),
        },
        _ => return Err(Stop::Unknown),
    };
    Ok((What::Act(act), count))
}

impl Motion {
    /// The caret leaves the place it was at: Ctrl+O and ` `` ` come back to it.
    pub fn is_jump(&self) -> bool {
        use Motion::*;
        matches!(
            self,
            First | Last | Percent | Paragraph { .. } | Sentence { .. } | WindowTop | WindowMiddle | WindowBottom | Search { .. } | SearchAgain { .. } | Star { .. } | Mark { .. } | Unmatched(_)
        )
    }

    /// What was deleted over these motions goes to register 1 even when it is short.
    pub fn is_big(&self) -> bool {
        use Motion::*;
        matches!(self, Percent | Paragraph { .. } | Sentence { .. } | Search { .. } | SearchAgain { .. } | Mark { line: false, .. })
    }

    pub fn span(&self) -> Span {
        use Motion::*;
        match self {
            Down | Up | Here | LineDown | LineUp | First | Last | WindowTop | WindowMiddle | WindowBottom | Mark { line: true, .. } => Span::Line,
            LineEnd | DisplayEnd | LastNonblank | WordEnd { .. } | WordEndBack { .. } | Percent | Find { forward: true, .. } => Span::Inclusive,
            _ => Span::Exclusive,
        }
    }
}
