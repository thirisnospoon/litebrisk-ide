//! Reading a tar stream: the old and the POSIX headers, and the long names of GNU and pax.

use crate::Kind;
use std::io::{Error, ErrorKind, Read, Result};

const BLOCK: usize = 512;
/// Long names and pax records past this are no names.
const MAX_META: u64 = 1 << 20;

pub struct Header {
    pub at: usize,
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    /// The letter of its kind, as the archive has it.
    pub flag: u8,
    /// What a link leads to.
    pub link: String,
    /// Read, write and execute rights of a Unix system.
    #[cfg(unix)]
    pub mode: u32,
}

/// What stands before an entry and says more than fits its header.
#[derive(Default)]
struct More {
    path: Option<String>,
    link: Option<String>,
    size: Option<u64>,
}

pub struct Reader<'a> {
    r: &'a mut dyn Read,
    /// Bytes of the last entry not read yet, and those that fill its last block.
    left: u64,
    pad: u64,
    at: usize,
}

fn broken(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, what)
}

/// A number of a header: octal digits, or, in GNU's way for large ones, binary.
fn number(field: &[u8]) -> Option<u64> {
    if field[0] & 0x80 != 0 {
        let mut n: u64 = u64::from(field[0] & 0x7f);
        for b in &field[1..] {
            n = n.checked_mul(256)?.checked_add(u64::from(*b))?;
        }
        return Some(n);
    }
    let mut digits = field.iter().copied().skip_while(|b| *b == b' ').take_while(|b| !matches!(b, 0 | b' '));
    digits.try_fold(0u64, |n, b| if (b'0'..=b'7').contains(&b) { n.checked_mul(8)?.checked_add(u64::from(b - b'0')) } else { None })
}

fn text(field: &[u8]) -> String {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

/// `path`, `linkpath` and `size` of pax records: `<length> <key>=<value>\n`.
fn pax(records: &[u8], more: &mut More) {
    let mut rest = records;
    while let Some(space) = rest.iter().position(|b| *b == b' ') {
        let len = std::str::from_utf8(&rest[..space]).ok().and_then(|s| s.parse::<usize>().ok());
        let Some(record) = len.filter(|n| *n > space).and_then(|n| rest.get(space + 1..n)) else { break };
        let record = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(v) = record.strip_prefix(b"path=") {
            more.path = Some(String::from_utf8_lossy(v).into_owned());
        } else if let Some(v) = record.strip_prefix(b"linkpath=") {
            more.link = Some(String::from_utf8_lossy(v).into_owned());
        } else if let Some(v) = record.strip_prefix(b"size=") {
            more.size = std::str::from_utf8(v).ok().and_then(|s| s.parse().ok());
        }
        rest = &rest[len.unwrap_or(rest.len())..];
    }
}

impl<'a> Reader<'a> {
    pub fn new(r: &'a mut dyn Read) -> Self {
        Self { r, left: 0, pad: 0, at: 0 }
    }

    fn skip(&mut self) -> Result<()> {
        let n = self.left + self.pad;
        (self.left, self.pad) = (0, 0);
        if std::io::copy(&mut (&mut *self.r).take(n), &mut std::io::sink())? < n {
            return Err(broken("the archive breaks off"));
        }
        Ok(())
    }

    fn set_size(&mut self, size: u64) -> Result<()> {
        // No file of this size; and the sum below must not run over.
        if size > i64::MAX as u64 {
            return Err(broken("an entry has an impossible size"));
        }
        self.left = size;
        self.pad = size.next_multiple_of(BLOCK as u64) - size;
        Ok(())
    }

    fn meta(&mut self) -> Result<Vec<u8>> {
        if self.left > MAX_META {
            return Err(broken("a name is too long"));
        }
        let mut v = Vec::new();
        self.contents().read_to_end(&mut v)?;
        Ok(v)
    }

    /// The next entry; None at the end.
    pub fn next(&mut self) -> Result<Option<Header>> {
        let mut more = More::default();
        loop {
            self.skip()?;
            let mut b = Vec::with_capacity(BLOCK);
            (&mut *self.r).take(BLOCK as u64).read_to_end(&mut b)?;
            // Two empty blocks end it, or just the end of the file.
            if b.is_empty() || b.iter().all(|b| *b == 0) {
                return Ok(None);
            }
            if b.len() < BLOCK {
                return Err(broken("the archive breaks off"));
            }
            let sum: u64 = b.iter().enumerate().map(|(i, b)| u64::from(if (148..156).contains(&i) { b' ' } else { *b })).sum();
            if number(&b[148..156]) != Some(sum) {
                return Err(broken("not a tar archive"));
            }
            let size = number(&b[124..136]).ok_or_else(|| broken("an entry has no size"))?;
            let flag = b[156];
            match flag {
                b'L' | b'K' | b'x' => {
                    self.set_size(size)?;
                    let v = self.meta()?;
                    match flag {
                        b'L' => more.path = Some(text(&v)),
                        b'K' => more.link = Some(text(&v)),
                        _ => pax(&v, &mut more),
                    }
                }
                // Records about the whole archive.
                b'g' => self.set_size(size)?,
                _ => {
                    let prefix = if &b[257..262] == b"ustar" && b[262] == 0 { text(&b[345..500]) } else { String::new() };
                    let short = text(&b[..100]);
                    let name = more.path.unwrap_or(if prefix.is_empty() { short } else { format!("{prefix}/{short}") });
                    let kind = match flag {
                        b'5' => Kind::Dir,
                        b'0' | b'7' | 0 if name.ends_with('/') => Kind::Dir,
                        b'1' | b'2' => Kind::Link,
                        _ => Kind::File,
                    };
                    let size = if kind == Kind::File { more.size.unwrap_or(size) } else { 0 };
                    self.set_size(size)?;
                    self.at += 1;
                    return Ok(Some(Header {
                        at: self.at - 1,
                        name,
                        kind,
                        size,
                        flag,
                        link: more.link.unwrap_or_else(|| text(&b[157..257])),
                        #[cfg(unix)]
                        mode: number(&b[100..108]).and_then(|m| u32::try_from(m).ok()).unwrap_or(0o644),
                    }));
                }
            }
        }
    }

    /// Reads what comes after the end, for a program that ends with an error to say so.
    pub fn finish(&mut self) -> Result<()> {
        std::io::copy(self.r, &mut std::io::sink()).map(|_| ())
    }

    /// The contents of the last entry, once.
    pub fn contents<'b>(&'b mut self) -> Contents<'a, 'b> {
        Contents { tar: self }
    }
}

pub struct Contents<'a, 'b> {
    tar: &'b mut Reader<'a>,
}

impl Read for Contents<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let want = buf.len().min(usize::try_from(self.tar.left).unwrap_or(usize::MAX));
        if want == 0 {
            return Ok(0);
        }
        let n = self.tar.r.read(&mut buf[..want])?;
        if n == 0 {
            return Err(broken("the archive breaks off"));
        }
        self.tar.left -= n as u64;
        Ok(n)
    }
}
