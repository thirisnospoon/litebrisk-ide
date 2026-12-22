//! The lines a Run tab ends with: the exit code, how long it ran, and in words what the code
//! says when it says anything.

use i18n::{tr, trf};
use run::exit::{Codes, Meaning};
use std::time::Duration;

/// `code` is `None` for a run that was stopped: how its process ended says nothing then.
pub(super) fn exit_line(code: Option<i32>, codes: Codes, kind: run::RunKind, elapsed: Duration) -> String {
    let took = super::took(elapsed);
    let Some(code) = code else {
        return format!("{} \x1b[90m{}\x1b[0m", tr("Process terminated"), trf("after {time}", &[("time", &took)]));
    };
    let end = format!("{} \x1b[90m{}\x1b[0m", finished(code), trf("in {time}", &[("time", &took)]));
    match run::exit::meaning(code, codes, kind) {
        Some(m) => format!("{end}\r\n{}", words(m)),
        None => end,
    }
}

/// "Process finished with exit code 1"; a code Windows gives as a status also as its
/// documentation writes it.
pub(crate) fn finished(code: i32) -> String {
    let code = match run::exit::hex(code) {
        Some(hex) => format!("{code} ({hex})"),
        None => code.to_string(),
    };
    trf("Process finished with exit code {code}", &[("code", &code)])
}

pub(crate) fn words(m: Meaning) -> &'static str {
    match m {
        Meaning::Interrupted => tr("Interrupted, as by Ctrl+C."),
        Meaning::HungUp => tr("Ended by SIGHUP: its terminal or connection was closed."),
        Meaning::Quit => tr("Ended by SIGQUIT."),
        Meaning::IllegalInstruction => tr("Illegal instruction: usually a native extension built for another processor."),
        Meaning::Aborted => tr("Aborted (SIGABRT): native code, such as an extension, gave up on an internal error."),
        Meaning::ArithmeticError => tr("Arithmetic error in native code (SIGFPE), usually a division by zero."),
        Meaning::Killed => tr("Killed (SIGKILL) by the system or another process, possibly because memory ran out."),
        Meaning::SegmentationFault => tr("Segmentation fault (SIGSEGV): native code, usually an extension, used memory that is not its own."),
        Meaning::BrokenPipe => tr("Broken pipe (SIGPIPE): the program reading its output had ended."),
        Meaning::Terminated => tr("Asked to end (SIGTERM) by the system or another process."),
        Meaning::NotExecutable => tr("A command was found but cannot be executed: no permission, or not a program for this system."),
        Meaning::CommandNotFound => tr("A command was not found."),
        Meaning::AccessViolation => tr("Access violation: native code, usually an extension, used memory that is not its own."),
        Meaning::StackOverflow => tr("Stack overflow: usually recursion that goes too deep."),
        Meaning::IntegerDivision => tr("Division by zero in native code."),
        Meaning::HeapCorruption => tr("Heap corruption: native code, usually an extension, damaged the program's memory."),
        Meaning::FailFast => tr("Native code, such as an extension, stopped the program on an internal error."),
        Meaning::NoMemory => tr("Not enough memory."),
        Meaning::DllMissing => tr("The program could not start: a DLL it needs was not found."),
        Meaning::DllMismatch => tr("The program could not start: a DLL it uses is of another version and lacks a function it needs."),
        Meaning::DllInitFailed => tr("The program could not start: a DLL failed to initialize."),
        Meaning::BadImage => tr("The program could not start: a DLL is damaged, or 32-bit and 64-bit files are mixed."),
        Meaning::CppException => tr("Native code ended with a C++ exception that nothing handled."),
        Meaning::TestsInterrupted => tr("pytest was interrupted: by Ctrl+C, or by errors while collecting the tests."),
        Meaning::TestRunnerError => tr("Internal error in pytest or one of its plugins."),
        Meaning::TestUsage => tr("pytest was given a wrong option or a path that does not exist."),
        Meaning::NoTests => tr("No tests were found."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use run::RunKind;

    fn line(code: Option<i32>, codes: Codes) -> String {
        exit_line(code, codes, RunKind::Python, Duration::from_millis(1200))
    }

    #[test]
    fn a_code_that_says_something_gets_a_second_line() {
        assert_eq!(line(Some(1), Codes::Posix).lines().count(), 1);
        assert!(line(Some(1), Codes::Posix).starts_with("Process finished with exit code 1 "));
        let killed = line(Some(137), Codes::Posix);
        assert!(killed.contains("exit code 137 ") && killed.contains("\r\nKilled (SIGKILL)"), "{killed}");
        let crash = line(Some(0xC000_0005u32 as i32), Codes::Windows);
        assert!(crash.contains("exit code -1073741819 (0xC0000005)") && crash.contains("\r\nAccess violation"), "{crash}");
    }

    #[test]
    fn a_stopped_run_is_not_a_crash() {
        assert!(line(None, Codes::Posix).starts_with("Process terminated"));
        assert_eq!(line(None, Codes::Windows).lines().count(), 1);
    }
}
