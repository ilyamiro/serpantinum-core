//! The plugin registries: JSON indexes of plugins, local or kept in git repositories, merged into
//! one list. Git registries are cached and fetched again after six hours.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value as Json, json};
use sha2::{Digest, Sha256};

use super::lock::{self, Lock};
use super::manifest::valid_id;
use super::source::Source;
use super::{Context, git};

const FILE: &str = "registry.json";
const STAMP: &str = "fetched_at";
const MAX_AGE: Duration = Duration::from_secs(6 * 3600);

struct Loaded {
    entries: Vec<Json>,
    invalid: Vec<Json>,
    fetched_at: Option<String>,
    stale: bool,
    error: Option<String>,
}

/// Merges the registries in priority order and marks the plugins that are installed
pub fn run(cx: &Context, sources: &[String], refresh: bool) -> Result<Json, String> {
    let installed = installed(cx)?;
    let (mut plugins, mut reports): (Vec<Json>, Vec<Json>) = (Vec::new(), Vec::new());
    for source in sources {
        let (loaded, ok) = match load(cx, source, refresh) {
            Ok(loaded) => (loaded, true),
            Err(error) => {
                let loaded =
                    Loaded { entries: vec![], invalid: vec![], fetched_at: None, stale: false, error: Some(error) };
                (loaded, false)
            }
        };
        reports.push(json!({
            "source": source,
            "ok": ok,
            "error": loaded.error,
            "fetchedAt": loaded.fetched_at,
            "stale": loaded.stale,
            "count": loaded.entries.len(),
            "invalid": loaded.invalid,
        }));
        for mut entry in loaded.entries {
            let id = entry["id"].as_str().unwrap_or_default().to_owned();
            if plugins.iter().any(|p| p["id"] == id.as_str()) {
                continue;
            }
            let Some(map) = entry.as_object_mut() else { continue };
            map.insert("registry".to_owned(), json!(source));
            map.insert(
                "installed".to_owned(),
                installed.iter().find(|(name, _)| *name == id).map_or(Json::Null, |(_, v)| v.clone()),
            );
            plugins.push(entry);
        }
    }
    Ok(json!({"plugins": plugins, "sources": reports}))
}

fn installed(cx: &Context) -> Result<Vec<(String, Json)>, String> {
    let mut found: Vec<(String, Json)> = Lock::load(&cx.lock)?
        .plugins
        .into_iter()
        .map(|(id, e)| (id, json!({"commit": e.commit, "version": e.version, "source": e.source})))
        .collect();
    if let Some(extra) = &cx.extra_lock {
        for (id, e) in Lock::load(extra)?.plugins {
            if !found.iter().any(|(name, _)| *name == id) {
                found.push((id, json!({"commit": e.commit, "version": e.version, "source": "nix"})));
            }
        }
    }
    Ok(found)
}

fn is_local(source: &str) -> bool {
    source.starts_with('/') || source.starts_with("./") || source.starts_with("../")
}

fn load(cx: &Context, source: &str, refresh: bool) -> Result<Loaded, String> {
    if is_local(source) {
        let text = fs::read_to_string(source).map_err(|e| format!("cannot read {source}: {e}"))?;
        let (entries, invalid) = parse(&text).map_err(|e| format!("{source}: {e}"))?;
        return Ok(Loaded { entries, invalid, fetched_at: None, stale: false, error: None });
    }
    let git_source = Source::parse(source, cx.any_host)?;
    let dir = cx.registry_cache.join(format!("{:x}", Sha256::digest(source.as_bytes())));
    let cached = read_cache(&dir);
    let fresh = cached.as_ref().is_some_and(|(_, _, age)| !refresh && *age < MAX_AGE);
    let (text, fetched_at, stale, error) = match cached {
        Some((text, stamp, _)) if fresh => (text, stamp, false, None),
        cached => match fetch(&git_source, &dir) {
            Ok((text, stamp)) => (text, stamp, false, None),
            Err(e) => match cached {
                Some((text, stamp, _)) => (text, stamp, true, Some(e)),
                None => return Err(e),
            },
        },
    };
    let (entries, invalid) = parse(&text).map_err(|e| format!("{source}: {e}"))?;
    Ok(Loaded { entries, invalid, fetched_at: Some(fetched_at), stale, error })
}

fn read_cache(dir: &Path) -> Option<(String, String, Duration)> {
    let text = fs::read_to_string(dir.join(FILE)).ok()?;
    let stamp = dir.join(STAMP);
    let age = fs::metadata(&stamp).ok()?.modified().ok().and_then(|m| SystemTime::now().duration_since(m).ok())?;
    Some((text, fs::read_to_string(&stamp).ok()?.trim().to_owned(), age))
}

fn fetch(source: &Source, dir: &Path) -> Result<(String, String), String> {
    let work = dir.join(".work");
    let cannot = |e: std::io::Error| format!("cannot write {}: {e}", dir.display());
    let result = git::fetch(source, &work).and_then(|fetched| {
        fs::read_to_string(fetched.dir.join(FILE)).map_err(|e| format!("the repository has no {FILE}: {e}"))
    });
    let _ = fs::remove_dir_all(&work);
    let text = result?;
    parse(&text)?;
    let stamp = lock::now();
    fs::create_dir_all(dir).map_err(cannot)?;
    let tmp: PathBuf = dir.join(".registry.json.tmp");
    fs::write(&tmp, &text).map_err(cannot)?;
    fs::rename(&tmp, dir.join(FILE)).map_err(cannot)?;
    fs::write(dir.join(STAMP), &stamp).map_err(cannot)?;
    Ok((text, stamp))
}

fn parse(text: &str) -> Result<(Vec<Json>, Vec<Json>), String> {
    let value: Json = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    let Some(Json::Array(items)) = value.get("plugins") else { return Err("has no plugins array".to_owned()) };
    let (mut entries, mut invalid) = (Vec::new(), Vec::new());
    for (index, item) in items.iter().enumerate() {
        match check(item) {
            Ok(()) => entries.push(item.clone()),
            Err(message) => invalid.push(json!({"index": index, "message": message})),
        }
    }
    Ok((entries, invalid))
}

fn check(item: &Json) -> Result<(), String> {
    let map: &Map<String, Json> = item.as_object().ok_or("is not an object")?;
    if !map.get("id").and_then(Json::as_str).is_some_and(valid_id) {
        return Err("id is not a plugin id".to_owned());
    }
    let repo = map.get("repo").and_then(Json::as_str).ok_or("repo must be a string")?;
    let repo_ok = if repo.starts_with("https://") {
        repo.len() > 8 && !repo.contains(char::is_whitespace)
    } else {
        Source::parse(repo, false).is_ok_and(|s| s.kind == "github" && s.reference.is_none())
    };
    if !repo_ok {
        return Err("repo must be owner/repo or an https URL".to_owned());
    }
    if !map.get("name").and_then(Json::as_str).is_some_and(|n| !n.trim().is_empty()) {
        return Err("name must be a non-empty string".to_owned());
    }
    for key in ["description", "icon", "homepage", "screenshot", "version"] {
        if map.get(key).is_some_and(|v| !v.is_string()) {
            return Err(format!("{key} must be a string"));
        }
    }
    if map.get("ref").is_some_and(|v| !v.is_string() && !v.is_null()) {
        return Err("ref must be a string or null".to_owned());
    }
    for key in ["authors", "tags", "permissions"] {
        if map.get(key).is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().all(Json::is_string))) {
            return Err(format!("{key} must be an array of strings"));
        }
    }
    Ok(())
}
