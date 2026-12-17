//! `cargo xtask i18n`: brings every catalog in `crates/i18n/locales` up to date with the
//! sources. New strings are added untranslated, strings no longer used are dropped,
//! translations are kept. `--check` only reports which catalogs are out of date.

use std::process::ExitCode;

pub fn run(args: &[String]) -> ExitCode {
    let check = args.iter().any(|a| a == "--check");
    let root = super::root();
    let ids = i18n::extract::strings(&root);
    let dir = root.join("crates/i18n/locales");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        eprintln!("i18n: cannot read {}", dir.display());
        return ExitCode::FAILURE;
    };
    let mut stale = false;
    let mut files: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "po")).collect();
    files.sort();
    for f in files {
        let old = std::fs::read_to_string(&f).unwrap_or_default();
        let new = i18n::extract::catalog(&old, &ids);
        let done = i18n::parse(&new).iter().filter(|(_, t)| !t.is_empty()).count();
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        println!("{name}: {done} of {} translated", ids.len());
        if new == old {
            continue;
        }
        stale = true;
        if !check {
            if let Err(e) = std::fs::write(&f, new) {
                eprintln!("i18n: {name}: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    if check && stale {
        eprintln!("i18n: catalogs are out of date; run `cargo xtask i18n`");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
