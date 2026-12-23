//! The lock file that records what was installed from where, the lock that serializes changes to
//! it, and the timestamps it holds.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rustix::fs::{FlockOperation, flock};
use serde_json::{Map, Value as Json, json};

/// What the lock file knows of one plugin
#[derive(Clone)]
pub struct Entry {
    /// `github`, `url`, `link` or `nix`
    pub source: String,
    pub repo: Option<String>,
    pub url: Option<String>,
    pub reference: Option<String>,
    pub commit: Option<String>,
    pub version: String,
    /// Whether this is the commit the marketplace reviewed
    pub approved: bool,
    pub installed_at: String,
    pub updated_at: String,
    /// Where an entry of an extra lock lives, when it is not in the plugins directory
    pub dir: Option<PathBuf>,
}

impl Entry {
    fn from_json(value: &Json) -> Option<Entry> {
        let text = |key: &str| value.get(key).and_then(Json::as_str).map(str::to_owned);
        Some(Entry {
            source: text("source")?,
            repo: text("repo"),
            url: text("url"),
            reference: text("ref"),
            commit: text("commit"),
            version: text("version").unwrap_or_default(),
            approved: value.get("approved").and_then(Json::as_bool).unwrap_or(false),
            installed_at: text("installedAt").unwrap_or_default(),
            updated_at: text("updatedAt").unwrap_or_default(),
            dir: text("dir").map(PathBuf::from),
        })
    }

    fn to_json(&self) -> Json {
        json!({
            "source": self.source,
            "repo": self.repo,
            "url": self.url,
            "ref": self.reference,
            "commit": self.commit,
            "version": self.version,
            "approved": self.approved,
            "installedAt": self.installed_at,
            "updatedAt": self.updated_at,
        })
    }
}

/// The plugins recorded in a lock file, in the order they were added
#[derive(Default)]
pub struct Lock {
    pub plugins: Vec<(String, Entry)>,
}

impl Lock {
    /// Reads the lock file, which may be missing
    pub fn load(path: &Path) -> Result<Lock, String> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Lock::default()),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let bad = |why: &str| format!("{}: {why}", path.display());
        let value: Json = serde_json::from_str(&text).map_err(|e| bad(&format!("invalid JSON: {e}")))?;
        let Some(Json::Object(plugins)) = value.get("plugins") else { return Err(bad("has no plugins object")) };
        let plugins = plugins
            .iter()
            .map(|(id, entry)| {
                Entry::from_json(entry).map(|e| (id.clone(), e)).ok_or_else(|| bad(&format!("bad entry {id}")))
            })
            .collect::<Result<_, _>>()?;
        Ok(Lock { plugins })
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.plugins.iter().find(|(name, _)| name == id).map(|(_, entry)| entry)
    }

    pub fn set(&mut self, id: &str, entry: Entry) {
        match self.plugins.iter_mut().find(|(name, _)| name == id) {
            Some((_, slot)) => *slot = entry,
            None => self.plugins.push((id.to_owned(), entry)),
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.plugins.retain(|(name, _)| name != id);
    }

    /// Writes the lock file through a temporary file and a rename
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let cannot = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(cannot)?;
        }
        let plugins: Map<String, Json> = self.plugins.iter().map(|(id, entry)| (id.clone(), entry.to_json())).collect();
        let mut text =
            serde_json::to_string_pretty(&json!({"schema": 1, "plugins": plugins})).map_err(|e| e.to_string())?;
        text.push('\n');
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        fs::write(&tmp, text).map_err(cannot)?;
        fs::rename(&tmp, path).map_err(cannot)
    }
}

/// An exclusive lock on `<lock>.lck`, held until it is dropped
pub struct Guard {
    _file: File,
}

impl Guard {
    pub fn acquire(lock: &Path) -> Result<Guard, String> {
        let mut name = lock.as_os_str().to_owned();
        name.push(".lck");
        let path = PathBuf::from(name);
        let cannot = |e: &dyn std::fmt::Display| format!("cannot lock {}: {e}", path.display());
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| cannot(&e))?;
        }
        let file = File::options().create(true).append(true).open(&path).map_err(|e| cannot(&e))?;
        flock(&file, FlockOperation::LockExclusive).map_err(|e| cannot(&e))?;
        Ok(Guard { _file: file })
    }
}

/// The current time as `YYYY-MM-DDTHH:MM:SSZ`
pub fn now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = ((secs / 86400) as i64, secs % 86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}
