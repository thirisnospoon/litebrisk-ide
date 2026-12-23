//! Bookmarks in an open file and method navigation (Alt+Up / Alt+Down). Bookmarks follow edits.
//! After a change nobody followed (a branch switch, another program) they are looked for by the
//! text of their line and the lines around it; one that is not found is kept as lost, and is
//! back when its text is.

use super::{secrets, Editor};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use text::anchor::Anchor;

/// A bookmark without its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    /// Tells it apart while it moves between an editor and the project's list.
    pub id: u64,
    pub mnemonic: Option<char>,
    /// Its description: plain text of any number of lines.
    pub note: String,
}

impl Mark {
    pub fn new(mnemonic: Option<char>, note: String) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Mark { id: NEXT.fetch_add(1, Ordering::Relaxed), mnemonic, note }
    }
}

/// A bookmark with what finds it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub mark: Mark,
    /// Of a lost one: where it was last.
    pub line: usize,
    /// None: saved before there were anchors.
    pub anchor: Option<Anchor>,
    pub lost: bool,
}

impl Placed {
    /// Looks for the bookmark in `lines`, the text of its file now.
    pub fn find(&mut self, lines: &[&str], path: Option<&Path>) {
        let found = match &self.anchor {
            None => Some(self.line).filter(|l| *l < lines.len()),
            // Secrets were hidden when the anchor was made, so they are for comparing too.
            Some(a) if a.line.contains('•') || a.above.iter().chain(&a.below).any(|l| l.contains('•')) => {
                a.find(lines.len(), self.line, |l| secrets::masked(lines[l], path, false))
            }
            Some(a) => a.find(lines.len(), self.line, |l| lines[l]),
        };
        self.lost = found.is_none();
        self.line = found.unwrap_or(self.line);
    }
}

#[derive(Default)]
pub struct Bookmarks {
    /// By the char position of the line's start, with the anchor as last made.
    marks: Vec<(usize, Mark, Option<Anchor>)>,
    lost: Vec<Placed>,
    version: u64,
}

/// One bookmark a line: two that came together become one, and no description is dropped.
fn joined(mut marks: Vec<(usize, Mark, Option<Anchor>)>) -> Vec<(usize, Mark, Option<Anchor>)> {
    marks.sort_by_key(|m| m.0);
    marks.dedup_by(|b, a| {
        if a.0 != b.0 {
            return false;
        }
        if a.1.note.is_empty() {
            a.1.note = std::mem::take(&mut b.1.note);
        } else if !b.1.note.is_empty() && a.1.note != b.1.note {
            a.1.note = format!("{}\n{}", a.1.note, b.1.note);
        }
        a.1.mnemonic = a.1.mnemonic.or(b.1.mnemonic);
        true
    });
    marks
}

impl Editor {
    /// Follow edits; one bookmark per line.
    pub(super) fn sync_bookmarks(&mut self) {
        let v = self.buffer.version();
        if self.bookmarks.version == v {
            return;
        }
        if self.bookmarks.marks.is_empty() {
            self.bookmarks.version = v;
            return;
        }
        let b = &self.buffer;
        let Some(changes) = b.changes_since(self.bookmarks.version) else {
            // The whole text was put in anew.
            let all = std::mem::take(&mut self.bookmarks.marks);
            let list = all.into_iter().map(|(p, mark, anchor)| Placed { mark, line: b.pos_to_line_col(p.min(b.len_chars())).0, anchor, lost: false }).collect();
            self.place_bookmarks(list);
            return;
        };
        let marks = std::mem::take(&mut self.bookmarks.marks)
            .into_iter()
            .map(|(p, m, a)| (b.line_start(b.pos_to_line_col(text::map_through(p, &changes).min(b.len_chars())).0), m, a))
            .collect();
        self.bookmarks.marks = joined(marks);
        self.bookmarks.version = v;
    }

    /// Bookmarks as (line, mnemonic), by line.
    #[cfg(feature = "smoke")]
    pub fn bookmark_lines(&mut self) -> Vec<(usize, Option<char>)> {
        self.sync_bookmarks();
        self.bookmark_lines_now()
    }

    fn bookmark_anchor(&self, line: usize) -> Anchor {
        let b = &self.buffer;
        Anchor::of(b.len_lines(), line, |l| secrets::masked(&b.line(l), self.path.as_deref(), false))
    }

    fn marks_now(&self) -> Vec<(usize, &Mark)> {
        let b = &self.buffer;
        let changes = (self.bookmarks.version != b.version()).then(|| b.changes_since(self.bookmarks.version)).flatten();
        let line = |p: usize| b.pos_to_line_col(changes.as_deref().map_or(p, |c| text::map_through(p, c)).min(b.len_chars())).0;
        self.bookmarks.marks.iter().map(|(p, m, _)| (line(*p), m)).collect()
    }

    /// Every bookmark of the file, the lost ones last. Edits since the last frame are applied on
    /// the fly.
    pub fn bookmarks_snapshot(&self) -> Vec<Placed> {
        let here = self.marks_now().into_iter().map(|(line, m)| Placed { mark: m.clone(), line, anchor: Some(self.bookmark_anchor(line)), lost: false });
        here.chain(self.bookmarks.lost.iter().cloned()).collect()
    }

    pub(super) fn bookmark_lines_now(&self) -> Vec<(usize, Option<char>)> {
        let mut v: Vec<(usize, Option<char>)> = self.marks_now().into_iter().map(|(l, m)| (l, m.mnemonic)).collect();
        v.dedup_by_key(|x| x.0);
        v
    }

    pub fn has_bookmarks(&self) -> bool {
        !self.bookmarks.marks.is_empty() || !self.bookmarks.lost.is_empty()
    }

    /// The bookmarks of the file, to be found in its text.
    pub fn place_bookmarks(&mut self, mut list: Vec<Placed>) {
        if !list.is_empty() {
            let text = self.buffer.text();
            let lines: Vec<&str> = text.split('\n').collect();
            for p in &mut list {
                p.find(&lines, self.path.as_deref());
            }
        }
        let (lost, here): (Vec<_>, Vec<_>) = list.into_iter().partition(|p| p.lost);
        let marks = here.into_iter().map(|p| (self.buffer.line_start(p.line), p.mark, p.anchor)).collect();
        self.bookmarks = Bookmarks { marks: joined(marks), lost, version: self.buffer.version() };
    }

    /// The text was read anew from the disk; `list` is the bookmarks as they were before.
    pub(super) fn find_bookmarks(&mut self, mut list: Vec<Placed>) {
        if list.is_empty() {
            return;
        }
        for p in list.iter_mut().filter(|p| !p.lost) {
            p.line = self.bookmark_line(p.mark.id).unwrap_or(p.line);
        }
        self.place_bookmarks(list);
    }

    /// The bookmark on `line`, a new one when there is none.
    pub fn bookmark_at(&mut self, line: usize) -> &mut Mark {
        self.sync_bookmarks();
        let line = line.min(self.buffer.len_lines().saturating_sub(1));
        let at = self.buffer.line_start(line);
        let i = self.bookmarks.marks.partition_point(|m| m.0 < at);
        if self.bookmarks.marks.get(i).is_none_or(|m| m.0 != at) {
            let anchor = self.bookmark_anchor(line);
            self.bookmarks.marks.insert(i, (at, Mark::new(None, String::new()), Some(anchor)));
        }
        &mut self.bookmarks.marks[i].1
    }

    pub fn bookmark_line(&self, id: u64) -> Option<usize> {
        self.marks_now().into_iter().find(|(_, m)| m.id == id).map(|m| m.0)
    }

    /// The description to show after the code of `line`: its first line.
    pub(super) fn bookmark_note(&self, line: usize) -> Option<gpui::SharedString> {
        if self.bookmarks.marks.is_empty() || !settings::bookmark_notes() {
            return None;
        }
        let at = self.buffer.line_start(line);
        let i = self.bookmarks.marks.partition_point(|m| m.0 < at);
        let first = self.bookmarks.marks.get(i).filter(|m| m.0 == at)?.1.note.lines().find(|l| !l.trim().is_empty())?;
        Some(secrets::masked_message(first.trim()).into())
    }

    /// F11 (`mnemonic` None) and Ctrl+F11: add a bookmark on the caret line, or remove it.
    /// With a mnemonic, an existing bookmark on the line takes it. The one that was removed.
    pub fn toggle_bookmark(&mut self, mnemonic: Option<char>) -> Option<Placed> {
        self.sync_bookmarks();
        let (line, _) = self.caret_line_col();
        let at = self.buffer.line_start(line);
        let old = self.bookmarks.marks.iter().find(|m| m.0 == at).map(|m| (m.1.id, m.1.mnemonic));
        match old {
            Some((id, m)) if mnemonic.is_none() || m == mnemonic => self.remove_bookmark(id),
            _ => {
                self.bookmark_at(line).mnemonic = mnemonic;
                None
            }
        }
    }

    /// Remove a mnemonic from this file (it moved to another bookmark).
    pub fn clear_mnemonic(&mut self, c: char) {
        let lost = self.bookmarks.lost.iter_mut().map(|p| &mut p.mark);
        for m in self.bookmarks.marks.iter_mut().map(|m| &mut m.1).chain(lost).filter(|m| m.mnemonic == Some(c)) {
            m.mnemonic = None;
        }
    }

    pub fn remove_bookmark(&mut self, id: u64) -> Option<Placed> {
        let p = self.bookmarks_snapshot().into_iter().find(|p| p.mark.id == id)?;
        self.sync_bookmarks();
        self.bookmarks.marks.retain(|m| m.1.id != id);
        self.bookmarks.lost.retain(|p| p.mark.id != id);
        Some(p)
    }

    /// Changes the description of a bookmark, a lost one too. False when it is not here.
    pub fn describe_bookmark(&mut self, id: u64, note: &str) -> bool {
        let lost = self.bookmarks.lost.iter_mut().map(|p| &mut p.mark);
        let Some(m) = self.bookmarks.marks.iter_mut().map(|m| &mut m.1).chain(lost).find(|m| m.id == id) else { return false };
        m.note = note.into();
        true
    }

    /// Alt+Down / Alt+Up: the caret goes to the name of the next / previous class or function.
    pub fn goto_method(&mut self, forward: bool, cx: &mut gpui::Context<Self>) -> bool {
        let items = self.outline_cached();
        let (line, col) = self.caret_line_col();
        let here = (line, col);
        let target = if forward {
            items.iter().map(|o| (o.line, self.buffer.pos_to_line_col(self.byte_to_pos(o.byte)).1)).filter(|&p| p > here).min()
        } else {
            items.iter().map(|o| (o.line, self.buffer.pos_to_line_col(self.byte_to_pos(o.byte)).1)).filter(|&p| p < here).max()
        };
        let Some((l, c)) = target else { return false };
        let pos = self.buffer.line_col_to_pos(l, c);
        self.buffer.set_caret(pos, false);
        self.ensure_caret_visible();
        cx.notify();
        true
    }

    fn byte_to_pos(&self, byte: usize) -> usize {
        let rope = self.buffer.rope();
        rope.byte_to_char(byte.min(rope.len_bytes()))
    }
}
