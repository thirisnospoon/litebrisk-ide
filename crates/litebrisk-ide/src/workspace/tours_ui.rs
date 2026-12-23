//! Code tours (crate `tours`): the window that lists the project's, playing one step by step
//! with a card at its line in the editor (`card`), and making and changing them. The window
//! and its button come only with a project that has tours. A tour is the project's text:
//! nothing in it runs, and its links go where every link of a document may go.

mod card;

use super::hub::field;
use super::menu_ui::Entry;
use super::{LeftTool, Workspace};
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::{self, OneLine};
use card::{Shown, TourCard};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, AnyElement, AnyWindowHandle, Context, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton, Pixels, Point, ScrollStrategy, UniformListScrollHandle, WeakEntity, Window};
use i18n::{tr, trf};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tours::{Place, Step, Tour};

/// What the card asks for.
#[derive(Clone)]
pub(super) enum TourCmd {
    Back,
    Next,
    End,
    Edit,
    Add,
    Save,
    Cancel,
    Delete,
    PutHere,
    Link(String),
}

/// A step that is being written.
pub(super) struct Draft {
    /// The name of a tour that is new.
    tour: Option<Entity<Editor>>,
    title: Entity<Editor>,
    text: Entity<Editor>,
    /// Where it is, for reading.
    place: String,
    /// Its file and 0-based line; None for a step without a place.
    at: Option<(String, usize)>,
    /// It is a step of the tour already, not a new one after the shown one.
    old: bool,
}

struct Play {
    tour: Tour,
    /// As it was read: another one on the disk now is not written over.
    read: Option<Tour>,
    step: usize,
    card: Entity<TourCard>,
    /// Where the card is; None: over the window, for a step without a place.
    editor: Option<WeakEntity<Editor>>,
}

pub(super) struct Tours {
    pub focus: FocusHandle,
    /// The project has the folder.
    any: bool,
    list: Vec<Tour>,
    broken: Vec<(PathBuf, String)>,
    generation: u64,
    /// The tour to play once the files are read, and in which window.
    wanted: Option<(PathBuf, AnyWindowHandle)>,
    open: HashSet<PathBuf>,
    selected: usize,
    scroll: UniformListScrollHandle,
    play: Option<Play>,
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Tour(usize),
    Step(usize, usize),
    Broken(usize),
}

impl Tours {
    pub fn new(root: &Path, cx: &mut Context<Workspace>) -> Self {
        Tours {
            focus: cx.focus_handle(),
            any: tours::has_folder(root),
            list: Vec::new(),
            broken: Vec::new(),
            generation: 0,
            wanted: None,
            open: HashSet::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            play: None,
        }
    }

    /// The window has something to show.
    pub fn shown(&self) -> bool {
        self.any && settings::code_tours()
    }

    pub fn fields(&self, cx: &gpui::App) -> Vec<Entity<Editor>> {
        let Some(d) = self.play.as_ref().and_then(|p| p.card.read(cx).draft.as_ref()) else { return Vec::new() };
        d.tour.iter().chain([&d.title, &d.text]).cloned().collect()
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, t) in self.list.iter().enumerate() {
            rows.push(Row::Tour(i));
            if self.open.contains(&t.path) {
                rows.extend((0..t.steps.len()).map(|s| Row::Step(i, s)));
            }
        }
        rows.extend((0..self.broken.len()).map(Row::Broken));
        rows
    }

    /// (tour, step, steps, the 0-based line of the card) of what plays, for the smoke.
    #[cfg(feature = "smoke")]
    pub fn playing(&self, cx: &gpui::App) -> Option<(String, usize, usize, Option<usize>)> {
        let p = self.play.as_ref()?;
        let line = p.editor.as_ref().and_then(|e| e.upgrade()).and_then(|e| e.read(cx).line_card_line());
        Some((p.tour.title.clone(), p.step, p.tour.steps.len(), line))
    }

    #[cfg(feature = "smoke")]
    pub fn note(&self, cx: &gpui::App) -> Option<String> {
        self.play.as_ref()?.card.read(cx).shown.as_ref()?.note.clone()
    }

    #[cfg(feature = "smoke")]
    pub fn counts(&self) -> (usize, usize) {
        (self.list.len(), self.broken.len())
    }
}

impl Workspace {
    /// Whether the project has tours now, and what is in them when somebody looks.
    pub(super) fn tours_changed(&mut self, cx: &mut Context<Self>) {
        self.tours.any = tours::has_folder(&self.root);
        if self.left == Some(LeftTool::Tours) || self.tours.play.is_some() {
            self.read_tours(cx);
        }
    }

    pub(super) fn tours_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        if saved.iter().any(|p| tours::is_tour(p)) {
            self.tours_changed(cx);
        }
    }

    /// Reads the tours off the UI thread, then plays the one that is wanted.
    fn read_tours(&mut self, cx: &mut Context<Self>) {
        self.tours.generation += 1;
        let (generation, root) = (self.tours.generation, self.root.clone());
        let task = cx.background_executor().spawn(async move { tours::load(&root) });
        cx.spawn(async move |this, cx| {
            let (list, broken) = task.await;
            let wanted = this.update(cx, |this, cx| {
                // A newer reading plays it.
                if this.tours.generation != generation {
                    return None;
                }
                let first = this.tours.list.is_empty() && list.len() == 1;
                if first {
                    this.tours.open.insert(list[0].path.clone());
                }
                (this.tours.list, this.tours.broken) = (list, broken);
                this.tours.selected = this.tours.selected.min(this.tours.rows().len().saturating_sub(1));
                cx.notify();
                this.tours.wanted.take()
            });
            if let Ok(Some((path, window))) = wanted {
                let _ = window.update(cx, |_, window, cx| this.update(cx, |this, cx| this.play_file(&path, window, cx)));
            }
        })
        .detach();
    }

    pub(super) fn tours_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.tours.focus);
        self.read_tours(cx);
    }

    /// Start Tour on a file in the Project tree.
    pub(super) fn start_tour_file(&mut self, path: &Path, window: &Window, cx: &mut Context<Self>) {
        self.tours.wanted = Some((path.to_path_buf(), window.window_handle()));
        self.read_tours(cx);
    }

    fn play_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.tours.list.iter().find(|t| t.path == path).cloned() {
            self.play_tour(t, 0, window, cx);
        } else if let Some((_, e)) = self.tours.broken.iter().find(|b| b.0 == path) {
            let text = trf("{file} is not a tour: {error}", &[("file", &self.rel(path)), ("error", e)]);
            self.show_toast(text, true, cx);
        }
    }

    fn play_tour(&mut self, tour: Tour, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        if tour.steps.is_empty() {
            self.show_toast(trf("{tour} has no steps yet: Add Code Tour Step puts one at the caret", &[("tour", &tour.title)]), false, cx);
        }
        self.begin_play(tour.clone(), Some(tour), step, window, cx);
        self.show_step(window, cx);
    }

    fn begin_play(&mut self, tour: Tour, read: Option<Tour>, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.take_card(cx);
        let card = match self.tours.play.take() {
            Some(p) => p.card,
            None => {
                let card = cx.new(TourCard::new);
                cx.subscribe_in(&card, window, |this, _, cmd: &TourCmd, window, cx| this.tour_cmd(cmd.clone(), window, cx)).detach();
                card
            }
        };
        self.tours.play = Some(Play { tour, read, step, card, editor: None });
    }

    /// Takes the card off the editor it is in.
    fn take_card(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.tours.play.as_mut().and_then(|p| p.editor.take()).and_then(|e| e.upgrade()) {
            e.update(cx, |e, cx| e.clear_line_card(cx));
        }
    }

    /// Opens the shown step's file and puts the card at its line.
    fn show_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.take_card(cx);
        let Some((tour, i)) = self.tours.play.as_ref().map(|p| (p.tour.clone(), p.step)) else { return };
        let Some(step) = tour.steps.get(i) else { return };
        let mut shown = Shown::new(step, &tour, i, &self.root);
        let path = step.file.as_ref().map(|f| self.root.join(f));
        let mut editor = None;
        match &path {
            Some(p) if p.is_file() => {
                self.open_file(p, window, cx);
                editor = self.active_editor().filter(|e| e.read(cx).path.as_ref() == Some(p)).cloned();
            }
            Some(_) => shown.note = Some(trf("{file} is not in the project", &[("file", step.file.as_deref().unwrap_or_default())])),
            None => shown.note = step.uri().map(|u| trf("The step is about {address}, outside the project", &[("address", u)])),
        }
        let card = self.tours.play.as_ref().map(|p| p.card.clone());
        let Some(card) = card else { return };
        if let Some(e) = &editor {
            let place = tour.place(i, &e.read(cx).text_string());
            if let Place::Lost(_) = place {
                (shown.note, shown.lost) = (Some(tr("Its line is not found any more: this is where it was").into()), true);
            }
            let view = card.clone();
            e.update(cx, |e, cx| {
                e.go_to_line(place.line(), cx);
                e.set_line_card(place.line(), view.into(), cx);
            });
        }
        window.focus(&card.read(cx).focus);
        card.update(cx, |c, cx| c.show(shown, cx));
        if let Some(p) = self.tours.play.as_mut() {
            p.editor = editor.map(|e| e.downgrade());
        }
        if let Some(t) = self.tours.list.iter().position(|t| t.path == tour.path).filter(|_| self.left == Some(LeftTool::Tours)) {
            self.tours.open.insert(tour.path.clone());
            if let Some(row) = self.tours.rows().iter().position(|r| *r == Row::Step(t, i)) {
                self.tours.selected = row;
                self.tours.scroll.scroll_to_item(row, ScrollStrategy::Center);
            }
        }
        cx.notify();
    }

    fn end_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.take_card(cx);
        if self.tours.play.take().is_some() {
            self.focus_editor(window, cx);
        }
        cx.notify();
    }

    fn step_to(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.tours.play.as_mut() else { return };
        // A step that is being written is not thrown away by a key.
        if p.card.read(cx).draft.is_some() {
            return;
        }
        if !forward {
            p.step = p.step.saturating_sub(1);
        } else if p.step + 1 < p.tour.steps.len() {
            p.step += 1;
        } else {
            let next = p.tour.next.clone().and_then(|n| self.tours.list.iter().find(|t| t.title == n).cloned());
            return match next {
                Some(t) => self.play_tour(t, 0, window, cx),
                None => self.end_tour(window, cx),
            };
        }
        self.show_step(window, cx);
    }

    fn tour_cmd(&mut self, cmd: TourCmd, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            TourCmd::Back => self.step_to(false, window, cx),
            TourCmd::Next => self.step_to(true, window, cx),
            TourCmd::End => self.end_tour(window, cx),
            TourCmd::Edit => self.edit_step(window, cx),
            TourCmd::Add => self.add_step(window, cx),
            TourCmd::Save => self.save_step(window, cx),
            TourCmd::Cancel => self.cancel_draft(window, cx),
            TourCmd::Delete => self.delete_step(window, cx),
            TourCmd::PutHere => self.put_step_here(window, cx),
            TourCmd::Link(url) => self.tour_link(&url, window, cx),
        }
        cx.notify();
    }

    fn tour_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(n) = url.strip_prefix("step:").and_then(|n| n.parse::<usize>().ok()) {
            if let Some(p) = self.tours.play.as_mut().filter(|p| (1..=p.tour.steps.len()).contains(&n)) {
                p.step = n - 1;
                self.show_step(window, cx);
            }
            return;
        }
        if url.starts_with("command:") {
            self.show_toast(trf("Commands in a tour are not run: {command}", &[("command", url)]), false, cx);
            return;
        }
        let file = tours::inside(url.split(['#', '?']).next().unwrap_or_default()).map(|f| self.root.join(f)).filter(|p| p.is_file());
        match file {
            Some(p) => self.open_file(&p, window, cx),
            None => {
                if let Err(e) = crate::links::open_url(cx, url) {
                    self.show_toast(e, true, cx);
                }
            }
        }
    }

    // --- Making and changing ----------------------------------------------------------------

    /// The file and 0-based line of the caret, for a step.
    fn caret_place(&self, cx: &gpui::App) -> Option<(String, usize)> {
        let e = self.active_editor()?.read(cx);
        let rel = e.path.as_ref()?.strip_prefix(&self.root).ok()?.to_string_lossy().replace('\\', "/");
        Some((rel, e.caret_line_col().0))
    }

    fn open_draft(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.tours.play.as_ref().map(|p| p.card.clone()) else { return };
        self.take_card(cx);
        let first = draft.tour.clone().unwrap_or_else(|| draft.text.clone());
        let line = draft.at.as_ref().map(|a| a.1);
        card.update(cx, |c, cx| {
            c.draft = Some(draft);
            cx.notify();
        });
        if let Some((e, line)) = self.active_editor().cloned().zip(line) {
            let view = card.clone();
            e.update(cx, |e, cx| e.set_line_card(line, view.into(), cx));
            if let Some(p) = self.tours.play.as_mut() {
                p.editor = Some(e.downgrade());
            }
        }
        window.focus(&first.read(cx).focus_handle(cx));
    }

    fn draft(&self, step: Option<&Step>, at: Option<(String, usize)>, tour: bool, cx: &mut Context<Self>) -> Draft {
        let (title, text) = step.map(|s| (s.title.clone(), s.text.clone())).unwrap_or_default();
        Draft {
            tour: tour.then(|| field("", cx)),
            title: field(&title, cx),
            text: cx.new(|cx| Editor::text_area(&text, cx)),
            place: at.as_ref().map(|(f, l)| format!("{f}:{}", l + 1)).unwrap_or_default(),
            at,
            old: step.is_some(),
        }
    }

    /// New Code Tour: its name and first step are written at the caret; no file before Save.
    pub(super) fn new_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing_step(cx) {
            return;
        }
        let Some(at) = self.caret_place(cx) else {
            self.show_toast(tr("Open a file of the project and put the caret where the tour begins").into(), false, cx);
            return;
        };
        self.begin_play(Tour::new(&self.root, ""), None, 0, window, cx);
        let draft = self.draft(None, Some(at), true, cx);
        self.open_draft(draft, window, cx);
        cx.notify();
    }

    fn writing_step(&self, cx: &gpui::App) -> bool {
        self.tours.play.as_ref().is_some_and(|p| p.card.read(cx).draft.is_some())
    }

    /// A new step at the caret after the shown one, or a new tour when none plays.
    pub(super) fn add_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tours.play.is_none() {
            return self.new_tour(window, cx);
        }
        if self.writing_step(cx) {
            return;
        }
        let Some(at) = self.caret_place(cx) else {
            self.show_toast(tr("Open a file of the project and put the caret on a line").into(), false, cx);
            return;
        };
        let draft = self.draft(None, Some(at), false, cx);
        self.open_draft(draft, window, cx);
    }

    fn edit_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((step, editor)) = self.tours.play.as_ref().and_then(|p| Some((p.tour.steps.get(p.step)?.clone(), p.editor.clone()))) else { return };
        let line = editor.and_then(|e| e.upgrade()).and_then(|e| e.read(cx).line_card_line());
        let at = step.file.clone().zip(line);
        let draft = self.draft(Some(&step), at, false, cx);
        self.open_draft(draft, window, cx);
    }

    #[cfg(feature = "smoke")]
    pub(super) fn edit_step_for_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_step(window, cx);
    }

    fn cancel_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.tours.play.as_ref() else { return };
        p.card.update(cx, |c, cx| {
            c.draft = None;
            cx.notify();
        });
        // A new tour, or one without steps, has nothing to go back to.
        match p.tour.steps.is_empty() {
            true => self.end_tour(window, cx),
            false => self.show_step(window, cx),
        }
    }

    /// Saves the tour that plays. False when its file is another one by now, or cannot be written.
    fn store_tour(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.tours.play.as_mut() else { return false };
        let on_disk = std::fs::read_to_string(&p.tour.path).ok().and_then(|t| Tour::parse(&p.tour.path, &t).ok());
        let failed = if on_disk != p.read {
            Some(trf("{file} was changed meanwhile: start the tour again to change it", &[("file", &p.tour.path.display().to_string())]))
        } else {
            p.tour.save().err().map(|e| format!("{}: {e}", p.tour.path.display()))
        };
        if let Some(e) = failed {
            self.show_toast(e, true, cx);
            return false;
        }
        // As it is read next time.
        p.read = Tour::parse(&p.tour.path, &p.tour.source()).ok();
        self.reload_editors(cx);
        self.tours.any = true;
        self.read_tours(cx);
        true
    }

    /// Changes the tour that plays with `f`, and its file; the change is taken back when that fails.
    fn change_tour(&mut self, f: impl FnOnce(&mut Play), cx: &mut Context<Self>) -> bool {
        let Some(p) = self.tours.play.as_mut() else { return false };
        let before = (p.tour.clone(), p.step);
        f(p);
        if self.store_tour(cx) {
            return true;
        }
        if let Some(p) = self.tours.play.as_mut() {
            (p.tour, p.step) = before;
        }
        false
    }

    fn save_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.tours.play.as_ref().map(|p| p.card.clone()) else { return };
        let Some((name, title, text, at, old)) = card.read(cx).draft.as_ref().map(|d| {
            let read = |e: &Entity<Editor>| e.read(cx).text_string().trim().to_string();
            (d.tour.as_ref().map(read), read(&d.title), read(&d.text), d.at.clone(), d.old)
        }) else {
            return;
        };
        if name.as_ref().is_some_and(String::is_empty) {
            self.show_toast(tr("Enter a name of the tour").into(), true, cx);
            return;
        }
        if title.is_empty() && text.is_empty() {
            self.show_toast(tr("Write what there is to see at this line").into(), true, cx);
            return;
        }
        let code = self.active_editor().map(|e| e.read(cx).text_string()).unwrap_or_default();
        let root = self.root.clone();
        let saved = self.change_tour(
            |p| {
                if let Some(n) = &name {
                    p.tour = Tour::new(&root, n);
                }
                if old {
                    if let Some(s) = p.tour.steps.get_mut(p.step) {
                        (s.title, s.text) = (title, text);
                    }
                } else if let Some((file, line)) = at {
                    let mut s = Step::new(file, line, &code, text);
                    s.title = title;
                    p.step = if p.tour.steps.is_empty() { 0 } else { p.step + 1 };
                    p.tour.steps.insert(p.step.min(p.tour.steps.len()), s);
                }
            },
            cx,
        );
        if saved {
            self.show_step(window, cx);
        }
    }

    fn put_step_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((file, line)), Some(code)) = (self.caret_place(cx), self.active_editor().map(|e| e.read(cx).text_string())) else { return };
        let saved = self.change_tour(
            |p| {
                if let Some(s) = p.tour.steps.get_mut(p.step) {
                    s.move_to(file, line, &code);
                }
            },
            cx,
        );
        // What is being written stays; its step is at the caret now.
        if saved && self.writing_step(cx) {
            let place = self.caret_place(cx);
            let Some(p) = self.tours.play.as_ref() else { return };
            let view = p.card.clone();
            p.card.update(cx, |c, cx| {
                if let (Some(d), Some((f, l))) = (c.draft.as_mut(), &place) {
                    d.place = format!("{f}:{}", l + 1);
                }
                cx.notify();
            });
            self.take_card(cx);
            if let Some((e, (_, line))) = self.active_editor().cloned().zip(place) {
                e.update(cx, |e, cx| e.set_line_card(line, view.into(), cx));
                if let Some(p) = self.tours.play.as_mut() {
                    p.editor = Some(e.downgrade());
                }
            }
        } else if saved {
            self.show_step(window, cx);
        }
    }

    fn delete_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.change_tour(
            |p| {
                if p.step < p.tour.steps.len() {
                    p.tour.steps.remove(p.step);
                    p.step = p.step.min(p.tour.steps.len().saturating_sub(1));
                }
            },
            cx,
        );
        if saved {
            self.cancel_draft(window, cx);
        }
    }

    /// Moves a step of a listed tour one place up or down.
    fn move_step(&mut self, tour: usize, step: usize, down: bool, cx: &mut Context<Self>) {
        let Some(t) = self.tours.list.get(tour) else { return };
        let to = if down { step + 1 } else { step.wrapping_sub(1) };
        if step >= t.steps.len() || to >= t.steps.len() {
            return;
        }
        let mut t = t.clone();
        t.steps.swap(step, to);
        match t.save() {
            Ok(()) => {
                if let Some(p) = self.tours.play.as_mut().filter(|p| p.tour.path == t.path) {
                    p.step = if p.step == step { to } else if p.step == to { step } else { p.step };
                    (p.tour, p.read) = (t.clone(), Tour::parse(&t.path, &t.source()).ok());
                }
                self.tours.selected = if down { self.tours.selected + 1 } else { self.tours.selected.saturating_sub(1) };
                self.reload_editors(cx);
                self.read_tours(cx);
            }
            Err(e) => self.show_toast(format!("{}: {e}", t.path.display()), true, cx),
        }
    }

    // --- Actions and keys -------------------------------------------------------------------

    /// The actions of tours. True if handled.
    pub(super) fn tour_action(&mut self, a: keymap::Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use keymap::Action as A;
        match a {
            A::NewTour => self.new_tour(window, cx),
            A::AddTourStep => self.add_step(window, cx),
            A::TourNext => self.step_to(true, window, cx),
            A::TourBack => self.step_to(false, window, cx),
            A::EndTour => self.end_tour(window, cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn tour_plays(&self) -> bool {
        self.tours.play.is_some()
    }

    pub(super) fn tours_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (k, m) = (e.keystroke.key.as_str(), &e.keystroke.modifiers);
        let plain = !m.control && !m.alt && !m.platform;
        if let Some(card) = self.tours.play.as_ref().map(|p| p.card.clone()) {
            let fields = self.tours.fields(cx);
            if let Some(i) = fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window)) {
                let text = i + 1 == fields.len();
                match k {
                    "enter" if m.control => self.save_step(window, cx),
                    "escape" if plain => self.cancel_draft(window, cx),
                    "enter" | "tab" if plain && !text => window.focus(&fields[i + 1].read(cx).focus_handle(cx)),
                    "tab" if m.shift && i > 0 => window.focus(&fields[i - 1].read(cx).focus_handle(cx)),
                    _ => return false,
                }
                return true;
            }
            if card.read(cx).focus.is_focused(window) && plain {
                match k {
                    "right" | "enter" | "space" => self.step_to(true, window, cx),
                    "left" => self.step_to(false, window, cx),
                    "escape" => self.end_tour(window, cx),
                    _ => return false,
                }
                return true;
            }
        }
        if self.left != Some(LeftTool::Tours) || !self.tours.focus.is_focused(window) || !plain {
            return false;
        }
        let rows = self.tours.rows();
        let row = rows.get(self.tours.selected).cloned();
        match (k, &row) {
            ("up", _) => self.tours.selected = self.tours.selected.saturating_sub(1),
            ("down", _) => self.tours.selected = (self.tours.selected + 1).min(rows.len().saturating_sub(1)),
            ("right" | "left", Some(Row::Tour(t))) => {
                let path = self.tours.list[*t].path.clone();
                if k == "right" {
                    self.tours.open.insert(path);
                } else {
                    self.tours.open.remove(&path);
                }
            }
            ("enter", Some(r)) => self.start_row(r.clone(), window, cx),
            ("escape", _) => self.focus_editor(window, cx),
            _ => return false,
        }
        self.tours.scroll.scroll_to_item(self.tours.selected, ScrollStrategy::Center);
        cx.notify();
        true
    }

    fn start_row(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            Row::Tour(t) => {
                if let Some(t) = self.tours.list.get(t).cloned() {
                    self.play_tour(t, 0, window, cx);
                }
            }
            Row::Step(t, s) => {
                if let Some(t) = self.tours.list.get(t).cloned() {
                    self.play_tour(t, s, window, cx);
                }
            }
            Row::Broken(b) => {
                if let Some((p, _)) = self.tours.broken.get(b).cloned() {
                    self.open_file(&p, window, cx);
                }
            }
        }
    }

    fn row_menu(&mut self, row: Row, at: Point<Pixels>, cx: &mut Context<Self>) {
        let item = |label: &str, enabled: bool, run: super::menu_ui::MenuFn| Entry::Item { label: label.into(), shortcut: String::new(), enabled, run };
        let path = match &row {
            Row::Tour(t) | Row::Step(t, _) => self.tours.list.get(*t).map(|t| t.path.clone()),
            Row::Broken(b) => self.tours.broken.get(*b).map(|b| b.0.clone()),
        };
        let Some(path) = path else { return };
        let mut entries = Vec::new();
        if let Row::Step(t, s) = row {
            let last = self.tours.list.get(t).map_or(0, |t| t.steps.len()).saturating_sub(1);
            entries.push(item(tr("Go to Step"), true, Rc::new(move |this, w, cx| this.start_row(Row::Step(t, s), w, cx))));
            entries.push(item(
                tr("Edit Step"),
                true,
                Rc::new(move |this, w, cx| {
                    this.start_row(Row::Step(t, s), w, cx);
                    this.edit_step(w, cx);
                }),
            ));
            entries.push(item(tr("Move Step Up"), s > 0, Rc::new(move |this, _, cx| this.move_step(t, s, false, cx))));
            entries.push(item(tr("Move Step Down"), s < last, Rc::new(move |this, _, cx| this.move_step(t, s, true, cx))));
        } else if matches!(row, Row::Tour(_)) {
            let r = row.clone();
            entries.push(item(tr("Start Tour"), true, Rc::new(move |this, w, cx| this.start_row(r.clone(), w, cx))));
        }
        entries.push(Entry::Separator);
        entries.push(item(tr("Open the Tour's File"), true, Rc::new(move |this, w, cx| this.open_file(&path, w, cx))));
        self.open_menu(at, entries, cx);
    }

    // --- Drawing ----------------------------------------------------------------------------

    /// The card of a step without a place in the project: over the editors.
    pub(super) fn render_tour_card(&self) -> Option<AnyElement> {
        let p = self.tours.play.as_ref().filter(|p| p.editor.as_ref().is_none_or(|e| e.upgrade().is_none()))?;
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(ui_px(56.))
                .flex()
                .justify_center()
                .child(div().w(ui_px(560.)).max_w(gpui::relative(0.9)).occlude().child(p.card.clone()))
                .into_any_element(),
        )
    }

    fn tour_row(&self, i: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let sel = i == self.tours.selected;
        let playing = self.tours.play.as_ref().map(|p| (&p.tour.path, p.step));
        let r = row.clone();
        let base = div()
            .id(("tour-row", i))
            .w_full()
            .h(ui_px(26.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(7.))
            .cursor_pointer()
            .when(sel, |d| d.bg(Theme::selection_row()))
            .when(!sel, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let r = r.clone();
                    move |this, e: &gpui::MouseDownEvent, _, cx| {
                        this.tours.selected = i;
                        this.row_menu(r.clone(), e.position, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                this.tours.selected = i;
                window.focus(&this.tours.focus);
                match &r {
                    // A click folds a tour; the button and a double click start it.
                    Row::Tour(t) if e.click_count() < 2 => {
                        let path = this.tours.list[*t].path.clone();
                        if !this.tours.open.remove(&path) {
                            this.tours.open.insert(path);
                        }
                    }
                    r => this.start_row(r.clone(), window, cx),
                }
                cx.notify();
            }));
        let quiet = |t: String| div().flex_none().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(t);
        match row {
            Row::Tour(t) => {
                let tour = &self.tours.list[*t];
                let open = self.tours.open.contains(&tour.path);
                let r = row.clone();
                base.pl(px(8.))
                    .child(crate::icons::tree_arrow(!tour.steps.is_empty(), open, Theme::text_dim()))
                    .child(div().flex_1().min_w_0().one_line().text_color(Theme::text()).child(tour.title.clone()))
                    .child(quiet(tour.steps.len().to_string()))
                    .child(ui_kit::view_button(("tour-start", i), "play", tr("Start Tour"), false).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.start_row(r.clone(), window, cx);
                    })))
                    .into_any_element()
            }
            Row::Step(t, s) => {
                let (tour, step) = (&self.tours.list[*t], &self.tours.list[*t].steps[*s]);
                let here = playing == Some((&tour.path, *s));
                let file = step.file.as_deref().and_then(|f| f.rsplit('/').next()).unwrap_or_default().to_string();
                base.pl(px(28.))
                    .child(div().w(ui_px(16.)).flex_none().text_size(ui_px(12.)).text_color(if here { Theme::accent() } else { Theme::text_dim() }).child((s + 1).to_string()))
                    .child(div().flex_1().min_w_0().one_line().text_color(if here { Theme::text() } else { Theme::text_muted() }).child(step.name()))
                    .child(quiet(file))
                    .into_any_element()
            }
            Row::Broken(b) => {
                let (path, error) = &self.tours.broken[*b];
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let tip = error.clone();
                base.pl(px(12.))
                    .child(crate::icons::ui_icon("triangle-alert", 13., Theme::warning()))
                    .child(div().flex_1().min_w_0().one_line().text_color(Theme::text_muted()).child(name))
                    .child(quiet(tr("not a tour").into()))
                    .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.clone().into())).into())
                    .into_any_element()
            }
        }
    }

    /// The Code Tours tool window.
    pub(super) fn render_tours(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rows = Rc::new(self.tours.rows());
        let n = rows.len();
        div()
            .id("tours")
            .track_focus(&self.tours.focus)
            .size_full()
            .flex()
            .flex_col()
            .text_size(ui_px(13.))
            .child(
                ui_kit::tool_header().child(div().flex_1().min_w_0().child(ui_kit::tool_title(tr("Code Tours")))).child(
                    ui_kit::view_button("tour-new", "plus", tr("New Code Tour at the Caret…"), false).on_click(cx.listener(|this, _, window, cx| this.new_tour(window, cx))),
                ),
            )
            .when(n == 0, |d| {
                d.child(div().px(px(12.)).py(px(4.)).text_color(Theme::text_muted()).child(tr("No tours in .tours. A new one begins at the caret, with a text for the line.")))
            })
            .when(n > 0, |d| {
                d.child(
                    uniform_list(
                        "tour-rows",
                        n,
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| range.filter_map(|i| rows.get(i).map(|r| this.tour_row(i, r, cx))).collect()),
                    )
                    .flex_1()
                    .track_scroll(self.tours.scroll.clone()),
                )
            })
            .into_any_element()
    }
}
