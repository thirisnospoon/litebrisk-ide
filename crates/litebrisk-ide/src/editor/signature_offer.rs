//! After a parameter list was edited by hand: one quiet "Update calls" behind its `def`, while
//! the calls that fitted the old list may not fit the new one. A click on it, or Alt+Enter
//! there, brings them (and the overrides) after it.

use super::line_end::Kind;
use super::{Editor, EditorEvent};
use gpui::{Context, Pixels, Point};
use syntax::signature::NewSignature;

/// A parameter list as it was before the user went into it.
struct Before {
    /// Where the function's name is, in characters of the text `version`.
    at: usize,
    version: u64,
    name: String,
    params: String,
}

#[derive(Default)]
pub(super) struct SignatureOffer {
    before: Option<Before>,
    /// The text version and the caret `offer` was looked at for.
    key: Option<(u64, usize)>,
    offer: Option<NewSignature>,
    /// The project has the name elsewhere; `None`: not asked yet.
    used: Option<bool>,
    asked: bool,
    pub(super) hover: bool,
}

/// What Update calls works with.
pub struct EditedSignature {
    /// The byte of the function's name.
    pub at: usize,
    pub name: String,
    /// The old parameter list.
    pub before: String,
    pub new: NewSignature,
}

impl Editor {
    /// Before a frame: follows the caret into a parameter list and compares the list after an
    /// edit with what it was.
    pub(super) fn update_signature_offer(&mut self, cx: &mut Context<Self>) {
        if self.is_field || self.path.is_none() || !self.is_python() {
            return;
        }
        let (version, caret) = (self.buffer.version(), self.buffer.primary().head);
        if self.signature_offer.key == Some((version, caret)) {
            return;
        }
        let Some(tree) = self.python_tree().cloned() else { return };
        let edited = self.signature_offer.key.is_some_and(|k| k.0 != version);
        self.signature_offer.key = Some((version, caret));
        let rope = self.buffer.rope().clone();
        let params_of = |name_at: usize| {
            let n = tree.root_node().descendant_for_byte_range(name_at, name_at)?;
            let def = n.parent().filter(|p| p.kind() == "function_definition" && p.child_by_field_name("name") == Some(n))?;
            let list = def.child_by_field_name("parameters")?;
            let whole = list.end_byte() > list.start_byte() + 1 && !list.has_error();
            Some((n.byte_range(), list.byte_range(), whole))
        };
        let piece = |r: std::ops::Range<usize>| rope.slice(rope.byte_to_char(r.start)..rope.byte_to_char(r.end)).to_string();
        let followed = self.signature_offer.before.take().and_then(|b| {
            let changes = self.buffer.changes_since(b.version)?;
            Some(Before { at: text::map_through(b.at, &changes), version, ..b })
        });
        let offer = &mut self.signature_offer;
        offer.before = followed;
        if edited {
            let was = offer.offer.is_some();
            let now = offer.before.as_ref().and_then(|b| {
                let (name, list, whole) = params_of(rope.char_to_byte(b.at.min(rope.len_chars())))?;
                let same = piece(name) == b.name;
                (same && whole).then(|| syntax::signature::hand_edited(&b.params, &piece(list.start + 1..list.end - 1)))?
            });
            offer.offer = now;
            if offer.offer.is_some() && !offer.asked {
                offer.asked = true;
                cx.emit(EditorEvent::SignatureEdited);
            }
            if was || offer.offer.is_some() {
                cx.notify();
            }
            return;
        }
        // The caret came here without an edit: this is the list before any.
        let byte = rope.char_to_byte(caret);
        let mut cur = tree.root_node().descendant_for_byte_range(byte.saturating_sub(1), byte);
        while let Some(n) = cur {
            if matches!(n.kind(), "block" | "module" | "class_definition") {
                return;
            }
            if n.kind() == "function_definition" {
                break;
            }
            cur = n.parent();
        }
        let Some(name) = cur.and_then(|f| f.child_by_field_name("name")).map(|n| n.start_byte()) else { return };
        let Some((name, list, true)) = params_of(name) else { return };
        let at = rope.byte_to_char(name.start);
        if !(list.start < byte && byte < list.end) || offer.before.as_ref().is_some_and(|b| b.at == at) {
            return;
        }
        let before = Before { at, version, name: piece(name), params: piece(list.start + 1..list.end - 1) };
        *offer = SignatureOffer { before: Some(before), key: offer.key, ..Default::default() };
    }

    /// The name of the function whose list was edited, for the search for it.
    pub fn edited_function(&self) -> Option<&str> {
        self.signature_offer.before.as_ref().map(|b| b.name.as_str())
    }

    /// The workspace's answer to [`EditorEvent::SignatureEdited`].
    pub fn set_function_used(&mut self, name: &str, used: bool, cx: &mut Context<Self>) {
        if self.edited_function() == Some(name) {
            self.signature_offer.used = Some(used);
            cx.notify();
        }
    }

    /// The calls were brought after the list: it is the one to compare with from now on.
    pub fn signature_settled(&mut self, cx: &mut Context<Self>) {
        self.signature_offer = SignatureOffer::default();
        cx.notify();
    }

    /// The function whose calls can be updated.
    pub fn edited_signature(&self) -> Option<EditedSignature> {
        let o = &self.signature_offer;
        let (b, new) = (o.before.as_ref()?, o.offer.clone()?);
        let current = b.version == self.buffer.version() && o.used == Some(true);
        current.then(|| EditedSignature { at: self.buffer.rope().char_to_byte(b.at), name: b.name.clone(), before: b.params.clone(), new })
    }

    /// The offer stands behind `line`.
    pub(super) fn offers_update(&self, line: usize) -> bool {
        let o = &self.signature_offer;
        o.offer.is_some() && o.used == Some(true) && o.before.as_ref().is_some_and(|b| b.version == self.buffer.version() && self.buffer.pos_to_line_col(b.at).0 == line)
    }

    fn offer_at_point(&self, p: Point<Pixels>) -> bool {
        self.line_end_texts.borrow().iter().any(|t| t.kind == Kind::Update && t.bounds.contains(&p))
    }

    /// The pointer moved; true over the offer.
    pub(super) fn offer_hover(&mut self, p: Option<Point<Pixels>>, cx: &mut Context<Self>) -> bool {
        let hover = p.is_some_and(|p| self.offer_at_point(p));
        if hover != self.signature_offer.hover {
            self.signature_offer.hover = hover;
            cx.notify();
        }
        hover
    }

    pub(super) fn offer_click(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let hit = self.offer_at_point(p);
        if hit {
            cx.emit(EditorEvent::UpdateCalls);
        }
        hit
    }
}
