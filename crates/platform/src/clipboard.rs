//! What the system's clipboard takes from this app.

/// Whether a picture can be put on the clipboard. GPUI writes only text on Linux.
pub const TAKES_IMAGES: bool = !cfg!(target_os = "linux");
