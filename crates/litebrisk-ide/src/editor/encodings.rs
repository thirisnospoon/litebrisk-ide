//! The encodings the user chose for files that do not say theirs, and changing it: Reload
//! reads the same bytes in another encoding, Convert writes the same text in another one.
//! `encodings.json` in the settings folder keeps the choices.

use super::Editor;
use gpui::Context;
use i18n::trf;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use text::encoding::{self, encoding_rs::Encoding, Decoded, TextEncoding};

/// Files remembered; past this the choices of files that are gone are dropped.
const MANY: usize = 500;

type Choices = BTreeMap<String, String>;

/// Read once; what other windows choose is read before writing.
static CHOICES: Mutex<Option<Choices>> = Mutex::new(None);

fn store() -> PathBuf {
    platform::dirs::config_dir().join("encodings.json")
}

fn read_store() -> Choices {
    std::fs::read(store()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn choices() -> MutexGuard<'static, Option<Choices>> {
    CHOICES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The encoding chosen for the file `p`.
pub fn chosen(p: &Path) -> Option<TextEncoding> {
    let mut guard = choices();
    let all = guard.get_or_insert_with(read_store);
    let name = all.get(p.to_str()?)?;
    Encoding::for_label(name.as_bytes()).map(|encoding| TextEncoding { encoding, bom: false })
}

/// Keeps `e` for `p`, or nothing when the file is read as `e` without being told.
fn remember(p: &Path, bytes: &[u8], e: TextEncoding) -> std::io::Result<()> {
    let Some(name) = p.to_str() else { return Ok(()) };
    let by_itself = matches!(encoding::decode(bytes, encoding::system_legacy()), Decoded::Text { encoding, .. } if encoding == e)
        && text::guess::better(bytes, e.encoding, false).is_none();
    let mut guard = choices();
    let mut all = read_store();
    let changed = if by_itself { all.remove(name).is_some() } else { all.insert(name.to_string(), e.encoding.name().to_string()).as_deref() != Some(e.encoding.name()) };
    if all.len() > MANY {
        all.retain(|p, _| Path::new(p).exists());
    }
    let done = if changed { serde_json::to_vec_pretty(&all).map_err(std::io::Error::other).and_then(|b| platform::fs::write_atomic(&store(), &b)) } else { Ok(()) };
    *guard = Some(all);
    done
}

impl Editor {
    pub fn encoding(&self) -> TextEncoding {
        self.encoding
    }

    /// Where the editor was painted last, in the window.
    pub fn shown_bounds(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.layout.as_ref().map(|l| l.bounds)
    }

    /// Told in the status bar for a text without a file.
    pub fn show_encoding(&mut self, e: TextEncoding) {
        self.encoding = e;
    }

    /// The banner suggests another encoding.
    pub fn reads_wrongly(&self) -> bool {
        self.better_encoding.is_some()
    }

    /// Why the encoding cannot be changed now: what is unsaved would be lost.
    fn encoding_fixed(&self) -> Option<String> {
        let busy = self.buffer.is_dirty() && self.read_error.is_none() || self.disk_conflict.is_some();
        busy.then(|| i18n::tr("Save the file first").to_string())
    }

    /// Reads the file again as `e`.
    pub fn reload_as(&mut self, e: TextEncoding, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(p) = self.path.clone() else { return Ok(()) };
        if let Some(why) = self.encoding_fixed() {
            return Err(why);
        }
        let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
        if text::guess::decode_as(&bytes, e).1 {
            return Err(trf("The file has bytes that mean nothing in {encoding}", &[("encoding", &e.label())]));
        }
        remember(&p, &bytes, e).map_err(|e| e.to_string())?;
        self.take_from_disk(true);
        // A file of ASCII, or with a mark, reads the same in any: the choice holds for what
        // is typed next.
        if self.read_error.is_none() && !self.encoding.bom {
            self.encoding = e;
        }
        cx.notify();
        Ok(())
    }

    /// Writes the text as `e` from now on, the file at once.
    pub fn convert_to(&mut self, e: TextEncoding, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(p) = self.path.clone() else { return Ok(()) };
        if let Some(why) = self.encoding_fixed().or_else(|| self.read_error.clone()) {
            return Err(why);
        }
        if super::disk::stamp(&p) != self.disk_stamp {
            return Err(i18n::tr("The file changed on disk: reload it first").into());
        }
        let bytes = encoding::encode(&self.buffer.text_for_save(), e)?;
        super::disk::write_atomic(&p, &bytes).map_err(|e| e.to_string())?;
        self.encoding = e;
        self.better_encoding = None;
        self.written(&p);
        cx.notify();
        remember(&p, &bytes, e).map_err(|e| e.to_string())
    }

    /// The banner's It Is Right: no more suggestions for this file.
    pub(super) fn keep_encoding(&mut self, cx: &mut Context<Self>) {
        self.better_encoding = None;
        if let Some((p, bytes)) = self.path.as_ref().and_then(|p| Some((p, std::fs::read(p).ok()?))) {
            if let Err(e) = remember(p, &bytes, self.encoding) {
                cx.emit(super::EditorEvent::Status(trf("The choice is not kept: {error}", &[("error", &e.to_string())])));
            }
        }
        cx.notify();
    }

    #[cfg(feature = "smoke")]
    pub fn better_encoding_for_smoke(&self) -> Option<&'static str> {
        self.better_encoding.map(|e| e.name())
    }
}
