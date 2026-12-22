//! Vim mode without a user interface: keys go in, edits of the [`Buffer`], the caret and
//! requests to the IDE come out. The editor implements [`Host`]; everything typed in insert
//! mode stays its own (completion, closing brackets, templates), and this crate only watches
//! what came of it, for `.` and macros.
//!
//! [`Vim`] is the state of one editor, [`Shared`] what all of them have in common.

mod command;
mod edit;
mod ex;
mod go;
mod insert;
mod key;
mod motion;
mod object;
mod pattern;
mod register;
#[cfg(test)]
mod tests;
mod view;

pub use command::{Request, Scroll};
pub use ex::{Ex, Prompt, PromptKind};
pub use key::{Key, Layout};
pub use pattern::{Case, Pattern};
pub use view::View;

use command::{parse, Act, Command, Force, Motion, Stop, What};
use insert::{Change, Session};
use register::{Registers, Step};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};
use text::{Buffer, Selection};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Replace,
    Visual,
    VisualLine,
    VisualBlock,
}

impl Mode {
    pub fn is_visual(self) -> bool {
        matches!(self, Mode::Visual | Mode::VisualLine | Mode::VisualBlock)
    }

    /// Typed characters are text, not commands.
    pub fn is_typing(self) -> bool {
        matches!(self, Mode::Insert | Mode::Replace)
    }
}

/// Something to tell the user. The words are the app's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    NotFound(String),
    BadPattern(String),
    NoPattern,
    UnknownCommand(String),
    /// An option of `:set` there is none of here.
    UnknownOption(String),
    /// A command Vim has and this mode does not (`:!`, `:w name`).
    Unsupported(String),
    BadRange,
    NoMark(char),
    EmptyRegister(char),
    ReadOnly,
    /// `:s` and `:g`: how many places changed, on how many lines.
    Substituted { count: usize, lines: usize },
    Lines { deleted: bool, count: usize },
    /// A macro or `:g` ran too long and was stopped.
    Stopped,
    /// `:set option?`.
    Option(String),
    /// Ctrl+G.
    Position { line: usize, lines: usize },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Ask(Request),
    Tell(Notice),
}

/// A function or a class: its lines, and the lines of its body.
pub struct Definition {
    pub whole: Range<usize>,
    pub body: Range<usize>,
}

/// The editor a [`Vim`] drives. Lines and positions are the buffer's.
pub trait Host {
    fn buffer(&self) -> &Buffer;
    fn buffer_mut(&mut self) -> &mut Buffer;
    /// The text may change.
    fn editable(&self) -> bool;
    /// The first and the last line that are wholly in the window.
    fn window(&self) -> (usize, usize);
    /// The rows of the window.
    fn rows(&self) -> usize;
    /// The line `rows` rows below `line` (above when negative); a closed fold is one row.
    fn shown_line(&self, line: usize, rows: isize) -> usize;
    /// The first and the last line a closed fold hides behind `line`, or the line itself.
    fn fold(&self, line: usize) -> (usize, usize);
    /// `gj`, `gk`: a position by rows of wrapped text, with the column to keep.
    fn display_move(&mut self, pos: usize, rows: isize, goal: Option<usize>) -> (usize, usize);
    /// `g0`, `g$`: the first or the last character of the wrapped row of `pos`.
    fn display_edge(&self, pos: usize, end: bool) -> usize;
    fn scroll(&mut self, how: Scroll, pos: usize);
    fn clipboard(&mut self) -> Option<String>;
    fn set_clipboard(&mut self, text: String);
    fn toggle_comment(&mut self, first: usize, last: usize);
    fn definition(&mut self, pos: usize, class: bool) -> Option<Definition>;
    /// The right margin, where `gq` breaks lines.
    fn text_width(&self) -> Option<usize>;
}

/// The options the user can set, by the Settings or `:set`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub case: Case,
    /// Show all matches of the last search.
    pub highlight: bool,
    /// Two characters that leave insert mode when typed quickly.
    pub escape: Option<[char; 2]>,
}

impl Default for Options {
    fn default() -> Self {
        Self { case: Case { ignore: true, smart: true }, highlight: true, escape: None }
    }
}

/// One macro that is being played: its steps, the next one, and how often it still runs.
struct Playing {
    steps: Rc<[Step]>,
    at: usize,
    left: usize,
}

struct Recording {
    name: char,
    steps: Vec<Step>,
}

/// What all editors have in common: registers, the last search and change, macros, options.
#[derive(Default)]
pub struct Shared {
    pub options: Options,
    pub registers: Registers,
    /// What the host has to do, in order. While there is something here no macro goes on.
    pub events: Vec<Event>,
    search: Option<(Pattern, bool)>,
    /// `:noh`: until the next search.
    search_hidden: bool,
    find: Option<(char, bool, bool)>,
    change: Option<Change>,
    substitute: Option<ex::Substitute>,
    history: [Vec<String>; 2],
    playing: Vec<Playing>,
    play_until: Option<Instant>,
    /// Stops a macro after so many steps, in place of the clock.
    #[cfg(test)]
    play_steps: Option<usize>,
    last_macro: Option<char>,
    recording: Option<Recording>,
}

/// How long macros and `:g` may keep the editor busy.
const MAX_RUN: Duration = Duration::from_secs(3);
/// How soon the second character of `jk` has to come.
const ESCAPE_TIME: Duration = Duration::from_millis(600);

impl Shared {
    pub fn is_playing(&self) -> bool {
        !self.playing.is_empty()
    }

    /// The register that is being recorded.
    pub fn recording(&self) -> Option<char> {
        self.recording.as_ref().map(|r| r.name)
    }

    /// The pattern to show the matches of.
    pub fn highlighted(&self) -> Option<&Pattern> {
        self.search.as_ref().filter(|_| self.options.highlight && !self.search_hidden).map(|(p, _)| p)
    }

    fn out_of_time(&mut self) -> bool {
        #[cfg(test)]
        if let Some(n) = &mut self.play_steps {
            *n = n.saturating_sub(1);
            return *n == 0;
        }
        self.play_until.is_some_and(|t| Instant::now() > t)
    }

    /// End the macro that is being played.
    pub fn stop(&mut self) {
        self.playing.clear();
        self.play_until = None;
    }

    fn tell(&mut self, n: Notice) {
        self.events.push(Event::Tell(n));
    }

    fn ask(&mut self, r: Request) {
        self.events.push(Event::Ask(r));
    }

    /// The matches of a changed `ignorecase` or `smartcase`.
    pub fn set_case(&mut self, case: Case) {
        self.options.case = case;
        if let Some((p, _)) = &mut self.search {
            if let Ok(new) = Pattern::new(&p.source, case) {
                *p = new;
            }
        }
    }
}

/// A command did nothing: macros stop here. What to tell the user was told already.
struct Fail;
type Done = Result<(), Fail>;

/// Where the caret wants to be in lines too short for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goal {
    Column(usize),
    End,
}

/// A selection to come back to with `gv`.
#[derive(Clone, Copy)]
struct Last {
    mode: Mode,
    anchor: usize,
    cur: usize,
    goal: Option<Goal>,
}

/// The Vim state of one editor.
#[derive(Default)]
pub struct Vim {
    mode: Mode,
    /// The character under the caret (normal and visual mode).
    cur: usize,
    /// The other end of the selection.
    anchor: usize,
    goal: Option<Goal>,
    /// The columns of a block that `.` selects: its last line may be shorter.
    width: Option<usize>,
    pending: Vec<Key>,
    prompt: Option<Prompt>,
    confirm: Option<ex::Confirm>,
    /// `:g` is running its command.
    in_global: bool,
    session: Option<Session>,
    marks: HashMap<char, usize>,
    last: Option<Last>,
    /// Other carets of normal mode, made with the IDE's own actions: `i` and `a` use them.
    others: Vec<usize>,
    /// The selections this mode set last: others are the user's or an action's.
    shown: Vec<Selection>,
    /// The version of the text the marks are for.
    version: u64,
    /// The first character of `jk` was typed: its place and time.
    escape: Option<(usize, Instant)>,
}

fn ends_with_break(b: &Buffer) -> bool {
    let n = b.len_chars();
    n > 0 && b.rope().char(n - 1) == '\n'
}

impl Vim {
    pub fn new(host: &mut dyn Host) -> Self {
        let b = host.buffer_mut();
        b.open_end = !ends_with_break(b);
        let mut v = Self { version: host.buffer().version(), ..Default::default() };
        v.cur = host.buffer().primary().head;
        v
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn prompt(&self) -> Option<&Prompt> {
        self.prompt.as_ref()
    }

    pub fn confirm(&self) -> Option<&ex::Confirm> {
        self.confirm.as_ref()
    }

    /// The keys of a command that is not complete.
    pub fn pending(&self) -> String {
        if self.prompt.is_some() {
            return String::new();
        }
        self.pending.iter().map(|k| k.label()).collect()
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty() || self.prompt.is_some() || self.confirm.is_some()
    }

    /// The caret in normal and visual mode; in the others the buffer has it.
    pub fn caret(&self) -> Option<usize> {
        (!self.mode.is_typing()).then_some(self.cur)
    }

    /// Nothing changed since the last key: neither the text nor, outside of insert mode, the
    /// carets.
    pub fn is_synced(&self, b: &Buffer) -> bool {
        self.version == b.version() && (self.mode.is_typing() || b.selections == self.shown)
    }

    /// Take over the caret and the selection when something else set them: a click, an action
    /// of the IDE, undo. `select`: a selection is one to work on (visual mode); without it, it
    /// only shows a place, like a match of Find.
    pub fn sync(&mut self, host: &mut dyn Host, select: bool) {
        // The IDE made the text another one. What is typed goes on from what it was.
        if self.version != host.buffer().version() && !self.mode.is_typing() {
            host.buffer_mut().open_end = false;
        }
        self.follow_text(host.buffer_mut());
        if self.mode.is_typing() {
            return;
        }
        let b = host.buffer();
        if b.selections == self.shown {
            return;
        }
        let v = View::new(b);
        let p = b.primary();
        self.goal = None;
        self.others.clear();
        // What was being typed was for the old place.
        self.pending.clear();
        self.prompt = None;
        self.confirm = None;
        if p.is_empty() || !select {
            self.mode = Mode::Normal;
            self.cur = v.clamp(p.range().start);
            self.others = b.selections.iter().map(|s| v.clamp(s.range().start)).filter(|c| *c != self.cur).collect();
            self.others.dedup();
        } else {
            let r = p.range();
            let (first, last) = (v.line_of(r.start), v.line_of(r.end));
            let lines = r.start == v.start(first) && ((r.end == v.start(last) && last > first) || (r.end == v.len_chars() && last > first));
            self.mode = if lines { Mode::VisualLine } else { Mode::Visual };
            let end = v.prev(r.end);
            (self.anchor, self.cur) = if p.head >= p.anchor { (r.start, end) } else { (end, r.start) };
            if b.selections.len() > 1 {
                // Several selections, like those of Select Next Occurrence, stay as they are.
                self.shown = b.selections.clone();
                return;
            }
        }
        self.show(host);
    }

    /// Go to insert mode at the buffer's carets: the IDE started something to be typed in, like
    /// a live template.
    pub fn start_insert(&mut self, host: &dyn Host) {
        if !self.mode.is_typing() {
            self.pending.clear();
            self.begin(1, host);
        }
    }

    /// Move the marks along with edits made since the last look.
    fn follow_text(&mut self, b: &mut Buffer) {
        if !ends_with_break(b) {
            b.open_end = true;
        }
        if let Some(s) = &mut self.session {
            s.follow(b);
        }
        if self.version == b.version() {
            return;
        }
        let changes = b.changes_since(self.version);
        self.version = b.version();
        let len = b.len_chars();
        let last = self.last.as_mut().map(|l| [&mut l.anchor, &mut l.cur]).into_iter().flatten();
        for p in self.marks.values_mut().chain(last) {
            if let Some(c) = &changes {
                *p = text::map_through(*p, c);
            }
            *p = (*p).min(len);
        }
        // The last change's place, for `` `. ``.
        if let Some(&(at, _, _)) = changes.as_ref().and_then(|c| c.last()) {
            self.marks.insert('.', at);
        }
    }

    /// Put the caret or the selection into the buffer, as the editor draws and scrolls to it.
    fn show(&mut self, host: &mut dyn Host) {
        let v = View::new(host.buffer());
        let sels = match self.mode {
            Mode::Insert | Mode::Replace => return,
            Mode::Normal => {
                self.cur = v.clamp(self.cur);
                self.others.iter().map(|c| v.clamp(*c)).chain([self.cur]).map(Selection::caret).collect()
            }
            _ => {
                let forward = self.cur >= self.anchor;
                self.extent(host).ranges(host.buffer()).into_iter().map(|r| if forward { (r.start, r.end) } else { (r.end, r.start) }).map(|(anchor, head)| Selection { anchor, head, goal_col: None }).collect()
            }
        };
        host.buffer_mut().set_selections(sels);
        self.shown = host.buffer().selections.clone();
    }

    /// One key. False: it is not for this mode and the editor handles it.
    pub fn key(&mut self, key: Key, host: &mut dyn Host, shared: &mut Shared) -> bool {
        self.sync(host, true);
        self.press(key, host, shared)
    }

    /// Text from the keyboard or an input method that no key event stood for: composed
    /// characters, and all characters of insert mode. False: the editor inserts it.
    pub fn text(&mut self, text: &str, host: &mut dyn Host, shared: &mut Shared) -> bool {
        self.sync(host, true);
        if self.mode == Mode::Insert && self.prompt.is_none() && self.confirm.is_none() {
            self.check_caret(host, shared);
            return self.escaped_by(text, host, shared);
        }
        for c in text.chars() {
            self.press(Key::char(c), host, shared);
        }
        true
    }

    /// `jk` typed quickly leaves insert mode.
    fn escaped_by(&mut self, text: &str, host: &mut dyn Host, shared: &mut Shared) -> bool {
        let first = self.escape.take();
        let mut chars = text.chars();
        let (Some(c), None, Some([a, z])) = (chars.next(), chars.next(), shared.options.escape) else { return false };
        let b = host.buffer();
        let at = b.primary().head;
        let alone = b.selections.len() == 1 && b.primary().is_empty();
        if let Some((p, when)) = first {
            if c == z && alone && at == p + 1 && View::new(b).ch(p) == a && when.elapsed() < ESCAPE_TIME {
                host.buffer_mut().replace_ranges(vec![(p..at, String::new())]);
                self.sync(host, true);
                self.press(Key::Esc, host, shared);
                return true;
            }
        }
        if c == a && alone {
            self.escape = Some((at, Instant::now()));
        }
        false
    }

    fn press(&mut self, key: Key, host: &mut dyn Host, shared: &mut Shared) -> bool {
        let key = if key == Key::Ctrl('[') { Key::Esc } else { key };
        let taken = self.take(key, host, shared);
        self.after(host);
        taken
    }

    fn after(&mut self, host: &mut dyn Host) {
        self.follow_text(host.buffer_mut());
        self.show(host);
    }

    fn take(&mut self, key: Key, host: &mut dyn Host, shared: &mut Shared) -> bool {
        if self.confirm.is_some() {
            self.answer(key, host, shared);
            return true;
        }
        if self.prompt.is_some() {
            self.record(key, shared);
            if self.prompt_key(key, host, shared).is_err() {
                shared.playing.clear();
            }
            return true;
        }
        if self.mode.is_typing() {
            return self.typing_key(key, host, shared);
        }
        if key == Key::Esc && self.mode == Mode::Normal {
            // With nothing to leave it is the editor's: it closes what is open there.
            let had = !self.pending.is_empty() || !self.others.is_empty();
            self.pending.clear();
            self.others.clear();
            if had {
                self.record(key, shared);
            }
            return had;
        }
        self.record(key, shared);
        self.pending.push(key);
        if key == Key::Esc && self.pending.len() > 1 {
            self.pending.clear();
            return true;
        }
        self.advance(host, shared);
        true
    }

    fn record(&self, key: Key, shared: &mut Shared) {
        if shared.playing.is_empty() {
            if let Some(r) = &mut shared.recording {
                r.steps.push(Step::Key(key));
            }
        }
    }

    /// Run the pending keys if they are a whole command.
    fn advance(&mut self, host: &mut dyn Host, shared: &mut Shared) {
        let recording = shared.recording.is_some() && shared.playing.is_empty();
        match parse(&self.pending, self.mode.is_visual(), recording) {
            Err(Stop::More) => {}
            Err(Stop::Pattern(forward)) => {
                self.prompt = Some(Prompt::new(PromptKind::Search { forward }));
            }
            Err(Stop::Unknown) => {
                self.pending.clear();
                shared.playing.clear();
            }
            Ok(cmd) => {
                self.pending.clear();
                if self.run(cmd, host, shared).is_err() {
                    shared.playing.clear();
                }
            }
        }
    }

    /// One command as one undo step.
    fn run(&mut self, cmd: Command, host: &mut dyn Host, shared: &mut Shared) -> Done {
        host.buffer_mut().break_undo_group();
        let undo = host.buffer().undo_state();
        let change = self.as_change(&cmd, host);
        let visual = self.mode.is_visual();
        if visual {
            self.remember_selection();
        }
        let r = self.execute(&cmd, host, shared);
        if let Some(s) = &mut self.session {
            s.undo = undo;
            s.change = change;
        } else {
            host.buffer_mut().merge_undo_since(undo);
            host.buffer_mut().break_undo_group();
            if let (Ok(()), Some(c)) = (&r, change) {
                shared.change = Some(c);
            }
        }
        r
    }

    fn remember_selection(&mut self) {
        self.last = Some(Last { mode: self.mode, anchor: self.anchor, cur: self.cur, goal: self.goal });
    }

    /// Back to normal mode with the caret at `pos`.
    fn settle(&mut self, pos: usize) {
        self.mode = Mode::Normal;
        self.cur = pos;
        self.goal = None;
        self.width = None;
        self.others.clear();
    }

    fn execute(&mut self, cmd: &Command, host: &mut dyn Host, shared: &mut Shared) -> Done {
        match &cmd.what {
            What::Move(m) => self.travel(m, cmd.count, host, shared),
            What::Operate(op, target, wrap) => self.operate_over(*op, target, wrap.as_ref(), cmd, host, shared),
            What::Selection { op, lines, wrap } => self.operate_selection(*op, *lines, wrap.as_ref(), cmd, host, shared),
            What::Act(a) => self.act(a, cmd, host, shared),
        }
    }

    /// A motion that is a command: the caret goes there.
    fn travel(&mut self, m: &Motion, count: Option<usize>, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let from = self.cur;
        let land = self.go(m, count, None, host, shared)?;
        self.others.clear();
        if m.is_jump() {
            self.jump_from(from, land.pos, host, shared);
        }
        let v = View::new(host.buffer());
        // In visual mode the caret may be on the line break, after `$` only.
        self.cur = if self.mode.is_visual() && land.goal == Some(Goal::End) { land.pos } else { v.clamp(land.pos) };
        self.goal = land.goal;
        Ok(())
    }

    /// Remember the place a long move leaves.
    fn jump_from(&mut self, from: usize, to: usize, host: &dyn Host, shared: &mut Shared) {
        self.marks.insert('\'', from);
        let v = View::new(host.buffer());
        if v.line_of(from) != v.line_of(to) {
            shared.ask(Request::Jump { from });
        }
    }

    fn act(&mut self, a: &Act, cmd: &Command, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let count = cmd.count.unwrap_or(1);
        match a {
            Act::Insert(at) => self.insert_at(*at, count, host, shared),
            Act::Open { above } => self.open_line(*above, count, host, shared),
            Act::ReplaceMode => self.start_replace(count, host, shared),
            Act::BlockInsert { after } => self.block_insert(*after, host, shared),
            Act::ToggleChar => self.toggle_chars(count, host, shared),
            Act::Put { before, after_text } if self.mode.is_visual() => self.put_over(*before, *after_text, cmd, host, shared),
            Act::Put { before, after_text } => self.put(*before, *after_text, cmd, host, shared),
            Act::Join { spaces } => {
                let first = View::new(host.buffer()).line_of(self.cur);
                self.join(first, host.fold(first).1.max(first + count.max(2) - 1), *spaces, host, shared)
            }
            Act::Add { up, progressive } => self.add(*up, *progressive, count, host, shared),
            Act::DeleteSurround(w) => self.change_surround(w, None, host, shared),
            Act::ChangeSurround(w, to) => self.change_surround(w, Some(to), host, shared),
            Act::RepeatSubstitute { whole } => self.repeat_substitute(*whole, host, shared),
            Act::Repeat => self.repeat(cmd.count, host, shared),
            Act::Visual(f) => {
                self.visual(*f, count, host);
                Ok(())
            }
            Act::Reselect => {
                let l = self.last.ok_or(Fail)?;
                if self.mode.is_visual() {
                    self.remember_selection();
                }
                let v = View::new(host.buffer());
                let place = |p: usize| p.min(v.eol(v.line_of(p)));
                (self.mode, self.anchor, self.cur, self.goal) = (l.mode, place(l.anchor), place(l.cur), l.goal);
                self.others.clear();
                Ok(())
            }
            Act::SwapEnds { same_line } => {
                if *same_line && self.mode == Mode::VisualBlock {
                    let v = View::new(host.buffer());
                    let (a, c) = (v.line_of(self.anchor), v.line_of(self.cur));
                    let (ca, cc) = (v.column(self.anchor), v.column(self.cur));
                    let at = |line, col| v.at_column(line, col).unwrap_or(v.last_on(line));
                    (self.anchor, self.cur) = (at(a, cc), at(c, ca));
                } else {
                    std::mem::swap(&mut self.anchor, &mut self.cur);
                }
                self.goal = None;
                Ok(())
            }
            Act::Object { object, around } => self.select_object(object, *around, count, host, shared),
            Act::SetMark(c) => {
                let c = if *c == '`' { '\'' } else { *c };
                if !c.is_ascii_alphabetic() && c != '\'' {
                    return Err(Fail);
                }
                self.marks.insert(c, self.cur);
                Ok(())
            }
            Act::Record(c) => {
                match shared.recording.take() {
                    Some(mut r) => {
                        // Without the `q` that ends it.
                        r.steps.pop();
                        shared.registers.record(r.name, r.steps);
                    }
                    None => shared.recording = Some(Recording { name: *c, steps: Vec::new() }),
                }
                Ok(())
            }
            Act::Play(c) => self.play_register(*c, count, shared),
            Act::CommandLine => {
                let mut p = Prompt::new(PromptKind::Command);
                if self.mode.is_visual() {
                    self.settle(self.cur);
                    p.insert("'<,'>");
                } else if let Some(n) = cmd.count {
                    p.insert(&if n > 1 { format!(".,.+{}", n - 1) } else { ".".into() });
                }
                self.prompt = Some(p);
                Ok(())
            }
            Act::HalfPage { down } => {
                let rows = cmd.count.unwrap_or(host.rows() / 2).max(1) as isize;
                self.page(if *down { rows } else { -rows }, host)
            }
            Act::Page { down } => {
                let rows = (host.rows().saturating_sub(2).max(1) * count) as isize;
                self.page(if *down { rows } else { -rows }, host)
            }
            Act::Scroll(how, home) => {
                if let (Some(n), false) = (cmd.count, matches!(how, Scroll::Lines(_))) {
                    let v = View::new(host.buffer());
                    self.cur = v.first_nonblank((n - 1).min(v.last_line()));
                }
                if *home {
                    let v = View::new(host.buffer());
                    self.cur = v.first_nonblank(v.line_of(self.cur));
                    self.goal = None;
                }
                host.scroll(*how, self.cur);
                if matches!(how, Scroll::Lines(_)) {
                    self.keep_in_window(host);
                }
                Ok(())
            }
            Act::FileInfo => {
                let v = View::new(host.buffer());
                shared.tell(Notice::Position { line: v.line_of(self.cur) + 1, lines: v.last_line() + 1 });
                Ok(())
            }
            Act::Ask(r) => {
                shared.ask(r.clone());
                Ok(())
            }
            Act::SaveAndClose => {
                shared.ask(Request::Save);
                shared.ask(Request::Close { force: false });
                Ok(())
            }
            Act::ClearSearch => {
                shared.search_hidden = true;
                Ok(())
            }
            Act::Escape => {
                self.settle(self.cur);
                Ok(())
            }
        }
    }

    /// Ctrl+D, Ctrl+F: the text and the caret move by the same number of rows.
    fn page(&mut self, rows: isize, host: &mut dyn Host) -> Done {
        let v = View::new(host.buffer());
        let from = v.line_of(self.cur);
        let line = host.shown_line(from, rows).min(v.last_line());
        if line == from {
            return Err(Fail);
        }
        self.goal.get_or_insert(Goal::Column(v.column(self.cur)));
        self.cur = self.at_goal(&v, line);
        host.scroll(Scroll::Lines(rows), self.cur);
        Ok(())
    }

    /// Ctrl+E, Ctrl+Y: the caret stays on its text while that is in the window.
    fn keep_in_window(&mut self, host: &mut dyn Host) {
        let (first, last) = host.window();
        let v = View::new(host.buffer());
        let line = v.line_of(self.cur);
        let to = line.clamp(first.min(last), last).min(v.last_line());
        if to != line {
            self.goal.get_or_insert(Goal::Column(v.column(self.cur)));
            self.cur = self.at_goal(&v, to);
        }
    }

    fn at_goal(&self, v: &View, line: usize) -> usize {
        match self.goal {
            Some(Goal::Column(c)) => v.at_column(line, c).unwrap_or(v.last_on(line)),
            Some(Goal::End) if self.mode.is_visual() => v.eol(line),
            _ => v.last_on(line),
        }
    }

    fn visual(&mut self, f: Force, count: usize, host: &dyn Host) {
        let mode = match f {
            Force::Chars => Mode::Visual,
            Force::Lines => Mode::VisualLine,
            Force::Block => Mode::VisualBlock,
        };
        if self.mode == mode {
            self.settle(self.cur);
            return;
        }
        if !self.mode.is_visual() {
            self.anchor = self.cur;
            self.others.clear();
            let v = View::new(host.buffer());
            match mode {
                Mode::VisualLine => self.cur = v.start(host.shown_line(v.line_of(self.cur), count as isize - 1)).max(self.cur),
                _ => self.cur = (1..count).fold(self.cur, |p, _| v.next(p)).min(v.last_on(v.line_of(self.cur))),
            }
        }
        self.mode = mode;
    }

    fn play_register(&mut self, c: char, count: usize, shared: &mut Shared) -> Done {
        let name = if c == '@' { shared.last_macro.ok_or(Fail)? } else { c };
        let Some(steps) = shared.registers.steps(name) else {
            shared.tell(Notice::EmptyRegister(name));
            return Err(Fail);
        };
        shared.last_macro = Some(name);
        // A macro that ends in itself runs until it fails, without piling up.
        shared.playing.retain(|p| p.at < p.steps.len() || p.left > 1);
        shared.play_until.get_or_insert_with(|| Instant::now() + MAX_RUN);
        shared.playing.push(Playing { steps, at: 0, left: count });
        Ok(())
    }

    /// Play macros until they end or something is to be done by the host first.
    pub fn play(&mut self, host: &mut dyn Host, shared: &mut Shared) {
        if shared.playing.is_empty() {
            return;
        }
        host.buffer_mut().break_undo_group();
        let undo = host.buffer().undo_state();
        self.sync(host, true);
        while shared.events.is_empty() {
            let Some(p) = shared.playing.last_mut() else { break };
            if p.at == p.steps.len() {
                p.left -= 1;
                p.at = 0;
                if p.left == 0 || p.steps.is_empty() {
                    shared.playing.pop();
                }
                continue;
            }
            let step = p.steps[p.at].clone();
            p.at += 1;
            if shared.out_of_time() {
                shared.playing.clear();
                // Nothing half done stays: the next key is the user's.
                self.pending.clear();
                self.prompt = None;
                if self.mode.is_typing() {
                    self.press(Key::Esc, host, shared);
                    host.buffer_mut().merge_undo_since(undo);
                }
                shared.tell(Notice::Stopped);
                break;
            }
            match step {
                Step::Key(k) => {
                    self.press(k, host, shared);
                }
                Step::Typed(t) => self.play_typed(&t, host, shared),
            }
            // A macro is one undo step, up to where the IDE had its part in it. Made one as it
            // goes: the buffer keeps only so many steps.
            if self.session.is_none() {
                host.buffer_mut().merge_undo_since(undo);
            }
        }
        host.buffer_mut().break_undo_group();
        if shared.playing.is_empty() {
            shared.play_until = None;
        }
    }

    /// Undo or redo `count` steps and put the caret where Vim does. False: nothing to undo.
    pub fn undo(&mut self, count: usize, redo: bool, host: &mut dyn Host) -> bool {
        if !host.editable() {
            return false;
        }
        let mut any = false;
        for _ in 0..count {
            let b = host.buffer_mut();
            let version = b.version();
            let carets = b.undo_carets().map(<[Selection]>::to_vec);
            if !(if redo { b.redo() } else { b.undo() }) {
                break;
            }
            any = true;
            let carets = if redo { b.undo_carets().map(<[Selection]>::to_vec) } else { carets };
            let v = View::new(b);
            let changes = b.changes_since(version).unwrap_or_default();
            // The first line that changed, in the text as it is now.
            let (mut top, mut added) = (usize::MAX, 0);
            for (s, removed, inserted) in changes {
                if top != usize::MAX && top > s + removed {
                    top = top - removed + inserted;
                }
                if s <= top {
                    (top, added) = (s, if removed == 0 { inserted } else { 0 });
                }
            }
            let mut line = v.line_of(top.min(v.len_chars()));
            // Lines put in after a line's end start on the next one.
            if added > 0 && top > v.start(line) && v.ch(top) == '\n' && v.ch(top + added) == '\n' {
                line += 1;
            }
            let was = carets.as_ref().and_then(|c| c.last()).map(|s| s.range().start.min(v.len_chars()));
            self.settle(match was {
                Some(p) if v.line_of(p) == line || (!redo && v.line_of(p) + 1 == line) => p,
                _ => v.first_nonblank(line),
            });
        }
        self.after(host);
        any
    }

    /// Leave whatever is going on: the editor lost its text or the mode is switched off.
    pub fn reset(&mut self, host: &mut dyn Host, shared: &mut Shared) {
        if self.mode.is_typing() {
            self.finish_typing(host, shared);
        }
        self.prompt = None;
        self.confirm = None;
        self.pending.clear();
        self.settle(self.cur);
        self.show(host);
    }
}
