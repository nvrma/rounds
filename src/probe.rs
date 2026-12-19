//! Runs the read-only probe on a machine, and the commands you ask for.
//!
//! Everything goes through your own OpenSSH client, so keys, ssh-agent,
//! known_hosts and ProxyJump work exactly as they do with `ssh`. Background
//! checks run in BatchMode: they never prompt, so they can never hang on a
//! password. When you open a shell or run a fix, ssh can prompt as usual, and
//! the login it makes is shared with the checks through a private control
//! socket until rounds quits.

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::io::AsyncWriteExt;

pub const SCRIPT: &str = include_str!("probe.sh");

/// How long one machine's whole check may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(45);
/// How long a look at the details may take.
const LOOK_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// This computer: no ssh at all.
    Local,
    /// What to hand `ssh`.
    Ssh(String),
}

/// What kind of failure, for the fix rounds can offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailKind {
    Login,
    NewHostKey,
    Other,
}

/// Why a machine couldn't be checked, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub title: String,
    pub explain: String,
    /// A changed host key: possibly someone in the middle.
    pub serious: bool,
    pub kind: FailKind,
}

impl Failure {
    fn new(title: &str, explain: &str) -> Self {
        Self { title: title.into(), explain: explain.into(), serious: false, kind: FailKind::Other }
    }

    fn kind(mut self, kind: FailKind) -> Self {
        self.kind = kind;
        self
    }
}

/// Read what ssh printed when it gave up, and say it plainly.
pub fn explain_ssh_error(stderr: &str) -> Failure {
    let e = stderr.to_ascii_lowercase();
    let last = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if e.contains("remote host identification has changed") {
        return Failure {
            title: "Its host key has changed".into(),
            explain: "ssh refused to connect because this machine's identity is different from last time. That's expected after a reinstall, but it can also mean someone is in the way. If you know why it changed, remove the old key with `ssh-keygen -R <host>`, then press s to connect and check the new one.".into(),
            serious: true,
            kind: FailKind::Other,
        };
    }
    if e.contains("host key verification failed") {
        return Failure::new(
            "Its host key isn't trusted yet",
            "This computer hasn't connected to this machine before, so ssh doesn't know it yet. Press f to connect once and check its fingerprint; after that, rounds can check it in the background.",
        )
        .kind(FailKind::NewHostKey);
    }
    if e.contains("permission denied") || e.contains("too many authentication failures") {
        return Failure::new(
            "Needs a login",
            if SHARED {
                "rounds checks in the background, so it can't type a password. Press f to set up your SSH key on the machine, so it never asks again. Or press s to log in once: rounds reuses that login for 15 minutes."
            } else {
                "rounds checks in the background, so it can't type a password. Press f to set up your SSH key on the machine, so it never asks again."
            },
        )
        .kind(FailKind::Login);
    }
    if e.contains("could not resolve hostname") || e.contains("name or service not known") {
        return Failure::new(
            "Name not found",
            "This computer can't find the machine by that name. Check the HostName in your ssh config.",
        );
    }
    if e.contains("connection refused") {
        return Failure::new(
            "ssh isn't accepting connections",
            "The machine answered, but nothing is listening for ssh on that port.",
        );
    }
    if e.contains("timed out") || e.contains("no route to host") || e.contains("network is unreachable") {
        return Failure::new(
            "Can't reach it",
            "The machine didn't answer. It may be off, asleep or on another network.",
        );
    }
    let mut f = Failure::new("Couldn't check it", "ssh stopped before the check could run.");
    if !last.is_empty() {
        f.explain = format!("ssh said: {last}");
    }
    f
}

/// Whether a login is shared with the checks through an OpenSSH control
/// socket. Windows' OpenSSH can't multiplex, so there every check logs in on
/// its own, which needs a key or ssh-agent.
pub const SHARED: bool = cfg!(unix);

/// Windows has no control sockets: a folder of rounds' own, and nothing more.
#[cfg(not(unix))]
pub fn runtime_dir() -> Result<PathBuf> {
    let dir = std::env::temp_dir().join("rounds");
    std::fs::create_dir_all(&dir).context("cannot create rounds' temp folder")?;
    Ok(dir)
}

/// Private directory for control sockets: $XDG_RUNTIME_DIR/rounds, or
/// /tmp/rounds-<uid>. Refuses a directory that is a symlink, not ours, or
/// open to anyone else.
#[cfg(unix)]
pub fn runtime_dir() -> Result<PathBuf> {
    let uid = unsafe { libc::getuid() };
    let dir = match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        Some(base) if base.is_dir() => base.join("rounds"),
        _ => std::env::temp_dir().join(format!("rounds-{uid}")),
    };
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).context("cannot create the socket directory"),
    }
    let md = std::fs::symlink_metadata(&dir)?;
    if !md.is_dir() || md.uid() != uid {
        anyhow::bail!("{} is not a directory owned by you", dir.display());
    }
    if md.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

/// Options that share one login per machine through the socket directory.
fn shared(sock: &Path) -> Vec<String> {
    if !SHARED {
        return Vec::new();
    }
    vec![
        "-o".into(),
        "ControlMaster=auto".into(),
        "-o".into(),
        format!("ControlPath={}/%C", sock.display()),
        "-o".into(),
        "ControlPersist=15m".into(),
    ]
}

fn background(dest: &str, sock: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("ssh");
    cmd.args(crate::hosts::base_args()).args(shared(sock)).args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-T",
        "--",
        dest,
    ]);
    quiet(&mut cmd);
    cmd
}

/// No console window flashes up for a background check on Windows.
fn quiet(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let _ = cmd;
}

/// Run `script` with `sh -s` on the target, fed on stdin. Returns stdout, or
/// why it couldn't run.
async fn run_script(target: &Target, sock: &Path, script: &str, timeout: Duration) -> Result<String, Failure> {
    let mut cmd = match target {
        Target::Local => {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-s");
            c
        }
        Target::Ssh(dest) => {
            let mut c = background(dest, sock);
            c.args(["sh", "-s"]);
            c
        }
    };
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Failure::new("ssh isn't installed", "rounds uses your OpenSSH client. Install openssh and try again.")
        } else {
            Failure::new("Couldn't start ssh", &e.to_string())
        }
    })?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes()).await;
    }
    let out = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Err(_) => {
            return Err(Failure::new(
                "Didn't answer in time",
                &format!(
                    "The check took longer than {} seconds, so rounds gave up. Press r to try again.",
                    timeout.as_secs()
                ),
            ));
        }
        Ok(Err(e)) => return Err(Failure::new("Couldn't check it", &e.to_string())),
        Ok(Ok(out)) => out,
    };
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    // ssh's own failures exit 255 and print nothing on stdout.
    if matches!(target, Target::Ssh(_)) && out.status.code() == Some(255) && stdout.trim().is_empty() {
        return Err(explain_ssh_error(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(stdout)
}

/// The full read-only check.
pub async fn probe(target: &Target, sock: &Path) -> Result<String, Failure> {
    run_script(target, sock, SCRIPT, PROBE_TIMEOUT).await
}

/// One read-only command for the details view. Its errors are shown too.
pub async fn look(target: &Target, sock: &Path, command: &str) -> Result<String, String> {
    let script =
        format!("export LC_ALL=C PATH=\"$PATH:/usr/sbin:/sbin:/usr/local/bin:/opt/homebrew/bin\"\n{command} 2>&1\n");
    match run_script(target, sock, &script, LOOK_TIMEOUT).await {
        Ok(out) if out.trim().is_empty() => Ok("(nothing to show)".into()),
        Ok(out) => Ok(out),
        Err(f) => Err(format!("{}. {}", f.title, f.explain)),
    }
}

/// An interactive command in this terminal: a shell when `command` is None,
/// or the command itself. ssh can prompt (for a password, a new host key or
/// sudo), and its login is then shared with the checks.
pub fn interactive(target: &Target, sock: &Path, command: Option<&str>) -> std::process::Command {
    match (target, command) {
        (Target::Local, None) if cfg!(windows) => {
            let mut c = std::process::Command::new("powershell");
            c.arg("-NoLogo");
            if let Some(home) = dirs::home_dir() {
                c.current_dir(home);
            }
            c
        }
        // Fixes for this computer are written for PowerShell on Windows.
        (Target::Local, Some(cmd)) if cfg!(windows) => {
            let mut c = std::process::Command::new("powershell");
            c.args(["-NoProfile", "-Command", cmd]);
            c
        }
        (Target::Local, None) => {
            let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
            let mut c = std::process::Command::new(shell);
            if let Some(home) = dirs::home_dir() {
                c.current_dir(home);
            }
            c
        }
        (Target::Local, Some(cmd)) => {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", cmd]);
            c
        }
        (Target::Ssh(dest), cmd) => {
            let mut c = std::process::Command::new("ssh");
            c.args(crate::hosts::base_args()).args(shared(sock));
            if let Some(cmd) = cmd {
                c.args(["-t", "--", dest, cmd]);
            } else {
                c.args(["--", dest]);
            }
            c
        }
    }
}

/// Close a machine's shared login, if one is open. Best effort.
pub fn close(dest: &str, sock: &Path) {
    if !SHARED {
        return;
    }
    let _ = std::process::Command::new("ssh")
        .args(crate::hosts::base_args())
        .arg("-o")
        .arg(format!("ControlPath={}/%C", sock.display()))
        .args(["-o", "BatchMode=yes", "-O", "exit", "--", dest])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::checks::Report;

    #[test]
    fn says_why_ssh_failed() {
        let t = |s: &str| explain_ssh_error(s).title;
        assert_eq!(t("nv@pi: Permission denied (publickey,password)."), "Needs a login");
        assert_eq!(
            t(
                "No ED25519 host key is known for pi and you have requested strict checking.\r\nHost key verification failed.\r\n"
            ),
            "Its host key isn't trusted yet"
        );
        assert!(
            explain_ssh_error(
                "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@\nHost key verification failed."
            )
            .serious
        );
        assert_eq!(t("ssh: Could not resolve hostname nope: Name or service not known"), "Name not found");
        assert_eq!(t("ssh: connect to host 10.0.0.9 port 22: Connection timed out"), "Can't reach it");
        assert_eq!(t("ssh: connect to host 10.0.0.9 port 22: Connection refused"), "ssh isn't accepting connections");
        let other = explain_ssh_error("kex_exchange_identification: read: Connection reset by peer\n");
        assert_eq!(other.explain, "ssh said: kex_exchange_identification: read: Connection reset by peer");
    }

    #[cfg(unix)]
    #[test]
    fn script_is_valid_sh() {
        let out = std::process::Command::new("sh").arg("-n").arg("-c").arg(SCRIPT).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// The real probe, on the computer running the tests (Linux or macOS).
    #[cfg(unix)]
    #[tokio::test]
    async fn probes_this_computer() {
        let dir = tempfile::tempdir().unwrap();
        let out = probe(&Target::Local, dir.path()).await.unwrap();
        let r = Report::parse(&out);
        assert!(r.complete, "{out}");
        let sys = r.system();
        assert!(sys.kernel == "Linux" || sys.kernel == "Darwin", "{out}");
        assert!(sys.now.is_some());
        assert!(!crate::checks::mounts(&r).is_empty(), "no disks found in:\n{out}");
        // Whatever this computer's state, the checks must not panic on it.
        let _ = crate::checks::problems(&r, chrono::Utc::now().timestamp());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn looks_report_errors_as_text() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(look(&Target::Local, dir.path(), "echo hi").await.unwrap(), "hi\n");
        assert_eq!(look(&Target::Local, dir.path(), "true").await.unwrap(), "(nothing to show)");
        assert!(look(&Target::Local, dir.path(), "ls /nope-rounds").await.unwrap().contains("nope-rounds"));
    }
}
