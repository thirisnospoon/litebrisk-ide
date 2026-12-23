//! A data file dropped into a Python file: the drop's question also offers the code that reads
//! it (syntax::read_data), with the libraries the project has. A file from outside can be copied
//! into the project first, so that the path in the code is one of the project.

use super::import_ui::{self, Import};
use super::{PopupItem, PopupKind, Target, Workspace};
use crate::editor::Editor;
use gpui::{Context, Entity, Pixels, Point, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};
use syntax::read_data::{insertion, Kind, Reader};

/// The code a dropped data file can turn into.
pub(super) struct DataCode {
    editor: Entity<Editor>,
    /// The byte the file was dropped at.
    at: usize,
    kind: Kind,
    /// `None`: a package is needed that the project does not have.
    reader: Option<Reader>,
}

impl Workspace {
    /// Files dropped on an editor.
    pub(super) fn drop_on_editor(&mut self, ed: &Entity<Editor>, paths: &[PathBuf], p: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let e = ed.read(cx);
        let kind = match paths {
            [one] if settings::drop_data_code() && e.is_python() && !e.buffer.read_only && one.is_file() => Kind::of(one),
            _ => None,
        };
        let Some(kind) = kind else { return self.drop_files(paths, self.root.clone(), cx) };
        let at = e.byte_at(p);
        let (ed, paths) = (ed.clone(), paths.to_vec());
        let python = self.interpreter(cx).map(|i| i.path);
        let task = cx.background_executor().spawn(async move { python.and_then(|p| run::env::installed::installed(&p)).unwrap_or_default() });
        cx.spawn_in(window, async move |this, cx| {
            let installed = task.await;
            let _ = this.update(cx, |this, cx| {
                let text = ed.read(cx).text_string();
                let Some(tree) = ed.read(cx).tree_copy().or_else(|| super::refactor_ui::parse(&text)) else { return };
                let reader = kind.reader(&tree, &text, &|name| installed.contains(name));
                let code = DataCode { editor: ed, at, kind, reader };
                this.ask_import(Import { from: paths, to: this.root.clone(), code: Some(code) }, cx);
            });
        })
        .detach();
    }

    /// The rows of the question about the code, before those about copying.
    pub(super) fn data_code_items(&self) -> Vec<PopupItem> {
        let Some((im, code)) = self.import.as_ref().and_then(|im| Some((im, im.code.as_ref()?))) else { return Vec::new() };
        let Some(file) = im.from.first() else { return Vec::new() };
        let name = import_ui::file_name(file);
        let Some(reader) = &code.reader else {
            let label = trf("To read '{name}', install one of: {packages}", &[("name", &name), ("packages", &code.kind.needs())]);
            return vec![PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Heading }];
        };
        let detail = reader.library.unwrap_or(tr("standard library")).to_string();
        let item = |label: String, copy: bool| PopupItem { label, detail: detail.clone(), hint: String::new(), target: Target::ReadCode(copy) };
        let inside = file.starts_with(&self.root);
        let mut out = Vec::new();
        if !inside && !im.to.join(&name).exists() {
            out.push(item(trf("Copy '{name}' to the project and insert code that reads it", &[("name", &name)]), true));
        }
        out.push(if inside {
            item(trf("Insert code that reads '{name}'", &[("name", &name)]), false)
        } else {
            item(trf("Insert code that reads '{name}' where it is", &[("name", &name)]), false)
        });
        out[0].hint = "Enter".into();
        out
    }

    pub(super) fn run_data_code(&mut self, copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Import { from, to, code: Some(code) }) = self.import.take() else { return };
        let Some(file) = from.first().cloned() else { return };
        if !copy {
            return self.insert_data_code(&code, &file, window, cx);
        }
        self.status = tr("Copying…").into();
        cx.notify();
        let dest = to.clone();
        let task = cx.background_executor().spawn(async move { import_ui::copy_in(&from, &dest, false) });
        cx.spawn_in(window, async move |this, cx| {
            let copied = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let new = copied.as_ref().ok().and_then(|c| c.first().cloned());
                this.import_done(&to, copied, window, cx);
                if let Some(new) = new {
                    this.insert_data_code(&code, &new, window, cx);
                }
            });
        })
        .detach();
    }

    fn insert_data_code(&mut self, code: &DataCode, file: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reader) = &code.reader else { return };
        let path = match file.strip_prefix(&self.root) {
            Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
            Err(_) => file.to_string_lossy().into_owned(),
        };
        let text = code.editor.read(cx).text_string();
        let Some(tree) = super::refactor_ui::parse(&text) else { return };
        let mut at = code.at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        let edits = insertion(&tree, &text, at, &path, reader, &|line| index::imports::place(&text, line, &|top| self.first_party(top)));
        code.editor.update(cx, |e, cx| e.apply_byte_edits(edits, cx));
        self.status = trf("Inserted code that reads {file}", &[("file", &path)]);
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn ask_import(&mut self, im: Import, cx: &mut Context<Self>) {
        self.import = Some(im);
        self.open_popup(PopupKind::Import);
        self.refresh_popup();
        // The summary line on top is not an answer.
        if let Some(p) = self.popup.as_mut() {
            p.selected = p.items.iter().position(|i| matches!(i.target, Target::Import(_) | Target::ReadCode(_))).unwrap_or(0);
        }
        cx.notify();
    }

    pub(super) fn ask_import_of(&mut self, from: Vec<PathBuf>, to: PathBuf, cx: &mut Context<Self>) {
        self.ask_import(Import { from, to, code: None }, cx);
    }
}
