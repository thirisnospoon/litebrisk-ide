//! Jupyter notebooks: the `.ipynb` file ([`model`]), what Litebrisk IDE draws of cell outputs
//! ([`output`]), other formats it is written in ([`export`]), the kernel cells run in ([`kernel`])
//! and the cells' code as one text for the language server ([`code_doc`]).

pub mod code_doc;
pub mod export;
pub mod kernel;
pub mod model;
pub mod output;

pub use code_doc::CodeDoc;
pub use kernel::{Event, Kernel};
pub use model::{multiline, new_id, Cell, CellKind, Notebook};
pub use output::Shown;
