//! Passwords go to the desktop's keyring through the Secret Service (GNOME Keyring, KWallet),
//! by its command-line client `secret-tool` (package `libsecret-tools`). The credentials file
//! holds only `secret-service:<token>`, the attribute the keyring finds the password by.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

const PREFIX: &str = "secret-service:";

fn tool() -> Command {
    let mut c = Command::new("secret-tool");
    crate::process::no_window(&mut c);
    c
}

/// 128 random bits as hex, from the kernel.
fn token() -> std::io::Result<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

pub fn seal(password: &str) -> std::io::Result<String> {
    let t = token()?;
    let spawned = tool()
        .args(["store", "--label=Litebrisk IDE", "application", crate::dirs::DIR_NAME, "token", &t])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "saving passwords needs the system keyring's secret-tool (package libsecret-tools); the password is kept until Litebrisk IDE closes",
            ))
        }
        Err(e) => return Err(e),
    };
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(password.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(std::io::Error::other(if why.is_empty() {
            "the keyring refused the password".into()
        } else {
            format!("the keyring refused the password: {why}")
        }));
    }
    Ok(format!("{PREFIX}{t}"))
}

pub fn open(sealed: &str) -> Option<String> {
    let t = sealed.strip_prefix(PREFIX).filter(|t| t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let out = tool().args(["lookup", "application", crate::dirs::DIR_NAME, "token", t]).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8(out.stdout).ok()).flatten()
}

/// Removes the password from the keyring too.
pub fn discard(sealed: &str) {
    if let Some(t) = sealed.strip_prefix(PREFIX).filter(|t| t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit())) {
        let _ = tool().args(["clear", "application", crate::dirs::DIR_NAME, "token", t]).stderr(Stdio::null()).status();
    }
}

/// Readable by the owner only (0600).
pub fn private_file_options() -> std::fs::OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true).mode(0o600);
    o
}
