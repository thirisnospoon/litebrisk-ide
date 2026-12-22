//! What the exit code of a run says about how it ended, for the codes that say anything.

use crate::{Command, RunKind};

/// Whose codes they are: Windows reports a crash as an NTSTATUS value, everything else as
/// 128 plus the signal's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codes {
    Windows,
    Posix,
}

impl Codes {
    /// A run over SSH, in a container or in WSL ends with the code of the process there.
    pub fn of(cmd: &Command) -> Self {
        Self::on(crate::ssh::is_remote(cmd))
    }

    pub fn on(remote: bool) -> Self {
        if cfg!(windows) && !remote {
            Codes::Windows
        } else {
            Codes::Posix
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meaning {
    /// Ctrl+C.
    Interrupted,
    HungUp,
    Quit,
    IllegalInstruction,
    Aborted,
    /// SIGFPE: dividing an integer by zero, as a rule.
    ArithmeticError,
    /// SIGKILL: nothing in the process can cause or catch it.
    Killed,
    SegmentationFault,
    BrokenPipe,
    Terminated,
    NotExecutable,
    CommandNotFound,
    AccessViolation,
    StackOverflow,
    IntegerDivision,
    HeapCorruption,
    FailFast,
    NoMemory,
    /// A DLL the program needs is not found.
    DllMissing,
    /// A DLL lacks a function the program needs.
    DllMismatch,
    DllInitFailed,
    /// A 32-bit DLL in a 64-bit program, or the other way round.
    BadImage,
    CppException,
    TestsInterrupted,
    TestRunnerError,
    TestUsage,
    NoTests,
}

/// What `code` tells about a run of `kind`; `None` when it is the program's own business.
pub fn meaning(code: i32, codes: Codes, kind: RunKind) -> Option<Meaning> {
    use Meaning as M;
    match (kind, code) {
        (RunKind::Pytest, 2) => return Some(M::TestsInterrupted),
        (RunKind::Pytest, 3) => return Some(M::TestRunnerError),
        (RunKind::Pytest, 4) => return Some(M::TestUsage),
        // unittest has it since Python 3.12.
        (RunKind::Pytest | RunKind::Unittest, 5) => return Some(M::NoTests),
        _ => {}
    }
    Some(match codes {
        Codes::Posix => match code {
            126 => M::NotExecutable,
            127 => M::CommandNotFound,
            129 => M::HungUp,
            130 => M::Interrupted,
            131 => M::Quit,
            132 => M::IllegalInstruction,
            134 => M::Aborted,
            136 => M::ArithmeticError,
            137 => M::Killed,
            139 => M::SegmentationFault,
            141 => M::BrokenPipe,
            143 => M::Terminated,
            _ => return None,
        },
        Codes::Windows => match code as u32 {
            0xC000_013A => M::Interrupted,
            0xC000_0005 => M::AccessViolation,
            0xC000_00FD => M::StackOverflow,
            0xC000_001D => M::IllegalInstruction,
            0xC000_0094 => M::IntegerDivision,
            0xC000_0374 => M::HeapCorruption,
            0xC000_0409 => M::FailFast,
            0xC000_0017 => M::NoMemory,
            0xC000_0135 => M::DllMissing,
            0xC000_0139 => M::DllMismatch,
            0xC000_0142 => M::DllInitFailed,
            0xC000_007B => M::BadImage,
            0xE06D_7363 => M::CppException,
            _ => return None,
        },
    })
}

/// The code as Windows' documentation writes it (`0xC0000005`), for one that reads as a
/// negative number.
pub fn hex(code: i32) -> Option<String> {
    (code < 0).then(|| format!("0x{:08X}", code as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_means_what_its_system_says() {
        let posix = |c| meaning(c, Codes::Posix, RunKind::Python);
        let windows = |c: u32| meaning(c as i32, Codes::Windows, RunKind::Python);
        assert_eq!(posix(137), Some(Meaning::Killed));
        assert_eq!(posix(143), Some(Meaning::Terminated));
        assert_eq!(posix(130), Some(Meaning::Interrupted));
        assert_eq!(posix(139), Some(Meaning::SegmentationFault));
        assert_eq!(posix(127), Some(Meaning::CommandNotFound));
        assert_eq!(windows(0xC000_013A), Some(Meaning::Interrupted));
        assert_eq!(windows(0xC000_0005), Some(Meaning::AccessViolation));
        assert_eq!(windows(0xC000_00FD), Some(Meaning::StackOverflow));
        assert_eq!(windows(0xC000_0135), Some(Meaning::DllMissing));
        // On Windows a program that exits with 137 chose that number itself.
        assert_eq!(windows(137), None);
        assert_eq!(posix(0xC000_0005u32 as i32), None);
        for c in [0, 1, 2, 3, 5, 255] {
            assert_eq!(posix(c), None, "{c}");
            assert_eq!(windows(c as u32), None, "{c}");
        }
    }

    #[test]
    fn test_runners_have_codes_of_their_own() {
        let on = |c, kind| meaning(c, Codes::Windows, kind);
        assert_eq!(on(1, RunKind::Pytest), None);
        assert_eq!(on(2, RunKind::Pytest), Some(Meaning::TestsInterrupted));
        assert_eq!(on(3, RunKind::Pytest), Some(Meaning::TestRunnerError));
        assert_eq!(on(4, RunKind::Pytest), Some(Meaning::TestUsage));
        assert_eq!(on(5, RunKind::Pytest), Some(Meaning::NoTests));
        assert_eq!(on(5, RunKind::Unittest), Some(Meaning::NoTests));
        assert_eq!(on(2, RunKind::Unittest), None);
        assert_eq!(on(0xC000_0005u32 as i32, RunKind::Pytest), Some(Meaning::AccessViolation));
    }

    #[test]
    fn hex_only_where_the_number_says_nothing() {
        assert_eq!(hex(0xC000_0005u32 as i32).as_deref(), Some("0xC0000005"));
        assert_eq!(hex(137), None);
    }
}
