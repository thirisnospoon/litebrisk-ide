//! Reads a file into a rope piece by piece, so the first lines are there at once and the rest
//! arrives while they are read. Bytes are not changed: line breaks stay as they are.

use crate::paged::read_full;
use crate::{Job, Source};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};
use text::encoding::encoding_rs::{CoderResult, Encoding, UTF_8};
use text::encoding::{self, TextEncoding};
use text::TextRope;

const FIRST: usize = 512 << 10;
const PIECE: usize = 4 << 20;
/// How often the text loaded so far is handed over.
const SHOW: Duration = Duration::from_millis(100);

/// What a file is, from its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looks {
    Text,
    Binary,
}

pub fn looks(path: &Path) -> std::io::Result<Looks> {
    let mut b = vec![0; 8192];
    let n = read_full(&mut File::open(path)?, &mut b)?;
    let b = &b[..n];
    Ok(if Encoding::for_bom(b).is_none() && b.contains(&0) { Looks::Binary } else { Looks::Text })
}

/// Files from this size on are for the view made for size.
pub const BIG_BYTES: u64 = 8 << 20;
/// So are smaller ones that begin with a line this long: the editor walks through the whole
/// line, which takes 25 ms a frame for each megabyte of it.
const BIG_LINE: u64 = 256 << 10;

/// Whether the file is for the view made for size. Reads 256 KB at most.
pub fn is_big(path: &Path) -> bool {
    let Ok(m) = std::fs::metadata(path) else { return false };
    if m.len() < BIG_LINE || !m.is_file() {
        return false;
    }
    let mut b = vec![0; BIG_LINE as usize];
    m.len() >= BIG_BYTES || File::open(path).and_then(|mut f| read_full(&mut f, &mut b)).is_ok_and(|n| memchr::memchr(b'\n', &b[..n]).is_none())
}

/// Size and time of a file, to notice that another program changed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Stamp {
    pub len: u64,
    pub modified: Option<SystemTime>,
}

pub fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some(Stamp { len: m.len(), modified: m.modified().ok() })
}

pub struct Loaded {
    pub rope: TextRope,
    pub encoding: TextEncoding,
    /// Some bytes are not valid in the encoding; saving would replace them for good.
    pub lossy: bool,
    /// The line break most lines end with.
    pub crlf: bool,
    pub stamp: Stamp,
}

/// What was added at the end of the file `source` was read from, when that is all that changed
/// between the two stamps (a log being written). None: it is another text now. A file that is
/// read as needed is made longer here, and gives an empty text.
pub fn grew(path: &Path, source: &Source, old: Stamp, now: Stamp) -> Option<String> {
    const EDGE: usize = 4096;
    let (len, new_len) = (old.len as usize, now.len as usize);
    if new_len <= len || source.len() != len {
        return None;
    }
    let mut f = File::open(path).ok()?;
    for from in [0, len.saturating_sub(EDGE)] {
        let mut b = vec![0; EDGE.min(len - from)];
        f.seek(SeekFrom::Start(from as u64)).ok()?;
        f.read_exact(&mut b).ok()?;
        if b != source.bytes(from..from + b.len()) {
            return None;
        }
    }
    match source {
        Source::File(p) => {
            p.grow([f, File::open(path).ok()?], new_len);
            Some(String::new())
        }
        Source::Text(_) => {
            let mut b = Vec::new();
            f.take((new_len - len) as u64).read_to_end(&mut b).ok()?;
            String::from_utf8(b).ok()
        }
    }
}

/// The encoding of a file from a byte order mark, or from its first bytes that are not ASCII
/// among the first `limit` ones; UTF-8 when there are none.
pub fn sniff(path: &Path, limit: usize, job: &Job) -> std::io::Result<TextEncoding> {
    let mut f = File::open(path)?;
    let mut b = vec![0; PIECE];
    let mut first = true;
    let mut read = 0;
    loop {
        let n = read_full(&mut f, &mut b)?;
        if first {
            if let Some((encoding, _)) = Encoding::for_bom(&b[..n]) {
                return Ok(TextEncoding { encoding, bom: true });
            }
            first = false;
        }
        read += n;
        if n == 0 || job.cancelled() {
            return Ok(TextEncoding::default());
        }
        if !b[..n].is_ascii() {
            return Ok(TextEncoding { encoding: guess(&b[..n]), bom: false });
        }
        if read >= limit {
            return Ok(TextEncoding::default());
        }
    }
}

/// UTF-8 or this machine's legacy code page. `b` may begin and end inside a character.
fn guess(b: &[u8]) -> &'static Encoding {
    let from = b.iter().take(3).take_while(|b| **b & 0xC0 == 0x80).count();
    let to = b.len() - unfinished(b);
    match encoding::decode(&b[from.min(to)..to], encoding::system_legacy()) {
        encoding::Decoded::Text { encoding, .. } => encoding.encoding,
        encoding::Decoded::Binary => UTF_8,
    }
}

/// Bytes at the end of `b` that begin a UTF-8 character without finishing it.
fn unfinished(b: &[u8]) -> usize {
    for n in 1..=b.len().min(3) {
        let c = b[b.len() - n];
        if c & 0xC0 != 0x80 {
            let needs = match c {
                0xF0.. => 4,
                0xE0.. => 3,
                0xC0.. => 2,
                _ => 1,
            };
            return if needs > n { n } else { 0 };
        }
    }
    0
}

pub fn load(path: &Path, job: &Job, mut show: impl FnMut(TextRope)) -> std::io::Result<Loaded> {
    let mut f = File::open(path)?;
    let stamp = stamp(path).unwrap_or_default();
    let mut head = [0; 3];
    let n = read_full(&mut f, &mut head)?;
    let mut encoding = Encoding::for_bom(&head[..n]).map(|(encoding, bom)| (TextEncoding { encoding, bom: true }, bom));
    'again: loop {
        let (now, skip) = encoding.unwrap_or((TextEncoding::default(), 0));
        f.seek(SeekFrom::Start(skip as u64))?;
        let mut decoder = now.encoding.new_decoder_without_bom_handling();
        let mut rope = TextRope::new();
        let (mut lossy, mut crlf, mut lf) = (false, 0usize, 0usize);
        let mut buf = vec![0; FIRST];
        let mut text = String::new();
        let mut total = skip;
        let mut shown: Option<Instant> = None;
        loop {
            if job.cancelled() {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let n = read_full(&mut f, &mut buf)?;
            let last = n < buf.len();
            // Not UTF-8 after all, and nothing said it was: decide by the bytes at hand.
            if encoding.is_none() && !buf[..n].is_ascii() {
                encoding = Some((TextEncoding { encoding: guess(&buf[..n]), bom: false }, 0));
                if encoding.is_some_and(|e| e.0 != now) {
                    continue 'again;
                }
            }
            text.clear();
            let mut from = 0;
            loop {
                text.reserve(decoder.max_utf8_buffer_length(n - from).unwrap_or(n * 3).max(16));
                let (result, read, bad) = decoder.decode_to_string(&buf[from..n], &mut text, last);
                from += read;
                lossy |= bad;
                if result == CoderResult::InputEmpty {
                    break;
                }
            }
            for i in memchr::memchr_iter(b'\n', text.as_bytes()) {
                if i > 0 && text.as_bytes()[i - 1] == b'\r' {
                    crlf += 1;
                } else {
                    lf += 1;
                }
            }
            rope.append(TextRope::from_str(&text));
            total += n;
            job.set_done(total);
            if last {
                return Ok(Loaded { rope, encoding: now, lossy, crlf: crlf > lf, stamp });
            }
            if shown.is_none_or(|t| t.elapsed() >= SHOW) {
                show(rope.clone());
                shown = Some(Instant::now());
            }
            buf.resize(PIECE, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use text::encoding::encoding_rs::WINDOWS_1251;

    fn file(name: &str, b: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("bigfile load ї {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, b).unwrap();
        p
    }

    #[test]
    fn pieces_do_not_break_characters() {
        let t = "漢字 рядок 🎉\r\n".repeat(400_000);
        let p = file("utf8", t.as_bytes());
        let mut pieces = 0;
        let l = load(&p, &Job::default(), |_| pieces += 1).unwrap();
        assert!(l.rope == t.as_str() && !l.lossy && l.crlf && pieces > 0);
        assert_eq!(sniff(&p, usize::MAX, &Job::default()).unwrap(), TextEncoding::default());
    }

    #[test]
    fn which_files_are_big() {
        let n = 256 << 10;
        assert!(!is_big(&file("line-1", &vec![b'a'; n - 1])));
        assert!(is_big(&file("line-2", &vec![b'a'; n])));
        let mut b = vec![b'a'; n + 9];
        b[n - 1] = b'\n';
        assert!(!is_big(&file("line-3", &b)));
        assert!(is_big(&file("lines", &b"abc\n".repeat(8 * n))));
        assert!(!is_big(&std::env::temp_dir()) && !is_big(Path::new("no such file")));
    }

    #[test]
    fn grown_or_another_text() {
        let t = "line ї\n".repeat(3000);
        let p = file("grown", t.as_bytes());
        let job = Job::default();
        let l = load(&p, &job, |_| ()).unwrap();
        let text = Source::Text(l.rope);
        let paged = std::sync::Arc::new(crate::Paged::open(&p, TextEncoding::default()).unwrap());
        paged.index(&job);
        let on_disk = Source::File(paged.clone());
        let more = |t: &str| {
            std::fs::write(&p, t).unwrap();
            stamp(&p).unwrap()
        };
        let now = more(&format!("{t}new ї\nend"));
        assert_eq!(grew(&p, &text, l.stamp, now).as_deref(), Some("new ї\nend"));
        assert_eq!(grew(&p, &on_disk, l.stamp, now).as_deref(), Some(""));
        paged.index(&job);
        assert_eq!((on_disk.len(), on_disk.lines()), (now.len as usize, (3002, true)));
        // Shorter, changed at the start or in the last lines, or cut inside a character.
        for other in [t[..90].to_string(), format!("X{}new", &t[1..]), format!("{}new and longer", t[..t.len() - 9].trim_end())] {
            let now = more(&other);
            assert_eq!(grew(&p, &text, l.stamp, now), None);
        }
        let mut cut = t.clone().into_bytes();
        cut.push(0xd1);
        std::fs::write(&p, &cut).unwrap();
        assert_eq!(grew(&p, &text, l.stamp, stamp(&p).unwrap()), None);
    }

    #[test]
    fn legacy_text_far_from_the_start() {
        let mut b = b"ascii only\n".repeat(600_000);
        b.extend(WINDOWS_1251.encode("кінець: ще трохи тексту\n").0.iter());
        let p = file("cp1251", &b);
        let l = load(&p, &Job::default(), |_| {}).unwrap();
        assert_eq!(l.rope.len_chars(), b.len());
        assert_eq!(l.encoding.encoding, encoding::system_legacy());
        assert_eq!(sniff(&p, usize::MAX, &Job::default()).unwrap().encoding, encoding::system_legacy());
    }

    #[test]
    fn small_odd_and_cancelled() {
        for (b, want, lossy) in [
            (&b""[..], "", false),
            (b"\xEF\xBB\xBFx", "x", false),
            (b"\xFF\xFEa\0", "a", false),
            ("й \u{2014}\n".as_bytes(), "й \u{2014}\n", false),
            (b"\xD0\xB9\xD0\xB9 \xD0", "йй \u{fffd}", true),
        ] {
            let l = load(&file("small", b), &Job::default(), |_| {}).unwrap();
            assert_eq!((l.rope.to_string().as_str(), l.lossy), (want, lossy), "{b:?}");
        }
        assert_eq!(looks(&file("bin", b"MZ\0\0")).unwrap(), Looks::Binary);
        assert_eq!(looks(&file("u16", b"\xFF\xFEa\0")).unwrap(), Looks::Text);
        let job = Job::default();
        job.cancel();
        assert!(load(&file("small", b"x"), &job, |_| {}).is_err());
        assert!(load(Path::new("no such file"), &Job::default(), |_| {}).is_err());
    }
}
