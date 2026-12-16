//! Finding the machines: this computer, every machine in your ssh config and
//! the ones on your tailnet. Nothing to set up.

use std::collections::HashSet;

use crate::checks::{Check, Problem, Severity, System};
use crate::hosts::{self, Host};
use crate::probe::{Failure, Target};
use crate::tailscale;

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
        }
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
                Some(Problem::new("connection", sev, Check::Connection, f.title.clone()).explain(f.explain.clone()))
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

/// The machine list, in a stable order: this computer, the ssh config's
/// machines in their order, then tailnet machines it doesn't cover.
pub async fn discover() -> Vec<Machine> {
    let mut out = Vec::new();
    if std::env::var_os("ROUNDS_NO_LOCAL").is_none_or(|v| v.is_empty()) {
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
    out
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
        let mut m = Machine::new(name, Target::Ssh(h.dest().to_string()), note_for(&h));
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
}
