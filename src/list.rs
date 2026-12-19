//! Machines you add yourself, and the ones you hide, kept in
//! `~/.config/rounds/machines`. It's plain text, so you can edit it too:
//!
//! ```text
//! # name    address
//! pi        nv@10.0.0.2
//! nas       nakul@nas.local:2222
//! -printer
//! ```
//!
//! `name address` adds a machine. `-name` hides a machine that rounds found
//! by itself, in `~/.ssh/config` or on Tailscale.

use std::collections::BTreeSet;
use std::path::PathBuf;

const HEADER: &str = "\
# rounds machines. Edit by hand, or use `a` and `x` in rounds.
#   name  address      adds a machine: address is user@host, user@host:port
#                      or a Host from ~/.ssh/config
#   -name              hides a machine rounds found by itself
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// As you typed it: `nv@10.0.0.2:2222`.
    pub address: String,
}

#[derive(Debug, Default)]
pub struct List {
    pub added: Vec<Entry>,
    pub hidden: BTreeSet<String>,
    path: Option<PathBuf>,
    /// The file as it was, so comments and order survive a change.
    lines: Vec<String>,
}

/// `~/.config/rounds`, or under `$XDG_CONFIG_HOME`; `%APPDATA%\rounds` on
/// Windows.
pub fn config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return dirs::config_dir().map(|d| d.join("rounds"));
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))?;
    Some(base.join("rounds"))
}

pub fn default_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ROUNDS_MACHINES_FILE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    config_dir().map(|d| d.join("machines"))
}

/// A name for the machine list: letters, digits, `.`, `_` and `-`.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Give it a name.".into());
    }
    if name.chars().count() > 32 {
        return Err("Keep the name to 32 characters.".into());
    }
    if name.starts_with('-') || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        return Err("Use only letters, digits, dots, dashes and underscores in the name.".into());
    }
    Ok(())
}

/// What ssh needs to reach the machine, split up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

impl Address {
    /// `user@host:port`, `user@[::1]:2222`, `host`, or `ssh://user@host:port`.
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.is_empty() {
            return Err("Type the machine's address, like nv@10.0.0.2.".into());
        }
        if s.starts_with('-') || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("An address has no spaces and doesn't start with a dash.".into());
        }
        let s = s.strip_prefix("ssh://").unwrap_or(s).trim_end_matches('/');
        let (user, rest) = match s.rsplit_once('@') {
            Some((u, r)) => (Some(u.to_string()), r),
            None => (None, s),
        };
        if user.as_deref().is_some_and(|u| u.is_empty() || u.contains(':')) {
            return Err("The part before @ should be your login name on that machine.".into());
        }
        let (host, port) = if let Some(r) = rest.strip_prefix('[') {
            let (h, after) = r.split_once(']').ok_or("A [ in the address needs its ].")?;
            match after.strip_prefix(':') {
                Some(p) => (h.to_string(), Some(p)),
                None if after.is_empty() => (h.to_string(), None),
                None => return Err("After ] only :port can follow.".into()),
            }
        } else if rest.matches(':').count() == 1 {
            let (h, p) = rest.split_once(':').unwrap_or((rest, ""));
            (h.to_string(), Some(p))
        } else {
            (rest.to_string(), None)
        };
        if host.is_empty() {
            return Err("The address needs a host name or IP after the @.".into());
        }
        let port = match port {
            None => None,
            Some(p) => match p.parse::<u16>() {
                Ok(n) if n > 0 => Some(n),
                _ => return Err("The port after : should be a number from 1 to 65535.".into()),
            },
        };
        Ok(Self { user, host, port })
    }

    fn host_part(&self) -> String {
        if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() }
    }

    fn login(&self) -> String {
        match &self.user {
            Some(u) => format!("{u}@{}", self.host),
            None => self.host.clone(),
        }
    }

    /// The destination to hand `ssh`. A port needs the `ssh://` form.
    pub fn dest(&self) -> String {
        match self.port.filter(|p| *p != 22) {
            Some(p) => {
                let user = self.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
                format!("ssh://{user}{}:{p}", self.host_part())
            }
            None => self.login(),
        }
    }

    /// Arguments for `ssh-copy-id`, which takes the port as `-p`.
    pub fn copy_id_args(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(p) = self.port.filter(|p| *p != 22) {
            v.push("-p".into());
            v.push(p.to_string());
        }
        v.push(self.login());
        v
    }

    /// A first guess at a name: `pi` for `nv@pi.local`, the IP for an IP.
    pub fn suggested_name(&self) -> String {
        let h = self.host.trim_end_matches('.');
        let is_ip = h.contains(':') || h.chars().all(|c| c.is_ascii_digit() || c == '.');
        // An IP says little, so a user like `pi` makes a better name.
        let user = self.user.as_deref().filter(|u| !matches!(*u, "root" | "admin" | "ubuntu" | "debian" | "ec2-user"));
        let name = match (is_ip, user) {
            (true, Some(u)) => u.to_string(),
            (true, None) => h.replace(':', "-"),
            (false, _) => h.split('.').next().unwrap_or(h).to_string(),
        };
        let name: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')).collect();
        let name = name.trim_start_matches('-').chars().take(32).collect::<String>();
        if name.is_empty() { "machine".into() } else { name }
    }
}

impl List {
    pub fn load() -> Self {
        Self::at(default_path())
    }

    pub fn at(path: Option<PathBuf>) -> Self {
        let text = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let mut list = Self { path, lines: text.lines().map(String::from).collect(), ..Default::default() };
        for line in &list.lines {
            let line = line.split('#').next().unwrap_or("").trim();
            if let Some(name) = line.strip_prefix('-') {
                let name = name.trim();
                if !name.is_empty() {
                    list.hidden.insert(name.to_string());
                }
                continue;
            }
            let mut words = line.split_whitespace();
            if let (Some(name), Some(address)) = (words.next(), words.next())
                && check_name(name).is_ok()
                && Address::parse(address).is_ok()
                && !list.added.iter().any(|e| e.name == name)
            {
                list.added.push(Entry { name: name.into(), address: address.into() });
            }
        }
        list
    }

    pub fn path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }

    pub fn is_added(&self, name: &str) -> bool {
        self.added.iter().any(|e| e.name == name)
    }

    /// Add a machine. `taken` are names already in use.
    pub fn add(&mut self, name: &str, address: &str, taken: &[String]) -> Result<(), String> {
        check_name(name)?;
        Address::parse(address)?;
        if self.is_added(name) || taken.iter().any(|t| t == name) {
            return Err(format!("There's already a machine called {name}. Pick another name."));
        }
        let was_hidden = self.hidden.remove(name);
        if was_hidden {
            self.drop_line(|l| l.strip_prefix('-').map(str::trim) == Some(name));
        }
        self.added.push(Entry { name: name.into(), address: address.trim().into() });
        self.lines.push(format!("{name:<10} {}", address.trim()));
        self.save().map_err(|e| format!("Couldn't save the machine list: {e}"))
    }

    /// Take a machine off rounds' list: forget one you added, hide one that
    /// rounds found. Returns true when it was one you added.
    pub fn remove(&mut self, name: &str) -> Result<bool, String> {
        let added = self.is_added(name);
        if added {
            self.added.retain(|e| e.name != name);
            self.drop_line(|l| l.split_whitespace().next() == Some(name));
        } else if self.hidden.insert(name.to_string()) {
            self.lines.push(format!("-{name}"));
        }
        self.save().map_err(|e| format!("Couldn't save the machine list: {e}"))?;
        Ok(added)
    }

    /// Show a hidden machine again. Returns false when it wasn't hidden.
    pub fn unhide(&mut self, name: &str) -> Result<bool, String> {
        if !self.hidden.remove(name) {
            return Ok(false);
        }
        self.drop_line(|l| l.strip_prefix('-').map(str::trim) == Some(name));
        self.save().map_err(|e| format!("Couldn't save the machine list: {e}"))?;
        Ok(true)
    }

    fn drop_line(&mut self, is_it: impl Fn(&str) -> bool) {
        self.lines.retain(|l| !is_it(l.split('#').next().unwrap_or("").trim()));
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut text = String::new();
        if !self.lines.iter().any(|l| l.starts_with('#')) {
            text.push_str(HEADER);
        }
        for l in &self.lines {
            text.push_str(l);
            text.push('\n');
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_addresses() {
        let a = Address::parse("nv@10.0.0.2").unwrap();
        assert_eq!((a.dest(), a.suggested_name()), ("nv@10.0.0.2".into(), "nv".into()));
        assert_eq!(Address::parse("root@10.0.0.2").unwrap().suggested_name(), "10.0.0.2");
        let a = Address::parse("nakul@nas.local:2222").unwrap();
        assert_eq!(a.dest(), "ssh://nakul@nas.local:2222");
        assert_eq!(a.copy_id_args(), ["-p", "2222", "nakul@nas.local"]);
        assert_eq!(a.suggested_name(), "nas");
        let a = Address::parse("root@[fd7a::1]:22").unwrap();
        assert_eq!((a.host.as_str(), a.dest()), ("fd7a::1", "root@fd7a::1".into()));
        assert_eq!(Address::parse("pi").unwrap().dest(), "pi");
        assert_eq!(Address::parse("ssh://me@box:2200").unwrap().dest(), "ssh://me@box:2200");
        for bad in ["", "-oProxyCommand=x", "a b", "nv@", "nv@host:99999", "nv@host:x", "@host"] {
            assert!(Address::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn checks_names() {
        assert!(check_name("pi-4.home").is_ok());
        for bad in ["", "-x", "a b", "a/b", &"x".repeat(33)] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn adds_hides_and_keeps_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("machines");
        std::fs::write(&path, "# mine\npi nv@10.0.0.2  # the pi\n-printer\n").unwrap();
        let mut l = List::at(Some(path.clone()));
        assert_eq!(l.added, [Entry { name: "pi".into(), address: "nv@10.0.0.2".into() }]);
        assert!(l.hidden.contains("printer"));
        assert!(l.add("pi", "x@y", &[]).is_err());
        assert!(l.add("web", "x@y", &["web".into()]).is_err());
        l.add("nas", "nakul@nas.local:2222", &[]).unwrap();
        assert!(!l.remove("old-vps").unwrap());
        assert!(l.remove("pi").unwrap());
        assert!(l.unhide("printer").unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "# mine\nnas        nakul@nas.local:2222\n-old-vps\n");
        let again = List::at(Some(path));
        assert_eq!(again.added.len(), 1);
        assert!(again.hidden.contains("old-vps"));
    }

    #[test]
    fn a_new_file_explains_itself() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rounds").join("machines");
        List::at(Some(path.clone())).add("pi", "nv@pi.local", &[]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# rounds machines"));
        assert!(text.ends_with("pi         nv@pi.local\n"));
    }
}
