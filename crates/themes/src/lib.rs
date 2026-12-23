//! Color themes as data: one [`Theme`] table each, in [`THEMES`]. The interface reads the one
//! in use through [`active`], an atomic load and an array read.
//!
//! Adding a theme is adding an entry to `palettes.rs`. A [`Seed`] of some thirty colors is
//! enough: [`Seed::ui`] mixes the remaining roles (hover, diff backgrounds, search marks, …)
//! from them and moves a color that would be hard to read toward the text color, all at
//! compile time. The tests hold every theme to the same contrast limits.
//!
//! The user's themes are made from pictures (`picture`) and join the others at run time
//! ([`add`]).

mod palettes;
pub mod picture;

pub use palettes::{COUNT, THEMES};

use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::RwLock;

/// A color as `0xRRGGBB`.
pub type Rgb = u32;

pub struct Theme {
    /// The name in `settings.json`.
    pub id: &'static str,
    /// The name people see. A proper name: not translated.
    pub name: &'static str,
    pub light: bool,
    pub ui: Ui<Rgb>,
    pub syntax: Syntax<Rgb>,
    pub hues: Hues<Rgb>,
    /// The terminal's 16 colors: black, red, green, yellow, blue, magenta, cyan, white, then
    /// the bright ones.
    pub ansi: [Rgb; 16],
    /// Lines of the Git log graph.
    pub lanes: [Rgb; 8],
    /// Nested brackets, from the outermost.
    pub brackets: [Rgb; 6],
    /// File icons keep the colors of what they stand for (Python's blue and yellow); false:
    /// they take the theme's hues.
    pub brand_icons: bool,
}

/// A set of named colors: `map` turns the table of one color type into another.
macro_rules! colors {
    ($(#[$m:meta])* $name:ident { $($(#[$fm:meta])* $f:ident,)* }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug)]
        pub struct $name<C> { $($(#[$fm])* pub $f: C,)* }

        impl<C: Copy> $name<C> {
            pub fn map<D>(&self, f: impl Fn(C) -> D) -> $name<D> {
                $name { $($f: f(self.$f),)* }
            }
        }
    };
}

colors! {
    /// The interface and the editor around the code.
    Ui {
        bg,
        /// The window behind the panels of the Floating style.
        frame,
        panel,
        panel_alt,
        border,
        divider,
        text,
        text_muted,
        text_dim,
        accent,
        /// Text and check marks on `accent`.
        on_accent,
        /// The label of filled buttons that are not a dialog's.
        accent_label,
        /// The label of a button filled with `error`.
        on_error,
        accent_hover,
        accent_press,
        focus_ring,
        selection_row,
        hover_row,
        press,
        inlay_bg,
        inlay_fg,
        excluded,
        modified,
        warning,
        warning_bg,
        warning_wave,
        error,
        typo,
        unused,
        editor_bg,
        /// Terminal, Run, Debug and Python Console: a shade apart from the editor.
        console_bg,
        console_link,
        gutter_fg,
        gutter_fg_active,
        current_line,
        caret,
        selection,
        indent_guide,
        indent_guide_active,
        right_margin,
        whitespace,
        vcs_added,
        vcs_modified,
        vcs_deleted,
        coverage_hit,
        coverage_miss,
        file_added,
        file_modified,
        file_untracked,
        file_deleted,
        file_conflict,
        diff_added_bg,
        diff_deleted_bg,
        diff_modified_bg,
        diff_filler_bg,
        diff_added_word_bg,
        diff_deleted_word_bg,
        diff_modified_word_bg,
        diff_fold_bg,
        diff_conflict_bg,
        diff_conflict_word_bg,
        search_hit,
        search_current,
        bracket_match,
        occurrence,
        occurrence_mark,
        bookmark,
        todo,
        breakpoint,
        run_icon,
        run_passed,
        exec_line,
    }
}

colors! {
    Syntax {
        keyword,
        function,
        function_builtin,
        method,
        class,
        string,
        escape,
        comment,
        number,
        constant,
        constant_builtin,
        property,
        decorator,
        operator,
        punctuation,
        self_param,
        call,
        keyword_arg,
        fstring_brace,
    }
}

colors! {
    /// Icons, badges and labels told apart by color. The default themes have close shades
    /// where most themes repeat one of their own.
    Hues {
        red,
        orange,
        amber,
        sand,
        yellow,
        olive,
        copper,
        green,
        leaf,
        teal,
        blue,
        sky,
        steel,
        violet,
        purple,
        pink,
        gray,
        slate,
        silver,
        /// The outline of file and folder icons.
        file,
    }
}

colors! {
    /// Colored text among the code: comments that begin with a mark, problems and values after
    /// their line.
    Notes {
        important,
        question,
        todo,
        error,
        warning,
        value,
    }
}

impl Theme {
    pub fn notes(&self) -> Notes<Rgb> {
        let away = if self.light { 0x000000 } else { 0xffffff };
        let h = &self.hues;
        let note = |c, faded, min| readable(mix(c, self.ui.editor_bg, faded), self.ui.editor_bg, min, away);
        Notes {
            important: note(h.red, 10, 4.),
            question: note(h.blue, 10, 4.),
            todo: note(h.orange, 10, 4.),
            error: note(h.red, 25, 3.2),
            warning: note(h.amber, 30, 3.2),
            value: note(h.leaf, 0, 4.),
        }
    }
}

/// The theme in use. Painting reads it thousands of times per frame: no lock.
static ACTIVE: AtomicPtr<Theme> = AtomicPtr::new((&raw const THEMES[0]).cast_mut());

/// The user's themes. One that is replaced or removed stays in memory (some 2 KB) until the
/// IDE closes: what was painted with it may still refer to it.
static USER: RwLock<Vec<&'static Theme>> = RwLock::new(Vec::new());

/// The built-in themes, then the user's.
pub fn all() -> Vec<&'static Theme> {
    THEMES.iter().chain(user()).collect()
}

fn user() -> Vec<&'static Theme> {
    USER.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The theme with this id.
pub fn find(id: &str) -> Option<&'static Theme> {
    THEMES.iter().chain(user()).find(|t| t.id == id)
}

/// Adds the theme a picture gave, in place of the one with the same id.
pub fn add(id: &str, name: &str, recipe: &picture::Recipe) -> &'static Theme {
    let theme: &'static Theme = Box::leak(Box::new(recipe.theme(String::from(id).leak(), String::from(name).leak())));
    let mut user = USER.write().unwrap_or_else(|e| e.into_inner());
    match user.iter_mut().find(|t| t.id == id) {
        Some(t) => *t = theme,
        None => user.push(theme),
    }
    drop(user);
    if active().id == id {
        activate(theme);
    }
    theme
}

/// Takes the user's theme `id` off the list. One in use stays in use until another is set.
pub fn remove(id: &str) {
    USER.write().unwrap_or_else(|e| e.into_inner()).retain(|t| t.id != id);
}

/// Where the theme `id` is in [`all`]; the default theme's place for an unknown one (a
/// settings file of a newer version).
pub fn index_of(id: &str) -> usize {
    all().iter().position(|t| t.id == id).unwrap_or(0)
}

/// Makes the theme `id` the one in use.
pub fn set_active(id: &str) {
    activate(find(id).unwrap_or(&THEMES[0]));
}

fn activate(theme: &'static Theme) {
    ACTIVE.store(std::ptr::from_ref(theme).cast_mut(), Ordering::Release);
}

pub fn active() -> &'static Theme {
    // SAFETY: `ACTIVE` only ever holds pointers made from `&'static Theme` (its first value and
    // `activate`), and nothing writes through them.
    unsafe { &*ACTIVE.load(Ordering::Acquire) }
}

/// The colors a theme is made of; the rest is mixed from them.
#[derive(Clone, Copy)]
pub(crate) struct Seed {
    pub light: bool,
    pub editor: Rgb,
    /// Tool windows, popups and dialogs.
    pub panel: Rgb,
    /// Bars and fields on a panel.
    pub chrome: Rgb,
    /// Cards on a panel or on the editor: tooltips, code blocks.
    pub raised: Rgb,
    /// Between tool windows, and inside them.
    pub border: Rgb,
    pub divider: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub dim: Rgb,
    pub accent: Rgb,
    pub on_accent: Rgb,
    pub line: Rgb,
    pub selection: Rgb,
    pub caret: Rgb,
    pub gutter: Rgb,
    pub red: Rgb,
    pub orange: Rgb,
    pub yellow: Rgb,
    pub green: Rgb,
    pub teal: Rgb,
    pub blue: Rgb,
    pub purple: Rgb,
    pub pink: Rgb,
}

/// The syntax colors a theme names; [`Seed::syntax`] gives the remaining kinds of text one of
/// them.
#[derive(Clone, Copy)]
pub(crate) struct Code {
    pub keyword: Rgb,
    pub function: Rgb,
    pub builtin: Rgb,
    pub class: Rgb,
    pub string: Rgb,
    pub escape: Rgb,
    pub comment: Rgb,
    pub number: Rgb,
    pub constant: Rgb,
    pub property: Rgb,
    pub decorator: Rgb,
    pub operator: Rgb,
    /// `self` and `cls`.
    pub self_param: Rgb,
    pub call: Rgb,
    pub argument: Rgb,
}

impl Seed {
    pub(crate) const fn ui(&self) -> Ui<Rgb> {
        let (e, p) = (self.editor, self.panel);
        let away = if self.light { 0x000000 } else { 0xffffff };
        let text = self.fit(self.text, 5.0);
        let muted = self.fit(self.muted, 4.5);
        let red = self.fit(self.red, 3.5);
        let orange = self.fit(self.orange, 3.5);
        let yellow = self.fit(self.yellow, 3.5);
        let green = self.fit(self.green, 3.5);
        let blue = self.fit(self.blue, 3.5);
        // A filled button moves away from its own text, so the label stays readable.
        let button = if luminance(self.on_accent) > 0.5 { 0x000000 } else { 0xffffff };
        let accent = readable(self.fit(self.accent, 3.1), self.on_accent, 4.5, button);
        Ui {
            bg: self.chrome,
            frame: if self.light { mix(self.chrome, 0x000000, 6) } else { mix(self.chrome, 0x000000, 34) },
            panel: p,
            panel_alt: self.raised,
            border: self.border,
            divider: self.divider,
            text,
            text_muted: muted,
            text_dim: self.fit(self.dim, 3.3),
            accent,
            on_accent: self.on_accent,
            accent_label: self.on_accent,
            on_error: if contrast(red, 0x000000) > contrast(red, 0xffffff) { 0x000000 } else { 0xffffff },
            accent_hover: mix(accent, button, 9),
            accent_press: mix(accent, button, 18),
            focus_ring: accent,
            selection_row: under(p, under(p, self.accent, 30, muted, 3.6), 100, text, 4.6),
            hover_row: mix(p, self.text, 7),
            press: under(p, self.text, 14, text, 4.6),
            inlay_bg: mix(e, self.text, 7),
            inlay_fg: readable(mix(e, self.text, 50), mix(e, self.text, 7), 3.3, away),
            excluded: orange,
            modified: blue,
            warning: yellow,
            warning_bg: under(p, self.yellow, 16, text, 5.0),
            warning_wave: yellow,
            error: red,
            typo: green,
            unused: readable(mix(e, self.text, 45), e, 3.0, away),
            editor_bg: e,
            console_bg: self.console(),
            console_link: readable(blue, self.console(), 4.5, away),
            gutter_fg: self.gutter,
            gutter_fg_active: readable(mix(e, self.text, 65), e, 4.5, away),
            current_line: self.line,
            caret: readable(self.caret, e, 3.2, away),
            selection: under(e, self.selection, 100, text, 4.6),
            indent_guide: mix(e, self.text, 11),
            indent_guide_active: mix(e, self.text, 28),
            right_margin: mix(e, self.text, 13),
            whitespace: mix(e, self.text, 28),
            vcs_added: mix(e, self.green, 72),
            vcs_modified: mix(e, self.blue, 72),
            vcs_deleted: mix(e, self.text, 48),
            coverage_hit: mix(e, self.green, 72),
            coverage_miss: mix(e, self.red, 72),
            file_added: green,
            file_modified: blue,
            file_untracked: self.fit(mix(self.red, self.orange, 45), 3.5),
            file_deleted: muted,
            file_conflict: red,
            diff_added_bg: under(e, self.green, 16, text, 4.5),
            diff_deleted_bg: under(e, self.red, 16, text, 4.5),
            diff_modified_bg: under(e, self.blue, 17, text, 4.5),
            diff_filler_bg: mix(e, self.text, 4),
            diff_added_word_bg: under(e, self.green, 36, text, 4.5),
            diff_deleted_word_bg: under(e, self.red, 36, text, 4.5),
            diff_modified_word_bg: under(e, self.blue, 36, text, 4.5),
            diff_fold_bg: mix(e, self.text, 6),
            diff_conflict_bg: under(e, mix(self.red, self.orange, 40), 22, text, 4.5),
            diff_conflict_word_bg: under(e, mix(self.red, self.orange, 40), 42, text, 4.5),
            search_hit: under(e, self.yellow, 20, text, 5.2),
            search_current: under(e, self.orange, 55, text, 4.5),
            bracket_match: under(e, self.teal, 34, text, 4.5),
            occurrence: under(e, self.purple, 20, text, 4.5),
            occurrence_mark: self.purple,
            bookmark: blue,
            todo: self.fit(self.teal, 3.5),
            breakpoint: red,
            run_icon: green,
            run_passed: green,
            exec_line: under(e, self.blue, 32, text, 4.5),
        }
    }

    pub(crate) const fn syntax(&self, c: Code) -> Syntax<Rgb> {
        let keyword = self.code(c.keyword);
        let function = self.code(c.function);
        let argument = self.code(c.argument);
        let operator = self.code(c.operator);
        let escape = self.code(c.escape);
        Syntax {
            keyword,
            function,
            function_builtin: self.code(c.builtin),
            method: function,
            class: self.code(c.class),
            string: self.code(c.string),
            escape,
            comment: self.code_at(c.comment, 3.3),
            number: self.code(c.number),
            constant: self.code(c.constant),
            constant_builtin: self.code(c.constant),
            property: self.code(c.property),
            decorator: self.code(c.decorator),
            operator,
            punctuation: self.code(mix(self.text, self.editor, 12)),
            self_param: self.code(c.self_param),
            call: self.code(c.call),
            keyword_arg: argument,
            fstring_brace: escape,
        }
    }

    pub(crate) const fn hues(&self) -> Hues<Rgb> {
        let gray = self.fit(mix(self.panel, self.text, 55), 3.3);
        let red = self.fit(self.red, 3.);
        let orange = self.fit(self.orange, 3.);
        let yellow = self.fit(self.yellow, 3.);
        let green = self.fit(self.green, 3.);
        let blue = self.fit(self.blue, 3.);
        let purple = self.fit(self.purple, 3.);
        let teal = self.fit(self.teal, 3.);
        Hues {
            red,
            orange,
            amber: yellow,
            sand: yellow,
            yellow,
            olive: yellow,
            copper: orange,
            green,
            leaf: green,
            teal,
            blue,
            sky: blue,
            steel: blue,
            violet: purple,
            purple,
            pink: self.fit(self.pink, 3.),
            gray,
            slate: gray,
            silver: gray,
            file: gray,
        }
    }

    pub(crate) const fn lanes(&self) -> [Rgb; 8] {
        let h = self.hues();
        [h.blue, h.green, h.orange, h.pink, h.teal, h.red, h.yellow, h.purple]
    }

    pub(crate) const fn brackets(&self) -> [Rgb; 6] {
        [self.code(self.yellow), self.code(self.pink), self.code(self.blue), self.code(self.green), self.code(self.orange), self.code(self.purple)]
    }

    /// The terminal's own colors of the theme, those too close to the console's background
    /// moved away from it. Black stays: programs use it as a background, and as text on a
    /// colored one.
    pub(crate) const fn ansi(&self, mut c: [Rgb; 16]) -> [Rgb; 16] {
        let mut i = 1;
        while i < 16 {
            // Bright black is what programs print hints in.
            let min = if i == 8 { 3.0 } else { 3.5 };
            c[i] = readable(c[i], self.console(), min, if self.light { 0x000000 } else { 0xffffff });
            i += 1;
        }
        c
    }

    const fn console(&self) -> Rgb {
        if self.light {
            mix(self.editor, 0x000000, 3)
        } else {
            mix(self.editor, 0x000000, 26)
        }
    }

    /// `c`, readable on every surface of the theme.
    const fn fit(&self, c: Rgb, min: f64) -> Rgb {
        let away = if self.light { 0x000000 } else { 0xffffff };
        let c = readable(c, self.panel, min, away);
        let c = readable(c, self.chrome, min, away);
        let c = readable(c, self.raised, min, away);
        readable(c, self.editor, min, away)
    }

    const fn code(&self, c: Rgb) -> Rgb {
        self.code_at(c, 3.6)
    }

    /// `c`, readable as code: on the editor and on the caret's line.
    const fn code_at(&self, c: Rgb, min: f64) -> Rgb {
        let away = if self.light { 0x000000 } else { 0xffffff };
        readable(readable(c, self.editor, min, away), self.line, min, away)
    }
}

/// `pct` percent of `b` in `a`.
pub const fn mix(a: Rgb, b: Rgb, pct: u32) -> Rgb {
    const fn channel(a: Rgb, b: Rgb, pct: u32, shift: u32) -> Rgb {
        let (a, b) = ((a >> shift) & 0xff, (b >> shift) & 0xff);
        ((a * (100 - pct) + b * pct + 50) / 100) << shift
    }
    channel(a, b, pct, 16) | channel(a, b, pct, 8) | channel(a, b, pct, 0)
}

/// `c` moved toward `away` only as far as its contrast on `bg` needs to reach `min`.
const fn readable(c: Rgb, bg: Rgb, min: f64, away: Rgb) -> Rgb {
    let mut pct = 0;
    while pct < 100 && contrast(mix(c, away, pct), bg) < min {
        pct += 2;
    }
    mix(c, away, pct)
}

/// A background tinted with up to `pct` percent of `color`, weaker where `text` on it would
/// fall below the contrast `min`.
const fn under(base: Rgb, color: Rgb, pct: u32, text: Rgb, min: f64) -> Rgb {
    let mut pct = pct;
    while pct > 6 && contrast(text, mix(base, color, pct)) < min {
        pct -= 1;
    }
    mix(base, color, pct)
}

/// The contrast ratio of two colors as WCAG defines it: 1 (the same) to 21 (black on white).
pub const fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    if a > b {
        (a + 0.05) / (b + 0.05)
    } else {
        (b + 0.05) / (a + 0.05)
    }
}

const fn luminance(c: Rgb) -> f64 {
    /// sRGB to linear light. A polynomial within 0.003 of the exact curve: `powf` is not
    /// available at compile time.
    const fn linear(v: Rgb) -> f64 {
        let v = (v & 0xff) as f64 / 255.;
        v * (v * (v * 0.305306011 + 0.682171111) + 0.012522878)
    }
    0.2126 * linear(c >> 16) + 0.7152 * linear(c >> 8) + 0.0722 * linear(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Collects the pairs of a theme that are harder to read than their role allows.
    struct Check {
        theme: &'static Theme,
        bad: Vec<String>,
    }

    impl Check {
        fn on(&mut self, what: &str, fg: Rgb, bg: Rgb, min: f64) {
            let c = contrast(fg, bg);
            if c < min - 0.005 {
                self.bad.push(format!("{}: {what}: #{fg:06x} on #{bg:06x} is {c:.2}, needs {min}", self.theme.id));
            }
        }
    }

    /// Text on every background it is drawn on, and what has to differ from it.
    pub(crate) fn unreadable(t: &'static Theme) -> Vec<String> {
        let (u, s, h) = (&t.ui, &t.syntax, &t.hues);
        let mut c = Check { theme: t, bad: Vec::new() };
        let surfaces = [("panel", u.panel), ("bg", u.bg), ("panel_alt", u.panel_alt), ("editor_bg", u.editor_bg)];
        for (name, bg) in surfaces {
            c.on(&format!("text on {name}"), u.text, bg, 5.0);
            c.on(&format!("text_muted on {name}"), u.text_muted, bg, 4.0);
            c.on(&format!("text_dim on {name}"), u.text_dim, bg, 2.8);
            for (what, fg) in [
                ("error", u.error),
                ("warning", u.warning),
                ("file_added", u.file_added),
                ("file_modified", u.file_modified),
                ("file_untracked", u.file_untracked),
                ("file_deleted", u.file_deleted),
                ("file_conflict", u.file_conflict),
                ("accent", u.accent),
            ] {
                c.on(&format!("{what} on {name}"), fg, bg, 3.0);
            }
            for (what, fg) in [("orange", h.orange), ("yellow", h.yellow), ("green", h.green), ("blue", h.blue), ("purple", h.purple), ("pink", h.pink), ("gray", h.gray)] {
                c.on(&format!("hue {what} on {name}"), fg, bg, 2.8);
            }
        }
        for (name, bg) in [("selection_row", u.selection_row), ("hover_row", u.hover_row), ("press", u.press), ("warning_bg", u.warning_bg)] {
            c.on(&format!("text on {name}"), u.text, bg, 4.5);
            c.on(&format!("text_muted on {name}"), u.text_muted, bg, 3.0);
        }
        for (name, bg) in [("accent", u.accent), ("accent_hover", u.accent_hover), ("accent_press", u.accent_press)] {
            c.on(&format!("on_accent on {name}"), u.on_accent, bg, 4.0);
            c.on(&format!("accent_label on {name}"), u.accent_label, bg, 3.4);
        }
        c.on("on_error on error", u.on_error, u.error, 4.0);
        for (name, bg) in [
            ("selection", u.selection),
            ("current_line", u.current_line),
            ("console_bg", u.console_bg),
            ("search_hit", u.search_hit),
            ("search_current", u.search_current),
            ("bracket_match", u.bracket_match),
            ("occurrence", u.occurrence),
            ("exec_line", u.exec_line),
            ("diff_added_bg", u.diff_added_bg),
            ("diff_deleted_bg", u.diff_deleted_bg),
            ("diff_modified_bg", u.diff_modified_bg),
            ("diff_added_word_bg", u.diff_added_word_bg),
            ("diff_deleted_word_bg", u.diff_deleted_word_bg),
            ("diff_modified_word_bg", u.diff_modified_word_bg),
            ("diff_conflict_bg", u.diff_conflict_bg),
            ("diff_conflict_word_bg", u.diff_conflict_word_bg),
            ("diff_fold_bg", u.diff_fold_bg),
        ] {
            c.on(&format!("text on {name}"), u.text, bg, 4.5);
        }
        // Backgrounds that say something must differ from the editor.
        for (name, bg, min) in [
            ("selection", u.selection, 1.18),
            ("search_hit", u.search_hit, 1.12),
            ("search_current", u.search_current, 1.3),
            ("diff_added_bg", u.diff_added_bg, 1.05),
            ("diff_deleted_bg", u.diff_deleted_bg, 1.05),
            ("diff_modified_bg", u.diff_modified_bg, 1.05),
            ("vcs_added", u.vcs_added, 1.5),
            ("vcs_modified", u.vcs_modified, 1.5),
            ("vcs_deleted", u.vcs_deleted, 1.5),
        ] {
            c.on(&format!("{name} on the editor"), bg, u.editor_bg, min);
        }
        c.on("selection_row on panel", u.selection_row, u.panel, 1.15);
        c.on("search_current beside search_hit", u.search_current, u.search_hit, 1.1);
        c.on("gutter_fg_active", u.gutter_fg_active, u.editor_bg, 4.0);
        c.on("gutter_fg", u.gutter_fg, u.editor_bg, 1.7);
        c.on("inlay_fg", u.inlay_fg, u.inlay_bg, 2.8);
        c.on("console_link", u.console_link, u.console_bg, 4.0);
        c.on("caret", u.caret, u.editor_bg, 3.0);
        for (what, fg) in [
            ("keyword", s.keyword),
            ("function", s.function),
            ("function_builtin", s.function_builtin),
            ("method", s.method),
            ("class", s.class),
            ("string", s.string),
            ("escape", s.escape),
            ("number", s.number),
            ("constant", s.constant),
            ("constant_builtin", s.constant_builtin),
            ("property", s.property),
            ("decorator", s.decorator),
            ("operator", s.operator),
            ("punctuation", s.punctuation),
            ("self_param", s.self_param),
            ("call", s.call),
            ("keyword_arg", s.keyword_arg),
            ("fstring_brace", s.fstring_brace),
        ] {
            c.on(what, fg, u.editor_bg, 3.5);
            c.on(&format!("{what} on the caret's line"), fg, u.current_line, 3.4);
            c.on(&format!("{what} in the selection"), fg, u.selection, 2.0);
        }
        c.on("comment", s.comment, u.editor_bg, 3.2);
        c.on("comment in the selection", s.comment, u.selection, 1.6);
        for (i, &b) in t.brackets.iter().enumerate() {
            c.on(&format!("bracket {i}"), b, u.editor_bg, 3.3);
        }
        for (i, &a) in t.ansi.iter().enumerate().skip(1) {
            c.on(&format!("terminal color {i}"), a, u.console_bg, if i == 8 { 2.9 } else { 3.4 });
        }
        c.bad
    }

    /// Every theme is held to the limits. The two default themes keep the colors they always
    /// had: `LEGACY` lists what is below the limits in them.
    #[test]
    fn every_theme_is_readable() {
        let bad = THEMES.iter().flat_map(unreadable);
        let new: Vec<String> = bad.filter(|b| !LEGACY.iter().any(|l| b.starts_with(l))).collect();
        assert!(new.is_empty(), "{} hard to read:\n{}", new.len(), new.join("\n"));
    }

    const LEGACY: &[&str] = &[
        "dark: text_muted on press",
        "dark: accent_label on accent",
        "dark: on_error on error",
        "dark: text on search_current",
        "dark: property",
        "dark: self_param",
        "dark: keyword_arg",
        "light: hue ",
        "light: accent_label on accent",
        "light: on_error on error",
        "light: console_link",
        "light: decorator on the caret's line",
    ];

    #[test]
    fn ids_are_unique_and_found() {
        for (i, t) in THEMES.iter().enumerate() {
            assert_eq!(index_of(t.id), i, "{}", t.id);
            assert!(t.id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'), "{}", t.id);
            assert!(THEMES.iter().filter(|o| o.name == t.name).count() == 1, "{}", t.name);
        }
        assert!(find("no-such-theme").is_none());
        assert_eq!(index_of("no-such-theme"), 0);
    }

    /// `light` is what scrollbars, shadows and dimmed backgrounds go by.
    #[test]
    fn light_themes_are_light() {
        for t in &THEMES {
            assert!(luminance_agrees(t), "{}", t.id);
        }
    }

    pub(crate) fn luminance_agrees(t: &Theme) -> bool {
        (luminance(t.ui.editor_bg) > 0.5) == t.light && (luminance(t.ui.text) < luminance(t.ui.editor_bg)) == t.light
    }

    #[test]
    fn user_themes_come_and_go() {
        let recipe = picture::Recipe { light: true, base: 0xffffff, accent: 0, colors: vec![0x3366cc] };
        let first = add("user-test", "First", &recipe);
        assert_eq!(all().len(), COUNT + 1);
        assert_eq!((index_of("user-test"), find("user-test").map(|t| t.name)), (COUNT, Some("First")));
        set_active("user-test");
        assert!(std::ptr::eq(active(), first));
        // Changed while in use: the new colors show at once.
        add("user-test", "Second", &picture::Recipe { light: false, ..recipe });
        assert_eq!((active().name, active().light, all().len()), ("Second", false, COUNT + 1));
        remove("user-test");
        assert_eq!((active().name, find("user-test").is_none()), ("Second", true));
        set_active("user-test");
        assert_eq!(active().id, THEMES[0].id);
    }

    #[test]
    fn bracket_colors_differ() {
        for t in &THEMES {
            for (i, a) in t.brackets.iter().enumerate() {
                assert!(!t.brackets[i + 1..].contains(a), "{}: bracket color {a:06x} twice", t.id);
            }
        }
    }

    #[test]
    fn notes_are_readable_and_differ() {
        for t in &THEMES {
            let n = t.notes();
            for (c, min) in [(n.important, 4.), (n.question, 4.), (n.todo, 4.), (n.error, 3.2), (n.warning, 3.2), (n.value, 4.)] {
                assert!(contrast(c, t.ui.editor_bg) >= min, "{}: {c:06x}", t.id);
                assert_ne!(c, t.syntax.comment, "{}", t.id);
            }
            assert!(n.important != n.question && n.question != n.todo && n.important != n.todo, "{}", t.id);
            assert_ne!(n.error, n.warning, "{}", t.id);
        }
    }

    #[test]
    fn mixes() {
        assert_eq!(mix(0x000000, 0xffffff, 0), 0x000000);
        assert_eq!(mix(0x000000, 0xffffff, 100), 0xffffff);
        assert_eq!(mix(0x102030, 0x304050, 50), 0x203040);
        assert!((contrast(0x000000, 0xffffff) - 21.).abs() < 0.05);
        assert!((contrast(0x777777, 0xffffff) - 4.48).abs() < 0.05);
        assert_eq!(readable(0x808080, 0x000000, 3.0, 0xffffff), 0x808080);
        assert!(contrast(readable(0x202020, 0x000000, 4.5, 0xffffff), 0x000000) >= 4.5);
    }
}
