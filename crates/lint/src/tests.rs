use super::*;

#[test]
fn optimize_imports_summary() {
    let before = "import sys, os\nfrom typing import (\n    Any,\n    List,\n)\nimport json\n\nprint(os, Any)\n";
    let after = "import os\nfrom typing import Any\n\nprint(os, Any)\n";
    assert_eq!(imports_summary(before, after), "Removed 3 unused imports; imports sorted");
    assert_eq!(imports_summary("import b\nimport a\n", "import a\nimport b\n"), "Imports sorted");
    assert_eq!(imports_summary("import a\n", "import a\n"), "Imports are already optimized");
}

const SAMPLE: &str = r#"[
  {"cell": null, "code": "F401", "end_location": {"column": 10, "row": 1}, "filename": "C:/p/a.py",
   "fix": {"applicability": "safe", "edits": [{"content": "", "end_location": {"column": 1, "row": 2}, "location": {"column": 1, "row": 1}}], "message": "Remove unused import: `os`"},
   "location": {"column": 8, "row": 1}, "message": "`os` imported but unused", "name": "unused-import", "noqa_row": 1, "severity": "error", "url": null},
  {"cell": null, "code": null, "end_location": {"column": 8, "row": 3}, "filename": "C:/p/a.py", "fix": null,
   "location": {"column": 7, "row": 3}, "message": "Expected `)`", "name": "invalid-syntax", "noqa_row": null, "severity": "error", "url": null},
  {"cell": null, "code": "E711", "end_location": {"column": 13, "row": 2}, "filename": "C:/p/a.py",
   "fix": {"applicability": "unsafe", "edits": [{"content": "x is None", "end_location": {"column": 13, "row": 2}, "location": {"column": 4, "row": 2}}], "message": "Replace with `cond is None`"},
   "location": {"column": 9, "row": 2}, "message": "Comparison to `None` should be `cond is None`", "name": "none-comparison", "noqa_row": 2, "severity": "error", "url": null}
]"#;

#[test]
fn parse_and_fix() {
    let d = parse(SAMPLE).unwrap();
    // Sorted by position.
    assert_eq!(d.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), ["F401", "E711", "invalid-syntax"]);
    assert_eq!(d[0].severity, Severity::Unused);
    assert_eq!(d[1].severity, Severity::Warning);
    assert_eq!(d[2].severity, Severity::Error);
    assert_eq!((d[0].start, d[0].end), (Pos { line: 0, col: 7 }, Pos { line: 0, col: 9 }));
    assert_eq!(d[0].title(), "`os` imported but unused (F401)");
    assert_eq!(d[2].title(), "Syntax error: Expected `)`");
    assert_eq!(d[2].noqa_line, None);
    assert!(d[0].fix.as_ref().unwrap().safe && !d[1].fix.as_ref().unwrap().safe);

    let text = "import os\nif x == None: pass\n";
    assert_eq!(apply_edits(text, &d[0].fix.as_ref().unwrap().edits), "if x == None: pass\n");
    assert_eq!(apply_edits(text, &d[1].fix.as_ref().unwrap().edits), "import os\nif x is None: pass\n");
    // Character columns, not bytes.
    let e = Edit { start: Pos { line: 0, col: 5 }, end: Pos { line: 0, col: 6 }, content: "X".into() };
    assert_eq!(apply_edits("a = 'привет'", &[e]), "a = 'Xривет'");
}

#[test]
fn apply_edits_clamps_columns_and_keeps_insertion_order() {
    let edit = |l0, c0, l1, c1, s: &str| Edit { start: Pos { line: l0, col: c0 }, end: Pos { line: l1, col: c1 }, content: s.into() };
    // A column past the line's end stops at the end, before its newline.
    assert_eq!(apply_edits("ab\ncd\nef\n", &[edit(0, 0, 0, 4, "X")]), "X\ncd\nef\n");
    assert_eq!(apply_edits("ab\ncd", &[edit(1, 9, 1, 9, "!")]), "ab\ncd!");
    // On CRLF lines too: the `\r` stays.
    assert_eq!(apply_edits("ab\r\ncd", &[edit(0, 0, 0, 99, "X")]), "X\r\ncd");
    assert_eq!(apply_edits("ab\r\ncd\r\n", &[edit(0, 9, 0, 9, "!")]), "ab!\r\ncd\r\n");
    // Insertions at one place in the order given, before a replacement starting there.
    assert_eq!(apply_edits("x", &[edit(0, 0, 0, 0, "a"), edit(0, 0, 0, 0, "b")]), "abx");
    assert_eq!(apply_edits("xy", &[edit(0, 0, 0, 1, "R"), edit(0, 0, 0, 0, "a"), edit(0, 0, 0, 0, "b")]), "abRy");
}

#[test]
fn noqa() {
    assert_eq!(noqa_line("import os", "F401"), "import os  # noqa: F401");
    assert_eq!(noqa_line("import os  # noqa: E401", "F401"), "import os  # noqa: E401, F401");
    assert_eq!(noqa_line("import os  # noqa: F401", "F401"), "import os  # noqa: F401");
    assert_eq!(noqa_line("import os  # noqa", "F401"), "import os  # noqa");
    assert_eq!(ty_ignore_line("x: str = 1", "invalid-assignment"), "x: str = 1  # ty: ignore[invalid-assignment]");
    assert_eq!(ty_ignore_line("f(x)  # ty: ignore[a]", "b"), "f(x)  # ty: ignore[a, b]");
    assert_eq!(ty_ignore_line("f(x)  # ty: ignore[b]", "b"), "f(x)  # ty: ignore[b]");
    assert_eq!(own_ignore_line("d = {[]: 1}", "unhashable-item"), "d = {[]: 1}  # litebrisk: ignore[unhashable-item]");
    assert_eq!(suppressed_line("a  # litebrisk: ignore[x]", "none-result"), "a  # litebrisk: ignore[x, none-result]");
    assert_eq!(suppressed_line("a", "F401"), "a  # noqa: F401");
    assert!(!is_ty_code("none-result"));
    assert!(is_ty_code("invalid-assignment") && !is_ty_code("F401") && !is_ty_code("ARG001"));
}

/// Real ruff, when it is installed next to some Python on this machine.
#[test]
fn real_ruff() {
    let root = std::env::temp_dir().join(format!("litebrisk-lint-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let ruff = run::discover_all(&root).iter().find_map(|i| find_ruff(Some(&i.path))).or_else(|| find_ruff(None));
    let Some(ruff) = ruff else {
        platform::skip_test("ruff", "real_ruff");
        return;
    };
    // Pin the rules: the machine may have a user-level ruff config.
    std::fs::write(root.join("ruff.toml"), "[lint]\nselect = [\"F\"]\n").unwrap();
    let file = root.join("app.py");
    // Unsaved text, Cyrillic before the problem.
    let text = "import os\ns = 'привет'; print(undefined_name)\n";
    let d = check_text(&ruff, &root, &file, text, &Profile::default()).unwrap();
    let codes: Vec<_> = d.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(codes, ["F401", "F821"], "{d:?}");
    assert_eq!(d[1].start, Pos { line: 1, col: 20 });
    assert_eq!(d[1].file, file);
    let fixed = apply_edits(text, &d[0].fix.as_ref().unwrap().edits);
    assert_eq!(fixed, "s = 'привет'; print(undefined_name)\n");
    assert_eq!(fix_all(&ruff, &root, &file, text, Some("F401"), &Profile::default()).unwrap(), fixed);
    // A config in the project is honoured.
    std::fs::write(root.join("ruff.toml"), "[lint]\nselect = [\"F\"]\nignore = [\"F401\"]\n").unwrap();
    let d = check_text(&ruff, &root, &file, text, &Profile::default()).unwrap();
    assert_eq!(d.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), ["F821"]);
    // Project check.
    std::fs::write(&file, text).unwrap();
    std::fs::write(root.join("bad.py"), "def f(:\n  pass\n").unwrap();
    let p = check_project(&ruff, &root, Path::new("."), &Profile::default()).unwrap();
    assert!(p.iter().any(|d| d.file == root.join("bad.py") && d.severity == Severity::Error), "{p:?}");
    assert!(p.iter().any(|d| d.file == file && d.code == "F821"), "{p:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ty_project_check_merges_with_ruff() {
    let gl = r#"[
      {"check_name": "unresolved-reference", "description": "unresolved-reference: Name `y` used when not defined", "severity": "major",
       "location": {"path": "a.py", "positions": {"begin": {"line": 2, "column": 7}, "end": {"line": 2, "column": 8}}}},
      {"check_name": "invalid-assignment", "description": "invalid-assignment: Object of type `str` is not assignable to `int`", "severity": "major",
       "location": {"path": "a.py", "positions": {"begin": {"line": 1, "column": 10}, "end": {"line": 1, "column": 13}}}},
      {"check_name": "undefined-reveal", "description": "undefined-reveal: `reveal_type` used without importing it", "severity": "minor",
       "location": {"path": "a.py", "positions": {"begin": {"line": 3, "column": 1}, "end": {"line": 3, "column": 12}}}},
      {"check_name": "revealed-type", "description": "revealed-type: Revealed type: `int`", "severity": "info",
       "location": {"path": "a.py", "positions": {"begin": {"line": 3, "column": 13}, "end": {"line": 3, "column": 14}}}}
    ]"#;
    let ty = parse_ty(gl).unwrap();
    assert_eq!(
        ty.iter().map(|d| (d.code.as_str(), d.severity)).collect::<Vec<_>>(),
        [("unresolved-reference", Severity::Error), ("invalid-assignment", Severity::Error), ("undefined-reveal", Severity::Warning)]
    );
    assert_eq!(ty[1].message, "Object of type `str` is not assignable to `int`");
    assert_eq!((ty[1].start, ty[1].end), (Pos { line: 0, col: 9 }, Pos { line: 0, col: 12 }));
    // ruff's F821 on the same span wins over ty's unresolved-reference.
    let f821 = Diagnostic {
        file: "a.py".into(),
        code: "F821".into(),
        message: "Undefined name `y`".into(),
        severity: Severity::Error,
        start: Pos { line: 1, col: 6 },
        end: Pos { line: 1, col: 7 },
        fix: None,
        noqa_line: Some(1),
    };
    let all = merge_project(vec![f821], ty);
    assert_eq!(all.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), ["invalid-assignment", "F821", "undefined-reveal"]);
}

/// The bundled ty over a small project (skipped when it is not there).
#[test]
fn ty_checks_a_project() {
    let on_path = || std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe("ty"))).find(|p| p.is_file()));
    let Some(ty) = bundled_tool("ty").or_else(on_path) else {
        platform::skip_test("ty", "ty_checks_a_project");
        return;
    };
    let root = std::env::temp_dir().join(format!("litebrisk-ty-project-{}", std::process::id()));
    std::fs::create_dir_all(root.join("pkg")).unwrap();
    std::fs::write(root.join("pkg").join("m.py"), "x: int = 'a'\n").unwrap();
    std::fs::write(root.join("ok.py"), "y: int = 1\n").unwrap();
    let all = check_types_project(&ty, &root, Path::new("."), None, &[], &[], &[]).unwrap();
    assert_eq!(all.iter().map(|d| (d.file.clone(), d.code.as_str())).collect::<Vec<_>>(), [(root.join("pkg").join("m.py"), "invalid-assignment")]);
    // Scoped to a folder that has no problems.
    std::fs::create_dir_all(root.join("clean")).unwrap();
    std::fs::write(root.join("clean").join("c.py"), "z = 1\n").unwrap();
    assert!(check_types_project(&ty, &root, Path::new("clean"), None, &[], &[], &[]).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn headline_is_the_first_line() {
    let d = Diagnostic {
        file: "a.py".into(),
        code: "unresolved-import".into(),
        message: "Cannot resolve imported module `x`\ninfo: searched in the following paths".into(),
        severity: Severity::Error,
        start: Pos::default(),
        end: Pos::default(),
        fix: None,
        noqa_line: None,
    };
    assert_eq!(d.headline(), "Cannot resolve imported module `x` (unresolved-import)");
    assert!(d.title().contains("searched"));
}

#[test]
fn notebook_problems_name_their_cell() {
    let json = r#"[
      {"cell":4,"code":"F821","message":"Undefined name `y`","location":{"row":2,"column":5},"end_location":{"row":2,"column":6},"filename":"a.ipynb","fix":null,"noqa_row":2},
      {"cell":2,"code":null,"message":"Expected an expression","location":{"row":1,"column":1},"end_location":{"row":1,"column":2},"filename":"a.ipynb","fix":null,"noqa_row":null},
      {"cell":null,"code":"E902","message":"no cell","location":{"row":1,"column":1},"end_location":{"row":1,"column":1},"filename":"a.ipynb","fix":null,"noqa_row":null}]"#;
    let v = parse_cells(json).unwrap();
    assert_eq!(v.iter().map(|(c, d)| (*c, d.code.as_str(), d.start)).collect::<Vec<_>>(), [(3, "F821", Pos { line: 1, col: 4 }), (1, "invalid-syntax", Pos { line: 0, col: 0 })]);
}

/// The additional rules: only without a configuration, also when that lies further down.
#[test]
fn additional_rules() {
    let Some(ruff) = bundled_tool("ruff") else {
        platform::skip_test("ruff", "additional_rules");
        return;
    };
    let root = std::env::temp_dir().join(format!("litebrisk-extra-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("strict")).unwrap();
    if rules::is_configured(&root, "ruff") {
        platform::skip_test("a machine without its own ruff configuration", "additional_rules");
        return;
    }
    let text = "def f(x, id):\n    if x == None:\n        return x._y\n";
    let file = root.join("a.py");
    let codes = |v: Vec<Diagnostic>| v.into_iter().map(|d| (d.code, d.severity)).collect::<Vec<_>>();
    let default = Profile::default();
    // Private members are off until they are switched on.
    assert!(!codes(check_text(&ruff, &root, &file, text, &default).unwrap()).iter().any(|(c, _)| c == "SLF001"));
    let private = ("SLF001".to_string(), Some(Severity::Weak));
    let default = Profile([private.clone()].into());
    let shown = codes(check_text(&ruff, &root, &file, text, &default).unwrap());
    for (code, level) in [("A002", Severity::Weak), ("E711", Severity::Warning), ("SLF001", Severity::Weak), ("RET503", Severity::Weak)] {
        assert!(shown.contains(&(code.to_string(), level)), "{code}: {shown:?}");
    }
    // Private members are fine in tests, and a rule can be switched off.
    let off = Profile([("A002".to_string(), None), private].into());
    let shown = codes(check_text(&ruff, &root, &root.join("test_a.py"), text, &off).unwrap());
    assert!(shown.iter().any(|(c, _)| c == "E711") && !shown.iter().any(|(c, _)| c == "SLF001" || c == "A002"), "{shown:?}");
    // The project check says the same, and a configuration below it is respected.
    std::fs::write(&file, text).unwrap();
    std::fs::write(root.join("strict").join("b.py"), text).unwrap();
    std::fs::write(root.join("strict").join("ruff.toml"), "[lint]\nselect = ['E7']\nignore = ['E711']\n").unwrap();
    let p = check_project(&ruff, &root, Path::new("."), &default).unwrap();
    assert!(p.iter().any(|d| d.file == file && d.code == "E711"), "{p:?}");
    assert!(!p.iter().any(|d| d.file != file), "{p:?}");
    assert!(check_text(&ruff, &root, &root.join("strict").join("b.py"), text, &default).unwrap().is_empty());
    // Fix all fixes the same set.
    assert!(fix_all(&ruff, &root, &file, "a = 1;\n", None, &default).unwrap().starts_with("a = 1\n"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn suppress_in_file() {
    let done = |text: &str, code: &str| {
        let (r, new) = suppressed_in_file(text, code);
        let mut t = text.to_string();
        t.replace_range(r, &new);
        t
    };
    assert_eq!(done("import os\n", "F401"), "# ruff: noqa: F401\nimport os\n");
    assert_eq!(done("# ruff: noqa: F401\nimport os\n", "E711"), "# ruff: noqa: F401, E711\nimport os\n");
    assert_eq!(done("#!/usr/bin/env python\n# -*- coding: utf-8 -*-\n# About.\nx\n", "none-result"), "#!/usr/bin/env python\n# -*- coding: utf-8 -*-\n# litebrisk: ignore-file[none-result]\n# About.\nx\n");
    assert_eq!(done("# About.\n# ty: ignore[a-b]\nx\n", "c-d"), "# About.\n# ty: ignore[a-b, c-d]\nx\n");
    assert_eq!(done("", "F401"), "# ruff: noqa: F401\n");
    assert_eq!(done("\u{feff}x\n", "F401"), "\u{feff}# ruff: noqa: F401\nx\n");
}
