//! Check RegExp: the pattern of the `re` call at the caret, its flags and a sample
//! text with the matches and groups marked as you type. The project's own Python matches
//! (run::regex_try), so the answer is what the program will get. Replace writes the changed
//! pattern back as a correct literal.

use super::git_merge_ui::dialog_frame;
use super::Workspace;
use crate::editor::Editor;
use crate::regex_code;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, AnyElement, Context, Entity, Focusable, KeyDownEvent, Subscription, Window};
use i18n::{tr, trf};
use run::regex_try::{self, Failure, Matches, Request};
use std::ops::Range;
use std::time::Duration;
use syntax::regex_call::{pattern_at, PatternCall};

/// The pause in typing before Python is asked.
const DELAY: Duration = Duration::from_millis(150);
/// A longer sample is a file, not a sample.
const MAX_SAMPLE: usize = 200_000;
/// Groups marked in the sample; a list of all of them is below it.
const MAX_MARKS: usize = 5_000;
/// Characters of a match shown in the list.
const SHOWN: usize = 200;

const FLAGS: [(char, &str, &str); 5] =
    [('I', "regex-i", "IGNORECASE"), ('M', "regex-m", "MULTILINE"), ('S', "regex-s", "DOTALL"), ('X', "regex-x", "VERBOSE"), ('A', "regex-a", "ASCII")];

pub(super) enum Answer {
    /// Nothing was asked yet.
    Waiting,
    /// Python cannot be asked, and why.
    Off(String),
    Given(Result<Matches, Failure>),
}

pub(super) struct RegexPanel {
    target: Entity<Editor>,
    call: PatternCall,
    /// The literal as it stands in the code, and the pattern it makes.
    code: String,
    was: String,
    pub(super) pattern: Entity<Editor>,
    pub(super) sample: Entity<Editor>,
    flags: String,
    pub(super) answer: Answer,
    /// The sample the answer is for.
    chars: Vec<char>,
    /// What was asked last; the same question is not asked twice.
    asked: Option<Request>,
    running: bool,
    _subs: [Subscription; 2],
}

/// A match (its number) or a group of it.
type Row = (usize, usize);

impl RegexPanel {
    pub(super) fn fields(&self) -> [Entity<Editor>; 2] {
        [self.pattern.clone(), self.sample.clone()]
    }

    fn request(&self, cx: &gpui::App) -> Request {
        Request {
            pattern: self.pattern.read(cx).text_string(),
            flags: self.flags.clone(),
            bytes: self.call.parts.iter().any(|p| p.prefix.contains(['b', 'B'])),
            whole: match self.call.function {
                f @ ("match" | "fullmatch") => Some(f),
                _ => None,
            },
            text: self.sample.read(cx).text_string(),
        }
    }

    fn found(&self) -> Option<&Matches> {
        match &self.answer {
            Answer::Given(Ok(m)) => Some(m),
            _ => None,
        }
    }

    fn rows(&self) -> usize {
        self.found().map_or(0, |m| m.matches.len() * m.names.len())
    }

    fn row(&self, i: usize) -> Option<(Row, Option<Range<usize>>)> {
        let m = self.found()?;
        let (n, g) = (i / m.names.len(), i % m.names.len());
        Some(((n, g), m.matches.get(n)?.get(g)?.clone()))
    }

    /// The characters of a match on one line.
    fn shown(&self, r: &Range<usize>) -> String {
        let r = r.start.min(self.chars.len())..r.end.min(self.chars.len());
        let long = r.len() > SHOWN;
        let mut s: String = self.chars[r].iter().take(SHOWN).map(|c| if *c == '\n' { '⏎' } else { *c }).collect();
        if long {
            s.push('…');
        }
        s
    }

    fn status(&self) -> (String, gpui::Hsla) {
        let bad = |s: String| (s, Theme::error());
        match &self.answer {
            Answer::Waiting => (tr("Matching…").into(), Theme::text_dim()),
            Answer::Off(why) => bad(why.clone()),
            Answer::Given(Err(Failure::Pattern(e, Some(at)))) => {
                bad(trf("Not a valid pattern: {error} (character {n})", &[("error", e), ("n", &(at + 1).to_string())]))
            }
            Answer::Given(Err(Failure::Pattern(e, None))) => bad(trf("Not a valid pattern: {error}", &[("error", e)])),
            Answer::Given(Err(Failure::TooSlow)) => {
                let s = regex_try::LIMIT.as_secs().to_string();
                bad(trf("Stopped after {n} seconds: on this text the pattern tries too many ways to match", &[("n", &s)]))
            }
            Answer::Given(Err(Failure::Python(e))) => bad(trf("Python did not run: {error}", &[("error", e)])),
            Answer::Given(Ok(m)) if m.matches.is_empty() => (tr("No matches").into(), Theme::text_muted()),
            Answer::Given(Ok(m)) if m.more => {
                (trf("The first {n} matches", &[("n", &m.matches.len().to_string())]), Theme::text_muted())
            }
            Answer::Given(Ok(m)) => (trf("Matches: {n}", &[("n", &m.matches.len().to_string())]), Theme::text_muted()),
        }
    }
}

/// The `re` call at the caret.
fn call_here(ed: &Entity<Editor>, cx: &gpui::App) -> Option<(PatternCall, String)> {
    let e = ed.read(cx);
    if !e.is_python() {
        return None;
    }
    let text = e.text_string();
    let tree = e.tree_copy().or_else(|| super::refactor_ui::parse(&text))?;
    let byte = e.buffer.rope().char_to_byte(e.buffer.primary().head);
    Some((pattern_at(&tree, &text, byte)?.ok()?, text))
}

impl Workspace {
    /// Whether Alt+Enter offers the panel here.
    pub(super) fn regex_here(&self, ed: &Entity<Editor>, cx: &gpui::App) -> bool {
        call_here(ed, cx).is_some()
    }

    pub(super) fn open_regex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.python_editor(window, cx).and_then(|ed| call_here(&ed, cx).map(|c| (ed, c)));
        let Some((target, (call, text))) = here else {
            self.status = tr("Put the caret in the pattern of re.compile(), re.search() or another call of re").into();
            return cx.notify();
        };
        let was = match regex_code::pattern(&call.parts, &text) {
            Ok(p) => p,
            Err(e) => return self.show_toast(trf("The pattern cannot be read: {error}", &[("error", &e)]), true, cx),
        };
        let mut field = |text: &str| {
            let sub_text = text.to_string();
            let e = cx.new(|cx| {
                let mut e = Editor::scratch(&sub_text, cx);
                e.buffer.auto_pairs = false;
                e
            });
            let sub = cx.observe(&e, |this: &mut Workspace, _, cx| this.regex_changed(cx));
            (e, sub)
        };
        let (pattern, a) = field(&was);
        let (sample, b) = field(&self.regex_sample);
        window.focus(&sample.read(cx).focus_handle(cx));
        self.regex = Some(RegexPanel {
            code: text[call.literal.clone()].to_string(),
            flags: call.flags.clone(),
            target,
            call,
            was,
            pattern,
            sample,
            answer: Answer::Waiting,
            chars: Vec::new(),
            asked: None,
            running: false,
            _subs: [a, b],
        });
        self.regex_changed(cx);
    }

    /// The pattern, the flags or the sample may have changed (a field also tells of caret moves).
    fn regex_changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let python = self.interpreter(cx).map(|i| i.path);
        let Some(p) = self.regex.as_mut() else { return };
        let request = p.request(cx);
        if p.running || p.asked.as_ref() == Some(&request) {
            return;
        }
        let off = if platform::trust::restricted() {
            Some(tr("Restricted mode: trust this project to match with its Python"))
        } else if python.is_none() {
            Some(tr("Matching needs a Python interpreter: choose one in the status bar"))
        } else if request.text.len() > MAX_SAMPLE {
            Some(tr("The sample is too long"))
        } else {
            None
        };
        let (Some(python), None) = (python, off) else {
            p.answer = Answer::Off(off.unwrap_or_default().into());
            p.asked = Some(request);
            return self.show_regex_marks(cx);
        };
        p.running = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            // What stands there after the pause.
            let Ok(Some(request)) = this.update(cx, |this, cx| {
                let p = this.regex.as_mut()?;
                let r = p.request(cx);
                p.asked = Some(r.clone());
                Some(r)
            }) else {
                return;
            };
            let chars: Vec<char> = request.text.chars().collect();
            let answer = cx.background_executor().spawn(async move { regex_try::evaluate(&python, &request) }).await;
            let _ = this.update(cx, |this, cx| {
                let Some(p) = this.regex.as_mut() else { return };
                p.running = false;
                (p.answer, p.chars) = (Answer::Given(answer), chars);
                this.show_regex_marks(cx);
                // Typed on meanwhile.
                this.regex_changed(cx);
            });
        })
        .detach();
    }

    /// Marks the matches and their groups in the sample, and the mistake in the pattern.
    fn show_regex_marks(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.regex.as_ref() else { return };
        let mut marks: Vec<(Range<usize>, bool)> = Vec::new();
        for m in p.found().map_or(&[][..], |m| &m.matches) {
            marks.extend(m.iter().enumerate().filter_map(|(g, r)| Some((r.clone()?, g > 0))));
            if marks.len() > MAX_MARKS {
                break;
            }
        }
        // The painter wants them in order; a group is drawn over its match.
        marks.sort_by_key(|(r, group)| (r.start, *group));
        let mistake = match &p.answer {
            Answer::Given(Err(Failure::Pattern(_, Some(at)))) => vec![(*at..at + 1, true)],
            _ => Vec::new(),
        };
        for (e, marks) in [(p.sample.clone(), marks), (p.pattern.clone(), mistake)] {
            e.update(cx, |e, cx| {
                if e.shown_matches != marks {
                    e.shown_matches = marks;
                    cx.notify();
                }
            });
        }
    }

    fn toggle_regex_flag(&mut self, flag: char, cx: &mut Context<Self>) {
        let Some(p) = self.regex.as_mut().filter(|p| p.call.can_change_flags()) else { return };
        match p.flags.find(flag) {
            Some(i) => {
                p.flags.remove(i);
            }
            None => p.flags.push(flag),
        }
        self.regex_changed(cx);
    }

    fn close_regex(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.regex.as_ref() else { return };
        let mut edits = Vec::new();
        if replace {
            let pattern = p.pattern.read(cx).text_string();
            if pattern != p.was {
                match regex_code::literal(&pattern, &p.call.parts[0]) {
                    Ok(new) => edits.push((p.call.literal.clone(), new)),
                    Err(e) => return self.show_toast(e, true, cx),
                }
            }
            edits.extend(p.call.flags_edit(&p.flags));
        }
        let Some(p) = self.regex.take() else { return };
        self.regex_sample = p.sample.read(cx).text_string();
        window.focus(&p.target.read(cx).focus_handle(cx));
        cx.notify();
        if edits.is_empty() {
            return;
        }
        // The file can have been read again from the disk under the panel.
        if p.target.read(cx).text_string().get(p.call.literal.clone()) != Some(&p.code) {
            return self.show_toast(tr("The code has changed: the pattern was not replaced").into(), true, cx);
        }
        if p.target.read(cx).buffer.read_only {
            return self.show_toast(tr("The file is read-only").into(), true, cx);
        }
        p.target.update(cx, |e, cx| e.apply_byte_edits(edits, cx));
    }

    /// Keys while the panel is open; the rest go to the focused field.
    pub(super) fn regex_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.regex.as_ref() else { return false };
        let k = &e.keystroke;
        let in_pattern = p.pattern.read(cx).focus_handle(cx).is_focused(window);
        let in_sample = p.sample.read(cx).focus_handle(cx).is_focused(window);
        // Enter is a new line in the sample, and in a pattern that has several.
        let one_line = in_pattern && p.pattern.read(cx).buffer.len_lines() == 1;
        match k.key.as_str() {
            "enter" if k.modifiers.secondary() || (one_line && !k.modifiers.modified()) => self.close_regex(true, window, cx),
            "escape" => self.close_regex(false, window, cx),
            "tab" => {
                let next = if in_pattern { &p.sample } else { &p.pattern };
                window.focus(&next.read(cx).focus_handle(cx));
                cx.notify();
            }
            _ => return !in_pattern && !in_sample,
        }
        true
    }

    pub(super) fn render_regex(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.regex.as_ref()?;
        let area = |e: &Entity<Editor>, h: f32| {
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            div()
                .h(px(h))
                .flex_shrink_0()
                .relative()
                .border_1()
                .border_color(if focused { Theme::accent() } else { Theme::divider() })
                .rounded(px(ui_kit::RADIUS))
                .overflow_hidden()
                .child(e.clone())
        };
        let lines = p.pattern.read(cx).buffer.len_lines().clamp(1, 6) as f32;
        let pattern = area(&p.pattern, lines * crate::editor::line_height() + 6.);
        // Smaller in a low window, so that the list keeps some rows.
        let room = f32::from(window.viewport_size().height);
        let sample = area(&p.sample, (room * 0.24).clamp(80., 220.));
        let can_flag = p.call.can_change_flags();
        let flags = FLAGS.map(|(c, id, name)| {
            let on = p.flags.contains(c);
            if can_flag {
                ui_kit::chip(id, name.into(), on, false).on_click(cx.listener(move |this, _, _, cx| this.toggle_regex_flag(c, cx)))
            } else {
                ui_kit::chip(id, name.into(), on, false).opacity(0.5)
            }
        });
        let label = |s: &'static str| div().pt(px(8.)).pb(px(4.)).text_color(Theme::text_muted()).child(s);
        let (status, color) = p.status();
        let list = uniform_list(
            "regex-matches",
            p.rows(),
            cx.processor(|this, range: Range<usize>, _, _| {
                let Some(p) = this.regex.as_ref() else { return Vec::new() };
                range.filter_map(|i| p.row(i).map(|(row, r)| regex_row(p, i, row, r))).collect()
            }),
        )
        .size_full();
        let changed = p.pattern.read(cx).text_string() != p.was || p.call.flags_edit(&p.flags).is_some();
        let hint = if p.call.parts.len() > 1 { tr("The pattern is written in parts: a changed one becomes one string") } else { tr("Ctrl+Enter replace · Tab next field · Esc close") };
        let body = dialog_frame("regex-panel", 680., tr("Check RegExp"))
            .child(pattern)
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .text_size(ui_px(11.5))
                    .children(flags)
                    .when(!can_flag, |d| d.child(div().text_color(Theme::text_dim()).child(tr("Change these flags in the code")))),
            )
            .child(label(tr("Sample text")))
            .child(sample)
            .child(div().pt(px(8.)).pb(px(4.)).min_w_0().text_color(color).child(status))
            .child(div().h(ui_px(150.)).min_h(ui_px(48.)).flex_shrink().text_size(ui_px(12.)).child(list))
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(hint))
                    .child(ui_kit::button("regex-close", tr("Close"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_regex(false, w, cx))))
                    .child(ui_kit::button("regex-replace", tr("Replace in Code"), changed, true).when(changed, |b| {
                        b.on_click(cx.listener(|this, _, w, cx| this.close_regex(true, w, cx)))
                    })),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(24.)).occlude().child(body).into_any_element())
    }
}

/// One row of the list: a match with its number, or a group under it.
fn regex_row(p: &RegexPanel, i: usize, (n, g): Row, r: Option<Range<usize>>) -> AnyElement {
    let name = match (g, p.found().and_then(|m| m.names.get(g)?.as_deref())) {
        (0, _) => trf("Match {n}", &[("n", &(n + 1).to_string())]),
        (_, Some(name)) => name.to_string(),
        _ => trf("Group {n}", &[("n", &g.to_string())]),
    };
    let (place, text) = match &r {
        Some(r) if r.is_empty() => (r.start.to_string(), (tr("empty").to_string(), Theme::text_dim())),
        Some(r) => (format!("{}–{}", r.start, r.end), (p.shown(r), Theme::text())),
        None => (String::new(), (tr("took no part").to_string(), Theme::text_dim())),
    };
    div()
        .id(("regex-row", i))
        .h(ui_px(20.))
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(6.))
        .when(g > 0, |d| d.pl(px(22.)))
        .child(div().w(ui_px(if g > 0 { 104. } else { 120. })).flex_none().one_line().text_color(Theme::text_muted()).child(name))
        .child(div().w(ui_px(90.)).flex_none().one_line().text_color(Theme::text_dim()).child(place))
        .child(div().flex_1().min_w_0().one_line().font_family(settings::editor_font()).text_color(text.1).child(text.0))
        .into_any_element()
}
