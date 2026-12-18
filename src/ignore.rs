//! Problems you set aside, kept between runs in `~/.config/rounds/ignored`.
//!
//! One `machine<TAB>problem` per line ignores a problem for good.
//! `machine<TAB>problem<TAB>until=<unix time>` puts it off until then
//! (`z`, "later"); the line goes away once that time has passed.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// How long "later" puts a problem off.
pub const LATER: i64 = 24 * 60 * 60;

#[derive(Debug, Default)]
pub struct Ignored {
    /// None: for good. Some(t): until Unix time t.
    set: BTreeMap<(String, String), Option<i64>>,
    path: Option<PathBuf>,
}

fn default_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ROUNDS_IGNORE_FILE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    crate::list::config_dir().map(|d| d.join("ignored"))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Ignored {
    pub fn load() -> Self {
        Self::at(default_path())
    }

    pub fn at(path: Option<PathBuf>) -> Self {
        let mut set = BTreeMap::new();
        let t = now();
        if let Some(text) = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
            for line in text.lines() {
                let mut parts = line.split('\t');
                let (Some(m), Some(k)) = (parts.next(), parts.next()) else { continue };
                let until = parts.next().and_then(|u| u.strip_prefix("until=")).and_then(|u| u.parse::<i64>().ok());
                if until.is_some_and(|u| u <= t) {
                    continue;
                }
                set.insert((m.to_string(), k.to_string()), until);
            }
        }
        Self { set, path }
    }

    fn get(&self, machine: &str, key: &str) -> Option<Option<i64>> {
        self.set.get(&(machine.to_string(), key.to_string())).copied()
    }

    /// Set aside right now: ignored for good, or put off until later.
    pub fn contains(&self, machine: &str, key: &str) -> bool {
        match self.get(machine, key) {
            Some(None) => true,
            Some(Some(until)) => until > now(),
            None => false,
        }
    }

    /// When a problem put off with "later" comes back, if it was.
    pub fn until(&self, machine: &str, key: &str) -> Option<i64> {
        self.get(machine, key).flatten().filter(|u| *u > now())
    }

    /// How many problems are set aside now.
    pub fn len(&self) -> usize {
        let t = now();
        self.set.values().filter(|u| u.is_none_or(|u| u > t)).count()
    }

    /// Ignore it for good, or bring it back. Returns whether it is now set aside.
    pub fn toggle(&mut self, machine: &str, key: &str) -> std::io::Result<bool> {
        let k = (machine.to_string(), key.to_string());
        let aside = if self.contains(machine, key) {
            self.set.remove(&k);
            false
        } else {
            self.set.insert(k, None);
            true
        };
        self.save()?;
        Ok(aside)
    }

    /// Put it off until `until`, or bring it back if it's already set aside.
    /// Returns whether it is now set aside.
    pub fn later(&mut self, machine: &str, key: &str, until: i64) -> std::io::Result<bool> {
        let k = (machine.to_string(), key.to_string());
        let aside = if self.contains(machine, key) {
            self.set.remove(&k);
            false
        } else {
            self.set.insert(k, Some(until));
            true
        };
        self.save()?;
        Ok(aside)
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let t = now();
        let text: String = self
            .set
            .iter()
            .filter_map(|((m, k), until)| match until {
                None => Some(format!("{m}\t{k}\n")),
                Some(u) if *u > t => Some(format!("{m}\t{k}\tuntil={u}\n")),
                Some(_) => None,
            })
            .collect();
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_between_runs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/ignored");
        let mut ig = Ignored::at(Some(path.clone()));
        assert!(ig.toggle("pi", "updates:apt").unwrap());
        assert!(ig.toggle("nas", "disk:/mnt/media disk").unwrap());
        let again = Ignored::at(Some(path.clone()));
        assert!(again.contains("pi", "updates:apt") && again.contains("nas", "disk:/mnt/media disk"));
        assert_eq!(again.len(), 2);
        let mut ig = again;
        assert!(!ig.toggle("pi", "updates:apt").unwrap());
        assert!(!Ignored::at(Some(path)).contains("pi", "updates:apt"));
    }

    #[test]
    fn later_comes_back_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ignored");
        let mut ig = Ignored::at(Some(path.clone()));
        assert!(ig.later("pi", "reboot", now() + 3600).unwrap());
        let again = Ignored::at(Some(path.clone()));
        assert!(again.contains("pi", "reboot"));
        assert!(again.until("pi", "reboot").is_some());
        // A line whose time has passed is dropped as the file is read.
        std::fs::write(&path, format!("pi\treboot\tuntil={}\nnas\tdisk:/\n", now() - 5)).unwrap();
        let old = Ignored::at(Some(path));
        assert!(!old.contains("pi", "reboot"));
        assert!(old.contains("nas", "disk:/") && old.until("nas", "disk:/").is_none());
        assert_eq!(old.len(), 1);
    }

    #[test]
    fn reads_the_old_two_field_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ignored");
        std::fs::write(&path, "pi\tupdates:apt\n").unwrap();
        let mut ig = Ignored::at(Some(path.clone()));
        assert!(ig.contains("pi", "updates:apt"));
        // Pressing z on an ignored problem brings it back.
        assert!(!ig.later("pi", "updates:apt", now() + 10).unwrap());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "");
    }
}
