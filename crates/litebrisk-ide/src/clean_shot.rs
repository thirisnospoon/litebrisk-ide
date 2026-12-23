//! What a screenshot must not show: the names, paths, e-mails and secrets among the texts
//! painted in a window (`Window::picture` lists them), where they are, and the picture with
//! them painted over. A solid color, not a blur: a blurred text can be read back.

use gpui::{Bounds, PaintedText, Pixels};
use std::ops::Range;

/// The color of a cover: it stands out in dark and light themes.
pub const COVER: [u8; 3] = [118, 124, 136];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    Name,
    Path,
    Email,
    Secret,
    /// Drawn by the user.
    Own,
}

/// A covered area, in the window's pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cover {
    pub area: Bounds<Pixels>,
    pub what: What,
    pub on: bool,
}

/// The names to look for, as the letters they are compared by.
#[derive(Default)]
pub struct Names(Vec<Vec<char>>);

/// Accounts that tell nothing about who uses them.
const ANYONE: [&str; 14] = ["admin", "administrator", "user", "root", "home", "test", "dev", "developer", "default", "guest", "localhost", "ubuntu", "main", "github"];

fn folded(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

impl Names {
    /// `people` are looked for as a whole and word by word, `others` as a whole.
    pub fn new(people: impl IntoIterator<Item = String>, others: impl IntoIterator<Item = String>) -> Names {
        let mut all: Vec<String> = others.into_iter().collect();
        for p in people {
            all.extend(p.split_whitespace().map(str::to_string));
            all.push(p);
        }
        let mut all: Vec<Vec<char>> = all.iter().map(|n| n.trim().chars().map(folded).collect::<Vec<_>>()).filter(|n| n.len() >= 3).collect();
        all.retain(|n| !ANYONE.contains(&n.iter().collect::<String>().as_str()));
        // The longest first: "Ada Lovelace" before "Ada".
        all.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        all.dedup();
        Names(all)
    }
}

/// The parts of one painted text to cover, by bytes.
fn parts(text: &str, names: &Names, env: bool, pem: bool) -> Vec<(Range<usize>, What)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let byte = |i: usize| chars.get(i).map_or(text.len(), |c| c.0);
    let at = |i: usize| chars.get(i).map(|c| c.1);
    let mut out: Vec<(Range<usize>, What)> =
        crate::editor::secrets::scan_part(text, env, pem).into_iter().map(|r| (byte(r.start)..byte(r.end), What::Secret)).collect();
    // A row of a key whose first line is not in view.
    let row = text.trim();
    if row.len() >= 40 && row.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b)) && row.bytes().any(|b| b.is_ascii_digit()) && row.bytes().any(|b| b.is_ascii_uppercase()) {
        out.push((0..text.len(), What::Secret));
    }
    for (i, (_, c)) in chars.iter().enumerate() {
        if *c == '@' {
            let local = |c: char| c.is_alphanumeric() || "._%+-".contains(c);
            let from = (0..i).rev().take_while(|j| at(*j).is_some_and(local)).last();
            let to = (i + 1..chars.len()).take_while(|j| at(*j).is_some_and(|c| c.is_alphanumeric() || ".-".contains(c))).last();
            if let (Some(from), Some(to)) = (from, to) {
                // A shortened address ends with the dots.
                if text[byte(i)..byte(to + 1)].trim_end_matches('.').contains('.') || at(to + 1) == Some('…') {
                    out.push((byte(from)..byte(to + 1), What::Email));
                }
            }
        }
    }
    let mut i = 0;
    while i < chars.len() {
        match path_end(&chars, i) {
            Some(end) => {
                out.push((byte(i)..byte(end), What::Path));
                i = end;
            }
            None => i += 1,
        }
    }
    let word = |i: usize| at(i).is_some_and(char::is_alphanumeric);
    let mut i = 0;
    while i < chars.len() {
        if !word(i) || (i > 0 && word(i - 1)) {
            i += 1;
            continue;
        }
        let end = names.0.iter().find_map(|n| {
            let same = n.iter().enumerate().take_while(|(k, c)| at(i + k).map(folded) == Some(**c)).count();
            // The rest of it was cut off to fit.
            let cut = same >= 3 && at(i + same) == Some('…');
            ((same == n.len() && !word(i + same)) || cut).then_some(i + same)
        });
        match end {
            Some(end) => {
                out.push((byte(i)..byte(end), What::Name));
                i = end;
            }
            None => i += 1,
        }
    }
    out
}

/// Folders of a Unix system where a path tells something about its user.
const PLACES: [&str; 11] = ["home", "Users", "root", "mnt", "media", "srv", "opt", "var", "tmp", "run", "data"];

/// The end of the absolute path that starts at `i`, if one does.
fn path_end(c: &[(usize, char)], i: usize) -> Option<usize> {
    let at = |i: usize| c.get(i).map(|c| c.1);
    let slash = |i: usize| matches!(at(i), Some('/' | '\\'));
    if i > 0 && at(i - 1).is_some_and(|b| b.is_alphanumeric() || "/\\._-~".contains(b)) {
        // `file:///home/...`, and nothing else in the middle of a word.
        let url = i >= 7 && c[i - 7..i].iter().map(|c| c.1).eq("file://".chars());
        if !url {
            return None;
        }
    }
    let start = match at(i)? {
        d if d.is_ascii_alphabetic() && at(i + 1) == Some(':') && slash(i + 2) => i + 3,
        '~' if slash(i + 1) => i + 2,
        '\\' if at(i + 1) == Some('\\') && at(i + 2).is_some_and(char::is_alphanumeric) => i + 2,
        '/' => {
            let first: String = c[i + 1..].iter().map(|c| c.1).take(8).take_while(|c| c.is_alphanumeric()).collect();
            // A drive in the way of Git Bash, `/c/Users`.
            let drive = first.len() == 1 && first.is_ascii();
            if !(PLACES.contains(&first.as_str()) || drive) || !slash(i + 1 + first.chars().count()) {
                return None;
            }
            i + 1
        }
        _ => return None,
    };
    let stop = |c: char| c.is_control() || "\"'`<>|*?;,…".contains(c);
    let mut end = start;
    // The dots in the middle of a shortened path are one more folder.
    while let Some(ch) = at(end).filter(|c| !stop(*c) || (*c == '…' && slash(end + 1))) {
        if ch.is_whitespace() {
            // A space is in the path when another folder comes after it; a text that is
            // nothing but a path is one to its end.
            let next = (end + 1..c.len()).take_while(|j| at(*j).is_some_and(|c| !stop(c) && !":&=~".contains(c))).find(|j| slash(*j));
            if next.map_or(i > 0, |n| at(n - 1).is_some_and(char::is_whitespace)) {
                break;
            }
        }
        end += 1;
    }
    // So do those at its end.
    Some(if at(end) == Some('…') { end + 1 } else { end })
}

/// Where the bytes `range` of a painted text are, one area for each of its rows.
fn areas(t: &PaintedText, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
    let mut rows: Vec<Bounds<Pixels>> = Vec::new();
    for (i, (from, area)) in t.glyphs.iter().enumerate() {
        let to = t.glyphs.get(i + 1).map_or(t.text.len(), |g| g.0).max(from + 1);
        if *from >= range.end || to <= range.start {
            continue;
        }
        match rows.last_mut().filter(|r| r.origin.y == area.origin.y) {
            Some(r) => *r = r.union(area),
            None => rows.push(*area),
        }
    }
    let shown = |r: Bounds<Pixels>| r.intersect(&t.clip);
    rows.into_iter().map(shown).filter(|r| r.size.width > Pixels::ZERO && r.size.height > Pixels::ZERO).collect()
}

/// The covers for the painted texts. `env` says that lines may be `NAME=value` settings.
pub fn find(texts: &[PaintedText], names: &Names, env: bool) -> Vec<Cover> {
    let mut out: Vec<Cover> = Vec::new();
    let mut add = |t: &PaintedText, r: &Range<usize>, what| {
        for area in areas(t, r) {
            // A smaller part of what is covered already.
            if !out.iter().any(|c| c.area.intersect(&area) == area) {
                out.push(Cover { area, what, on: true });
            }
        }
    };
    let place = |t: &PaintedText| t.glyphs.first().map(|g| g.1.origin);
    // The column of a key that began above, until its last line.
    let mut key: Option<Pixels> = None;
    let mut before: Option<&PaintedText> = None;
    for t in texts {
        let Some(origin) = place(t) else { continue };
        let pem = key == Some(origin.x);
        for (r, what) in parts(&t.text, names, env, pem) {
            add(t, &r, what);
        }
        if t.text.contains("PRIVATE KEY-----") {
            key = t.text.contains("-----BEGIN").then_some(origin.x);
        }
        // A long line goes on in the row below: a secret may be cut by the end of the row.
        if let Some(above) = before {
            let last = above.glyphs.last().map(|g| g.1);
            let below = place(above).is_some_and(|a| a.y < origin.y && above.glyphs.iter().all(|g| g.1.bottom() - origin.y < g.1.size.height * 0.5) && origin.y - a.y < above.glyphs[0].1.size.height * 1.5);
            let full = last.is_some_and(|l| l.right() - above.clip.left() > above.clip.size.width * 0.6);
            if below && full && above.clip == t.clip {
                let (cut, whole) = (above.text.len(), format!("{}{}", above.text, t.text));
                for (r, what) in parts(&whole, &Names::default(), env, false) {
                    if what == What::Secret && r.start < cut && r.end > cut {
                        add(above, &(r.start..cut), what);
                        add(t, &(0..r.end - cut), what);
                    }
                }
            }
        }
        before = Some(t);
    }
    out
}

/// The picture cut to `crop` with the areas painted over; all in the picture's pixels, as
/// x, y, width, height.
pub fn finish(image: &image::RgbImage, crop: Option<[u32; 4]>, covers: &[[u32; 4]]) -> image::RgbImage {
    let (w, h) = image.dimensions();
    let mut out = image.clone();
    for [x, y, cw, ch] in covers {
        for py in *y..y.saturating_add(*ch).min(h) {
            for px in *x..x.saturating_add(*cw).min(w) {
                out.put_pixel(px, py, image::Rgb(COVER));
            }
        }
    }
    match crop {
        Some([x, y, cw, ch]) if x < w && y < h => image::imageops::crop_imm(&out, x, y, cw.min(w - x).max(1), ch.min(h - y).max(1)).to_image(),
        _ => out,
    }
}

/// An area of the window in the picture's pixels, whole ones and a little wider: no edge of a
/// letter looks out.
pub fn in_picture(a: &Bounds<Pixels>, scale: f32, image: (u32, u32)) -> [u32; 4] {
    let edge = |v: Pixels, more: f32| (f32::from(v) * scale + more).max(0.);
    let (x, y) = (edge(a.left(), -2.).floor() as u32, edge(a.top(), 0.).floor() as u32);
    let (r, b) = (edge(a.right(), 2.).ceil() as u32, edge(a.bottom(), 0.).ceil() as u32);
    let (r, b) = (r.min(image.0), b.min(image.1));
    [x.min(r), y.min(b), r.saturating_sub(x), b.saturating_sub(y)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn found(text: &str) -> Vec<(&str, What)> {
        let names = Names::new(["Ada Lovelace".to_string(), "Admin".into(), "Юлія Косач".into()], ["analytical".to_string(), "ab".into()]);
        let mut v: Vec<_> = parts(text, &names, false, false).into_iter().map(|(r, w)| (&text[r], w)).collect();
        v.dedup();
        v
    }

    #[test]
    fn names_are_found_as_words() {
        assert_eq!(found("by Ada Lovelace, ada_x, ADA; Adam"), [("Ada Lovelace", What::Name), ("ada", What::Name), ("ADA", What::Name)]);
        assert_eq!(found("автор: косач Юлія"), [("косач", What::Name), ("Юлія", What::Name)]);
        assert_eq!(found("Ada Love…"), [("Ada Love", What::Name)]);
        assert!(found("Admin ab analyticals").is_empty());
        assert!(found("").is_empty());
    }

    #[test]
    fn emails_and_paths() {
        assert_eq!(found("to: ann.o-n+x@mail.example.com."), [("ann.o-n+x@mail.example.com.", What::Email)]);
        assert!(found("@decorator a @ b x@y user@…").is_empty());
        assert_eq!(found(r"C:\My Files (3)\a b.txt"), [(r"C:\My Files (3)\a b.txt", What::Path)]);
        assert_eq!(found(r"open C:\My Files\b.txt now"), [(r"C:\My Files\b.txt", What::Path)]);
        assert_eq!(found(r#"p = "D:/x/y.py", 1"#), [("D:/x/y.py", What::Path)]);
        assert_eq!(found("cd /home/nn/x && ls ~/y"), [("/home/nn/x", What::Path), ("~/y", What::Path)]);
        assert_eq!(found("file:///home/nn/a.txt"), [("/home/nn/a.txt", What::Path)]);
        assert_eq!(found(r"\\server\share\x"), [(r"\\server\share\x", What::Path)]);
        assert_eq!(found("/c/Users/nn"), [("/c/Users/nn", What::Path)]);
        assert!(found("/api/users/ a/home/b https://x.org/home/ // home/ 1/2").is_empty());
        assert_eq!(found("/home/a and /home/b"), [("/home/a", What::Path), ("/home/b", What::Path)]);
        assert_eq!(found("C:\\Users\\Som…"), [("C:\\Users\\Som…", What::Path)]);
        assert_eq!(found(r"~\…\s\work"), [(r"~\…\s\work", What::Path)]);
    }

    #[test]
    fn secrets_and_rows_of_keys() {
        let key = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7";
        assert_eq!(found(key), [(key, What::Secret)]);
        assert!(found("password = 'kX9vQ2mZ7pL4wR8t'").iter().any(|f| f.1 == What::Secret && f.0.contains("kX9vQ2mZ7pL4wR8t")));
        assert!(found("def a_function_with_a_long_name_that_goes_on_and_on").is_empty());
    }

    /// A text of ten pixels a letter.
    fn painted(text: &str, x: f32, y: f32, clip: f32) -> PaintedText {
        let glyphs = text.char_indices().enumerate().map(|(i, (at, _))| (at, Bounds::new(point(px(x + 10. * i as f32), px(y)), size(px(10.), px(20.))))).collect();
        PaintedText { text: text.to_string().into(), glyphs, clip: Bounds::new(point(px(0.), px(0.)), size(px(clip), px(1000.))) }
    }

    #[test]
    fn covers_lie_on_the_letters() {
        let names = Names::new(["Юлія".to_string()], []);
        let c = find(&[painted("я: Юлія!", 100., 40., 1000.)], &names, false);
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].area, c[0].what), (Bounds::new(point(px(130.), px(40.)), size(px(40.), px(20.))), What::Name));
        // Half of it, and all of it, outside of what is shown.
        assert_eq!(find(&[painted("Юлія", 0., 0., 20.)], &names, false)[0].area.size.width, px(20.));
        assert!(find(&[painted("Юлія", 50., 0., 20.)], &names, false).is_empty());
        assert_eq!(in_picture(&c[0].area, 1.5, (1000, 80)), [193, 60, 64, 20]);
    }

    #[test]
    fn a_secret_cut_by_the_end_of_a_row() {
        let whole = "password = 'kX9vQ2mZ7pL4wR8tB6nJ'";
        let (a, b) = whole.split_at(20);
        let c = find(&[painted(a, 0., 0., 200.), painted(b, 0., 20., 200.)], &Names::default(), false);
        assert!(c.iter().any(|c| c.area.origin.y == px(0.)) && c.iter().any(|c| c.area.origin.y == px(20.)), "{c:?}");
    }

    #[test]
    fn the_picture_is_painted_over_and_cut() {
        let white = image::RgbImage::from_pixel(20, 10, image::Rgb([255; 3]));
        let out = finish(&white, None, &[[2, 3, 4, 2], [18, 8, 50, 50]]);
        let covered = |i: &image::RgbImage| i.pixels().filter(|p| p.0 == COVER).count();
        assert_eq!((out.dimensions(), covered(&out)), ((20, 10), 8 + 4));
        let out = finish(&white, Some([1, 2, 6, 100]), &[[2, 3, 4, 2]]);
        assert_eq!((out.dimensions(), covered(&out)), ((6, 8), 8));
    }
}
