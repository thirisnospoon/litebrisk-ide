//! Each template made for real, with packages from PyPI, then its own tests run in the new
//! environment. Needs the network and a Python on this machine, so it is ignored by default:
//! `cargo test -p scaffold --test online -- --ignored --nocapture`. With uv installed,
//! `LITEBRISK_SCAFFOLD_UV=1` makes the projects with uv instead of pip + venv.

use scaffold::{Options, Packages, Python, Template, Tools};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;

#[test]
#[ignore = "needs the network and a Python"]
fn templates_make_projects_that_pass_their_tests() {
    let root = std::env::temp_dir().join(format!("litebrisk-scaffold-online-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let tools = scaffold::probe(&root);
    let base = tools.pythons.first().expect("a Python on this machine").clone();
    let uv = std::env::var_os("LITEBRISK_SCAFFOLD_UV").is_some();
    assert!(!uv || tools.uv, "LITEBRISK_SCAFFOLD_UV is set but uv is not installed");
    let templates = [Template::FastApi, Template::Flask, Template::Django, Template::Cli, Template::Library, Template::Notebook, Template::Python];
    // Side by side: nearly all of the time is pip waiting for the network and the disk.
    std::thread::scope(|s| {
        for template in templates {
            let (root, tools, base) = (&root, &tools, &base);
            s.spawn(move || make_and_check(template, root, tools, base, uv));
        }
    });
    let _ = std::fs::remove_dir_all(&root);
}

fn make_and_check(template: Template, root: &Path, tools: &Tools, base: &run::Interpreter, uv: bool) {
    let cancel = AtomicBool::new(false);
    let o = Options {
        template,
        name: format!("t-{}", template.title().to_lowercase().replace(' ', "-")),
        location: root.to_path_buf(),
        python: Some(Python::Installed { path: base.path.clone(), version: base.version.clone() }),
        packages: if uv { Packages::Uv } else { Packages::Venv },
        git: tools.git,
        github: None,
        django_lts: true,
        data_packages: false,
    };
    for step in scaffold::steps(&o) {
        if let Err(e) = scaffold::run_step(step, &o, &cancel) {
            panic!("{}: {step:?}: {e}", template.title());
        }
    }
    let dir = o.dir();
    let python = run::venv_python(&dir.join(".venv")).expect(".venv");
    let check: Option<Vec<&str>> = match template {
        Template::Django => Some(vec!["manage.py", "check"]),
        Template::Notebook => Some(vec!["-c", "import ipykernel"]),
        Template::Python => Some(vec!["main.py"]),
        _ => Some(vec!["-m", "pytest", "-q"]),
    };
    if let Some(args) = check {
        let out = Command::new(&python).args(&args).current_dir(&dir).output().unwrap();
        assert!(
            out.status.success(),
            "{}: {args:?} failed:\n{}\n{}",
            template.title(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        eprintln!("{}: {args:?} ok", template.title());
    }
    if template == Template::Cli {
        let out = Command::new(&python).args(["-m", &o.package(), "Ada"]).current_dir(&dir).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Hello, Ada!");
    }
}
