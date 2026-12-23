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
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

pub const SCRIPT: &str = include_str!("probe.sh");

/// How long one machine's whole check may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(45);
/// How long a look at the details may take: a full disk takes a while to add up.
const LOOK_TIMEOUT: Duration = Duration::from_secs(60);
/// How long until the script's first line. Longer means a connection that
/// went quiet, not a slow check.
const FIRST_LINE: Duration = Duration::from_secs(25);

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

/// The longest folder name a control socket fits in. A socket's whole path
/// can be 103 bytes (on macOS; Linux allows four more), and ssh needs a slash,
/// 40 characters for `%C` and 17 more while it creates it.
#[cfg(unix)]
const SOCKET_DIR_MAX: usize = 103 - 1 - 40 - 17;

/// $XDG_RUNTIME_DIR/rounds, or rounds-<uid> in the temp folder, or in /tmp
/// when those are too long for a socket: macOS's own temp folder is.
#[cfg(unix)]
fn socket_dir(xdg: Option<PathBuf>, temp: PathBuf, uid: u32) -> PathBuf {
    let own = format!("rounds-{uid}");
    [xdg.map(|d| d.join("rounds")), Some(temp.join(&own))]
        .into_iter()
        .flatten()
        .find(|d| d.as_os_str().len() <= SOCKET_DIR_MAX)
        .unwrap_or_else(|| Path::new("/tmp").join(own))
}

/// Private directory for control sockets. Refuses a directory that is a
/// symlink, not ours, or open to anyone else.
#[cfg(unix)]
pub fn runtime_dir() -> Result<PathBuf> {
    let uid = unsafe { libc::getuid() };
    let xdg = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_dir());
    let dir = socket_dir(xdg, std::env::temp_dir(), uid);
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
/// `keep` leaves the login open for the next check.
fn shared(sock: &Path, keep: bool) -> Vec<String> {
    if !SHARED {
        return Vec::new();
    }
    vec![
        "-o".into(),
        "ControlMaster=auto".into(),
        "-o".into(),
        format!("ControlPath={}/%C", sock.display()),
        "-o".into(),
        if keep { "ControlPersist=15m".into() } else { "ControlPersist=no".into() },
    ]
}

/// What a host's config sets up for your own shell stays out of rounds'
/// commands. ssh refuses a command next to a RemoteCommand (tmux, say), and a
/// check must never take the local port you forward.
const COMMAND_ONLY: [&str; 6] =
    ["-o", "RemoteCommand=none", "-o", "ClearAllForwardings=yes", "-o", "PermitLocalCommand=no"];

fn background(dest: &str, sock: &Path, keep: bool) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("ssh");
    cmd.args(crate::hosts::base_args()).args(shared(sock, keep)).args(COMMAND_ONLY).args([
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

/// How a script ended.
enum Ended {
    /// By itself, or with its connection.
    Done(Option<i32>),
    /// Still running when its time was up.
    Late,
    /// It never said anything.
    Silent,
}

/// Read until the end. Whatever arrived before a timeout stays in `buf`.
async fn drain(from: Option<impl AsyncRead + Unpin>, buf: &mut Vec<u8>) {
    let Some(mut from) = from else { return };
    while from.read_buf(buf).await.is_ok_and(|n| n > 0) {}
}

/// Run `script` with `sh -s` on the target, fed on stdin. Its first line of
/// output has to come at once, so a dead connection is noticed early. Returns
/// stdout, stderr and how it ended.
async fn run_once(
    target: &Target,
    sock: &Path,
    keep: bool,
    script: &str,
    limit: Duration,
    first_line: Duration,
) -> Result<(String, String, Ended), Failure> {
    let mut cmd = match target {
        Target::Local => {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-s");
            c
        }
        Target::Ssh(dest) => {
            let mut c = background(dest, sock, keep);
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
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (mut stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let ended = {
        let errors = drain(stderr, &mut err);
        tokio::pin!(errors);
        let work = async {
            if let Some(s) = &mut stdout {
                let first = tokio::time::timeout(first_line, s.read_buf(&mut out)).await;
                if first.is_err() {
                    return Ended::Silent;
                }
            }
            drain(stdout.as_mut(), &mut out).await;
            Ended::Done(None)
        };
        let ended = tokio::time::timeout(limit, async {
            tokio::pin!(work);
            // Both at once: ssh can wait on either pipe. An answer that never
            // comes ends it whatever the errors do.
            tokio::select! {
                ended = &mut work => {
                    if matches!(ended, Ended::Done(_)) {
                        errors.await;
                    }
                    ended
                }
                () = &mut errors => work.await,
            }
        })
        .await;
        ended.unwrap_or(Ended::Late)
    };
    let ended = match ended {
        Ended::Done(_) => Ended::Done(child.wait().await.ok().and_then(|s| s.code())),
        other => other,
    };
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Ok((text(&out), text(&err), ended))
}

/// `run_once`, and once more on a new connection if the shared one is dead:
/// a computer that slept or changed networks leaves those behind.
async fn run_script(
    target: &Target,
    sock: &Path,
    keep: bool,
    script: &str,
    limit: Duration,
) -> Result<(String, Ended), Failure> {
    let mut ran = run_once(target, sock, keep, script, limit, FIRST_LINE).await?;
    if let Target::Ssh(dest) = target
        && matches!(ran.2, Ended::Silent)
        && stop_sharing(dest, sock).await
    {
        ran = run_once(target, sock, keep, script, limit, FIRST_LINE).await?;
    }
    let (out, err, ended) = ran;
    match ended {
        Ended::Silent => Err(Failure::new(
            "Didn't answer in time",
            "The machine didn't say anything for a while, so rounds gave up. Press r to try again.",
        )),
        // ssh's own failures exit 255 and print nothing on stdout.
        Ended::Done(Some(255)) if matches!(target, Target::Ssh(_)) && out.trim().is_empty() => {
            Err(explain_ssh_error(&err))
        }
        ended => Ok((out, ended)),
    }
}

/// The full read-only check. A check that ran out of time returns what it had
/// so far. `keep` leaves the login open for the next one.
pub async fn probe(target: &Target, sock: &Path, keep: bool) -> Result<String, Failure> {
    run_script(target, sock, keep, SCRIPT, PROBE_TIMEOUT).await.map(|(out, _)| out)
}

/// One read-only command for the details view. Its errors are shown too.
pub async fn look(target: &Target, sock: &Path, command: &str) -> Result<String, String> {
    look_for(target, sock, command, LOOK_TIMEOUT).await
}

async fn look_for(target: &Target, sock: &Path, command: &str, limit: Duration) -> Result<String, String> {
    const START: &str = "@@look\n";
    let script = format!(
        "export LC_ALL=C PATH=\"$PATH:/usr/sbin:/sbin:/usr/local/bin:/opt/homebrew/bin\"\necho @@look\n{command} 2>&1\n"
    );
    match run_script(target, sock, true, &script, limit).await {
        Ok((out, ended)) => {
            // Anything before it is the login shell's own talk.
            let mut out = out.split_once(START).map_or(out.as_str(), |(_, o)| o).trim_end().to_string();
            if matches!(ended, Ended::Late) {
                out.push_str(&format!("\n(stopped after {} seconds)", limit.as_secs()));
            }
            Ok(if out.trim().is_empty() { "(nothing to show)".into() } else { out })
        }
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
            c.args(crate::hosts::base_args()).args(shared(sock, true));
            if let Some(cmd) = cmd {
                c.args(COMMAND_ONLY).args(["-t", "--", dest, cmd]);
            } else {
                c.args(["--", dest]);
            }
            c
        }
    }
}

/// Say something to the ssh that holds a machine's shared login.
fn control(dest: &str, sock: &Path, what: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new("ssh");
    cmd.args(crate::hosts::base_args())
        .arg("-o")
        .arg(format!("ControlPath={}/%C", sock.display()))
        .args(["-o", "BatchMode=yes", "-O", what, "--", dest])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

/// Close a machine's shared login, if one is open. Best effort.
pub fn close(dest: &str, sock: &Path) {
    if SHARED {
        let _ = control(dest, sock, "exit").status();
    }
}

/// Give back the local ports your shell forwarded: its login stays open for
/// the checks, and would hold on to them. Best effort.
pub fn release_forwards(dest: &str, sock: &Path) {
    if SHARED {
        let _ = control(dest, sock, "cancel").status();
    }
}

/// Take no more work on a machine's shared login; what runs on it can finish.
/// Returns whether there was one.
async fn stop_sharing(dest: &str, sock: &Path) -> bool {
    SHARED && tokio::process::Command::from(control(dest, sock, "stop")).status().await.is_ok_and(|s| s.success())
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
        let out = probe(&Target::Local, dir.path(), true).await.unwrap();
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
        assert_eq!(look(&Target::Local, dir.path(), "echo hi").await.unwrap(), "hi");
        assert_eq!(look(&Target::Local, dir.path(), "true").await.unwrap(), "(nothing to show)");
        assert!(look(&Target::Local, dir.path(), "ls /nope-rounds").await.unwrap().contains("nope-rounds"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_look_shows_what_it_had() {
        let dir = tempfile::tempdir().unwrap();
        let out = look_for(&Target::Local, dir.path(), "echo first; sleep 20", Duration::from_secs(1)).await.unwrap();
        assert_eq!(out, "first\n(stopped after 1 seconds)");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn silence_is_noticed_early() {
        let dir = tempfile::tempdir().unwrap();
        let run = |script: &'static str| {
            let dir = dir.path().to_path_buf();
            async move {
                let (limit, first) = (Duration::from_secs(10), Duration::from_millis(500));
                run_once(&Target::Local, &dir, true, script, limit, first).await.unwrap()
            }
        };
        assert!(matches!(run("sleep 20").await.2, Ended::Silent));
        let (out, err, ended) = run("echo out; echo err >&2; sleep 1; echo more; exit 3").await;
        assert_eq!((out.as_str(), err.as_str()), ("out\nmore\n", "err\n"));
        assert!(matches!(ended, Ended::Done(Some(3))));
        assert!(matches!(run("exit 0").await.2, Ended::Done(Some(0))));
    }

    #[cfg(unix)]
    #[test]
    fn sockets_go_where_they_fit() {
        let dir = |xdg: Option<&str>, temp: &str| socket_dir(xdg.map(PathBuf::from), temp.into(), 501);
        assert_eq!(dir(Some("/run/user/501"), "/tmp"), Path::new("/run/user/501/rounds"));
        assert_eq!(dir(None, "/tmp"), Path::new("/tmp/rounds-501"));
        // macOS: ssh can't make a socket in here.
        let mac = "/var/folders/zz/zyxvpxvq6csfxvn_n0000000000000/T/";
        assert_eq!(dir(None, mac), Path::new("/tmp/rounds-501"));
        assert_eq!(dir(Some(mac), mac), Path::new("/tmp/rounds-501"));
    }

    #[test]
    fn commands_leave_your_config_extras_out() {
        let args = |c: &std::process::Command| -> Vec<String> {
            c.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
        };
        let target = Target::Ssh("pi".into());
        let fix = args(&interactive(&target, Path::new("/s"), Some("uptime")));
        assert!(fix.contains(&"RemoteCommand=none".into()) && fix.contains(&"ClearAllForwardings=yes".into()));
        // Your own shell keeps them.
        let shell = args(&interactive(&target, Path::new("/s"), None));
        assert!(!shell.iter().any(|a| a.starts_with("RemoteCommand") || a.starts_with("ClearAll")));
        let check = args(background("pi", Path::new("/s"), true).as_std());
        assert!(check.contains(&"RemoteCommand=none".into()) && check.ends_with(&["--".into(), "pi".into()]));
    }
}
