//! Finding the machines: this computer, every machine in your ssh config, the
//! ones on your tailnet and the ones you added in rounds. Nothing to set up.

use std::collections::HashSet;
use std::path::PathBuf;

use crate::checks::{Check, Problem, Report, Severity, System, shell_quote};
use crate::hosts::{self, Host};
use crate::list::{Address, List};
use crate::probe::{Failure, Target};
use crate::tailscale;

/// Where rounds found a machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Local,
    /// A `Host` in this ssh config file.
    Config(PathBuf),
    Tailnet,
    /// Added in rounds, with this address.
    Added(String),
}

impl Source {
    pub fn words(&self) -> String {
        match self {
            Source::Local => "this computer".into(),
            Source::Config(p) => {
                let home = dirs::home_dir().unwrap_or_default();
                match p.strip_prefix(&home) {
                    Ok(rest) => format!("from ~/{}", rest.display()),
                    Err(_) => format!("from {}", p.display()),
                }
            }
            Source::Tailnet => "from Tailscale".into(),
            Source::Added(_) => "added in rounds".into(),
        }
    }
}

/// Git hosting: in many ssh configs, never a machine to check.
const FORGES: [&str; 6] =
    ["github.com", "gitlab.com", "bitbucket.org", "codeberg.org", "ssh.dev.azure.com", "vs-ssh.visualstudio.com"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Not checked yet.
    Waiting,
    Checking,
    /// Checked; its problems are current.
    Checked,
    /// Couldn't be checked.
    Failed(Failure),
    /// Tailscale says it's offline: `offline · 3d ago`.
    Offline(String),
}

#[derive(Debug, Clone)]
pub struct Machine {
    pub name: String,
    pub target: Target,
    /// `this computer`, `nv@10.0.0.2`, `tailscale · linux`.
    pub note: String,
    pub state: State,
    pub problems: Vec<Problem>,
    pub system: Option<System>,
    /// Unix time of the last finished check.
    pub checked_at: Option<i64>,
    /// A machine that's usually asleep (a laptop): offline isn't a problem.
    pub portable: bool,
    pub source: Source,
    /// The last full report, for the machine card.
    pub report: Option<Report>,
}

impl Machine {
    pub fn new(name: impl Into<String>, target: Target, note: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            target,
            note: note.into(),
            state: State::Waiting,
            problems: Vec::new(),
            system: None,
            checked_at: None,
            portable: false,
            source: Source::Local,
            report: None,
        }
    }

    pub fn with_source(mut self, source: Source) -> Self {
        self.source = source;
        self
    }

    /// How to set up this computer's SSH key on the machine: make one if
    /// there is none, then copy it with ssh-copy-id.
    fn key_setup(&self) -> Option<String> {
        let dest = self.dest()?;
        let args: Vec<String> = match &self.source {
            Source::Added(a) => Address::parse(a).map(|a| a.copy_id_args()).unwrap_or_else(|_| vec![dest.into()]),
            _ => vec![dest.into()],
        };
        if cfg!(windows) {
            return key_setup_windows(&args);
        }
        let mut copy = vec!["ssh-copy-id".to_string()];
        if let Some(f) = hosts::config_override() {
            copy.push("-F".into());
            copy.push(shell_quote(&f.to_string_lossy()));
        }
        copy.extend(args.iter().map(|a| shell_quote(a)));
        Some(format!(
            "ls ~/.ssh/id_*.pub >/dev/null 2>&1 || ssh-keygen -t ed25519 -f ~/.ssh/id_ed25519; {}",
            copy.join(" ")
        ))
    }

    /// Connect once in this terminal, to see and accept the host key.
    fn first_connect(&self) -> Option<String> {
        let dest = self.dest()?;
        if cfg!(windows) {
            // PowerShell can drop a `--` before a program's arguments, so
            // a name that looks like an option is never passed at all.
            if dest.starts_with('-') {
                return None;
            }
            let mut cmd = vec!["ssh".to_string()];
            if let Some(f) = hosts::config_override() {
                cmd.push("-F".into());
                cmd.push(ps_quote(&f.to_string_lossy()));
            }
            cmd.extend(["-o".into(), "BatchMode=no".into(), ps_quote(dest), "exit".into()]);
            return Some(cmd.join(" "));
        }
        let mut cmd = vec!["ssh".to_string()];
        if let Some(f) = hosts::config_override() {
            cmd.push("-F".into());
            cmd.push(shell_quote(&f.to_string_lossy()));
        }
        cmd.extend(["-o".into(), "BatchMode=no".into(), "--".into(), shell_quote(dest), "exit".into()]);
        Some(cmd.join(" "))
    }

    pub fn dest(&self) -> Option<&str> {
        match &self.target {
            Target::Ssh(d) => Some(d),
            Target::Local => None,
        }
    }

    /// Why it couldn't be checked, as a row in the list.
    pub fn state_problem(&self) -> Option<Problem> {
        match &self.state {
            State::Failed(f) => {
                let sev = if f.serious { Severity::Critical } else { Severity::Warning };
                let mut explain = f.explain.clone();
                if matches!(self.source, Source::Added(_)) && !f.serious {
                    explain.push_str(" If the address is wrong, press x to remove the machine and a to add it again.");
                }
                let mut p = Problem::new("connection", sev, Check::Connection, f.title.clone()).explain(explain);
                match f.kind {
                    crate::probe::FailKind::Login => {
                        if let Some(cmd) = self.key_setup() {
                            p = p.detail("f sets up your SSH key, s logs in once").fix_here(
                                cmd,
                                "Makes an SSH key on this computer if you don't have one yet (it asks for an optional passphrase), then copies it to the machine. You type the machine's password once; after that rounds checks it with the key.",
                            );
                        }
                    }
                    crate::probe::FailKind::NewHostKey => {
                        if let Some(cmd) = self.first_connect() {
                            p = p.detail("f connects once so you can check its fingerprint").fix_here(
                                cmd,
                                "Connects to the machine in this terminal. ssh shows its fingerprint: type yes only if it matches the machine. If ssh then asks for a password, rounds offers to set up your key next.",
                            );
                        }
                    }
                    _ => {}
                }
                Some(p)
            }
            State::Offline(text) => {
                let (sev, explain) = if self.portable {
                    (
                        Severity::Info,
                        "Tailscale says this machine is offline. It's a laptop or desktop, so it may just be asleep.",
                    )
                } else {
                    (
                        Severity::Warning,
                        "Tailscale says this machine is offline: it may be off, or have lost its network or Tailscale.",
                    )
                };
                Some(Problem::new("offline", sev, Check::Connection, "Offline").detail(text.clone()).explain(explain))
            }
            _ => None,
        }
    }

    /// Worth running the probe on now.
    pub fn probeable(&self) -> bool {
        !matches!(self.state, State::Offline(_))
    }
}

/// Quote a word for PowerShell: safe characters as they are, anything else
/// in single quotes, where nothing is special but a doubled quote.
pub fn ps_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./@:+=,".contains(c)) && !s.starts_with('-') {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

/// Windows has no ssh-copy-id: make a key if there is none, then append the
/// public half to the machine's authorized_keys over ssh, in PowerShell.
fn key_setup_windows(args: &[String]) -> Option<String> {
    if args.last().is_some_and(|a| a.starts_with('-')) {
        return None;
    }
    let mut ssh = vec!["ssh".to_string()];
    if let Some(f) = hosts::config_override() {
        ssh.push("-F".into());
        ssh.push(ps_quote(&f.to_string_lossy()));
    }
    ssh.extend(args.iter().map(|a| if a.starts_with('-') { a.clone() } else { ps_quote(a) }));
    // The remote side: a blank line first in case the file doesn't end in
    // one, and carriage returns from Windows taken out.
    ssh.push(
        "'umask 077; mkdir -p ~/.ssh && echo >> ~/.ssh/authorized_keys && tr -d ''\\r'' >> ~/.ssh/authorized_keys'"
            .into(),
    );
    Some(format!(
        "if (-not (Test-Path $HOME\\.ssh\\id_*.pub)) {{ New-Item -ItemType Directory -Force $HOME\\.ssh | Out-Null; ssh-keygen -t ed25519 -f $HOME\\.ssh\\id_ed25519 }}; Get-Content (Get-Item $HOME\\.ssh\\id_*.pub | Select-Object -First 1) | {}",
        ssh.join(" ")
    ))
}

fn is_forge(h: &Host) -> bool {
    let host = h.hostname.as_deref().unwrap_or(&h.alias).to_ascii_lowercase();
    h.user.as_deref() == Some("git") || FORGES.iter().any(|f| host == *f || host.ends_with(&format!(".{f}")))
}

/// What the machine list says under a config machine's name.
fn note_for(h: &Host) -> String {
    match &h.device {
        Some(d) if h.is_tailnet() => format!("tailscale · {}", d.system()),
        _ => h.address(),
    }
}

pub fn local() -> Machine {
    Machine::new("local", Target::Local, "this computer")
}

/// Is this computer listed? Off with ROUNDS_NO_LOCAL, or when you hid it.
pub fn local_shown(list: &List) -> bool {
    // The checks are a POSIX shell script, which Windows can't run.
    !cfg!(windows) && std::env::var_os("ROUNDS_NO_LOCAL").is_none_or(|v| v.is_empty()) && !list.hidden.contains("local")
}

/// The machine list, in a stable order: this computer, the ssh config's
/// machines in their order, then tailnet machines it doesn't cover.
pub async fn discover() -> Vec<Machine> {
    let list = List::load();
    let mut out = Vec::new();
    if local_shown(&list) {
        out.push(local());
    }
    let scan = hosts::scan();
    let resolved = futures::future::join_all(
        scan.hosts
            .iter()
            .map(|(alias, src)| async move { Host { source: Some(src.clone()), ..hosts::resolve(alias).await } }),
    )
    .await;
    let config: Vec<Host> = resolved.into_iter().filter(|h| !is_forge(h)).collect();
    let tailnet = if tailscale::enabled() {
        match tailscale::status().await {
            Some(tailscale::Status::On(t)) => Some(t),
            _ => None,
        }
    } else {
        None
    };
    out.extend(from_hosts(tailscale::merge(&config, tailnet.as_ref())));
    with_list(out, &list)
}

/// Add the machines you added, and leave out the ones you hid.
pub fn with_list(mut found: Vec<Machine>, list: &List) -> Vec<Machine> {
    found.retain(|m| m.source == Source::Local || !list.hidden.contains(&m.name));
    for e in &list.added {
        if found.iter().any(|m| m.name == e.name) {
            continue;
        }
        let Ok(a) = Address::parse(&e.address) else { continue };
        found.push(
            Machine::new(e.name.clone(), Target::Ssh(a.dest()), e.address.clone())
                .with_source(Source::Added(e.address.clone())),
        );
    }
    found
}

/// Turn the merged host list into machines. Tailnet-only machines are listed
/// when they're yours and run Linux or macOS, the systems rounds checks.
pub fn from_hosts(hosts: Vec<Host>) -> Vec<Machine> {
    let mut taken: HashSet<String> = HashSet::from(["local".to_string()]);
    let mut out = Vec::new();
    for h in hosts {
        if h.is_tailnet() {
            let Some(d) = &h.device else { continue };
            let os = d.os.to_ascii_lowercase();
            if !d.mine || !(os == "linux" || os == "macos") {
                continue;
            }
        }
        let mut name = h.alias.clone();
        if !taken.insert(name.clone()) {
            name = format!("{}-2", h.alias);
            taken.insert(name.clone());
        }
        let source = match &h.source {
            Some(p) => Source::Config(p.clone()),
            None => Source::Tailnet,
        };
        let mut m = Machine::new(name, Target::Ssh(h.dest().to_string()), note_for(&h)).with_source(source);
        if let Some(d) = &h.device {
            m.portable = !d.os.eq_ignore_ascii_case("linux");
            if !d.online {
                m.state = State::Offline(d.offline_text());
            }
        }
        out.push(m);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_key_setup_is_powershell() {
        assert_eq!(ps_quote("pi@10.0.0.7"), "pi@10.0.0.7");
        assert_eq!(ps_quote("it's"), "'it''s'");
        assert_eq!(ps_quote("-oProxyCommand=x"), "'-oProxyCommand=x'");
        let cmd = key_setup_windows(&["-p".into(), "2222".into(), "nv@pi".into()]).unwrap();
        assert!(cmd.starts_with("if (-not (Test-Path $HOME\\.ssh\\id_*.pub))"), "{cmd}");
        assert!(cmd.contains("| ssh -p 2222 nv@pi 'umask 077;"), "{cmd}");
        assert!(cmd.ends_with("tr -d ''\\r'' >> ~/.ssh/authorized_keys'"), "{cmd}");
        assert_eq!(key_setup_windows(&["-oProxyCommand=x".into()]), None);
    }
    use crate::tailscale::Device;

    fn host(alias: &str, hostname: &str, user: Option<&str>) -> Host {
        Host {
            hostname: Some(hostname.into()),
            user: user.map(Into::into),
            source: Some("/c".into()),
            ..Host::new(alias)
        }
    }

    fn tail(name: &str, os: &str, online: bool, mine: bool) -> Host {
        let d = Device {
            name: name.into(),
            dns_name: format!("{name}.t.ts.net"),
            os: os.into(),
            online,
            mine,
            ..Default::default()
        };
        Host { hostname: Some(d.dns_name.clone()), dest: Some(d.dns_name.clone()), device: Some(d), ..Host::new(name) }
    }

    #[test]
    fn leaves_out_git_hosting() {
        assert!(is_forge(&host("gh", "github.com", Some("git"))));
        assert!(is_forge(&host("work-gh", "ssh.github.com", Some("nakul"))));
        assert!(is_forge(&host("gitea", "git.home", Some("git"))));
        assert!(!is_forge(&host("pi", "10.0.0.2", Some("nv"))));
    }

    #[test]
    fn builds_the_list() {
        let ms = from_hosts(vec![
            host("pi", "10.0.0.2", Some("nv")),
            host("local", "127.0.0.1", None),
            tail("media", "linux", true, true),
            tail("attic", "linux", false, true),
            tail("macbook", "macOS", false, true),
            tail("sams-pc", "linux", true, false),
            tail("tv", "windows", true, true),
        ]);
        let names: Vec<_> = ms.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["pi", "local-2", "media", "attic", "macbook"]);
        assert_eq!(ms[0].target, Target::Ssh("pi".into()));
        assert_eq!(ms[0].note, "nv@10.0.0.2");
        assert_eq!(ms[2].target, Target::Ssh("media.t.ts.net".into()));
        assert_eq!(ms[2].note, "tailscale · linux");
        assert_eq!(ms[3].state, State::Offline("offline".into()));
        assert!(!ms[3].probeable() && ms[2].probeable());
        assert!(ms[4].portable && !ms[3].portable);
    }

    #[test]
    fn your_list_adds_and_hides_machines() {
        let dir = std::env::temp_dir().join(format!("rounds-wl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("machines");
        std::fs::write(&path, "pi pi@10.0.0.7\n-web\n-local\nnas nas.lan\n").unwrap();
        let list = List::at(Some(path));
        let found = vec![
            Machine::new("local", Target::Local, "this computer").with_source(Source::Local),
            Machine::new("web", Target::Ssh("web".into()), "").with_source(Source::Config("/c".into())),
            Machine::new("nas", Target::Ssh("nas".into()), "").with_source(Source::Config("/c".into())),
        ];
        let got = with_list(found, &list);
        let names: Vec<_> = got.iter().map(|m| m.name.as_str()).collect();
        // web is hidden, local always stays here, nas is already found.
        assert_eq!(names, ["local", "nas", "pi"]);
        assert_eq!(got[2].source, Source::Added("pi@10.0.0.7".into()));
        std::fs::remove_dir_all(dir).ok();
    }
}
