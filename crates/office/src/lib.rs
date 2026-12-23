//! Office files read for viewing: Excel and OpenDocument spreadsheets as rows of text
//! ([`sheets`], [`rows`]), Word, OpenDocument and RTF documents and presentations as the blocks that
//! the Markdown preview draws ([`read`]).
//!
//! The files are not trusted. A part of a package is unpacked up to a limit, whatever size it
//! says it has; sheets are read as a stream, as many rows as were asked for; XML entities
//! declared by a file are not expanded; macros, formulas and links to other files are never
//! run, computed or followed.

mod docx;
mod flow;
mod odf;
mod package;
mod pptx;
mod rtf;
mod sheet;
mod xml;

pub use sheet::{rows, sheets, SheetRows};

use markdown::Document;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The document asks for a password.
    Password,
    /// It unpacks to more than is reasonable to show.
    TooLarge,
    /// Not a file of its type, or a damaged one: what was wrong.
    Broken(String),
    Cancelled,
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Broken(e.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Sheets,
    /// Documents and presentations.
    Text,
}

/// What a file is by its extension, if this crate reads it. Old binary formats (`doc`, `xls`,
/// `ppt`, `xlsb`) are not read.
pub fn kind(path: &Path) -> Option<Kind> {
    match extension(path).as_str() {
        "xlsx" | "xlsm" | "ods" => Some(Kind::Sheets),
        "docx" | "docm" | "odt" | "rtf" | "pptx" | "pptm" | "odp" => Some(Kind::Text),
        _ => None,
    }
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// A picture of a document, as it is in the file (PNG, JPEG, GIF, BMP, WebP or TIFF).
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// The `src` of the images that show it.
    pub key: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub document: Document,
    pub pictures: Vec<Picture>,
}

/// The words put between the parts of a document, in the reader's language.
#[derive(Clone, Debug)]
pub struct Names {
    /// The heading of a slide, with its number for `{n}`.
    pub slide: String,
    pub hidden_slide: String,
    /// Before a slide's notes.
    pub notes: String,
}

/// Reads a document or a presentation.
pub fn read(path: &Path, names: &Names) -> Result<Text, Error> {
    match extension(path).as_str() {
        "docx" | "docm" => docx::read(path),
        "pptx" | "pptm" => pptx::read(path, names),
        "odt" | "odp" => odf::read(path, names),
        "rtf" => rtf::read(path),
        _ => Err(Error::Broken("unknown document type".into())),
    }
}

#[cfg(test)]
mod tests;
