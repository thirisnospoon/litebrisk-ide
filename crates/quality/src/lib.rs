//! Looking at the quality of a Python project, UI-free: the tests a change can affect, code
//! nobody uses, how much is typed, complexity, the time imports take, what a newer Python
//! changes, what should not go to a server, and a fair comparison of the speed of two pieces
//! of code.

pub mod affected;
pub mod complexity;
pub mod contexts;
pub mod deploy;
pub mod exec;
pub mod facts;
pub mod imports;
pub mod inspections;
pub mod project;
pub mod speed;
pub mod typed;
pub mod unused;
pub mod upgrade;
pub mod variants;

pub use project::Project;

use std::path::Path;

/// Writes one of the project's state files.
fn save_state<T: serde::Serialize + ?Sized>(root: &Path, file: &Path, value: &T) -> std::io::Result<()> {
    ::project::create_state_dir(root)?;
    platform::fs::write_atomic(file, &serde_json::to_vec(value).map_err(std::io::Error::other)?)
}
