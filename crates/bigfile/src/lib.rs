//! Files too big for the editor's whole-text features, without any UI: loading in pieces,
//! a read-only view of a file that reads only what is shown, rows on screen from byte
//! positions alone, editing and undo on a shared rope, search, log levels and filters, hex.
//!
//! Every position is a **byte offset** in the text as it is stored: in the file for
//! [`Source::File`], in the UTF-8 rope for [`Source::Text`]. A row on screen is found from any
//! position by looking at its own line only, so no operation needs a list of all rows, and a
//! file with one enormous line costs the same as one with a million short ones.

pub mod doc;
pub mod find;
pub mod hex;
pub mod lex;
pub mod lines;
pub mod load;
pub mod log;
pub mod paged;
pub mod reformat;
pub mod rows;
pub mod save;
pub mod shown;
pub mod source;

pub use doc::Doc;
pub use paged::Paged;
pub use rows::{Row, Rows};
pub use source::Source;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// Shared by a background job and the view that started it: how far it is, and a stop.
#[derive(Clone, Default)]
pub struct Job(Arc<JobState>);

#[derive(Default)]
struct JobState {
    stop: AtomicBool,
    done: AtomicU64,
}

impl Job {
    pub fn cancel(&self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.0.stop.load(Ordering::Relaxed)
    }
    pub fn set_done(&self, bytes: usize) {
        self.0.done.store(bytes as u64, Ordering::Relaxed);
    }
    pub fn done(&self) -> usize {
        self.0.done.load(Ordering::Relaxed) as usize
    }
}
