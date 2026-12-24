//! Packs `locales/*.po` for the binary, deflated: the English strings once, and per language their
//! translations in the same order (empty: none), each followed by a NUL. The files are megabytes
//! of text, mostly source references and repeated English.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::{env, fs};

#[path = "src/po.rs"]
mod po;

fn main() {
    println!("cargo:rerun-if-changed=locales");
    println!("cargo:rerun-if-changed=src/po.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let mut files: Vec<PathBuf> = fs::read_dir("locales").expect("locales").map(|e| e.expect("locales").path()).collect();
    files.retain(|p| p.extension().is_some_and(|e| e == "po"));
    files.sort();
    let catalogs: Vec<BTreeMap<String, String>> = files.iter().map(|f| po::parse(&fs::read_to_string(f).expect("a .po file")).into_iter().collect()).collect();
    let english: BTreeSet<&str> = catalogs.iter().flatten().filter(|(_, text)| !text.is_empty()).map(|(id, _)| id.as_str()).collect();
    pack(english.iter().copied(), &out.join("english.z"));
    let mut list = String::from("static ENGLISH: &[u8] = include_bytes!(\"english.z\");\nstatic CATALOGS: &[(&str, &[u8])] = &[\n");
    for (file, texts) in files.iter().zip(&catalogs) {
        let code = file.file_stem().and_then(|s| s.to_str()).expect("a UTF-8 file name");
        pack(english.iter().map(|id| texts.get(*id).map_or("", String::as_str)), &out.join(format!("{code}.z")));
        list.push_str(&format!("    ({code:?}, include_bytes!(\"{code}.z\")),\n"));
    }
    list.push_str("];\n");
    fs::write(out.join("catalogs.rs"), list).expect("OUT_DIR is writable");
}

fn pack<'a>(texts: impl Iterator<Item = &'a str>, to: &Path) {
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    for text in texts {
        assert!(!text.contains('\0'), "NUL in {text:?}");
        write!(z, "{text}\0").expect("writing to memory");
    }
    fs::write(to, z.finish().expect("writing to memory")).expect("OUT_DIR is writable");
}
