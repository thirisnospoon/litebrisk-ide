//! ODBC against a driver manager of our own: the same function table, answered in Rust.

use super::*;
use std::cell::RefCell;

/// What a fake statement gives: the columns with their types, and rows.
#[derive(Default)]
struct Fake {
    columns: Vec<(&'static str, i16)>,
    rows: Vec<Vec<Option<&'static str>>>,
    row: usize,
    /// How much of each value of the row was read.
    read: Vec<usize>,
    results_left: usize,
    affected: isize,
    error: Option<&'static str>,
    handles: i32,
    log: Vec<String>,
    bound: Vec<Option<String>>,
}

thread_local! { static FAKE: RefCell<Fake> = RefCell::default(); }

fn fake<T>(f: impl FnOnce(&mut Fake) -> T) -> T {
    FAKE.with(|x| f(&mut x.borrow_mut()))
}

unsafe fn text(p: *const u16, len: i32) -> String {
    let n = if len >= 0 { len as usize } else { (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count() };
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

unsafe fn put(s: &str, to: *mut u16, units: i16) {
    let w: Vec<u16> = s.encode_utf16().take(units as usize - 1).chain([0]).collect();
    unsafe { std::ptr::copy_nonoverlapping(w.as_ptr(), to, w.len()) };
}

extern "system" fn alloc(kind: i16, _: Raw, out: *mut Raw) -> Ret {
    fake(|f| f.handles += 1);
    unsafe { *out = kind as usize as Raw };
    0
}
extern "system" fn free(_: i16, _: Raw) -> Ret {
    fake(|f| f.handles -= 1);
    0
}
extern "system" fn set(_: Raw, attr: i32, value: Raw, _: i32) -> Ret {
    fake(|f| f.log.push(format!("set {attr}={}", value as usize)));
    0
}
extern "system" fn get_dbc(_: Raw, _: i32, out: Raw, bytes: i32, _: *mut i32) -> Ret {
    unsafe { put("shop", out.cast(), (bytes / 2) as i16) };
    0
}
extern "system" fn connect(_: Raw, _: Raw, s: *const u16, len: i16, _: *mut u16, _: i16, _: *mut i16, _: u16) -> Ret {
    let s = unsafe { text(s, len.into()) };
    let bad = s.contains("wrong");
    fake(|f| {
        f.log.push(s);
        f.error = bad.then_some("[Acme][ODBC Fake Driver][Fake DB]Login failed for user 'Ж'");
    });
    if bad { -1 } else { 1 }
}
extern "system" fn one(_: Raw) -> Ret {
    0
}
extern "system" fn info(_: Raw, what: u16, out: Raw, bytes: i16, _: *mut i16) -> Ret {
    unsafe { put(match what { INFO_DBMS_NAME => "FakeDB", INFO_DBMS_VERSION => "1.2", _ => "`" }, out.cast(), bytes / 2) };
    0
}
extern "system" fn end_tran(_: i16, _: Raw, what: i16) -> Ret {
    fake(|f| f.log.push(format!("end {what}")));
    0
}
extern "system" fn execute(_: Raw, sql: *const u16, len: i32) -> Ret {
    let sql = unsafe { text(sql, len) };
    fake(|f| {
        f.log.push(sql.clone());
        (f.row, f.results_left, f.columns, f.rows, f.affected) = (0, 0, Vec::new(), Vec::new(), -1);
        match sql.as_str() {
            "select" => {
                f.columns = vec![("id", 4), ("назва", -9), ("bin", -3)];
                f.rows = vec![vec![Some("1"), None, Some("AB")], vec![Some("2"), Some("LONG"), Some("")], vec![Some("3"), Some("NO_TOTAL"), None]];
            }
            "batch" => {
                f.results_left = 1;
                f.affected = 5;
            }
            "update" => f.affected = 7,
            "nothing" => return 100,
            _ => {
                f.error = Some("Syntax error");
                return -1;
            }
        }
        0
    })
}
extern "system" fn bind(_: Raw, _: u16, _: i16, _: i16, _: i16, _: usize, _: i16, v: Raw, _: isize, len: *mut isize) -> Ret {
    let n = unsafe { *len };
    fake(|f| f.bound.push((n >= 0).then(|| unsafe { text(v.cast(), (n / 2) as i32) })));
    0
}
extern "system" fn columns_of_result(_: Raw, n: *mut i16) -> Ret {
    unsafe { *n = fake(|f| f.columns.len()) as i16 };
    0
}
extern "system" fn describe(_: Raw, i: u16, name: *mut u16, units: i16, _: *mut i16, kind: *mut i16, _: *mut usize, _: *mut i16, _: *mut i16) -> Ret {
    let (n, k) = fake(|f| f.columns[i as usize - 1]);
    unsafe {
        put(n, name, units);
        *kind = k;
    }
    0
}
extern "system" fn fetch(_: Raw) -> Ret {
    fake(|f| {
        f.row += 1;
        f.read = vec![0; f.columns.len()];
        if f.row > f.rows.len() { 100 } else { 0 }
    })
}
/// As a driver does it: at most what fits, with a NUL, and what was left before in `len`.
extern "system" fn get_data(_: Raw, column: u16, kind: i16, out: Raw, bytes: isize, len: *mut isize) -> Ret {
    let c = column as usize - 1;
    let Some(v) = fake(|f| f.rows[f.row - 1][c]) else {
        unsafe { *len = NULL_DATA };
        return 0;
    };
    if kind == C_BINARY {
        unsafe {
            std::ptr::copy_nonoverlapping(v.as_ptr(), out.cast(), v.len());
            *len = v.len() as isize;
        }
        return 0;
    }
    let whole: Vec<u16> = if ["LONG", "NO_TOTAL"].contains(&v) { "Жa😀z".repeat(3000).encode_utf16().collect() } else { v.encode_utf16().collect() };
    let from = fake(|f| f.read[c]);
    if from > 0 && from == whole.len() {
        return 100;
    }
    let left = &whole[from..];
    let n = left.len().min(bytes as usize / 2 - 1);
    unsafe {
        std::ptr::copy_nonoverlapping(left.as_ptr(), out.cast::<u16>(), n);
        *out.cast::<u16>().add(n) = 0;
        *len = if v == "NO_TOTAL" && n < left.len() { NO_TOTAL } else { left.len() as isize * 2 };
    }
    fake(|f| f.read[c] += n);
    if n < left.len() { 1 } else { 0 }
}
extern "system" fn row_count(_: Raw, n: *mut isize) -> Ret {
    unsafe { *n = fake(|f| f.affected) };
    0
}
extern "system" fn more_results(_: Raw) -> Ret {
    fake(|f| {
        if f.results_left == 0 {
            return 100;
        }
        f.results_left -= 1;
        (f.columns, f.rows, f.row) = (vec![("x", 4)], vec![vec![Some("9")]], 0);
        0
    })
}
extern "system" fn diagnostic(_: i16, _: Raw, n: i16, state: *mut u16, _: *mut i32, out: *mut u16, units: i16, _: *mut i16) -> Ret {
    match fake(|f| f.error).filter(|_| n == 1) {
        Some(e) => {
            unsafe {
                put(if e.starts_with("Driver not") { "HYC00" } else { "28000" }, state, 6);
                put(e, out, units);
            }
            0
        }
        None => 100,
    }
}
fn catalog(rows: Vec<Vec<Option<&'static str>>>) -> Ret {
    fake(|f| {
        f.columns = vec![("c", -9); rows.first().map_or(1, Vec::len)];
        (f.rows, f.row) = (rows, 0);
    });
    0
}
extern "system" fn tables(_: Raw, c: Name, _: i16, _: Name, _: i16, _: Name, _: i16, _: Name, _: i16) -> Ret {
    assert_eq!(unsafe { text(c, -1) }, "shop");
    let t = |s, n, k| vec![Some("shop"), Some(s), Some(n), Some(k), None];
    catalog(vec![t("SYS", "X", "TABLE"), t("APP", "A", "TABLE"), t("APP", "V", "VIEW")])
}
extern "system" fn columns(_: Raw, _: Name, _: i16, _: Name, _: i16, _: Name, _: i16, _: Name, _: i16) -> Ret {
    let c = |t, n, kind, ty, size, digits, null| vec![None, Some("APP"), Some(t), Some(n), Some(kind), Some(ty), Some(size), None, digits, None, Some(null)];
    catalog(vec![c("A", "ID", "3", "NUMBER", "10", Some("0"), "0"), c("A", "N", "-9", "NVARCHAR2", "40", None, "1"), c("V", "ID", "4", "INT", "10", None, "1")])
}
extern "system" fn primary_keys(_: Raw, _: Name, _: i16, _: Name, _: i16, _: Name, _: i16) -> Ret {
    let k = |c, n| vec![None, Some("APP"), Some("A"), Some(c), Some(n), Some("A_PK")];
    catalog(vec![k("N", "2"), k("ID", "1")])
}
extern "system" fn foreign_keys(_: Raw, _: Name, _: i16, _: Name, _: i16, _: Name, _: i16, _: Name, _: i16, _: Name, _: i16, _: Name, _: i16) -> Ret {
    let k = |pk, fk, n| vec![None, Some("APP"), Some("B"), Some(pk), None, Some("APP"), Some("A"), Some(fk), Some(n), None, None, Some("A_FK")];
    catalog(vec![k("X", "ID", "1"), k("Y", "N", "2")])
}
extern "system" fn statistics(_: Raw, _: Name, _: i16, _: Name, _: i16, _: Name, _: i16, _: u16, _: u16) -> Ret {
    // This driver has none.
    fake(|f| f.error = Some("Driver not capable"));
    -1
}
extern "system" fn list(_: Raw, direction: u16, name: *mut u16, units: i16, _: *mut i16, about: *mut u16, more: i16, _: *mut i16) -> Ret {
    if direction != 2 {
        return 100;
    }
    unsafe {
        put("Мій Driver", name, units);
        put("x=y", about, more);
    }
    0
}

static API: Api = Api {
    alloc, free, set_env: set, set_dbc: set, get_dbc, set_stmt: set, connect, disconnect: one, info, end_tran, execute_direct: execute, bind, columns_of_result, describe, fetch, get_data, row_count,
    more_results, cancel: one, diagnostic, tables, columns, primary_keys, foreign_keys, statistics, drivers: list, data_sources: list,
};

#[test]
fn reads_values_of_every_length() {
    let mut c = connect_with(&API, "DSN=x", None).unwrap();
    assert_eq!((c.driver(), c.server_version()), (Driver::Odbc(Quote::Tick), "FakeDB 1.2".to_string()));
    let o = c.run("select", 10).unwrap();
    assert_eq!(o.columns, ["id", "назва", "bin"]);
    let long = Some("Жa😀z".repeat(3000));
    let s = |v: &str| Some(v.to_string());
    assert_eq!(o.rows, [vec![s("1"), None, s("0x4142")], vec![s("2"), long.clone(), s("0x")], vec![s("3"), long, None]]);
    let o = c.run("select", 2).unwrap();
    assert!(o.rows.len() == 2 && o.truncated && fake(|f| f.log.contains(&"set 1=3".to_string())));
    // A count comes before the rows of a batch.
    assert_eq!(c.run("batch", 10).unwrap().rows, [[s("9")]]);
    assert_eq!(c.run("update", 10).unwrap().affected, Some(7));
    assert_eq!(c.run("nothing", 10).unwrap().columns.len(), 0);
    assert_eq!(c.run("oops", 10).unwrap_err(), "[28000] Syntax error");
    assert_eq!(c.execute_params("update", &[s("Ж'"), None, s("")]).unwrap(), 7);
    assert_eq!(fake(|f| f.bound.clone()), [s("Ж'"), None, s("")]);
    drop(c);
    assert_eq!(fake(|f| f.handles), 0);
}

#[test]
fn reads_the_catalog() {
    let mut c = connect_with(&API, "DSN=x", None).unwrap();
    let v = crate::introspect(&mut c).unwrap();
    assert_eq!((v.len(), v[0].name.as_str(), v[0].tables.len()), (1, "APP", 2));
    let a = &v[0].tables[0];
    assert_eq!(a.columns.iter().map(|c| (c.type_name.as_str(), c.nullable)).collect::<Vec<_>>(), [("NUMBER(10,0)", false), ("NVARCHAR2(40)", true)]);
    let d = c.details("APP", "A").unwrap();
    assert_eq!(d.keys[0].columns, ["ID", "N"]);
    assert_eq!(d.keys[1].references, Some(("APP.B".into(), vec!["X".into(), "Y".into()])));
    let e = connect_with(&API, "UID=wrong", None).err().unwrap();
    assert_eq!(e, "[28000] Login failed for user 'Ж'");
    assert_eq!(super::list(&API, |a| a.drivers).unwrap(), [("Мій Driver".to_string(), "x=y".to_string())]);
    c.transaction(Tx::Begin).unwrap();
    c.transaction(Tx::Rollback).unwrap();
    assert_eq!(fake(|f| f.log[f.log.len() - 3..].to_vec()), ["set 102=0", "end 1", "set 102=1"]);
}

/// The driver manager of this machine: lists what is installed, and says why a data source
/// that is not there cannot be opened.
#[test]
fn the_real_manager() {
    let Ok(d) = drivers() else { return platform::skip_test("odbc", "odbc::the_real_manager") };
    assert!(sources().is_ok());
    println!("drivers: {d:?}");
    let e = super::connect("DSN=litebrisk-no-such-source", "x").err().unwrap();
    assert!(e.starts_with("[IM002]") || e.starts_with("[IM"), "{e}");
}

#[test]
fn connection_strings() {
    let (c, p) = split_password("Driver={My ;Driver};UID=a;PWD={x;}}y};Database=d;");
    assert_eq!((c.as_str(), p.as_deref()), ("Driver={My ;Driver};UID=a;Database=d", Some("x;}y")));
    assert_eq!(split_password("DSN=x"), ("DSN=x".into(), None));
    assert_eq!(with_password("sales", "a;b").unwrap(), "DSN=sales;PWD={a;b}");
    assert!(with_password(" ", "").is_err());
    for (s, n) in [("DSN=sales;UID=a", "sales"), ("Driver={X};Server=h;Database=shop", "shop"), ("Driver={X};DBQ=C:\\a\\b.mdb", "b.mdb"), ("sales", "sales")] {
        assert_eq!(source_name(s).as_deref(), Some(n), "{s}");
    }
    assert_eq!(source_name(""), None);
}
