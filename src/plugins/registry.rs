//! The marketplace registry: one JSON index of reviewed plugins, each at the commit that was
//! reviewed, and of revoked ones. It is read from an https URL or a file and cached; the cached
//! copy is used when it cannot be fetched.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value as Json, json};

use super::Context;
use super::lock::{self, Lock};
use super::manifest::valid_id;
use super::source::{Source, is_commit, normalized};
use crate::http;

const FILE: &str = "registry.json";
const STAMP: &str = "fetched_at";
const SOURCE: &str = "source";
const REVOKED: &str = "revoked.json";
const MAX_AGE: Duration = Duration::from_secs(6 * 3600);
const MAX_BYTES: u64 = 5 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

/// One reviewed plugin
#[derive(Clone)]
pub struct Listing {
    pub id: String,
    pub url: String,
    pub repo: String,
    pub commit: String,
    pub version: String,
    /// The entry as the registry has it
    pub json: Json,
}

#[derive(Default)]
struct Index {
    plugins: Vec<Listing>,
    revoked: Vec<Json>,
    invalid: Vec<Json>,
}

/// The registry as it could be loaded
#[derive(Default)]
pub struct Registry {
    index: Option<Index>,
    pub error: Option<String>,
    stale: bool,
    fetched_at: Option<String>,
}

impl Registry {
    /// Whether there is a registry, fresh or cached
    pub fn ok(&self) -> bool {
        self.index.is_some()
    }

    fn plugins(&self) -> &[Listing] {
        self.index.as_ref().map_or(&[], |index| &index.plugins)
    }

    pub fn by_id(&self, id: &str) -> Option<&Listing> {
        self.plugins().iter().find(|l| l.id == id)
    }

    /// The listings of the repository at `url`
    pub fn by_repo(&self, url: &str) -> impl Iterator<Item = &Listing> {
        let url = normalized(url);
        self.plugins().iter().filter(move |l| normalized(&l.url) == url)
    }

    /// The revoked list, from the cache when no registry could be loaded
    pub fn revoked(&self, cx: &Context) -> Vec<Json> {
        match &self.index {
            Some(index) => index.revoked.clone(),
            None => cached_revoked(cx),
        }
    }
}

/// The revoked list the last loaded registry had, without fetching
pub fn cached_revoked(cx: &Context) -> Vec<Json> {
    fs::read_to_string(cx.registry_cache.join(REVOKED))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Why `id` at `commit` is revoked, if it is
pub fn revocation(revoked: &[Json], id: &str, commit: Option<&str>) -> Option<String> {
    revoked
        .iter()
        .find(|r| r["id"] == id && r["commit"].as_str().is_none_or(|c| Some(c) == commit))
        .map(|r| r["reason"].as_str().unwrap_or_default().to_owned())
}

/// Prints the registry with the plugins that are installed marked
pub fn run(cx: &Context) -> Result<Json, String> {
    let installed = installed(cx)?;
    let registry = load(cx);
    let ok = registry.ok();
    let index = registry.index.unwrap_or_default();
    let plugins: Vec<Json> = index
        .plugins
        .into_iter()
        .map(|mut listing| {
            let found = installed.iter().find(|(name, _)| *name == listing.id);
            if let Some(map) = listing.json.as_object_mut() {
                map.insert("installed".to_owned(), found.map_or(Json::Null, |(_, v)| v.clone()));
            }
            listing.json
        })
        .collect();
    Ok(json!({
        "plugins": plugins,
        "revoked": index.revoked,
        "ok": ok,
        "error": registry.error,
        "stale": registry.stale,
        "fetchedAt": registry.fetched_at,
        "invalid": index.invalid,
    }))
}

fn installed(cx: &Context) -> Result<Vec<(String, Json)>, String> {
    let describe = |e: &lock::Entry, source: &str| json!({"commit": e.commit, "version": e.version, "source": source, "approved": e.approved});
    let mut found: Vec<(String, Json)> = Lock::load(&cx.lock)?
        .plugins
        .into_iter()
        .map(|(id, e)| {
            let value = describe(&e, &e.source);
            (id, value)
        })
        .collect();
    if let Some(extra) = &cx.extra_lock {
        for (id, e) in Lock::load(extra)?.plugins {
            if !found.iter().any(|(name, _)| *name == id) {
                found.push((id, describe(&e, "nix")));
            }
        }
    }
    Ok(found)
}

/// Loads the registry, from the cache while it is fresh, and records its revoked list
pub fn load(cx: &Context) -> Registry {
    let cached = read_cache(cx);
    let local = cx.registry.starts_with('/');
    let fresh = !local && !cx.refresh && cached.as_ref().is_some_and(|(_, _, age)| *age < MAX_AGE);
    let registry = match cached {
        Some((index, stamp, _)) if fresh => {
            Registry { index: Some(index), error: None, stale: false, fetched_at: Some(stamp) }
        }
        cached => match fetch(cx).and_then(|text| Ok((parse(&text, cx.any_host)?, text))) {
            Ok((index, text)) => {
                let stamp = lock::now();
                write_cache(cx, &text, &stamp);
                Registry { index: Some(index), error: None, stale: false, fetched_at: Some(stamp) }
            }
            Err(error) => match cached {
                Some((index, stamp, _)) => {
                    Registry { index: Some(index), error: Some(error), stale: true, fetched_at: Some(stamp) }
                }
                None => Registry { error: Some(error), ..Registry::default() },
            },
        },
    };
    if let Some(index) = &registry.index {
        write_atomic(&cx.registry_cache, REVOKED, &Json::Array(index.revoked.clone()).to_string());
    }
    registry
}

fn read_cache(cx: &Context) -> Option<(Index, String, Duration)> {
    let dir = &cx.registry_cache;
    if fs::read_to_string(dir.join(SOURCE)).ok()? != cx.registry {
        return None;
    }
    let index = parse(&fs::read_to_string(dir.join(FILE)).ok()?, cx.any_host).ok()?;
    let stamp = dir.join(STAMP);
    let age = fs::metadata(&stamp).ok()?.modified().ok().and_then(|m| SystemTime::now().duration_since(m).ok())?;
    Some((index, fs::read_to_string(&stamp).ok()?.trim().to_owned(), age))
}

fn write_cache(cx: &Context, text: &str, stamp: &str) {
    let dir = &cx.registry_cache;
    let _ = fs::remove_file(dir.join(SOURCE));
    if write_atomic(dir, FILE, text) && write_atomic(dir, STAMP, stamp) {
        write_atomic(dir, SOURCE, &cx.registry);
    }
}

fn write_atomic(dir: &Path, name: &str, text: &str) -> bool {
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    fs::create_dir_all(dir).is_ok() && fs::write(&tmp, text).is_ok() && fs::rename(&tmp, dir.join(name)).is_ok()
}

fn loopback(url: &str) -> bool {
    url.strip_prefix("http://").is_some_and(|rest| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
        matches!(host, "127.0.0.1" | "localhost") && port.bytes().all(|b| b.is_ascii_digit())
    })
}

fn fetch(cx: &Context) -> Result<String, String> {
    let source = cx.registry.as_str();
    let cannot = |e: &dyn std::fmt::Display| format!("cannot read {source}: {e}");
    if source.starts_with('/') {
        return fs::read_to_string(source).map_err(|e| cannot(&e));
    }
    let https = source.starts_with("https://");
    if !https && !(cx.any_host && loopback(source)) {
        return Err(format!("the registry must be an https URL or an absolute path: {source}"));
    }
    let agent: ureq::Agent = http::config(TIMEOUT).https_only(https).build().into();
    let mut response = agent.get(source).call().map_err(|e| cannot(&e))?;
    if response.status() != 200 {
        return Err(cannot(&response.status()));
    }
    response.body_mut().with_config().limit(MAX_BYTES).read_to_string().map_err(|e| cannot(&e))
}

fn parse(text: &str, any_host: bool) -> Result<Index, String> {
    let value: Json = serde_json::from_str(text).map_err(|e| format!("invalid registry JSON: {e}"))?;
    if value.get("schema").and_then(Json::as_u64) != Some(1) {
        return Err("the registry schema is not 1".to_owned());
    }
    let Some(Json::Array(items)) = value.get("plugins") else {
        return Err("the registry has no plugins array".to_owned());
    };
    let mut index = Index::default();
    for (position, item) in items.iter().enumerate() {
        match check(item, any_host) {
            Ok(listing) if index.plugins.iter().all(|l| l.id != listing.id) => index.plugins.push(listing),
            Ok(_) => index.invalid.push(json!({"index": position, "message": "id is listed twice"})),
            Err(message) => index.invalid.push(json!({"index": position, "message": message})),
        }
    }
    if let Some(Json::Array(revoked)) = value.get("revoked") {
        index.revoked = revoked.iter().filter(|r| r["id"].is_string()).cloned().collect();
    }
    Ok(index)
}

fn check(item: &Json, any_host: bool) -> Result<Listing, String> {
    let map: &Map<String, Json> = item.as_object().ok_or("is not an object")?;
    let text = |key: &str| map.get(key).and_then(Json::as_str).filter(|v| !v.trim().is_empty());
    let id = text("id").filter(|id| valid_id(id)).ok_or("id is not a plugin id")?;
    let repo = text("repo").ok_or("repo must be a string")?;
    let file = any_host && repo.starts_with("file://");
    let source = Source::parse(repo, file)
        .ok()
        .filter(|s| s.reference.is_none() && (file || !repo.contains("://")))
        .ok_or("repo must be owner/repo")?;
    let commit = text("commit")
        .filter(|c| is_commit(c) && !c.bytes().any(|b| b.is_ascii_uppercase()))
        .ok_or("commit must be 40 lowercase hex digits")?;
    let version = text("version").ok_or("version must be a non-empty string")?;
    text("name").ok_or("name must be a non-empty string")?;
    for key in ["description", "icon", "homepage", "screenshot", "license", "serpantinum"] {
        if map.get(key).is_some_and(|v| !v.is_string()) {
            return Err(format!("{key} must be a string"));
        }
    }
    for key in ["authors", "tags", "permissions", "contributes"] {
        if map.get(key).is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().all(Json::is_string))) {
            return Err(format!("{key} must be an array of strings"));
        }
    }
    Ok(Listing {
        id: id.to_owned(),
        url: source.url,
        repo: repo.to_owned(),
        commit: commit.to_owned(),
        version: version.to_owned(),
        json: item.clone(),
    })
}
