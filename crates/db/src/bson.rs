//! BSON: the values of MongoDB, their bytes, and their text (extended JSON, relaxed; what the
//! mongo shell accepts is read: bare keys, single quotes, `ObjectId("…")`, `/re/i`).

use serde_json::json;

pub type Doc = Vec<(String, Value)>;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Double(f64),
    String(String),
    Doc(Doc),
    Array(Vec<Value>),
    Binary(u8, Vec<u8>),
    ObjectId([u8; 12]),
    Bool(bool),
    /// Milliseconds since 1970.
    Date(i64),
    Null,
    Regex(String, String),
    Code(String),
    Int32(i32),
    Int64(i64),
    Timestamp(u64),
    Decimal(u128),
    MinKey,
    MaxKey,
}

/// How deep documents may nest: MongoDB allows 100.
const MAX_DEPTH: usize = 120;

pub fn get<'a>(d: &'a Doc, key: &str) -> Option<&'a Value> {
    d.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::String(s.to_string())
    }
}

impl Value {
    pub fn str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn doc(&self) -> Option<&Doc> {
        match self {
            Value::Doc(d) => Some(d),
            _ => None,
        }
    }

    /// Any number, or a bool as the server writes `ok`.
    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Double(f) => Some(*f),
            Value::Int32(i) => Some(f64::from(*i)),
            Value::Int64(i) => Some(*i as f64),
            Value::Bool(b) => Some(f64::from(u8::from(*b))),
            _ => None,
        }
    }

    pub fn int(&self) -> Option<i64> {
        match self {
            Value::Int32(i) => Some(i64::from(*i)),
            Value::Int64(i) => Some(*i),
            Value::Double(f) if f.fract() == 0.0 => Some(*f as i64),
            _ => None,
        }
    }

    pub fn json(&self) -> serde_json::Value {
        match self {
            Value::Double(f) if f.is_finite() => json!(f),
            Value::Double(f) => json!({ "$numberDouble": if f.is_nan() { "NaN" } else if *f > 0.0 { "Infinity" } else { "-Infinity" } }),
            Value::String(s) => json!(s),
            Value::Doc(d) => serde_json::Value::Object(d.iter().map(|(k, v)| (k.clone(), v.json())).collect()),
            Value::Array(a) => a.iter().map(Value::json).collect(),
            Value::Binary(4, b) if b.len() == 16 => json!({ "$uuid": uuid(b) }),
            Value::Binary(t, b) => json!({ "$binary": { "base64": crate::mongo::base64(b), "subType": format!("{t:02x}") } }),
            Value::ObjectId(o) => json!({ "$oid": hex(o) }),
            Value::Bool(b) => json!(b),
            Value::Date(ms) => json!({ "$date": date_text(*ms).map_or_else(|| json!({ "$numberLong": ms.to_string() }), |s| json!(s)) }),
            Value::Null => serde_json::Value::Null,
            Value::Regex(p, o) => json!({ "$regularExpression": { "pattern": p, "options": o } }),
            Value::Code(c) => json!({ "$code": c }),
            Value::Int32(i) => json!(i),
            Value::Int64(i) => json!(i),
            Value::Timestamp(t) => json!({ "$timestamp": { "t": t >> 32, "i": t & 0xffff_ffff } }),
            Value::Decimal(d) => json!({ "$numberDecimal": decimal_text(*d) }),
            Value::MinKey => json!({ "$minKey": 1 }),
            Value::MaxKey => json!({ "$maxKey": 1 }),
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len().is_multiple_of(2) && s.is_ascii()).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect())?
}

fn uuid(b: &[u8]) -> String {
    let h = hex(b);
    [&h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]].join("-")
}

/// `2024-05-01T10:20:30.123Z`; None outside the years 1..=9999.
fn date_text(ms: i64) -> Option<String> {
    let (days, rest) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (y, m, d) = civil(days);
    let time = format!("{:02}:{:02}:{:02}", rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60);
    let millis = if rest % 1000 > 0 { format!(".{:03}", rest % 1000) } else { String::new() };
    (1..=9999).contains(&y).then(|| format!("{y:04}-{m:02}-{d:02}T{time}{millis}Z"))
}

/// The date of a day counted from 1970 (Howard Hinnant's algorithm).
pub(crate) fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The day, counted from 1970, of a date.
pub(crate) fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// `2024-05-01`, `2024-05-01T10:20[:30[.123]][Z|+02:00]`: milliseconds since 1970.
fn date_ms(s: &str) -> Option<i64> {
    let (date, time) = s.split_once(['T', ' ']).unwrap_or((s, ""));
    let mut p = date.splitn(3, '-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let (time, zone) = match time.find(['Z', '+', '-']) {
        Some(i) => time.split_at(i),
        None => (time, "Z"),
    };
    let shift = match zone.strip_prefix(['+', '-']) {
        Some(z) => {
            let (h, m) = z.split_once(':').or_else(|| z.split_at_checked(2))?;
            (h.parse::<i64>().ok()? * 60 + m.parse::<i64>().unwrap_or(0)) * if zone.starts_with('-') { -1 } else { 1 }
        }
        None => 0,
    };
    let mut ms = 0.0;
    if !time.is_empty() {
        for (part, unit) in time.split(':').zip([3_600_000.0, 60_000.0, 1000.0]) {
            ms += part.parse::<f64>().ok()? * unit;
        }
    }
    Some(days(y, m, d) * 86_400_000 + (ms as i64) - shift * 60_000)
}

const EXPONENT_BIAS: i32 = 6176;

/// Decimal128 (binary integer significand), as the specification writes it.
fn decimal_text(bits: u128) -> String {
    let high = (bits >> 64) as u64;
    let sign = if high >> 63 == 1 { "-" } else { "" };
    let combination = (high >> 58) & 0x1f;
    if combination == 0x1f {
        return "NaN".into();
    }
    if combination == 0x1e {
        return format!("{sign}Infinity");
    }
    // A significand past 34 digits is not canonical and counts as 0.
    let (exponent, digits) = if combination >> 3 == 3 {
        (((high >> 47) & 0x3fff) as i32, 0)
    } else {
        (((high >> 49) & 0x3fff) as i32, bits & ((1 << 113) - 1))
    };
    let exponent = exponent - EXPONENT_BIAS;
    let digits = digits.to_string();
    let scientific = exponent + digits.len() as i32 - 1;
    if exponent > 0 || scientific < -6 {
        let (first, rest) = digits.split_at(1);
        let rest = if rest.is_empty() { String::new() } else { format!(".{rest}") };
        return format!("{sign}{first}{rest}E{scientific:+}");
    }
    let places = (-exponent) as usize;
    if places == 0 {
        return format!("{sign}{digits}");
    }
    let digits = format!("{digits:0>w$}", w = places + 1);
    let (whole, part) = digits.split_at(digits.len() - places);
    format!("{sign}{whole}.{part}")
}

fn decimal_bits(s: &str) -> Option<u128> {
    let (negative, body) = s.strip_prefix('-').map_or((false, s.strip_prefix('+').unwrap_or(s)), |b| (true, b));
    let sign = u128::from(negative) << 127;
    match body.to_ascii_lowercase().as_str() {
        "nan" => return Some(0x1f << 122),
        "infinity" | "inf" => return Some(sign | 0x1e << 122),
        _ => {}
    }
    let (number, exponent) = body.split_once(['e', 'E']).map_or(Some((body, 0)), |(n, e)| Some((n, e.parse::<i32>().ok()?)))?;
    let (whole, part) = number.split_once('.').unwrap_or((number, ""));
    let digits = format!("{whole}{part}");
    let digits = digits.trim_start_matches('0');
    if whole.len() + part.len() == 0 || digits.len() > 34 {
        return None;
    }
    let digits: u128 = if digits.is_empty() { 0 } else { digits.parse().ok()? };
    let exponent = exponent - part.len() as i32 + EXPONENT_BIAS;
    (0..=12287).contains(&exponent).then_some(sign | (exponent as u128) << 113 | digits)
}

// ---- bytes ----

pub fn encode(d: &Doc) -> Vec<u8> {
    let mut out = Vec::new();
    write_doc(d.iter().map(|(k, v)| (k.as_str(), v)), &mut out);
    out
}

fn write_doc<'a>(items: impl Iterator<Item = (&'a str, &'a Value)>, out: &mut Vec<u8>) {
    let start = out.len();
    out.extend([0; 4]);
    for (k, v) in items {
        let at = out.len();
        out.push(0);
        write_cstring(k, out);
        out[at] = write_value(v, out);
    }
    out.push(0);
    let len = (out.len() - start) as i32;
    out[start..start + 4].copy_from_slice(&len.to_le_bytes());
}

/// A NUL would end the text early, so what is after one is dropped, as the server does.
fn write_cstring(s: &str, out: &mut Vec<u8>) {
    out.extend(s.bytes().take_while(|&b| b != 0));
    out.push(0);
}

fn write_string(s: &str, out: &mut Vec<u8>) {
    out.extend((s.len() as i32 + 1).to_le_bytes());
    out.extend(s.as_bytes());
    out.push(0);
}

/// Writes the value and returns its type byte.
fn write_value(v: &Value, out: &mut Vec<u8>) -> u8 {
    match v {
        Value::Double(f) => out.extend(f.to_le_bytes()),
        Value::String(s) => write_string(s, out),
        Value::Doc(d) => write_doc(d.iter().map(|(k, v)| (k.as_str(), v)), out),
        Value::Array(a) => {
            let names: Vec<String> = (0..a.len()).map(|i| i.to_string()).collect();
            write_doc(names.iter().map(String::as_str).zip(a), out);
        }
        Value::Binary(t, b) => {
            out.extend((b.len() as i32).to_le_bytes());
            out.push(*t);
            out.extend(b);
        }
        Value::ObjectId(o) => out.extend(o),
        Value::Bool(b) => out.push(u8::from(*b)),
        Value::Date(i) | Value::Int64(i) => out.extend(i.to_le_bytes()),
        Value::Regex(p, o) => {
            write_cstring(p, out);
            write_cstring(o, out);
        }
        Value::Code(c) => write_string(c, out),
        Value::Int32(i) => out.extend(i.to_le_bytes()),
        Value::Timestamp(t) => out.extend(t.to_le_bytes()),
        Value::Decimal(d) => out.extend(d.to_le_bytes()),
        Value::Null | Value::MinKey | Value::MaxKey => {}
    }
    match v {
        Value::Double(_) => 0x01,
        Value::String(_) => 0x02,
        Value::Doc(_) => 0x03,
        Value::Array(_) => 0x04,
        Value::Binary(..) => 0x05,
        Value::ObjectId(_) => 0x07,
        Value::Bool(_) => 0x08,
        Value::Date(_) => 0x09,
        Value::Null => 0x0a,
        Value::Regex(..) => 0x0b,
        Value::Code(_) => 0x0d,
        Value::Int32(_) => 0x10,
        Value::Timestamp(_) => 0x11,
        Value::Int64(_) => 0x12,
        Value::Decimal(_) => 0x13,
        Value::MinKey => 0xff,
        Value::MaxKey => 0x7f,
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn len(&mut self) -> Option<usize> {
        usize::try_from(i32::from_le_bytes(self.array()?)).ok()
    }

    fn cstring(&mut self) -> Option<String> {
        let n = self.0.iter().position(|&b| b == 0)?;
        let s = String::from_utf8_lossy(self.take(n)?).into_owned();
        self.take(1)?;
        Some(s)
    }

    fn string(&mut self) -> Option<String> {
        let n = self.len()?;
        let b = self.take(n)?;
        Some(String::from_utf8_lossy(b.strip_suffix(b"\0")?).into_owned())
    }

    fn doc(&mut self, depth: usize) -> Option<Doc> {
        let len = self.len()?;
        let mut body = Reader(self.take(len.checked_sub(4)?)?.strip_suffix(b"\0")?);
        let mut out = Vec::new();
        if depth > MAX_DEPTH {
            return None;
        }
        while let Some([kind]) = body.array() {
            let name = body.cstring()?;
            out.push((name, body.value(kind, depth)?));
        }
        Some(out)
    }

    fn value(&mut self, kind: u8, depth: usize) -> Option<Value> {
        Some(match kind {
            0x01 => Value::Double(f64::from_le_bytes(self.array()?)),
            // 0x0e: a symbol, which old drivers wrote.
            0x02 | 0x0e => Value::String(self.string()?),
            0x03 => Value::Doc(self.doc(depth + 1)?),
            0x04 => Value::Array(self.doc(depth + 1)?.into_iter().map(|(_, v)| v).collect()),
            0x05 => {
                let n = self.len()?;
                let [t] = self.array()?;
                Value::Binary(t, self.take(n)?.to_vec())
            }
            0x07 => Value::ObjectId(self.array()?),
            0x08 => Value::Bool(self.array::<1>()?[0] != 0),
            0x09 => Value::Date(i64::from_le_bytes(self.array()?)),
            // 0x06: undefined, which old drivers wrote.
            0x0a | 0x06 => Value::Null,
            0x0b => Value::Regex(self.cstring()?, self.cstring()?),
            0x0c => {
                let of = self.string()?;
                Value::String(format!("{of}:{}", hex(&self.array::<12>()?)))
            }
            0x0d => Value::Code(self.string()?),
            0x0f => {
                self.len()?;
                let code = self.string()?;
                self.doc(depth + 1)?;
                Value::Code(code)
            }
            0x10 => Value::Int32(i32::from_le_bytes(self.array()?)),
            0x11 => Value::Timestamp(u64::from_le_bytes(self.array()?)),
            0x12 => Value::Int64(i64::from_le_bytes(self.array()?)),
            0x13 => Value::Decimal(u128::from_le_bytes(self.array()?)),
            0xff => Value::MinKey,
            0x7f => Value::MaxKey,
            _ => return None,
        })
    }
}

/// The document at the start of `bytes`, and what is after it. None when it is not BSON.
pub fn decode(bytes: &[u8]) -> Option<(Doc, &[u8])> {
    let mut r = Reader(bytes);
    let d = r.doc(0)?;
    Some((d, r.0))
}

// ---- text ----

/// Reads values as the mongo shell writes them, one after another.
pub struct Parser<'a> {
    text: &'a str,
    pub at: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    pub fn new(text: &'a str) -> Self {
        Self { text, at: 0, depth: 0 }
    }

    pub fn error(&self, what: &str) -> String {
        format!("{what}\nPosition: {}", self.text[..self.at].chars().count() + 1)
    }

    /// White space and comments.
    pub fn skip(&mut self) {
        loop {
            let rest = &self.text[self.at..];
            let t = rest.trim_start();
            self.at += rest.len() - t.len();
            if t.starts_with("//") {
                self.at += t.find('\n').unwrap_or(t.len());
            } else if t.starts_with("/*") {
                self.at += t.find("*/").map_or(t.len(), |i| i + 2);
            } else {
                return;
            }
        }
    }

    pub fn peek(&mut self) -> Option<char> {
        self.skip();
        self.text[self.at..].chars().next()
    }

    pub fn eat(&mut self, c: char) -> bool {
        let is = self.peek() == Some(c);
        if is {
            self.at += c.len_utf8();
        }
        is
    }

    pub fn expect(&mut self, c: char) -> Result<(), String> {
        if self.eat(c) { Ok(()) } else { Err(self.error(&format!("'{c}' expected"))) }
    }

    pub fn word(&mut self) -> &'a str {
        self.skip();
        let rest = &self.text[self.at..];
        let n = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).unwrap_or(rest.len());
        self.at += n;
        &rest[..n]
    }

    pub fn string(&mut self) -> Result<String, String> {
        let Some(q @ ('"' | '\'' | '`')) = self.peek() else { return Err(self.error("A string expected")) };
        let start = self.at;
        let mut out = String::new();
        let mut chars = self.text[self.at + 1..].char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                c if c == q => {
                    self.at += 1 + i + 1;
                    return Ok(out);
                }
                '\\' => {
                    let Some((_, e)) = chars.next() else { break };
                    let mut code = |n: usize| {
                        let s: String = chars.by_ref().take(n).map(|(_, c)| c).collect();
                        u32::from_str_radix(&s, 16).ok()
                    };
                    match e {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'x' => out.extend(code(2).and_then(char::from_u32)),
                        'u' => match code(4) {
                            // A pair of surrogates is one character.
                            Some(h @ 0xd800..=0xdbff) => {
                                // `\u` of the second half, which is not a number.
                                code(2);
                                let low = code(4);
                                let c = low.filter(|l| (0xdc00..=0xdfff).contains(l)).and_then(|l| char::from_u32(0x10000 + ((h - 0xd800) << 10) + (l - 0xdc00)));
                                out.push(c.unwrap_or('\u{fffd}'));
                            }
                            c => out.push(c.and_then(char::from_u32).unwrap_or('\u{fffd}')),
                        },
                        '\n' => {}
                        c => out.push(c),
                    }
                }
                c => out.push(c),
            }
        }
        self.at = start;
        Err(self.error("The string does not end"))
    }

    pub fn value(&mut self) -> Result<Value, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.error("Nested too deep"));
        }
        let v = self.value_inner();
        self.depth -= 1;
        v
    }

    fn value_inner(&mut self) -> Result<Value, String> {
        match self.peek() {
            Some('{') => {
                self.at += 1;
                let mut d = Vec::new();
                while !self.eat('}') {
                    let key = match self.peek() {
                        Some('"' | '\'') => self.string()?,
                        _ => self.word().to_string(),
                    };
                    if key.is_empty() && !self.text[..self.at].ends_with(['"', '\'']) {
                        return Err(self.error("A field name expected"));
                    }
                    self.expect(':')?;
                    d.push((key, self.value()?));
                    if !self.eat(',') {
                        self.expect('}')?;
                        break;
                    }
                }
                Ok(extended(d))
            }
            Some('[') => {
                self.at += 1;
                let mut a = Vec::new();
                while !self.eat(']') {
                    a.push(self.value()?);
                    if !self.eat(',') {
                        self.expect(']')?;
                        break;
                    }
                }
                Ok(Value::Array(a))
            }
            Some('"' | '\'' | '`') => self.string().map(Value::String),
            Some('/') => {
                let rest = &self.text[self.at + 1..];
                let mut escaped = false;
                let end = rest.find(|c| {
                    let end = c == '/' && !escaped;
                    escaped = c == '\\' && !escaped;
                    end
                });
                let Some(end) = end else { return Err(self.error("The regular expression does not end")) };
                self.at += end + 2;
                let options = self.word_here().to_string();
                Ok(Value::Regex(rest[..end].replace("\\/", "/"), options))
            }
            Some(c) if c == '-' || c == '.' || c.is_ascii_digit() => {
                let rest = &self.text[self.at..];
                let n = rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))).unwrap_or(rest.len());
                let v = number(&rest[..n]).ok_or_else(|| self.error("This is not a number"))?;
                self.at += n;
                Ok(v)
            }
            Some(_) => self.call(),
            None => Err(self.error("A value expected")),
        }
    }

    fn word_here(&mut self) -> &'a str {
        let rest = &self.text[self.at..];
        let n = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
        self.at += n;
        &rest[..n]
    }

    /// `true`, `null`, `ObjectId("…")`, `new Date("…")` and the like.
    fn call(&mut self) -> Result<Value, String> {
        let start = self.at;
        let mut name = self.word();
        if name == "new" {
            name = self.word();
        }
        match name {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            "null" | "undefined" => return Ok(Value::Null),
            "NaN" => return Ok(Value::Double(f64::NAN)),
            "Infinity" => return Ok(Value::Double(f64::INFINITY)),
            "MinKey" | "MaxKey" => {
                if self.eat('(') {
                    self.expect(')')?;
                }
                return Ok(if name == "MinKey" { Value::MinKey } else { Value::MaxKey });
            }
            _ => {}
        }
        let known = matches!(name, "ObjectId" | "ISODate" | "Date" | "NumberLong" | "Long" | "NumberInt" | "Int32" | "NumberDecimal" | "Decimal128" | "UUID" | "Timestamp");
        if !known {
            self.at = start;
            return Err(self.error("A value expected"));
        }
        self.expect('(')?;
        let mut args = Vec::new();
        while !self.eat(')') {
            args.push(self.value()?);
            if !self.eat(',') {
                self.expect(')')?;
                break;
            }
        }
        let first = args.first();
        let text = first.and_then(|v| v.str().map(str::to_string).or_else(|| v.int().map(|i| i.to_string())));
        let v = match (name, text) {
            ("ObjectId", Some(t)) => object_id(&t),
            ("ISODate" | "Date", Some(t)) => first.and_then(Value::int).or_else(|| date_ms(&t)).map(Value::Date),
            ("NumberLong" | "Long", Some(t)) => t.parse().ok().map(Value::Int64),
            ("NumberInt" | "Int32", Some(t)) => t.parse().ok().map(Value::Int32),
            ("NumberDecimal" | "Decimal128", Some(t)) => decimal_bits(&t).map(Value::Decimal),
            ("UUID", Some(t)) => unhex(&t.replace('-', "")).filter(|b| b.len() == 16).map(|b| Value::Binary(4, b)),
            ("Timestamp", Some(_)) => match args.iter().map(|a| a.int()).collect::<Option<Vec<_>>>().as_deref() {
                Some([t, i]) => Some(Value::Timestamp((*t as u64) << 32 | (*i as u64 & 0xffff_ffff))),
                _ => None,
            },
            _ => None,
        };
        v.ok_or_else(|| {
            self.at = start;
            self.error(&format!("Wrong value for {name}"))
        })
    }
}

fn object_id(s: &str) -> Option<Value> {
    Some(Value::ObjectId(unhex(s)?.try_into().ok()?))
}

fn number(s: &str) -> Option<Value> {
    if let Ok(i) = s.parse::<i64>() {
        return Some(i32::try_from(i).map_or(Value::Int64(i), Value::Int32));
    }
    if s == "-Infinity" {
        return Some(Value::Double(f64::NEG_INFINITY));
    }
    s.parse().ok().filter(|_| s.contains(|c: char| c.is_ascii_digit())).map(Value::Double)
}

/// A document that is a value in extended JSON (`{"$oid": "…"}`) as that value.
fn extended(d: Doc) -> Value {
    let [(key, v)] = d.as_slice() else { return Value::Doc(d) };
    let text = v.str();
    let value = match key.as_str() {
        "$oid" => text.and_then(object_id),
        "$date" => match v {
            Value::Int64(ms) => Some(Value::Date(*ms)),
            v => text.and_then(date_ms).or_else(|| v.int()).map(Value::Date),
        },
        "$numberLong" => text.and_then(|t| t.parse().ok()).map(Value::Int64),
        "$numberInt" => text.and_then(|t| t.parse().ok()).map(Value::Int32),
        "$numberDouble" => text.and_then(|t| t.parse().ok()).map(Value::Double),
        "$numberDecimal" => text.and_then(decimal_bits).map(Value::Decimal),
        "$uuid" => text.and_then(|t| unhex(&t.replace('-', ""))).filter(|b| b.len() == 16).map(|b| Value::Binary(4, b)),
        "$binary" => v.doc().and_then(|b| {
            let kind = u8::from_str_radix(get(b, "subType")?.str()?, 16).ok()?;
            Some(Value::Binary(kind, crate::mongo::unbase64(get(b, "base64")?.str()?)?))
        }),
        "$regularExpression" => v.doc().and_then(|r| Some(Value::Regex(get(r, "pattern")?.str()?.into(), get(r, "options")?.str()?.into()))),
        "$timestamp" => v.doc().and_then(|t| Some(Value::Timestamp((get(t, "t")?.int()? as u64) << 32 | get(t, "i")?.int()? as u64))),
        "$code" => text.map(|t| Value::Code(t.into())),
        "$minKey" => Some(Value::MinKey),
        "$maxKey" => Some(Value::MaxKey),
        _ => None,
    };
    value.unwrap_or(Value::Doc(d))
}

/// One value and nothing after it.
pub fn parse(text: &str) -> Result<Value, String> {
    let mut p = Parser::new(text);
    let v = p.value()?;
    if p.peek().is_some() {
        return Err(p.error("Nothing expected here"));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Doc {
        let text = r#"{ _id: ObjectId("507f1f77bcf86cd799439011"), 'a': 1, b: 5000000000, c: 1.5, d: "Ж\n😀", e: [1, {x: null},], f: true,
            g: ISODate("2024-02-29T10:20:30.120Z"), h: /a\/b/i, i: UUID("00112233-4455-6677-8899-aabbccddeeff"), j: NumberDecimal("-12.340"),
            k: NumberLong("7"), l: Timestamp(5, 6), m: MinKey(), n: {"$binary": {"base64": "AAH/", "subType": "00"}} /* c */ }"#;
        parse(text).unwrap().doc().unwrap().clone()
    }

    #[test]
    fn bytes_round_trip() {
        let d = all();
        let b = encode(&d);
        let (back, rest) = decode(&b).unwrap();
        assert_eq!((back, rest.len()), (d.clone(), 0));
        // Text round trip through extended JSON.
        assert_eq!(parse(&Value::Doc(d.clone()).json().to_string()).unwrap().doc().unwrap().iter().filter(|(k, _)| k != "k").collect::<Vec<_>>(), d.iter().filter(|(k, _)| k != "k").collect::<Vec<_>>());
        // Cut or damaged bytes are refused, not read past.
        for n in 0..b.len() {
            assert!(decode(&b[..n]).is_none());
        }
        let mut huge = b;
        huge[0..4].copy_from_slice(&i32::MAX.to_le_bytes());
        assert!(decode(&huge).is_none());
        assert_eq!(encode(&vec![("a".into(), Value::Int32(1))]), [12, 0, 0, 0, 0x10, b'a', 0, 1, 0, 0, 0, 0]);
    }

    #[test]
    fn dates_and_decimals() {
        for (s, ms) in [("1970-01-01", 0), ("2024-02-29T10:20:30.120Z", 1_709_202_030_120), ("1969-12-31T23:59:59Z", -1000), ("2024-01-01T02:00+02:00", 1_704_067_200_000)] {
            assert_eq!(date_ms(s), Some(ms), "{s}");
        }
        assert_eq!(date_text(-1000).as_deref(), Some("1969-12-31T23:59:59Z"));
        assert_eq!(date_text(i64::MAX), None);
        assert_eq!(date_ms("2024-13-01"), None);
        for s in ["0", "-12.340", "1E+3", "0.000001", "1.5E-7", "NaN", "-Infinity", "9999999999999999999999999999999999"] {
            assert_eq!(decimal_text(decimal_bits(s).unwrap()), s, "{s}");
        }
        assert_eq!(decimal_bits("1x"), None);
    }

    #[test]
    fn errors_have_a_place() {
        for (s, at) in [("{a 1}", 4), ("{a: }", 5), ("[1, 2", 6), ("\"abc", 1), ("{a: 1} x", 8), ("{a: foo}", 5), ("ObjectId('zz')", 1)] {
            let e = parse(s).unwrap_err();
            assert_eq!(crate::error_position(&e), Some(at), "{s}: {e}");
        }
        assert!(parse(&"[".repeat(5000)).is_err());
        assert_eq!(parse(r#"'\u0041\ud83d\ude00\x42'"#).unwrap(), Value::from("A😀B"));
    }
}
