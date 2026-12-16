//! Problems you chose to ignore, kept between runs in
//! `~/.config/rounds/ignored` (one `machine<TAB>problem` per line).

use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Debug, Default)]
pub struct Ignored {
    set: BTreeSet<(String, String)>,
    path: Option<PathBuf>,
}

fn default_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ROUNDS_IGNORE_FILE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))?;
    Some(base.join("rounds").join("ignored"))
}

impl Ignored {
    pub fn load() -> Self {
        Self::at(default_path())
    }

    pub fn at(path: Option<PathBuf>) -> Self {
        let mut set = BTreeSet::new();
        if let Some(text) = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
            for line in text.lines() {
                if let Some((m, k)) = line.split_once('\t') {
                    set.insert((m.to_string(), k.to_string()));
                }
            }
        }
        Self { set, path }
    }

    pub fn contains(&self, machine: &str, key: &str) -> bool {
        self.set.contains(&(machine.to_string(), key.to_string()))
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    /// Ignore it, or stop ignoring it. Returns whether it is now ignored.
    pub fn toggle(&mut self, machine: &str, key: &str) -> std::io::Result<bool> {
        let k = (machine.to_string(), key.to_string());
        let now = if self.set.remove(&k) {
            false
        } else {
            self.set.insert(k);
            true
        };
        self.save()?;
        Ok(now)
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text: String = self.set.iter().map(|(m, k)| format!("{m}\t{k}\n")).collect();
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
}
