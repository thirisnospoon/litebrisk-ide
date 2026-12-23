//! Configuration files: what may stand where, and what is wrong.
//!
//! - [`tree`]: the values of a JSON, YAML or TOML file with their places;
//! - [`caret`]: where the caret is in such a file, also while it is half typed;
//! - [`schema`]: checks, completion and descriptions by a JSON Schema;
//! - [`builtin`]: descriptions of well-known files, written for this project;
//! - [`dockerfile`] and [`compose`]: what those two say beyond their structure.
//!
//! Files are untrusted: nothing here runs, opens or downloads anything they name.

pub mod builtin;
pub mod caret;
pub mod compose;
pub mod dockerfile;
pub mod schema;
pub mod tree;
