//! What a value stands for: a date, a token, a picture, a color. Each answer is made from the
//! text alone; nothing is fetched or verified.

use std::fmt::Write as _;

const NOT_BASE64: &str = "Not valid Base64";

/// Standard or URL-safe Base64, padding optional, white space ignored.
pub fn base64(s: &str) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3 + 3);
    let (mut bits, mut n, mut pad) = (0u32, 0usize, 0usize);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => {
                pad += 1;
                continue;
            }
            _ => return Err(NOT_BASE64),
        };
        if pad > 0 {
            return Err(NOT_BASE64);
        }
        bits = bits << 6 | v as u32;
        n += 1;
        if n.is_multiple_of(4) {
            out.extend_from_slice(&bits.to_be_bytes()[1..]);
            bits = 0;
        }
    }
    if n % 4 == 1 || pad > 2 || (pad > 0 && !(n + pad).is_multiple_of(4)) {
        return Err(NOT_BASE64);
    }
    match n % 4 {
        2 => out.push((bits >> 4) as u8),
        3 => out.extend_from_slice(&[(bits >> 10) as u8, (bits >> 2) as u8]),
        _ => {}
    }
    Ok(out)
}

// --- Time ----------------------------------------------------------------------------------

/// The date of a day counted from 1970 (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = y - i64::from(m <= 2);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let yoe = y.rem_euclid(400);
    y.div_euclid(400) * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// `2025-12-23 12:00:00 UTC`, with the part of a second that is there. For the years 1 to 9999.
pub fn date(nanos: i128) -> Option<String> {
    let secs = i64::try_from(nanos.div_euclid(1_000_000_000)).ok()?;
    let part = nanos.rem_euclid(1_000_000_000);
    let (day, s) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    if !(-719_162..=2_932_896).contains(&day) {
        return None;
    }
    let (y, m, d) = civil(day);
    let mut out = format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
    if part > 0 {
        let _ = write!(out, ".{}", format!("{part:09}").trim_end_matches('0'));
    }
    Some(out + " UTC")
}

/// A Unix time in seconds, milli-, micro- or nanoseconds, told apart by its size, as
/// nanoseconds. Seconds may have a part after a point.
pub fn unix_time(s: &str) -> Option<i128> {
    let s = s.trim();
    let (whole, part) = s.split_once('.').unwrap_or((s, ""));
    let digits = whole.strip_prefix('-').unwrap_or(whole);
    if digits.is_empty() || digits.len() > 20 || !digits.bytes().chain(part.bytes()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: i128 = digits.parse().ok()?;
    let unit = match digits.len() {
        ..=11 => 1_000_000_000,
        12..=14 => 1_000_000,
        15..=17 => 1000,
        _ => 1,
    };
    let part: i128 = if unit == 1_000_000_000 { format!("{part:0<9}").get(..9)?.parse().ok()? } else { 0 };
    let nanos = n * unit + part;
    Some(if whole.starts_with('-') { -nanos } else { nanos })
}

/// A number that is most likely a time: from 2001 to 2100, or under a key that says so.
pub fn looks_like_time(key: &str, number: &str) -> Option<String> {
    let nanos = unix_time(number)?;
    let digits = number.split('.').next().unwrap_or_default().len();
    let usual = matches!(digits, 10 | 13 | 16 | 19) && (978_307_200..4_102_444_800).contains(&(nanos / 1_000_000_000));
    // An id may have ten digits too: only a name tells.
    let lower = key.to_lowercase();
    let word = |w: &&str| lower == **w || lower.ends_with(&format!("_{w}")) || lower.ends_with(&format!("-{w}")) || lower.starts_with(&format!("{w}_"));
    let named = ["at", "on", "ts", "exp", "iat", "nbf", "since", "until", "created", "updated", "modified", "expires", "last", "start", "end", "begin", "from", "to"].iter().any(word)
        || ["time", "date", "stamp"].iter().any(|w| lower.contains(w))
        || (key.ends_with("At") && key.len() > 2);
    (usual && named).then(|| date(nanos)).flatten()
}

/// `2025-12-23`, `2025-12-23T12:00[:30[.5]][Z|+02:00]` as nanoseconds since 1970; without a
/// zone it is UTC.
pub fn parse_date(s: &str) -> Option<i128> {
    let s = s.trim().trim_end_matches(" UTC").trim_end_matches(" GMT");
    let (date, time) = s.split_at_checked(10)?;
    let two = |s: &str, max: i64| s.parse::<i64>().ok().filter(|n| s.len() == 2 && *n <= max && s.as_bytes()[0].is_ascii_digit());
    let mut p = date.split('-');
    let (y, m, d) = (p.next()?, two(p.next()?, 12)?, two(p.next()?, 31)?);
    let y: i64 = y.parse().ok().filter(|n| y.len() == 4 && *n > 0)?;
    let day = days(y, m, d);
    if p.next().is_some() || m == 0 || civil(day) != (y, m, d) {
        return None;
    }
    let mut nanos = day as i128 * 86_400_000_000_000;
    if time.is_empty() {
        return Some(nanos);
    }
    let time = time.strip_prefix(['T', 't', ' '])?;
    let zone = time.find(['Z', 'z', '+', '-']).unwrap_or(time.len());
    let (clock, zone) = time.split_at(zone);
    let (clock, part) = clock.trim().split_once(['.', ',']).unwrap_or((clock.trim(), ""));
    let mut c = clock.split(':');
    let (h, min, sec) = (two(c.next()?, 24)?, two(c.next()?, 59)?, c.next().map_or(Some(0), |s| two(s, 60))?);
    if c.next().is_some() || !part.bytes().all(|b| b.is_ascii_digit()) || part.len() > 9 {
        return None;
    }
    nanos += (h * 3600 + min * 60 + sec) as i128 * 1_000_000_000 + format!("{part:0<9}").parse::<i128>().ok()?;
    let offset = match zone.as_bytes().first() {
        None | Some(b'Z' | b'z') if zone.len() < 2 => 0,
        Some(sign @ (b'+' | b'-')) => {
            let digits: String = zone[1..].chars().filter(|c| *c != ':').collect();
            let (h, m) = (two(digits.get(..2)?, 23)?, digits.get(2..).filter(|m| !m.is_empty()).map_or(Some(0), |m| two(m, 59))?);
            (h * 60 + m) * if *sign == b'+' { 60 } else { -60 }
        }
        _ => return None,
    };
    Some(nanos - offset as i128 * 1_000_000_000)
}

// --- Tokens ----------------------------------------------------------------------------------

/// The readable parts of a JWT. The signature is not checked: that needs the key.
#[derive(Clone, Debug, PartialEq)]
pub struct Jwt {
    pub header: serde_json::Value,
    pub payload: serde_json::Value,
    /// `exp`, as seconds since 1970.
    pub expires: Option<i64>,
}

pub fn jwt(s: &str) -> Result<Jwt, &'static str> {
    let s = s.trim().trim_start_matches("Bearer ").trim_matches(['"', '\'']);
    let mut parts = s.split('.');
    let (Some(h), Some(p), Some(_), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err("Not a JWT: it has three parts with dots between them");
    };
    let part = |s: &str| base64(s).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).filter(|v| v.is_object());
    let header = part(h).ok_or("Not a JWT: the first part is not JSON in Base64")?;
    let payload = part(p).ok_or("The second part of the JWT is not JSON in Base64 (it may be encrypted)")?;
    let expires = payload.get("exp").and_then(|e| e.as_i64().or_else(|| e.as_f64().map(|f| f as i64)));
    Ok(Jwt { header, payload, expires })
}

impl Jwt {
    /// The parts as JSON, the times in words beside them.
    pub fn text(&self) -> String {
        let show = |v: &serde_json::Value| serde_json::to_string_pretty(v).unwrap_or_default();
        format!("{{\n\"header\": {},\n\"payload\": {}\n}}", show(&self.header), show(&self.payload))
    }

    /// `iat`, `nbf` and `exp` as dates.
    pub fn times(&self) -> Vec<(&'static str, String)> {
        let of = |k: &'static str| Some((k, date(self.payload.get(k)?.as_f64()? as i128 * 1_000_000_000)?));
        ["iat", "nbf", "exp"].into_iter().filter_map(of).collect()
    }
}

// --- Bytes ------------------------------------------------------------------------------------

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// `48656c6c6f`, `48 65 6c`, `0x48, 0x65`, `\x48\x65`, `48:65`.
pub fn from_hex(s: &str) -> Result<Vec<u8>, &'static str> {
    let bad = "Not hex: pairs of the digits 0-9 and a-f";
    let plain = s.replace("0x", " ").replace("0X", " ").replace("\\x", " ");
    let mut out = Vec::with_capacity(plain.len() / 2);
    for group in plain.split([' ', ',', ':', '-', '\n', '\r', '\t']).filter(|g| !g.is_empty()) {
        if !group.len().is_multiple_of(2) || !group.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad);
        }
        out.extend((0..group.len()).step_by(2).filter_map(|i| u8::from_str_radix(&group[i..i + 2], 16).ok()));
    }
    if out.is_empty() {
        return Err(bad);
    }
    Ok(out)
}

// --- UUID --------------------------------------------------------------------------------------

/// What a UUID says about itself, one fact a line.
pub fn uuid(s: &str) -> Result<Vec<(&'static str, String)>, &'static str> {
    let bad = "Not a UUID";
    let t = s.trim().trim_matches(['"', '\'']).trim_start_matches("urn:uuid:").trim_matches(['{', '}']);
    let digits: String = t.chars().filter(|c| *c != '-').collect();
    if digits.len() != 32 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) || !matches!(t.len(), 32 | 36) {
        return Err(bad);
    }
    let n = u128::from_str_radix(&digits, 16).map_err(|_| bad)?;
    let h = format!("{n:032x}");
    let mut out = vec![("UUID", format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))];
    if n == 0 || n == u128::MAX {
        out.push(("Kind", if n == 0 { "nil: all zeros" } else { "max: all ones" }.into()));
        return Ok(out);
    }
    let version = (n >> 76 & 0xF) as u8;
    let variant = match (n >> 60 & 0xF) as u8 {
        0..=7 => "NCS",
        8..=0xB => "RFC 9562",
        0xC | 0xD => "Microsoft",
        _ => "reserved",
    };
    let kind = match version {
        1 => "1: time and network card",
        2 => "2: DCE security",
        3 => "3: MD5 of a name",
        4 => "4: random",
        5 => "5: SHA-1 of a name",
        6 => "6: time, sortable",
        7 => "7: Unix time, sortable",
        8 => "8: made by the application",
        _ => "unknown",
    };
    out.push(("Version", kind.into()));
    out.push(("Variant", variant.into()));
    // 100 ns steps since 15 October 1582.
    let gregorian = |t: u128| (t as i128 - 0x01B2_1DD2_1381_4000) * 100;
    let (top, mid, low) = (n >> 96, n >> 80 & 0xFFFF, n >> 64 & 0xFFF);
    let time = match version {
        1 => Some(gregorian(low << 48 | mid << 32 | top)),
        6 => Some(gregorian(top << 28 | mid << 12 | low)),
        7 => Some((n >> 80) as i128 * 1_000_000),
        _ => None,
    };
    if let Some(t) = time.and_then(date) {
        out.push(("Time", t));
    }
    if matches!(version, 1 | 6) {
        let node = &h[20..];
        out.push(("Node", (0..12).step_by(2).map(|i| &node[i..i + 2]).collect::<Vec<_>>().join(":")));
    }
    Ok(out)
}

// --- HTML ---------------------------------------------------------------------------------------

const ENTITIES: &[(&str, char)] = &[
    ("amp", '&'), ("lt", '<'), ("gt", '>'), ("quot", '"'), ("apos", '\''), ("nbsp", '\u{a0}'), ("copy", '©'), ("reg", '®'), ("trade", '™'),
    ("hellip", '…'), ("mdash", '—'), ("ndash", '–'), ("lsquo", '‘'), ("rsquo", '’'), ("sbquo", '‚'), ("ldquo", '“'), ("rdquo", '”'), ("bdquo", '„'),
    ("laquo", '«'), ("raquo", '»'), ("lsaquo", '‹'), ("rsaquo", '›'), ("bull", '•'), ("middot", '·'), ("sect", '§'), ("para", '¶'), ("deg", '°'),
    ("plusmn", '±'), ("times", '×'), ("divide", '÷'), ("minus", '−'), ("frac12", '½'), ("frac14", '¼'), ("frac34", '¾'), ("sup1", '¹'), ("sup2", '²'),
    ("sup3", '³'), ("micro", 'µ'), ("euro", '€'), ("pound", '£'), ("yen", '¥'), ("cent", '¢'), ("curren", '¤'), ("iexcl", '¡'), ("iquest", '¿'),
    ("ordf", 'ª'), ("ordm", 'º'), ("not", '¬'), ("shy", '\u{ad}'), ("macr", '¯'), ("acute", '´'), ("cedil", '¸'), ("uml", '¨'), ("brvbar", '¦'),
    ("larr", '←'), ("uarr", '↑'), ("rarr", '→'), ("darr", '↓'), ("harr", '↔'), ("rArr", '⇒'), ("hArr", '⇔'), ("ne", '≠'), ("le", '≤'), ("ge", '≥'),
    ("asymp", '≈'), ("equiv", '≡'), ("infin", '∞'), ("sum", '∑'), ("prod", '∏'), ("radic", '√'), ("part", '∂'), ("int", '∫'), ("prime", '′'), ("Prime", '″'),
    ("permil", '‰'), ("dagger", '†'), ("Dagger", '‡'), ("loz", '◊'), ("check", '✓'), ("ensp", '\u{2002}'), ("emsp", '\u{2003}'), ("thinsp", '\u{2009}'),
    ("zwnj", '\u{200c}'), ("zwj", '\u{200d}'), ("Agrave", 'À'), ("Aacute", 'Á'), ("Acirc", 'Â'), ("Atilde", 'Ã'), ("Auml", 'Ä'), ("Aring", 'Å'), ("AElig", 'Æ'),
    ("Ccedil", 'Ç'), ("Egrave", 'È'), ("Eacute", 'É'), ("Ecirc", 'Ê'), ("Euml", 'Ë'), ("Igrave", 'Ì'), ("Iacute", 'Í'), ("Icirc", 'Î'), ("Iuml", 'Ï'),
    ("ETH", 'Ð'), ("Ntilde", 'Ñ'), ("Ograve", 'Ò'), ("Oacute", 'Ó'), ("Ocirc", 'Ô'), ("Otilde", 'Õ'), ("Ouml", 'Ö'), ("Oslash", 'Ø'), ("Ugrave", 'Ù'),
    ("Uacute", 'Ú'), ("Ucirc", 'Û'), ("Uuml", 'Ü'), ("Yacute", 'Ý'), ("THORN", 'Þ'), ("szlig", 'ß'), ("agrave", 'à'), ("aacute", 'á'), ("acirc", 'â'),
    ("atilde", 'ã'), ("auml", 'ä'), ("aring", 'å'), ("aelig", 'æ'), ("ccedil", 'ç'), ("egrave", 'è'), ("eacute", 'é'), ("ecirc", 'ê'), ("euml", 'ë'),
    ("igrave", 'ì'), ("iacute", 'í'), ("icirc", 'î'), ("iuml", 'ï'), ("eth", 'ð'), ("ntilde", 'ñ'), ("ograve", 'ò'), ("oacute", 'ó'), ("ocirc", 'ô'),
    ("otilde", 'õ'), ("ouml", 'ö'), ("oslash", 'ø'), ("ugrave", 'ù'), ("uacute", 'ú'), ("ucirc", 'û'), ("uuml", 'ü'), ("yacute", 'ý'), ("thorn", 'þ'),
    ("yuml", 'ÿ'), ("OElig", 'Œ'), ("oelig", 'œ'), ("Scaron", 'Š'), ("scaron", 'š'),
];

/// `&amp;`, `&eacute;`, `&#233;`, `&#xe9;` as characters; what is no entity stays.
pub fn html_decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let near = &rest[..rest.floor_char_boundary(12)];
        let found = near.find(';').and_then(|e| {
            let name = &near[..e];
            let c = match name.strip_prefix('#') {
                Some(n) => {
                    let code = n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok());
                    code.filter(|c| *c != 0).and_then(char::from_u32)
                }
                None => ENTITIES.iter().find(|x| x.0 == name).map(|x| x.1),
            };
            Some((c?, e + 1))
        });
        match found {
            Some((c, n)) => {
                out.push(c);
                rest = &rest[n..];
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

/// The characters that mean something in HTML.
pub fn html_encode(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

// --- What a text is ------------------------------------------------------------------------------

/// A color written as `#rgb`, `#rrggbb` or `#rrggbbaa`: 0xRRGGBBAA.
pub fn color(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#').filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let n = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        3 => Some((((n >> 8) & 0xF) * 0x1100_0000) | (((n >> 4) & 0xF) * 0x11_0000) | ((n & 0xF) * 0x1100) | 0xFF),
        6 => Some(n << 8 | 0xFF),
        8 => Some(n),
        _ => None,
    }
}

pub fn is_link(s: &str) -> bool {
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"));
    rest.is_some_and(|r| r.contains(['.', ':']) || r.starts_with("localhost")) && !s.contains(|c: char| c.is_whitespace() || c.is_control())
}

/// The kinds of pictures told by their first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    Png,
    Jpeg,
    Gif,
    WebP,
    Bmp,
    Svg,
}

/// Whether a text is a picture in Base64, by its beginning: the first characters are enough.
pub fn is_picture(head: &str) -> Option<Picture> {
    if let Some(d) = head.strip_prefix("data:image/") {
        let (kind, _) = d.split_once([';', ','])?;
        return match kind {
            "png" => Some(Picture::Png),
            "jpeg" | "jpg" => Some(Picture::Jpeg),
            "gif" => Some(Picture::Gif),
            "webp" => Some(Picture::WebP),
            "bmp" => Some(Picture::Bmp),
            "svg+xml" => Some(Picture::Svg),
            _ => None,
        };
    }
    // Short texts may begin so by chance.
    let kinds = [("iVBORw0KGgo", Picture::Png), ("/9j/", Picture::Jpeg), ("R0lGOD", Picture::Gif), ("UklGR", Picture::WebP)];
    kinds.into_iter().find(|k| head.len() >= 64 && head.starts_with(k.0)).map(|k| k.1)
}

/// The bytes of a picture in Base64, with or without `data:image/…;base64,` before it.
pub fn picture(s: &str) -> Option<(Picture, Vec<u8>)> {
    let kind = is_picture(&s[..s.floor_char_boundary(128)])?;
    let data = match s.strip_prefix("data:") {
        Some(d) => d.split_once(',').filter(|(head, _)| head.ends_with(";base64"))?.1,
        None => s,
    };
    Some((kind, base64(data).ok()?))
}
