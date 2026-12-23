//! Writes a rope to its file by pieces: to a new file next to it, then swapped in, so a full
//! disk or a crash leaves the old contents whole.

use crate::Job;
use std::path::Path;
use text::encoding::{self, TextEncoding};
use text::TextRope;

#[derive(Debug)]
pub enum Failed {
    Io(std::io::Error),
    /// A character the file's encoding does not have.
    Encoding(String),
}

pub fn save(path: &Path, rope: &TextRope, encoding: TextEncoding, job: &Job) -> Result<(), Failed> {
    let mut missing = None;
    let written = platform::fs::write_atomic_with(path, &mut |out| {
        let mut mark = true;
        let mut buf = String::new();
        let mut done = 0;
        let mut chunks = rope.chunks().peekable();
        while mark || chunks.peek().is_some() {
            if job.cancelled() {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            buf.clear();
            while let Some(c) = chunks.next_if(|_| buf.len() < 1 << 20) {
                buf.push_str(c);
            }
            // The byte order mark goes once, before the first piece.
            let mut b = encoding::encode(&buf, TextEncoding { bom: encoding.bom && mark, ..encoding }).map_err(|e| {
                missing = Some(e);
                std::io::Error::from(std::io::ErrorKind::InvalidData)
            })?;
            if !mark && matches!(encoding.encoding.name(), "UTF-16LE" | "UTF-16BE") {
                b.drain(..2);
            }
            mark = false;
            out.write_all(&b)?;
            done += buf.len();
            job.set_done(done);
        }
        Ok(())
    });
    match (written, missing) {
        (Ok(()), _) => Ok(()),
        (Err(_), Some(e)) => Err(Failed::Encoding(e)),
        (Err(e), None) => Err(Failed::Io(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use text::encoding::encoding_rs::{UTF_16LE, UTF_8, WINDOWS_1251};

    #[test]
    fn what_is_loaded_is_saved() {
        let dir = std::env::temp_dir().join(format!("bigfile save ї {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("файл.txt");
        let t = "mixed\r\nline breaks\n№ рядок\n".repeat(90_000);
        for e in [
            TextEncoding::default(),
            TextEncoding { encoding: UTF_8, bom: true },
            TextEncoding { encoding: UTF_16LE, bom: true },
            TextEncoding { encoding: WINDOWS_1251, bom: false },
        ] {
            save(&p, &TextRope::from_str(&t), e, &Job::default()).unwrap();
            assert_eq!(std::fs::read(&p).unwrap(), encoding::encode(&t, e).unwrap());
        }
        let bad = save(&p, &TextRope::from_str("🎉"), TextEncoding { encoding: WINDOWS_1251, bom: false }, &Job::default());
        assert!(matches!(bad, Err(Failed::Encoding(m)) if m.contains('🎉')));
        // The file is as it was, and nothing is left next to it.
        assert_eq!(std::fs::metadata(&p).unwrap().len(), t.chars().count() as u64);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        save(&p, &TextRope::new(), TextEncoding::default(), &Job::default()).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 0);
    }
}
