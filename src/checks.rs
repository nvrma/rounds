//! Turns what the probe printed into a list of problems.
//!
//! Everything here is plain parsing with no I/O, so every check is tested
//! against real output from Linux and macOS.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// How much a problem needs you. Ordered: `Critical` sorts last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

impl Severity {
    pub fn word(self) -> &'static str {
        match self {
            Severity::Critical => "needs you now",
            Severity::Warning => "needs you soon",
            Severity::Info => "good to know",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Disk,
    Updates,
    Reboot,
    Service,
    Container,
    Certificate,
    Connection,
}

impl Check {
    pub fn label(self) -> &'static str {
        match self {
            Check::Disk => "disk",
            Check::Updates => "updates",
            Check::Reboot => "reboot",
            Check::Service => "service",
            Check::Container => "container",
            Check::Certificate => "certificate",
            Check::Connection => "connection",
        }
    }
}

/// A command that puts a problem right. Shown in full before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    pub command: String,
    /// What the command does, in a sentence.
    pub what: String,
    /// Takes the machine or a service away for a while (a reboot, say).
    pub disruptive: bool,
    /// Runs on this computer, not on the machine (setting up a key, say).
    pub here: bool,
    /// Only takes effect on a new login, so rounds logs in again after it.
    pub relogin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Stable within a machine, for ignoring it: `disk:/`, `svc:nginx.service`.
    pub key: String,
    pub severity: Severity,
    pub check: Check,
    pub title: String,
    pub detail: String,
    /// What it means and what to do, in plain words.
    pub explain: String,
    /// Read-only command that shows more, run when you open the details.
    pub look: Option<String>,
    pub fix: Option<Fix>,
}

impl Problem {
    pub(crate) fn new(key: impl Into<String>, severity: Severity, check: Check, title: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            severity,
            check,
            title: title.into(),
            detail: String::new(),
            explain: String::new(),
            look: None,
            fix: None,
        }
    }

    pub(crate) fn detail(mut self, s: impl Into<String>) -> Self {
        self.detail = s.into();
        self
    }

    pub(crate) fn explain(mut self, s: impl Into<String>) -> Self {
        self.explain = s.into();
        self
    }

    pub(crate) fn look(mut self, cmd: impl Into<String>) -> Self {
        self.look = Some(cmd.into());
        self
    }

    pub(crate) fn fix(mut self, command: impl Into<String>, what: impl Into<String>) -> Self {
        self.fix =
            Some(Fix { command: command.into(), what: what.into(), disruptive: false, here: false, relogin: false });
        self
    }

    /// A fix that runs on this computer.
    pub(crate) fn fix_here(mut self, command: impl Into<String>, what: impl Into<String>) -> Self {
        self = self.fix(command, what);
        if let Some(f) = &mut self.fix {
            f.here = true;
        }
        self
    }

    pub(crate) fn relogin(mut self) -> Self {
        if let Some(f) = &mut self.fix {
            f.relogin = true;
        }
        self
    }

    pub(crate) fn disruptive(mut self) -> Self {
        if let Some(f) = &mut self.fix {
            f.disruptive = true;
        }
        self
    }
}

/// The probe's output, split into sections.
#[derive(Debug, Default, Clone)]
pub struct Report {
    sections: HashMap<String, Vec<String>>,
    /// The probe ran to the end.
    pub complete: bool,
    /// The last section it started.
    last: String,
}

impl Report {
    pub fn parse(out: &str) -> Self {
        let mut r = Report::default();
        let mut current: Option<String> = None;
        for line in out.lines() {
            if let Some(name) = line.strip_prefix("@@") {
                let name = name.trim().to_string();
                if name == "end" {
                    r.complete = true;
                    current = None;
                } else {
                    r.sections.entry(name.clone()).or_default();
                    r.last.clone_from(&name);
                    current = Some(name);
                }
                continue;
            }
            if let Some(c) = &current {
                r.sections.entry(c.clone()).or_default().push(line.to_string());
            }
        }
        r
    }

    fn lines(&self, section: &str) -> &[String] {
        self.sections.get(section).map(Vec::as_slice).unwrap_or_default()
    }

    /// `key=value` lines of a section. Later lines win; `has` collects.
    fn values(&self, section: &str) -> BTreeMap<String, String> {
        let mut m = BTreeMap::new();
        for l in self.lines(section) {
            if let Some((k, v)) = l.split_once('=') {
                m.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        m
    }

    /// `kind|a|b|...` lines of a section with this kind, split.
    fn rows<'a>(&'a self, section: &str, kind: &'a str) -> impl Iterator<Item = Vec<&'a str>> + 'a {
        self.lines(section).iter().filter_map(move |l| {
            let mut parts: Vec<&str> = l.split('|').collect();
            (parts.first() == Some(&kind)).then(|| {
                parts.remove(0);
                parts
            })
        })
    }

    /// What the probe was looking at when it stopped.
    fn stopped_at(&self) -> Option<&'static str> {
        Some(match self.last.as_str() {
            "disk" | "readonly" => "the disks",
            "updates" => "OS updates",
            "reboot" => "whether it needs a reboot",
            "services" => "the services",
            "containers" => "the containers",
            "certs" => "the certificates",
            _ => return None,
        })
    }

    /// Commands found on the machine (`has=apt-get` lines).
    pub fn has(&self, cmd: &str) -> bool {
        self.lines("os").iter().any(|l| l.strip_prefix("has=") == Some(cmd))
    }

    pub fn system(&self) -> System {
        let v = self.values("os");
        let num = |k: &str| v.get(k).and_then(|s| s.parse::<i64>().ok());
        System {
            kernel: v.get("kernel").cloned().unwrap_or_default(),
            id: v.get("id").cloned().unwrap_or_default(),
            like: v.get("like").cloned().unwrap_or_default(),
            pretty: v.get("pretty").cloned().unwrap_or_default(),
            host: v.get("host").cloned().unwrap_or_default(),
            now: num("now"),
            boot: num("boot").filter(|b| *b > 0),
            root: num("uid") == Some(0),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct System {
    pub kernel: String,
    pub id: String,
    pub like: String,
    pub pretty: String,
    pub host: String,
    pub now: Option<i64>,
    pub boot: Option<i64>,
    /// rounds logs in as root there.
    pub root: bool,
}

impl System {
    pub fn is_mac(&self) -> bool {
        self.kernel == "Darwin"
    }

    /// `Ubuntu 24.04.1 LTS`, or the kernel when nothing better is known.
    pub fn name(&self) -> &str {
        if self.pretty.trim().is_empty() { &self.kernel } else { &self.pretty }
    }

    pub fn uptime(&self) -> Option<String> {
        Some(span(self.now? - self.boot?))
    }
}

/// `3d`, `5h`, `12m`.
pub fn span(secs: i64) -> String {
    match secs.max(0) {
        s @ 0..3600 => format!("{}m", s / 60),
        s @ 3600..86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

/// Every problem the report shows, most urgent first. `now` is Unix time
/// on this computer, used when the machine didn't say its own.
pub fn problems(r: &Report, now: i64) -> Vec<Problem> {
    let sys = r.system();
    let now = sys.now.unwrap_or(now);
    let mut out = Vec::new();
    out.extend(disks(r));
    out.extend(updates(r, now));
    out.extend(reboot(r, &sys, now));
    out.extend(services(r));
    out.extend(containers(r));
    out.extend(certificates(r, now));
    for p in &mut out {
        if let Some(f) = &mut p.fix {
            f.command = runnable(&f.command, r, &sys);
        }
    }
    if !r.complete {
        let at = r.stopped_at();
        out.push(
            Problem::new("probe", Severity::Warning, Check::Connection, "The check stopped part way")
                .detail(at.map(|a| format!("while looking at {a}")).unwrap_or_default())
                .explain("The machine stopped answering, or something on it took too long, so this list may be missing things. Press r to check again."),
        );
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.severity));
    out
}

/// A fix as this machine can run it. Root needs no sudo, and often has none
/// (Proxmox, Alpine, a small Debian). Without sudo there may be doas.
fn runnable(cmd: &str, r: &Report, sys: &System) -> String {
    let with = match (sys.root, r.has("sudo"), r.has("doas")) {
        (true, ..) => "",
        (false, false, true) => "doas ",
        _ => return cmd.to_string(),
    };
    let own = |c: &str| c.strip_prefix("sudo ").map(|rest| format!("{with}{rest}")).unwrap_or_else(|| c.to_string());
    cmd.split(" && ").map(own).collect::<Vec<_>>().join(" && ")
}

// ---------------------------------------------------------------- coverage

/// How well rounds can check one thing on a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Covered {
    /// Checked.
    Yes,
    /// Doesn't apply here (no containers, say).
    NotHere,
    /// Could be checked, but something is missing: the text says what.
    Missing,
}

/// What rounds could check on a machine, and what it couldn't and why, for
/// the machine card.
pub fn coverage(r: &Report) -> Vec<(Check, Covered, String)> {
    let mut out = Vec::new();
    let n = mounts(r).len();
    out.push((Check::Disk, Covered::Yes, format!("{n} disk{}", if n == 1 { "" } else { "s" })));
    let pm: Vec<&str> =
        [("apt-get", "apt"), ("dnf", "dnf"), ("pacman", "pacman"), ("apk", "apk"), ("brew", "Homebrew")]
            .iter()
            .filter(|(c, _)| r.has(c))
            .map(|(_, n)| *n)
            .collect();
    let mac = r.system().is_mac();
    let blind = r.rows("updates", "nolist").next().is_some();
    match (pm.is_empty(), mac) {
        _ if blind => {
            out.push((Check::Updates, Covered::Missing, format!("{} has no package lists yet", pm.join(", "))));
        }
        (true, false) => out.push((Check::Updates, Covered::NotHere, "no package manager rounds knows".into())),
        (true, true) => out.push((Check::Updates, Covered::Yes, "Software Update".into())),
        (false, _) => {
            let mut s = pm.join(", ");
            if mac {
                s = format!("Software Update, {s}");
            }
            out.push((Check::Updates, Covered::Yes, s));
        }
    }
    out.push((Check::Reboot, Covered::Yes, if mac { "macOS".into() } else { "kernel and packages".into() }));
    let systemd = r.has("systemctl");
    out.push(match (systemd, r.has("brew") && mac) {
        (true, _) => (Check::Service, Covered::Yes, "systemd".into()),
        (false, true) => (Check::Service, Covered::Yes, "Homebrew services".into()),
        _ => (Check::Service, Covered::NotHere, "no systemd".into()),
    });
    let c = r.values("containers");
    out.push(match (c.get("engine").map(String::as_str), c.get("access").map(String::as_str)) {
        (Some(e), _) if e.starts_with("sudo") => (Check::Container, Covered::Yes, "Docker, through sudo".into()),
        (Some("podman"), _) => (Check::Container, Covered::Yes, "Podman".into()),
        (Some(_), _) => (Check::Container, Covered::Yes, "Docker".into()),
        (None, Some("denied")) => {
            (Check::Container, Covered::Missing, "Docker is here, but your account can't use it".into())
        }
        (None, Some("stopped")) => (Check::Container, Covered::NotHere, "Docker isn't running".into()),
        _ => (Check::Container, Covered::NotHere, "no Docker or Podman".into()),
    });
    let certs = r.rows("certs", "cert").count();
    out.push(if !r.has("openssl") {
        (Check::Certificate, Covered::Missing, "openssl isn't installed, so certificates aren't read".into())
    } else if r.values("certs").contains_key("access") {
        (Check::Certificate, Covered::Missing, "Let's Encrypt is here, but reading its certificates takes root".into())
    } else if certs == 0 {
        (Check::Certificate, Covered::NotHere, "none found".into())
    } else {
        (Check::Certificate, Covered::Yes, format!("{certs} found"))
    });
    out
}

// -------------------------------------------------------------------- disk

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub fs: String,
    pub size_k: u64,
    pub avail_k: u64,
    pub percent: u8,
    pub mount: String,
}

/// One line of `df -P -k`. The file system and the mount point may both
/// contain spaces, so the line is read around the `NN%` column.
fn parse_df(line: &str) -> Option<Mount> {
    let t: Vec<&str> = line.split_whitespace().collect();
    let i = t.iter().position(|w| w.len() > 1 && w.ends_with('%') && w[..w.len() - 1].parse::<u8>().is_ok())?;
    if i < 4 || i + 1 >= t.len() {
        return None;
    }
    Some(Mount {
        fs: t[..i - 3].join(" "),
        size_k: t[i - 3].parse().ok()?,
        avail_k: t[i - 1].parse().ok()?,
        percent: t[i].trim_end_matches('%').parse().ok()?,
        mount: t[i + 1..].join(" "),
    })
}

const PSEUDO_FS: [&str; 14] = [
    "tmpfs", "devtmpfs", "overlay", "squashfs", "udev", "devfs", "efivarfs", "none", "shm", "nsfs", "proc", "sysfs",
    "cgroup", "cgroup2",
];
/// These folders and everything in them.
const SKIP_MOUNTS: [&str; 7] = ["/snap", "/run", "/sys", "/proc", "/dev", "/var/lib/docker", "/private/var/vm"];

/// The disks worth watching: real file systems of 1 GiB or more, and `/boot`,
/// which is small and stops kernel updates when it's full. On macOS the
/// sealed system volume is read-only, and the data volume is what fills up,
/// so that one stands for `/`.
pub fn mounts(r: &Report) -> Vec<Mount> {
    let all: Vec<Mount> = r.lines("disk").iter().filter_map(|l| parse_df(l)).collect();
    let read_only = |m: &Mount| m.mount != "/" && r.lines("readonly").contains(&m.mount);
    let mac_data = all.iter().any(|m| m.mount == "/System/Volumes/Data");
    let mut out: Vec<Mount> = all
        .into_iter()
        .filter(|m| !PSEUDO_FS.contains(&m.fs.as_str()) && !m.fs.starts_with("map ") && !m.fs.starts_with("/dev/loop"))
        .filter(|m| !SKIP_MOUNTS.iter().any(|p| Path::new(&m.mount).starts_with(p)))
        .filter(|m| !read_only(m))
        .filter(|m| !(mac_data && m.mount == "/"))
        .filter(|m| m.mount == "/System/Volumes/Data" || !m.mount.starts_with("/System/Volumes/"))
        .filter(|m| m.size_k >= 1024 * 1024 || m.mount == "/boot")
        .map(|mut m| {
            if m.mount == "/System/Volumes/Data" {
                m.mount = "/".into();
            }
            m
        })
        .collect();
    let mut seen = BTreeSet::new();
    out.retain(|m| seen.insert(m.mount.clone()));
    out
}

/// `1.2 GB`, from KiB.
pub fn size(k: u64) -> String {
    let b = k as f64 * 1024.0;
    if b >= 1e12 {
        format!("{:.1} TB", b / 1e12)
    } else if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else {
        format!("{:.0} MB", b / 1e6)
    }
}

/// The cleanup that is always safe: package caches, old logs and image
/// layers no container uses. Only for the disk those live on.
/// The safe cleanup for a full system disk, and what it does in words that
/// match the command exactly.
fn cleanup(r: &Report) -> Option<(String, String)> {
    let mut steps = Vec::new();
    let mut words = Vec::new();
    if r.has("apt-get") {
        steps.push("sudo apt-get clean".to_string());
    } else if r.has("dnf") {
        steps.push("sudo dnf clean packages".to_string());
    } else if r.has("pacman") {
        steps.push("sudo pacman -Sc --noconfirm".to_string());
    }
    if !steps.is_empty() {
        words.push("clears downloaded package files");
    }
    if r.has("journalctl") {
        steps.push("sudo journalctl --vacuum-size=200M".to_string());
        words.push("trims system logs to 200 MB");
    }
    if let Some(engine) = engine(r) {
        steps.push(format!("{engine} image prune -f"));
        words.push("removes untagged container images that nothing uses");
    }
    if steps.is_empty() {
        return None;
    }
    let mut said = words.join(", ");
    if let Some(i) = said.rfind(", ") {
        said.replace_range(i..i + 2, " and ");
    }
    let mut said: Vec<char> = said.chars().collect();
    said[0] = said[0].to_ascii_uppercase();
    let said: String = said.into_iter().collect();
    Some((steps.join(" && "), format!("{said}. Nothing else is deleted.")))
}

fn disks(r: &Report) -> Vec<Problem> {
    let mac = r.system().is_mac();
    let mut out = Vec::new();
    for m in mounts(r) {
        let severity = match m.percent {
            95.. => Severity::Critical,
            88.. => Severity::Warning,
            _ => continue,
        };
        let mut p = Problem::new(format!("disk:{}", m.mount), severity, Check::Disk, format!("{} is {}% full", m.mount, m.percent))
            .detail(format!("{} free of {}", size(m.avail_k), size(m.size_k)))
            .explain(format!(
                "The disk mounted at {} has {} left. When it fills up, databases, logs and updates start failing. The details show which folders take the most space.",
                m.mount,
                size(m.avail_k)
            ))
            // On a big disk du is stopped in time to show what it has so far.
            .look(format!(
                "s=; t=; sudo -n true 2>/dev/null && s='sudo -n'; command -v timeout >/dev/null && t='timeout 50'; \
                 $t $s du -xh -d 1 {mnt} 2>/dev/null | sort -rh | head -20",
                mnt = shell_quote(&m.mount)
            ));
        if m.mount == "/boot" {
            p.explain = format!(
                "/boot holds the kernels, and it has {} left. When it's full, updates fail half way. Old kernels usually fill it up.",
                size(m.avail_k)
            );
            if r.has("apt-get") {
                p = p.fix(
                    "sudo apt-get autoremove --purge",
                    "Removes old kernels and other packages nothing needs any more. apt lists them and asks first.",
                );
            }
        } else if !mac
            && (m.mount == "/" || m.mount == "/var")
            && let Some((cmd, said)) = cleanup(r)
        {
            p = p.fix(cmd, said);
        }
        out.push(p);
    }
    out
}

// ----------------------------------------------------------------- updates

struct Manager {
    name: &'static str,
    label: &'static str,
    fix: &'static str,
    /// Its updates are mostly security fixes even when not marked.
    security_by_default: bool,
    /// Gets fresh package lists, and what that does.
    refresh: (&'static str, &'static str),
}

/// Only the lists: nothing is installed.
const LISTS_ONLY: &str = "Downloads the latest package lists. Nothing is installed.";

const MANAGERS: [Manager; 6] = [
    Manager {
        name: "apt",
        label: "",
        fix: "sudo apt-get update && sudo apt-get -y --with-new-pkgs upgrade",
        security_by_default: false,
        refresh: ("sudo apt-get update", LISTS_ONLY),
    },
    Manager {
        name: "dnf",
        label: "",
        fix: "sudo dnf -y upgrade",
        security_by_default: false,
        refresh: ("sudo dnf makecache", LISTS_ONLY),
    },
    Manager {
        name: "pacman",
        label: "",
        fix: "sudo pacman -Syu --noconfirm",
        security_by_default: false,
        // Fresh lists alone would break the next install on Arch.
        refresh: ("sudo pacman -Syu", "Refreshes the package lists, then shows what it would update and asks first."),
    },
    Manager {
        name: "apk",
        label: "",
        fix: "sudo apk upgrade --update-cache",
        security_by_default: false,
        refresh: ("sudo apk update", LISTS_ONLY),
    },
    Manager {
        name: "softwareupdate",
        label: "macOS ",
        fix: "sudo softwareupdate --install --all",
        security_by_default: true,
        refresh: ("softwareupdate --list", LISTS_ONLY),
    },
    Manager {
        name: "brew",
        label: "Homebrew ",
        fix: "brew upgrade",
        security_by_default: false,
        refresh: ("brew update", LISTS_ONLY),
    },
];

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn updates(r: &Report, now: i64) -> Vec<Problem> {
    let mut out = Vec::new();
    let fetched: HashMap<&str, i64> =
        r.rows("updates", "fetched").filter_map(|p| Some((*p.first()?, p.get(1)?.parse().ok()?))).collect();
    for m in &MANAGERS {
        let pkgs: Vec<(&str, &str)> = r
            .rows("updates", "pkg")
            .filter(|p| p.first() == Some(&m.name))
            .filter_map(|p| Some((*p.get(1)?, p.get(2).copied().unwrap_or_default())))
            .collect();
        let age_days = fetched.get(m.name).map(|t| (now - t) / 86_400);
        if pkgs.is_empty() {
            // A package manager only knows what its last refresh saw, and
            // nothing at all before the first.
            let (title, detail) = if r.rows("updates", "nolist").any(|p| p.first() == Some(&m.name)) {
                ("No package lists yet", "never refreshed".to_string())
            } else if let Some(d) = age_days.filter(|d| *d >= 7) {
                ("Package lists are out of date", format!("last refreshed {d} days ago"))
            } else {
                continue;
            };
            out.push(
                Problem::new(format!("updates:{}:stale", m.name), Severity::Info, Check::Updates, title)
                    .detail(detail)
                    .explain("This machine hasn't looked for updates in a while, so rounds can't tell whether security updates are waiting. The fix makes it look.")
                    .fix(m.refresh.0, m.refresh.1),
            );
            continue;
        }
        let security = if m.security_by_default {
            pkgs.len()
        } else if m.name == "dnf" {
            r.rows("updates", "sec").filter(|p| p.first() == Some(&"dnf")).count().min(pkgs.len())
        } else {
            pkgs.iter().filter(|(_, info)| info.to_ascii_lowercase().contains("security")).count()
        };
        let (severity, title) = if m.name == "softwareupdate" {
            let t = if pkgs.len() == 1 {
                pkgs[0].0.to_string()
            } else {
                plural(pkgs.len(), "macOS update", "macOS updates")
            };
            (Severity::Warning, t)
        } else if security > 0 {
            let mut t = plural(security, "security update", "security updates");
            if pkgs.len() > security {
                t.push_str(&format!(" ({} in all)", pkgs.len()));
            }
            (Severity::Warning, t)
        } else {
            (Severity::Info, plural(pkgs.len(), &format!("{}update", m.label), &format!("{}updates", m.label)))
        };
        let names: Vec<&str> = pkgs.iter().map(|(n, _)| *n).collect();
        let shown = names.iter().take(8).copied().collect::<Vec<_>>().join(", ");
        let more = if names.len() > 8 { format!(" and {} more", names.len() - 8) } else { String::new() };
        let mut explain = format!("Waiting to install: {shown}{more}.");
        if let Some(d) = age_days.filter(|d| *d >= 3) {
            explain.push_str(&format!(" The package lists were last refreshed {d} days ago, so there may be more."));
        }
        if m.name == "softwareupdate" {
            explain.push_str(" Some macOS updates restart the computer when they finish.");
        }
        let what = match m.name {
            "brew" => "Upgrades every outdated Homebrew package.",
            "softwareupdate" => "Installs every waiting macOS update.",
            _ => "Refreshes the package lists and installs every waiting update.",
        };
        out.push(
            Problem::new(format!("updates:{}", m.name), severity, Check::Updates, title)
                .detail(shown.clone() + &more)
                .explain(explain)
                .fix(m.fix, what),
        );
    }
    out
}

fn reboot(r: &Report, sys: &System, now: i64) -> Option<Problem> {
    let v = r.values("reboot");
    if v.get("needed").map(String::as_str) != Some("yes") {
        return None;
    }
    let why: Vec<&str> = r.lines("reboot").iter().filter_map(|l| l.strip_prefix("why=")).collect();
    let up = sys.boot.map(|b| format!("up {}", span(now - b)));
    let detail = match (why.is_empty(), up) {
        (false, Some(u)) => format!("{} · {u}", why.join(", ")),
        (false, None) => why.join(", "),
        (true, Some(u)) => u,
        (true, None) => String::new(),
    };
    Some(
        Problem::new("reboot", Severity::Warning, Check::Reboot, "Needs a reboot")
            .detail(detail)
            .explain("Updates to the kernel or core libraries only take effect after a restart. Until then, the machine still runs the old code. A reboot takes it offline for a minute or two.")
            .fix("sudo reboot", "Restarts the machine now. Everything on it stops until it's back, usually in a minute or two.")
            .disruptive(),
    )
}

// ---------------------------------------------------------------- services

fn services(r: &Report) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for p in r.rows("services", "svc") {
        let (Some(kind), Some(unit)) = (p.first().copied(), p.get(1).copied()) else { continue };
        let desc = p.get(2).copied().unwrap_or_default();
        if unit.is_empty() || !seen.insert(unit.to_string()) {
            continue;
        }
        let q = shell_quote(unit);
        let problem = match kind {
            "failed" => Problem::new(format!("svc:{unit}"), Severity::Critical, Check::Service, format!("{unit} failed"))
                .detail(desc)
                .explain("This service stopped with an error and isn't running. The details show its last log lines, which usually say why.")
                .look(format!("systemctl status --no-pager --full --lines=40 -- {q}"))
                .fix(format!("sudo systemctl restart -- {q}"), "Starts the service again. If the cause is still there, it fails again and the logs say why."),
            "restarting" => Problem::new(format!("svc:{unit}"), Severity::Critical, Check::Service, format!("{unit} keeps restarting"))
                .detail(desc)
                .explain("This service crashes and systemd keeps starting it again. The details show its last log lines, which usually say why.")
                .look(format!("systemctl status --no-pager --full --lines=40 -- {q}"))
                .fix(format!("sudo systemctl restart -- {q}"), "Restarts the service cleanly. If it still crashes, the logs say why."),
            "brew" => Problem::new(format!("svc:{unit}"), Severity::Critical, Check::Service, format!("{unit} failed"))
                .detail("Homebrew service")
                .explain("This Homebrew service exited with an error and isn't running.")
                .look(format!("brew services info {q}"))
                .fix(format!("brew services restart {q}"), "Starts the Homebrew service again."),
            _ => continue,
        };
        out.push(problem);
    }
    out
}

// -------------------------------------------------------------- containers

/// The container command the probe could use, as you'd type it yourself.
fn engine(r: &Report) -> Option<String> {
    let e = r.values("containers").get("engine")?.clone();
    Some(if e.starts_with("sudo") { "sudo docker".into() } else { e })
}

/// `Exited (137) 3 hours ago` → 137.
fn exit_code(status: &str) -> Option<i32> {
    let s = status.strip_prefix("Exited (")?;
    s[..s.find(')')?].parse().ok()
}

fn containers(r: &Report) -> Vec<Problem> {
    let mut out = Vec::new();
    if r.values("containers").get("access").map(String::as_str) == Some("denied") {
        out.push(
            Problem::new("ctr:access", Severity::Info, Check::Container, "Can't see the containers")
                .detail("no permission to use Docker")
                .explain("Docker runs here, but your account on this machine isn't allowed to use it, so rounds can't check the containers. The fix adds your account to the docker group. That lets it run Docker without sudo, which is as powerful as root, so only do it on a machine where your account is an admin anyway.")
                .fix(
                    "sudo usermod -aG docker \"$(id -un)\"",
                    "Adds your account to the docker group. It counts from the next login, so rounds logs in again.",
                )
                .relogin(),
        );
    }
    let Some(engine) = engine(r) else { return out };
    for p in r.rows("containers", "ctr") {
        let [name, state, status, image, ..] = p[..] else { continue };
        let q = shell_quote(name);
        let base = |sev, title: String| {
            Problem::new(format!("ctr:{name}"), sev, Check::Container, title)
                .detail(format!("{image} · {status}"))
                .look(format!("{engine} logs --tail 60 {q} 2>&1"))
                .fix(
                    format!("{engine} restart {q}"),
                    "Restarts the container. If the cause is still there, the logs say why.",
                )
        };
        let problem = if state == "restarting" {
            base(Severity::Critical, format!("{name} keeps restarting")).explain(
                "This container crashes and Docker keeps starting it again. The details show its last log lines.",
            )
        } else if status.contains("(unhealthy)") {
            base(Severity::Critical, format!("{name} is unhealthy"))
                .explain("The container is running, but its own health check says it isn't working.")
        } else if state == "dead" {
            base(Severity::Warning, format!("{name} is dead"))
                .explain("Docker couldn't stop or remove this container cleanly.")
        } else if state == "exited" {
            match exit_code(status) {
                Some(0 | 130 | 143) | None => continue,
                Some(137) => base(Severity::Warning, format!("{name} was killed")).explain(
                    "The container was killed (exit code 137). That usually means it ran out of memory, or didn't stop in time when asked to.",
                ),
                Some(code) => base(Severity::Warning, format!("{name} stopped with an error"))
                    .explain(format!("The container exited with code {code}. The details show its last log lines.")),
            }
        } else {
            continue;
        };
        out.push(problem);
    }
    out
}

// ------------------------------------------------------------ certificates

/// openssl's `notAfter`: `Mar  1 12:00:00 2027 GMT`.
fn parse_openssl_date(s: &str) -> Option<i64> {
    let norm = s.split_whitespace().collect::<Vec<_>>().join(" ");
    chrono::NaiveDateTime::parse_from_str(&norm, "%b %d %H:%M:%S %Y GMT").ok().map(|t| t.and_utc().timestamp())
}

/// The common name from a subject, in OpenSSL 3 (`CN = a.com`), 1.1
/// (`CN=a.com`) or LibreSSL (`/CN=a.com`) form.
fn common_name(subject: &str) -> Option<String> {
    subject
        .split([',', '/'])
        .filter_map(|part| part.split_once('='))
        .find(|(key, value)| key.trim() == "CN" && !value.trim().is_empty())
        .map(|(_, value)| value.trim().to_string())
}

/// When a certificate made to last this long, in days, is close to its end.
/// Most live for months and renew weeks ahead. Some only live for hours or
/// days (Caddy's own, Let's Encrypt's short ones) and renew at a half or two
/// thirds, so for those it's the last quarter that says renewal is failing.
fn cert_urgency(left: i64, life: Option<i64>) -> Option<Severity> {
    const DAY: i64 = 86_400;
    if left <= 0 {
        return Some(Severity::Critical);
    }
    if let Some(life) = life.filter(|l| *l < 30 * DAY) {
        return (left < life / 4).then_some(Severity::Critical);
    }
    // Whole days, rounded: a certificate made for 90 days reads "in 90 days".
    match (left + DAY / 2) / DAY {
        ..=7 => Some(Severity::Critical),
        8..=21 => Some(Severity::Warning),
        _ => None,
    }
}

fn certificates(r: &Report, now: i64) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for p in r.rows("certs", "cert") {
        let [path, end, subject, ..] = p[..] else { continue };
        let Some(end) = parse_openssl_date(end) else { continue };
        let name = common_name(subject).unwrap_or_else(|| path.to_string());
        if !seen.insert((name.clone(), end)) {
            continue;
        }
        let expired = end <= now;
        let life = p.get(3).and_then(|s| parse_openssl_date(s)).map(|start| end - start);
        let Some(severity) = cert_urgency(end - now, life) else { continue };
        let days = (end - now + 43_200).div_euclid(86_400);
        let title = match days {
            _ if expired => format!("Certificate for {name} expired"),
            0 => format!("Certificate for {name} expires today"),
            d => format!("Certificate for {name} expires in {}", plural(d as usize, "day", "days")),
        };
        let when =
            chrono::DateTime::from_timestamp(end, 0).map(|t| t.format("%-d %b %Y").to_string()).unwrap_or_default();
        let detail = match (now - end) / 86_400 {
            _ if !expired => format!("{when} · {path}"),
            0 => format!("today · {path}"),
            ago => format!("{} ago · {path}", plural(ago as usize, "day", "days")),
        };
        let look = if path == "port 443" {
            "openssl s_client -connect 127.0.0.1:443 </dev/null 2>/dev/null | openssl x509 -noout -subject -issuer -dates".to_string()
        } else {
            let q = shell_quote(path);
            format!(
                "sudo -n openssl x509 -noout -subject -issuer -dates -in {q} 2>/dev/null || openssl x509 -noout -subject -issuer -dates -in {q}"
            )
        };
        let mut problem = Problem::new(format!("cert:{path}"), severity, Check::Certificate, title)
            .detail(detail)
            .explain("Once a certificate expires, browsers and apps refuse to connect. Certificates normally renew on their own weeks before this, so renewal is probably failing here.")
            .look(look);
        if let Some(cert) = path.strip_prefix("/etc/letsencrypt/live/").and_then(|p| p.split('/').next()) {
            problem = problem.fix(
                format!("sudo certbot renew --cert-name {}", shell_quote(cert)),
                "Asks Let's Encrypt for a fresh certificate now. If renewal is broken, certbot says why.",
            );
        } else if path.contains("/caddy/") {
            problem =
                problem.fix("sudo systemctl reload caddy", "Reloads Caddy, which renews certificates that are due.");
        }
        out.push(problem);
    }
    out
}

/// Quote for a POSIX shell: plain words stay as they are.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./@:+=,".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_797_400_000; // 16 Dec 2026

    fn report(s: &str) -> Report {
        Report::parse(&format!("{s}\n@@end\n"))
    }

    fn keys(ps: &[Problem]) -> Vec<&str> {
        ps.iter().map(|p| p.key.as_str()).collect()
    }

    #[test]
    fn splits_sections() {
        let r = Report::parse("@@os\nkernel=Linux\nhas=apt-get\nnow=5\n@@disk\nx\n");
        assert!(!r.complete);
        assert_eq!(r.system().kernel, "Linux");
        assert!(r.has("apt-get") && !r.has("dnf"));
        assert_eq!(r.lines("disk"), ["x"]);
        let ps = problems(&r, NOW);
        assert_eq!(keys(&ps), ["probe"]);
        assert!(problems(&report("@@os\nkernel=Linux"), NOW).is_empty());
    }

    #[test]
    fn linux_disks() {
        let r = report(
            "@@os\nkernel=Linux\nhas=apt-get\nhas=journalctl\n@@disk\n\
             tmpfs 16473156 16 16473140 1% /dev/shm\n\
             /dev/vda 41152736 39880000 1272736 97% /\n\
             /dev/sdb1 976284628 860000000 116284628 89% /mnt/media disk\n\
             /dev/sdc 338212 307216 24212 93% /opt/small\n\
             /dev/loop3 66000000 66000000 0 100% /snap/core/1\n\
             overlay 41152736 39880000 1272736 97% /var/lib/docker/overlay2/abc/merged\n\
             /dev/sdd 100000000 10000000 90000000 10% /srv",
        );
        let ps = problems(&r, NOW);
        assert_eq!(keys(&ps), ["disk:/", "disk:/mnt/media disk"]);
        assert_eq!(ps[0].severity, Severity::Critical);
        assert_eq!(ps[0].title, "/ is 97% full");
        assert_eq!(ps[0].detail, "1.3 GB free of 42.1 GB");
        assert_eq!(ps[0].fix.as_ref().unwrap().command, "sudo apt-get clean && sudo journalctl --vacuum-size=200M");
        assert_eq!(ps[1].severity, Severity::Warning);
        assert!(ps[1].fix.is_none());
        assert!(ps[1].look.as_ref().unwrap().contains("'/mnt/media disk'"));
    }

    #[test]
    fn mac_disks_use_the_data_volume() {
        let r = report(
            "@@os\nkernel=Darwin\n@@disk\n\
             /dev/disk3s1s1 482797652 10000000 30000000 25% /\n\
             devfs 199 199 0 100% /dev\n\
             /dev/disk3s6 482797652 2097152 30000000 7% /System/Volumes/VM\n\
             /dev/disk3s5 482797652 440000000 30000000 94% /System/Volumes/Data\n\
             map auto_home 0 0 0 100% /System/Volumes/Data/home",
        );
        let m = mounts(&r);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].mount, "/");
        assert_eq!(m[0].percent, 94);
        let ps = problems(&r, NOW);
        assert_eq!(ps[0].title, "/ is 94% full");
        assert!(ps[0].fix.is_none(), "no cleanup command on macOS");
    }

    #[test]
    fn apt_updates() {
        let r = report(&format!(
            "@@os\nkernel=Linux\n@@updates\nfetched|apt|{}\n\
             pkg|apt|openssl|3.0.13-0ubuntu3.5 Ubuntu:24.04/noble-security [amd64]\n\
             pkg|apt|libssl3t64|3.0.13-0ubuntu3.5 Ubuntu:24.04/noble-security, Ubuntu:24.04/noble-updates [amd64]\n\
             pkg|apt|vim|2:9.1.0016-1ubuntu7.6 Ubuntu:24.04/noble-updates [amd64]",
            NOW - 5 * 86_400
        ));
        let ps = problems(&r, NOW);
        assert_eq!(keys(&ps), ["updates:apt"]);
        assert_eq!(ps[0].severity, Severity::Warning);
        assert_eq!(ps[0].title, "2 security updates (3 in all)");
        assert_eq!(ps[0].detail, "openssl, libssl3t64, vim");
        assert!(ps[0].explain.contains("5 days ago"));
        assert!(ps[0].fix.as_ref().unwrap().command.starts_with("sudo apt-get update && "));
    }

    #[test]
    fn plain_updates_are_info_and_stale_lists_are_noticed() {
        let r =
            report("@@updates\npkg|apt|vim|2:9.1 Ubuntu:24.04/noble-updates [amd64]\npkg|brew|git|\npkg|brew|node|");
        let ps = problems(&r, NOW);
        let titles: Vec<_> = ps.iter().map(|p| (p.title.as_str(), p.severity)).collect();
        assert_eq!(titles, [("1 update", Severity::Info), ("2 Homebrew updates", Severity::Info)]);

        let stale = report(&format!("@@updates\nfetched|apt|{}", NOW - 30 * 86_400));
        let ps = problems(&stale, NOW);
        assert_eq!(keys(&ps), ["updates:apt:stale"]);
        assert_eq!(ps[0].detail, "last refreshed 30 days ago");
        assert!(problems(&report(&format!("@@updates\nfetched|apt|{}", NOW - 3600)), NOW).is_empty());
    }

    #[test]
    fn dnf_and_macos_updates() {
        let r = report(
            "@@updates\npkg|dnf|kernel.x86_64|updates\npkg|dnf|curl.x86_64|updates\nsec|dnf|curl-8.6-1.fc40.x86_64",
        );
        assert_eq!(problems(&r, NOW)[0].title, "1 security update (2 in all)");
        let r = report("@@updates\npkg|softwareupdate|macOS Sequoia 15.2|");
        let p = &problems(&r, NOW)[0];
        assert_eq!((p.title.as_str(), p.severity), ("macOS Sequoia 15.2", Severity::Warning));
        assert!(p.fix.as_ref().unwrap().command.contains("softwareupdate"));
    }

    #[test]
    fn reboot_needed() {
        let r = report(&format!(
            "@@os\nnow={NOW}\nboot={}\n@@reboot\nneeded=yes\nwhy=linux-image-6.8.0-50-generic\nwhy=libc6",
            NOW - 40 * 86_400
        ));
        let ps = problems(&r, NOW);
        assert_eq!(ps[0].title, "Needs a reboot");
        assert_eq!(ps[0].detail, "linux-image-6.8.0-50-generic, libc6 · up 40d");
        assert!(ps[0].fix.as_ref().unwrap().disruptive);
        assert!(problems(&report("@@reboot\n"), NOW).is_empty());
    }

    #[test]
    fn failed_and_restarting_services() {
        let r = report(
            "@@services\nsvc|failed|nginx.service|A high performance web server\n\
             svc|restarting|immich.service|Immich\nsvc|failed|nginx.service|dup\nsvc|brew|postgresql@16|exited with an error",
        );
        let ps = problems(&r, NOW);
        assert_eq!(keys(&ps), ["svc:nginx.service", "svc:immich.service", "svc:postgresql@16"]);
        assert_eq!(ps[0].fix.as_ref().unwrap().command, "sudo systemctl restart -- nginx.service");
        assert_eq!(ps[1].title, "immich.service keeps restarting");
        assert_eq!(ps[2].fix.as_ref().unwrap().command, "brew services restart postgresql@16");
    }

    #[test]
    fn containers_that_need_you() {
        let r = report(
            "@@containers\nengine=sudo -n docker\n\
             ctr|web|running|Up 3 days|nginx:1.27\n\
             ctr|db|running|Up 2 hours (unhealthy)|postgres:16\n\
             ctr|loop|restarting|Restarting (1) 5 seconds ago|app:latest\n\
             ctr|job|exited|Exited (0) 2 days ago|backup:1\n\
             ctr|stopped|exited|Exited (143) 2 days ago|x:1\n\
             ctr|crash|exited|Exited (2) 1 hour ago|worker:2\n\
             ctr|oom|exited|Exited (137) 1 hour ago|big:1",
        );
        let ps = problems(&r, NOW);
        assert_eq!(keys(&ps), ["ctr:db", "ctr:loop", "ctr:crash", "ctr:oom"]);
        assert_eq!(ps[0].title, "db is unhealthy");
        assert_eq!(ps[1].fix.as_ref().unwrap().command, "sudo docker restart loop");
        assert_eq!(ps[2].title, "crash stopped with an error");
        assert_eq!(ps[3].title, "oom was killed");
        let denied = problems(&report("@@containers\naccess=denied"), NOW);
        assert_eq!(keys(&denied), ["ctr:access"]);
    }

    #[test]
    fn certificates_close_to_expiry() {
        let r = report(
            "@@certs\n\
             cert|/etc/letsencrypt/live/example.com/cert.pem|Dec 20 10:00:00 2026 GMT|CN = example.com\n\
             cert|port 443|Dec 20 10:00:00 2026 GMT|CN=example.com\n\
             cert|/var/lib/caddy/.local/share/caddy/certificates/x/a.com/a.com.crt|Jan  2 00:00:00 2027 GMT|/CN=a.com\n\
             cert|/etc/ssl/old.pem|Dec  1 00:00:00 2026 GMT|C = US, O = Old, CN = old.example\n\
             cert|/etc/ssl/fine.pem|Jun  1 00:00:00 2027 GMT|CN = fine.example\n\
             cert|/etc/ssl/junk.pem|not a date|CN = junk",
        );
        let ps = problems(&r, NOW);
        let titles: Vec<_> = ps.iter().map(|p| p.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Certificate for example.com expires in 4 days",
                "Certificate for old.example expired",
                "Certificate for a.com expires in 17 days"
            ]
        );
        assert_eq!(ps[0].fix.as_ref().unwrap().command, "sudo certbot renew --cert-name example.com");
        assert!(ps[1].fix.is_none());
        assert!(ps[1].detail.starts_with("15 days ago"));
        assert_eq!(ps[2].fix.as_ref().unwrap().command, "sudo systemctl reload caddy");
    }

    #[test]
    fn helpers() {
        assert_eq!(parse_openssl_date("Mar  1 12:00:00 2027 GMT"), Some(1_803_902_400));
        assert_eq!(common_name("subject=/C=US/CN=x.io/O=y"), Some("x.io".into()));
        assert_eq!(common_name("O = y"), None);
        assert_eq!(exit_code("Exited (137) 1 hour ago"), Some(137));
        assert_eq!(exit_code("Up 2 days"), None);
        assert_eq!(shell_quote("nginx.service"), "nginx.service");
        assert_eq!(shell_quote("it's here"), r"'it'\''s here'");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(size(1_272_736), "1.3 GB");
        assert_eq!(span(90_000), "1d");
        assert!(parse_df("Filesystem 1024-blocks Used Available Capacity Mounted on").is_none());
    }

    #[test]
    fn coverage_says_what_was_and_wasnt_checked() {
        let r = report(
            "@@os\nkernel=Linux\nhas=apt-get\nhas=systemctl\n@@disk\n/dev/sda 100 10 90 10% /\n@@containers\naccess=denied",
        );
        let c = coverage(&r);
        let find = |k: Check| c.iter().find(|(x, _, _)| *x == k).unwrap();
        assert_eq!(find(Check::Updates).1, Covered::Yes);
        assert_eq!(find(Check::Service).2, "systemd");
        assert_eq!(find(Check::Container).1, Covered::Missing);
        assert_eq!(find(Check::Certificate).1, Covered::Missing, "no openssl");
        let bare = coverage(&report("@@os\nkernel=Linux"));
        assert!(bare.iter().any(|(k, c, _)| *k == Check::Updates && *c == Covered::NotHere));
    }

    #[test]
    fn the_disk_fix_says_what_it_runs() {
        let r = report("@@os\nkernel=Linux\nhas=apt-get\n@@disk\n/dev/sda 41152736 40740000 412736 99% /");
        let fix = disks(&r)[0].fix.clone().unwrap();
        assert_eq!(fix.command, "sudo apt-get clean");
        assert_eq!(fix.what, "Clears downloaded package files. Nothing else is deleted.");
        let r = report(
            "@@os\nkernel=Linux\nhas=apt-get\nhas=journalctl\n@@containers\nengine=docker\n@@disk\n/dev/sda 41152736 40740000 412736 99% /",
        );
        let fix = disks(&r)[0].fix.clone().unwrap();
        assert!(fix.what.contains(", trims system logs to 200 MB and removes"), "{}", fix.what);
    }

    #[test]
    fn no_lists_is_not_no_updates() {
        let r = report("@@os\nhas=dnf\n@@updates\nnolist|dnf\nfetched|dnf|");
        let ps = problems(&r, NOW);
        assert_eq!(keys(&ps), ["updates:dnf:stale"]);
        assert_eq!(ps[0].title, "No package lists yet");
        assert_eq!(ps[0].fix.as_ref().unwrap().command, "sudo dnf makecache");
        let c = coverage(&r);
        assert_eq!(c.iter().find(|(k, _, _)| *k == Check::Updates).unwrap().1, Covered::Missing);
        // Arch has no refresh on its own: that would be half an upgrade.
        let r = report("@@os\nhas=pacman\n@@updates\nnolist|pacman");
        assert_eq!(problems(&r, NOW)[0].fix.as_ref().unwrap().command, "sudo pacman -Syu");
    }

    #[test]
    fn fixes_run_with_what_the_machine_has() {
        let command = |os: &str| {
            let r = report(&format!(
                "@@os\nkernel=Linux\nhas=apt-get\nhas=journalctl\n{os}\n@@disk\n/dev/sda 41152736 40740000 412736 99% /"
            ));
            problems(&r, NOW)[0].fix.clone().unwrap().command
        };
        assert_eq!(command("uid=1000\nhas=sudo"), "sudo apt-get clean && sudo journalctl --vacuum-size=200M");
        // Proxmox and small images log in as root and have no sudo.
        assert_eq!(command("uid=0"), "apt-get clean && journalctl --vacuum-size=200M");
        assert_eq!(command("uid=0\nhas=sudo"), "apt-get clean && journalctl --vacuum-size=200M");
        assert_eq!(command("uid=1000\nhas=doas"), "doas apt-get clean && doas journalctl --vacuum-size=200M");
        // An older report doesn't say.
        assert!(command("").starts_with("sudo "));
    }

    #[test]
    fn disks_that_are_full_on_purpose_or_hide_behind_a_name() {
        let r = report(
            "@@os\nkernel=Linux\nhas=apt-get\n@@disk\n\
             /dev/sr0 5000000 5000000 0 100% /media/cdrom\n\
             /dev/sdb1 50000000 49000000 1000000 98% /devdata\n\
             /dev/sdb2 50000000 49000000 1000000 98% /run/media/usb\n\
             /dev/sda1 482922 460000 0 100% /boot\n\
             /dev/sda2 41152736 39880000 1272736 97% /\n\
             @@readonly\n/media/cdrom\n/",
        );
        let ps = problems(&r, NOW);
        assert_eq!(keys(&ps), ["disk:/devdata", "disk:/boot", "disk:/"]);
        assert_eq!(ps[1].fix.as_ref().unwrap().command, "sudo apt-get autoremove --purge");
    }

    #[test]
    fn a_check_that_stops_says_where() {
        let r = Report::parse("@@os\nkernel=Linux\n@@updates\n@@reboot\n@@services\n@@containers\nengine=docker\n");
        let ps = problems(&r, NOW);
        assert_eq!(keys(&ps), ["probe"]);
        assert_eq!(ps[0].detail, "while looking at the containers");
    }

    #[test]
    fn short_certificates_get_time_to_renew() {
        const HOUR: i64 = 3600;
        const DAY: i64 = 24 * HOUR;
        // Caddy's own certificates last 12 hours, and are never far from it.
        assert_eq!(cert_urgency(5 * HOUR, Some(12 * HOUR)), None);
        assert_eq!(cert_urgency(2 * HOUR, Some(12 * HOUR)), Some(Severity::Critical));
        // Let's Encrypt's six-day ones renew half way.
        assert_eq!(cert_urgency(3 * DAY, Some(160 * HOUR)), None);
        assert_eq!(cert_urgency(DAY, Some(160 * HOUR)), Some(Severity::Critical));
        assert_eq!(cert_urgency(20 * DAY, Some(90 * DAY)), Some(Severity::Warning));
        assert_eq!(cert_urgency(5 * DAY, None), Some(Severity::Critical));
        assert_eq!(cert_urgency(-5, Some(12 * HOUR)), Some(Severity::Critical));
        assert_eq!(common_name("O = CNN Ltd, CN = news.example"), Some("news.example".into()));
    }

    #[test]
    fn coverage_is_honest_about_what_it_cant_read() {
        let find = |s: &str, k: Check| coverage(&report(s)).into_iter().find(|(x, _, _)| *x == k).unwrap();
        assert_eq!(find("@@os\nhas=openssl\n@@certs\naccess=denied", Check::Certificate).1, Covered::Missing);
        assert_eq!(find("@@containers\naccess=stopped", Check::Container).2, "Docker isn't running");
    }
}
