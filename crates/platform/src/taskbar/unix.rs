use super::{Progress, Recent, WindowId};
use std::path::PathBuf;

pub fn flash(_: WindowId) {}

pub fn set_progress(_: WindowId, _: Progress) -> Result<(), String> {
    Ok(())
}

pub fn set_recent(_: &str, _: &[Recent]) -> Result<Vec<PathBuf>, String> {
    Ok(Vec::new())
}

pub fn clear_recent() -> Result<(), String> {
    Ok(())
}

pub fn separate_app(_: &str) -> Result<(), String> {
    Ok(())
}
