//! Packs `locales/*.po` for the binary: per language, the translated strings as `id\0text\0`…,
//! deflated. The files are 2 MB of text, mostly source references and repeated English.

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
    let mut list = String::from("static CATALOGS: &[(&str, &[u8])] = &[\n");
    for file in &files {
        let code = file.file_stem().and_then(|s| s.to_str()).expect("a UTF-8 file name");
        let packed = out.join(format!("{code}.z"));
        pack(&fs::read_to_string(file).expect("a .po file"), &packed);
        list.push_str(&format!("    ({code:?}, include_bytes!({packed:?})),\n"));
    }
    list.push_str("];\n");
    fs::write(out.join("catalogs.rs"), list).expect("OUT_DIR is writable");
}

fn pack(text: &str, to: &Path) {
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    for (id, st) in po::parse(text) {
        assert!(!id.contains('\0') && !st.contains('\0'), "NUL in {id:?}");
        if !st.is_empty() {
            write!(z, "{id}\0{st}\0").expect("writing to memory");
        }
    }
    fs::write(to, z.finish().expect("writing to memory")).expect("OUT_DIR is writable");
}
