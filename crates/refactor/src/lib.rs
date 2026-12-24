//! Refactorings of Python code over a whole project: what a name is, every place that means
//! it, and the edits that keep the code working. What cannot be found out for certain is
//! handed on as a possible place with the reason, for the user to decide on.
//!
//! No user interface and no processes here: a type checker answers through [`Types`].

mod calls;
mod classes;
mod fixtures;
mod lookups;
mod moving;
mod project;
mod rename;
mod signature;
mod target;
mod uses;
mod write;

pub use calls::{CallSite, FuncId, Group};
pub use classes::{ClassId, Family};
pub use moving::{relocate, Move, Relocation};
pub use project::{is_template, Module, Narrow, Project, Thing};
pub use rename::{apply, changes, conflicts, edits, is_name, Change, Conflict, Edits};
pub use signature::{check as check_parameters, Left, SignatureChange};
pub use target::{in_place, Found, Relatives, Target};
pub use uses::{tidy, Finder, Role, Types, Use, Why};
pub use write::{write, WriteError, Written};

#[cfg(test)]
mod tests;
