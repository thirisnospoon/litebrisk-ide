use super::*;

const SHOP: &str = r#"
import dataclasses
import logging


@dataclasses.dataclass
class Item:
    name: str
    price: float | None = None


class Cart:
    def total(self, items, rate, *rest, cur="UAH", **more):
        rate = rate * 2
        return sum(i.price for i in items)

    @classmethod
    def make(cls, items, password):
        raise RuntimeError("no")

    @staticmethod
    def share(a, /, b):
        return a / b


async def fetch(n):
    return n / 0


def handle(request):
    def inner():
        return request["user"]
    try:
        inner()
    except Exception:
        logging.exception("bad request")
"#;

const APP: &str = r#"
import asyncio, sys
from pkg.shop import Cart, Item, fetch, handle


def main(kind):
    if kind == "method":
        Cart().total([Item("ї")], 1, 2, z=3)
    if kind == "class":
        Cart.make([1], "hunter22")
    if kind == "static":
        Cart.share(1, b=0)
    if kind == "async":
        asyncio.run(fetch(3))
    if kind == "logged":
        handle({"ім'я": 1})
    if kind == "exit":
        sys.exit(3)


main(sys.argv[1])
"#;

/// Runs the program with the hook; its crash and its error output.
fn run(kind: &str) -> Option<(Option<Crash>, String)> {
    platform::dirs::use_test_config_dir();
    let dir = std::env::temp_dir().join(format!("litebrisk crash ї {kind}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("pkg")).unwrap();
    std::fs::write(dir.join("pkg/shop.py"), SHOP).unwrap();
    std::fs::write(dir.join("app.py"), APP).unwrap();
    let mut cmd = Command { program: "python".into(), args: vec!["app.py".into(), kind.into()], cwd: dir.clone(), env: Default::default() };
    cmd.env.insert("PYTHONUTF8".into(), "1".into());
    attach(&mut cmd, &dir).unwrap();
    crate::stacks::attach(&mut cmd).unwrap();
    assert_eq!(cmd.env["PYTHONPATH"].matches("hook").count(), 1, "one hook for both");
    let Ok(out) = platform::process::command(&cmd.program).args(&cmd.args).current_dir(&dir).envs(&cmd.env).output() else {
        platform::skip_test("python", "crash");
        return None;
    };
    let text = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    let crash = crate::traceback::last(&text).and_then(|t| of(&cmd, &t));
    forget(&cmd);
    assert!(folder(&cmd).is_some_and(|d| !d.exists()));
    let _ = std::fs::remove_dir_all(&dir);
    Some((crash, text))
}

#[test]
fn the_failed_call_is_kept_as_code() {
    let expected = [
        ("method", "TypeError", "total", "subject.total([Item(name='ї', price=None)], 2, 2, cur='UAH', z=3)"),
        ("class", "RuntimeError", "make", "Cart.make(items=[1], password=TODO_1)"),
        ("static", "ZeroDivisionError", "share", "Cart.share(1, b=0)"),
        ("async", "ZeroDivisionError", "fetch", "fetch(n=3)"),
        ("logged", "KeyError", "handle", "handle(request={\"ім'я\": 1})"),
    ];
    for (kind, error, name, call) in expected {
        let Some((crash, text)) = run(kind) else { return };
        let crash = crash.unwrap_or_else(|| panic!("{kind}: {text}"));
        assert_eq!((crash.error.as_str(), crash.calls[0].name.as_str(), crash.calls[0].call.as_str()), (error, name, call), "{kind}");
        assert!(!format!("{crash:?}").contains("hunter22"));
        match kind {
            // `Cart()` has nothing that says how it was made; the function around it can be called.
            "method" => {
                assert_eq!((crash.calls[0].subject.as_deref(), crash.calls[0].changed.as_slice()), (Some("TODO_1"), &["rate".to_string()][..]));
                assert_eq!(crash.call().unwrap().call, "main(kind='method')");
            }
            "async" => {
                let (lines, imports) = crash.call().unwrap().body(&crash.error, "app");
                assert_eq!(lines, ["# From a run that ended with ZeroDivisionError at shop.py:27: the call fails until that is fixed.", "asyncio.run(fetch(n=3))"]);
                assert_eq!(as_code::import_lines(&imports), ["import asyncio", "from pkg.shop import fetch"]);
            }
            _ => {}
        }
    }
    let Some((None, _)) = run("exit") else { panic!("an exit is not a crash") };
}

#[test]
fn only_the_hooks_own_folder_is_removed() {
    platform::dirs::use_test_config_dir();
    let dir = std::env::temp_dir().join(format!("litebrisk-crash-own-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cmd = Command { program: "python".into(), args: Vec::new(), cwd: dir.clone(), env: Default::default() };
    cmd.env.insert(VAR.into(), dir.display().to_string());
    forget(&cmd);
    assert!(dir.is_dir());
    sweep(&dir, Duration::ZERO);
    let _ = std::fs::remove_dir_all(&dir);
}
