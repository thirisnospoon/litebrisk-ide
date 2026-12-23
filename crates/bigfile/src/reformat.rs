//! Formatting a rope in the background: JSON as a stream of any size, other languages as one
//! string up to [`MAX_WHOLE`].

use crate::find::Builder;
use crate::Job;
use format::{json, Kind};
use text::TextRope;

/// The formatters other than JSON hold the whole text and more in memory.
pub const MAX_WHOLE: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    Json(json::Style),
    /// Keys in order, then pretty with this indentation.
    SortKeys(String),
    Other(Kind, String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    Cancelled,
    /// The text does not parse, and where.
    At(usize, String),
    Message(String),
    /// Over [`MAX_WHOLE`], and not JSON.
    TooLarge,
}

/// The formatted text with `line_break`s, and where `follow` (places in the old one) are now.
pub fn run(rope: &TextRope, what: &What, line_break: &str, follow: &[usize], job: &Job) -> Result<(TextRope, Vec<usize>), Failed> {
    match what {
        What::Json(style) => stream(rope.chunks().map(str::as_bytes), style, line_break, follow, job),
        What::SortKeys(indent) => {
            let sorted = json::sort_keys(&rope.to_string()).map_err(Failed::Message)?;
            if job.cancelled() {
                return Err(Failed::Cancelled);
            }
            let (rope, _) = stream(sorted.as_bytes().chunks(1 << 16), &json::Style::Pretty(indent.clone()), line_break, &[], job)?;
            // Lines have moved: the same distance from the start is as good a place as any.
            let to = follow.iter().map(|&f| rope.char_to_byte(rope.byte_to_char(f.min(rope.len_bytes())))).collect();
            Ok((rope, to))
        }
        What::Other(kind, indent) => {
            if rope.len_bytes() > MAX_WHOLE {
                return Err(Failed::TooLarge);
            }
            let old = rope.to_string();
            let new = format::format(*kind, &old.replace("\r\n", "\n"), indent).map_err(Failed::Message)?;
            if job.cancelled() {
                return Err(Failed::Cancelled);
            }
            let to = follow.iter().map(|&f| same_ink(&old, f, &new)).collect::<Vec<_>>();
            Ok(with_breaks(&new, line_break, to))
        }
    }
}

/// The place in `new` after as many visible characters as `at` has before it in `old`.
/// Formatters move spaces, so that is the same token.
fn same_ink(old: &str, at: usize, new: &str) -> usize {
    let n = old[..at.min(old.len())].chars().filter(|c| !c.is_whitespace()).count();
    new.char_indices().filter(|(_, c)| !c.is_whitespace()).nth(n).map_or(new.len(), |(i, _)| i)
}

fn with_breaks(t: &str, line_break: &str, places: Vec<usize>) -> (TextRope, Vec<usize>) {
    if line_break == "\n" {
        return (TextRope::from_str(t), places);
    }
    let places = places.into_iter().map(|p| p + t[..p].matches('\n').count() * (line_break.len() - 1)).collect();
    (TextRope::from_str(&t.replace('\n', line_break)), places)
}

fn stream<'a>(
    chunks: impl Iterator<Item = &'a [u8]>,
    style: &json::Style,
    line_break: &str,
    follow: &[usize],
    job: &Job,
) -> Result<(TextRope, Vec<usize>), Failed> {
    let mut f = json::Formatter::new(style.clone());
    f.follow(follow);
    let mut out = Builder::default();
    // Bytes of an unfinished character wait for the rest of it.
    let mut raw: Vec<u8> = Vec::new();
    let mut done = 0;
    let failed = |e: json::Error| Failed::At(e.at, e.message);
    let mut breaks: Vec<usize> = Vec::new();
    let mut written = 0;
    let extra = line_break.len() - 1;
    let mut emit = |raw: &mut Vec<u8>, all: bool| {
        let n = match std::str::from_utf8(raw) {
            Ok(_) => raw.len(),
            Err(e) if !all => e.valid_up_to(),
            Err(e) => return Err(Failed::Message(e.to_string())),
        };
        let t = std::str::from_utf8(&raw[..n]).unwrap_or_default();
        if extra == 0 {
            out.push(t);
        } else {
            // Line breaks inside the text itself (a comment) may be `\r\n` already.
            for (i, l) in t.split('\n').enumerate() {
                if i > 0 {
                    out.push(line_break);
                }
                out.push(l);
            }
            breaks.extend(memchr::memchr_iter(b'\n', t.as_bytes()).map(|i| written + i));
        }
        written += n;
        raw.drain(..n);
        Ok(())
    };
    for c in chunks {
        f.push(c).map_err(failed)?;
        done += c.len();
        if f.out.len() >= 1 << 18 {
            raw.append(&mut f.take());
            emit(&mut raw, false)?;
            job.set_done(done);
            if job.cancelled() {
                return Err(Failed::Cancelled);
            }
        }
    }
    f.finish().map_err(failed)?;
    raw.append(&mut f.take());
    emit(&mut raw, true)?;
    let places = f.followed().into_iter().map(|p| p + breaks.partition_point(|b| *b < p) * extra).collect();
    Ok((out.finish(), places))
}

/// Whether a JSON text looks like the output of a program: a long first line with several
/// members. Asked about the first piece of a file or a pasted text.
pub fn one_line_json(head: &str) -> bool {
    let line = head.lines().next().unwrap_or("");
    line.len() > 200 && line.trim_start().starts_with(['{', '[']) && line.matches([',', ':']).count() > 5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_with_places_and_line_breaks() {
        let t = "{\"a\":[1,2],\"кл\":\"漢\"}";
        let rope = TextRope::from_str(t);
        let what = What::Json(json::Style::Pretty("  ".into()));
        for lb in ["\n", "\r\n"] {
            let at = [0, t.find("2").unwrap(), t.find("漢").unwrap()];
            let (r, to) = run(&rope, &what, lb, &at, &Job::default()).unwrap();
            let s = r.to_string();
            assert_eq!(s, "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"кл\": \"漢\"\n}\n".replace('\n', lb));
            assert!(s[to[1]..].starts_with("2") && s[to[2]..].starts_with("漢"));
            // Again from the output: nothing changes, `\r\n` included.
            assert_eq!(run(&r, &what, lb, &[], &Job::default()).unwrap().0, r);
        }
        assert_eq!(run(&TextRope::from_str("[1,\n x y]"), &what, "\n", &[], &Job::default()).unwrap_err(), Failed::At(7, "expected ',' between items".into()));
    }

    #[test]
    fn big_and_cancelled() {
        let t = format!("[{}1]", "{\"ї\":\"漢🎉\",\"n\":[1,2,3]},".repeat(60_000));
        let what = What::Json(json::Style::Pretty("\t".into()));
        let (r, _) = run(&TextRope::from_str(&t), &what, "\n", &[], &Job::default()).unwrap();
        let (m, _) = run(&r, &What::Json(json::Style::Minify), "\n", &[], &Job::default()).unwrap();
        assert!(m == t.as_str());
        let job = Job::default();
        job.cancel();
        assert_eq!(run(&TextRope::from_str(&t), &what, "\n", &[], &job).unwrap_err(), Failed::Cancelled);
    }

    #[test]
    fn others_keep_the_caret() {
        let t = "a:   1\r\nb:\r\n      c: 2\r\n";
        let (r, to) = run(&TextRope::from_str(t), &What::Other(Kind::Yaml, "  ".into()), "\r\n", &[t.find("c:").unwrap()], &Job::default()).unwrap();
        assert_eq!(r.to_string(), "a: 1\r\nb:\r\n  c: 2\r\n");
        assert!(r.to_string()[to[0]..].starts_with("c: 2"));
        assert!(one_line_json(&format!("{{{}", "\"a\":1,".repeat(50))) && !one_line_json("{\n\"a\":1}"));
    }
}
