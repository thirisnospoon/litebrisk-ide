//! JSON, XML, YAML and TOML as a tree over the text, for files of any size, without any UI.
//!
//! JSON and XML are read once ([`Tree::read`]), and only the large containers are remembered:
//! where they start and end, how many children they have and where every 64th child begins.
//! Anything smaller is read again when it is asked for ([`Tree::page`]). The readers never
//! refuse a text: of a broken one they give what is there and say what is wrong. YAML and TOML
//! are parsed whole.
//!
//! Every position is a byte offset in the text. Nothing here is recursive over the text's
//! nesting, and values stay the bytes of the file.

pub mod convert;
pub mod decode;
pub mod diff;
pub mod edit;
pub mod find;
mod json;
pub mod path;
mod reader;
pub mod rows;
pub mod table;
mod tree;
mod xml;
#[cfg(test)]
mod tests;

pub use bigfile::{Job, Source};
pub use tree::{Problem, Stats, Tree, PAGE, SLICES};

use std::ops::Range;
use std::path::Path;

/// Deeper nesting is not read: every level costs memory while the text is read.
pub const MAX_DEPTH: usize = 200_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Json,
    /// One value per line.
    JsonLines,
    Xml,
    Yaml,
    Toml,
}

impl Format {
    pub fn of(path: &Path) -> Option<Format> {
        match format::Kind::of(path)? {
            format::Kind::Json => Some(Format::Json),
            format::Kind::JsonLines => Some(Format::JsonLines),
            format::Kind::Xml => Some(Format::Xml),
            format::Kind::Yaml => Some(Format::Yaml),
            format::Kind::Toml => Some(Format::Toml),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::Json => "JSON",
            Format::JsonLines => "JSON Lines",
            Format::Xml => "XML",
            Format::Yaml => "YAML",
            Format::Toml => "TOML",
        }
    }

    pub fn is_json(self) -> bool {
        matches!(self, Format::Json | Format::JsonLines)
    }

    /// Read in pieces, so that size is no matter.
    pub fn any_size(self) -> bool {
        self.is_json() || self == Format::Xml
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// The whole text: its values are the children.
    Root,
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
    /// Another word: a date of TOML, an alias of YAML, something that should not be there.
    Other,
    /// A key without a value.
    Missing,
    Element,
    Attribute,
    /// Text between the tags of XML.
    Text,
    CData,
    Comment,
    /// `<?target …?>`, `<!DOCTYPE …>`.
    Instruction,
}

impl Kind {
    pub fn is_container(self) -> bool {
        matches!(self, Kind::Root | Kind::Object | Kind::Array | Kind::Element)
    }
}

/// A value and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// The key of a member, the name of an element or an attribute.
    pub key: Option<Range<usize>>,
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
    /// Its place among its parent's children.
    pub index: usize,
    /// Children: members, items; attributes, elements and pieces of text.
    pub count: usize,
    /// The text of an element that has nothing else but attributes.
    pub text: Option<Range<usize>>,
    /// In a tree that was parsed whole.
    pub(crate) id: u32,
}

impl Node {
    /// Without children.
    pub fn new(key: Option<Range<usize>>, span: Range<usize>, kind: Kind) -> Node {
        Node { key, start: span.start, end: span.end, kind, index: 0, count: 0, text: None, id: 0 }
    }

    /// From the key to the end of the value.
    pub fn extent(&self) -> Range<usize> {
        self.key.as_ref().map_or(self.start, |k| k.start.min(self.start))..self.end
    }

    /// Has something to unfold: not an element with nothing but its text.
    pub fn opens(&self) -> bool {
        self.kind.is_container() && self.count > self.text.is_some() as usize
    }

    /// The same node, in the same text.
    pub fn is(&self, other: &Node) -> bool {
        (self.start, self.end, self.id, self.kind) == (other.start, other.end, other.id, other.kind)
    }
}
