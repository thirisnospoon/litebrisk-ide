use super::*;
use std::process::{Child, Stdio};

const PROGRAM: &str = r#"
import asyncio, threading, time, sys

def deep(n):
    if n:
        return deep(n - 1)
    blocked.acquire()

async def waits():
    await asyncio.sleep(60)

async def main():
    task = asyncio.create_task(waits(), name="чекає")
    print("ready", flush=True)
    await task

blocked = threading.Lock()
blocked.acquire()
threading.Thread(target=deep, args=(5,), name="worker ї", daemon=True).start()
time.sleep(0.2)
asyncio.run(main())
"#;

struct Running {
    child: Child,
    dir: PathBuf,
}

impl Drop for Running {
    fn drop(&mut self) {
        platform::process::kill_tree(&mut self.child);
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Starts `code` with the hook, and waits for its first line.
fn start(python: &str, name: &str, code: &str) -> Option<Running> {
    platform::dirs::use_test_config_dir();
    let dir = std::env::temp_dir().join(format!("litebrisk stacks ї {name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("app.py"), code).unwrap();
    // The user's own sitecustomize still runs.
    std::fs::write(dir.join("sitecustomize.py"), "import builtins; builtins.THEIRS = 1\n").unwrap();
    let mut cmd = Command { program: python.into(), args: vec!["app.py".into()], cwd: dir.clone(), env: Default::default() };
    cmd.env.insert("PYTHONPATH".into(), dir.display().to_string());
    attach(&mut cmd).unwrap();
    let mut c = platform::process::command(&cmd.program);
    let Ok(mut child) = c.args(&cmd.args).current_dir(&dir).envs(&cmd.env).stdout(Stdio::piped()).spawn() else {
        platform::skip_test("python", name);
        return None;
    };
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(child.stdout.take().unwrap()), &mut line).unwrap();
    assert_eq!(line.trim(), "ready");
    Some(Running { child, dir })
}

fn names(s: &Stack) -> Vec<&str> {
    s.frames.iter().map(|f| f.name.as_str()).collect()
}

#[test]
fn a_running_program_shows_its_threads_and_tasks() {
    let Some(r) = start("python", "threads", PROGRAM) else { return };
    let found = look(Path::new("python"), r.child.id()).unwrap();
    let all: Vec<&Stack> = found.iter().flat_map(|p| &p.stacks).collect();
    assert!(all.iter().any(|s| s.main), "{all:?}");
    assert!(all.iter().any(|s| s.name == "worker ї") || !cfg!(windows), "{all:?}");
    let worker = all.iter().find(|s| names(s).contains(&"deep")).expect("the worker");
    assert_eq!(names(worker).iter().filter(|n| **n == "deep").count(), 6);
    assert!(worker.frames[0].file.ends_with("app.py") && worker.frames[0].line == 7, "{worker:?}");
    if cfg!(windows) {
        let task = all.iter().find(|s| s.task && s.name == "чекає").expect("the task");
        assert!(names(task).contains(&"waits"), "{task:?}");
    }
    // It goes on, and can be asked again.
    assert_eq!(look(Path::new("python"), r.child.id()).unwrap().len(), found.len());
}

#[test]
fn an_ended_program() {
    let Some(mut r) = start("python", "ended", "assert THEIRS == 1\nprint('ready', flush=True)\ninput()") else { return };
    platform::process::kill_tree(&mut r.child);
    let _ = r.child.wait();
    assert!(look(Path::new("python"), r.child.id()).is_err());
}

#[test]
fn faulthandlers_text() {
    let text = "Thread 0x00007f3a5c [worker] (most recent call first):\n  File \"/app/\\u0457/shop.py\", line 3 in total\n\n\
                Current thread 0x0000000000000010 (most recent call first):\n  File \"/app/a, line.py\", line 12 in <module>\n";
    let p = &parse(&format!("process\t7\n{}", from_faulthandler(text)))[0];
    assert_eq!((p.stacks[0].id, p.stacks[0].name.as_str(), p.stacks[0].main), (0x7f3a5c, "worker", false));
    assert_eq!(p.stacks[0].frames, [Frame { file: "/app/ї/shop.py".into(), line: 3, name: "total".into() }]);
    assert_eq!((p.stacks[1].main, p.stacks[1].frames[0].file.as_str(), p.stacks[1].frames[0].line), (true, "/app/a, line.py", 12));
    assert_eq!(unescape(r"C:\x\u00e9\q\"), "C:\\x\u{e9}\\q\\");
    assert!(from_faulthandler("").is_empty());
}

#[test]
fn only_the_hooks_own_pipe_is_opened() {
    assert_eq!(way(r"pipe \\.\pipe\litebrisk-stacks-5", 5), Some(Way::Pipe(r"\\.\pipe\litebrisk-stacks-5".into())));
    assert_eq!(way(r"pipe \\server\pipe\x", 5), None);
    assert_eq!(way(r"pipe \\.\pipe\litebrisk-stacks-6", 5), None);
    assert_eq!(way("signal 61 4", 5), Some(Way::Signal(61, 4)));
    assert_eq!(way("signal x 4", 5), None);
    assert_eq!(way("", 5), None);
}

#[test]
fn the_users_code_first_and_what_moves() {
    let stack = |id, name: &str, frames: &[(&str, usize)]| Stack {
        id,
        name: name.into(),
        frames: frames.iter().map(|(f, l)| Frame { file: f.to_string(), line: *l, name: "f".into() }).collect(),
        ..Default::default()
    };
    let lib = stack(1, "pool", &[(r"C:\Py\Lib\threading.py", 5)]);
    let venv = stack(2, "", &[(r"C:\Proj\.venv\Lib\site-packages\x.py", 5)]);
    let mine = stack(3, "mine\u{1b}[31m", &[(r"C:\Py\Lib\queue.py", 1), (r"c:\proj\app.py", 9)]);
    let long = stack(4, "deep", &[(r"C:\Proj\r.py", 1); 1000]);
    let first = [Process { pid: 9, stacks: vec![lib.clone(), venv.clone(), mine.clone(), long] }];
    let second = [Process { pid: 9, stacks: vec![lib, stack(3, "", &[(r"c:\proj\app.py", 10)])] }];
    let text = report("app", &first, Some(&second), Path::new(r"C:\Proj"));
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} in {text}"));
    assert!(at("'mine [31m' · it moves") < at("'pool' · at the same line") && at("'deep'") < at("'pool'"));
    assert!(at("Thread 2 · it ended") > at("'pool'"));
    assert!(text.contains("940 more calls") && !text.contains('\u{1b}'));
    assert!(report("app", &first, None, Path::new("/x")).contains("ended a moment later"));
    // Links are found in it.
    assert!(crate::trace::paths(&text).contains(&r"c:\proj\app.py".to_string()));
}

#[test]
fn only_old_notes_of_dead_programs_go() {
    let dir = std::env::temp_dir().join(format!("litebrisk-notes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
    for (name, old) in [("7.how", true), ("8.how", true), ("9.how", false), ("readme", true)] {
        let f = std::fs::File::create(dir.join(name)).unwrap();
        if old {
            f.set_modified(hour_ago).unwrap();
        }
    }
    sweep(&dir, &[platform::process::ProcessInfo { pid: 7, parent: 1, name: "python".into(), working_set: 0 }]);
    assert_eq!(["7.how", "8.how", "9.how", "readme"].map(|n| dir.join(n).exists()), [true, false, true, true]);
    let _ = std::fs::remove_dir_all(&dir);
}
