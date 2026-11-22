//! The `plugins` commands.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::Path;

use serde_json::{Value as Json, json};

use super::lock::{self, Entry, Guard, Lock};
use super::manifest::{self, Validation, valid_id};
use super::source::{Source, is_commit};
use super::{Command, Context, Reply, git};

pub fn run(command: &Command, cx: &Context) -> Result<Reply, String> {
    match command {
        Command::List => list(cx),
        Command::Validate(dir) => {
            let validation = manifest::validate(dir, cx.version.as_ref());
            Ok(Reply { json: validation.to_json(true), ok: validation.ok() })
        }
        Command::Inspect(source) => inspect(cx, source),
        Command::Install { source, force } => install(cx, source, *force),
        Command::Update { ids, check: true } => update_check(cx, ids),
        Command::Update { ids, check: false } => update(cx, ids),
        Command::Remove { id, purge } => remove(cx, id, *purge, false),
        Command::Link { dir, force } => link(cx, dir, *force),
        Command::Unlink(id) => remove(cx, id, false, true),
        Command::Registry { sources, refresh } => reply(super::registry::run(cx, sources, *refresh)?),
    }
}

fn reply(json: Json) -> Result<Reply, String> {
    Ok(Reply { json, ok: true })
}

fn refusal(validation: &Validation) -> String {
    format!("validation failed: {}", validation.summary())
}

fn valid_manifest(validation: &Validation) -> Result<(String, String), String> {
    match (validation.id(), validation.version()) {
        (Some(id), Some(version)) if validation.ok() => Ok((id.to_owned(), version.to_owned())),
        _ => Err(refusal(validation)),
    }
}

fn remove_any(path: &Path) -> Result<(), String> {
    let result = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match result {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("cannot remove {}: {e}", path.display())),
        _ => Ok(()),
    }
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            symlink(fs::read_link(&source)?, &target)?;
        } else if kind.is_dir() {
            copy_tree(&source, &target)?;
        } else {
            fs::copy(&source, &target)?;
        }
    }
    Ok(())
}

fn updatable(entry: &Entry) -> bool {
    matches!(entry.source.as_str(), "github" | "url")
        && entry.url.is_some()
        && !entry.reference.as_deref().is_some_and(is_commit)
}

fn entry_source(entry: &Entry) -> Option<Source> {
    Some(Source {
        kind: if entry.source == "github" { "github" } else { "url" },
        repo: entry.repo.clone(),
        url: entry.url.clone()?,
        reference: entry.reference.clone(),
    })
}

fn list(cx: &Context) -> Result<Reply, String> {
    let mut plugins = Lock::load(&cx.lock)?.plugins;
    if let Some(extra) = &cx.extra_lock {
        for (id, mut entry) in Lock::load(extra)?.plugins {
            if !plugins.iter().any(|(name, _)| *name == id) {
                entry.source = "nix".to_owned();
                plugins.push((id, entry));
            }
        }
    }
    reply(json!({"plugins": plugins.iter().map(|(id, entry)| cx.entry_json(id, entry)).collect::<Vec<_>>()}))
}

fn inspect(cx: &Context, text: &str) -> Result<Reply, String> {
    let source = Source::parse(text, cx.any_host)?;
    git::prune(&cx.staging, source.reference.as_deref().filter(|_| source.is_commit()));
    let fetched = git::fetch(&source, &cx.staging)?;
    let validation = manifest::validate(&fetched.dir, cx.version.as_ref());
    let lock = Lock::load(&cx.lock)?;
    let installed =
        validation.id().and_then(|id| lock.get(id)).map(|e| json!({"commit": e.commit, "version": e.version}));
    reply(json!({
        "id": validation.id(),
        "source": source.kind,
        "repo": source.repo,
        "url": source.url,
        "ref": source.reference,
        "commit": fetched.commit,
        "manifest": validation.manifest,
        "validation": validation.to_json(false),
        "installed": installed,
    }))
}

fn install(cx: &Context, text: &str, force: bool) -> Result<Reply, String> {
    let source = Source::parse(text, cx.any_host)?;
    git::prune(&cx.staging, source.reference.as_deref().filter(|_| source.is_commit()));
    let fetched = git::fetch(&source, &cx.staging)?;
    let (id, version) = valid_manifest(&manifest::validate(&fetched.dir, cx.version.as_ref()))?;
    let _guard = Guard::acquire(&cx.lock)?;
    let mut lock = Lock::load(&cx.lock)?;
    let same_repo = |e: &Entry| e.source != "link" && e.url.as_deref() == Some(source.url.as_str());
    cx.check_free(&lock, &id, force, same_repo)?;
    cx.place_copy(&fetched.dir, &id)?;
    remove_any(&fetched.dir)?;
    let now = lock::now();
    let installed_at = lock.get(&id).filter(|e| same_repo(e)).map_or_else(|| now.clone(), |e| e.installed_at.clone());
    let entry = Entry {
        source: source.kind.to_owned(),
        repo: source.repo,
        url: Some(source.url),
        reference: source.reference,
        commit: Some(fetched.commit),
        version,
        installed_at,
        updated_at: now,
        dir: None,
    };
    lock.set(&id, entry.clone());
    lock.save(&cx.lock)?;
    reply(json!({"installed": cx.entry_json(&id, &entry)}))
}

fn selected(lock: &Lock, ids: &[String]) -> Result<Vec<(String, Entry)>, String> {
    if ids.is_empty() {
        return Ok(lock.plugins.iter().filter(|(_, e)| updatable(e)).cloned().collect());
    }
    ids.iter()
        .map(|id| lock.get(id).map(|e| (id.clone(), e.clone())).ok_or_else(|| format!("{id} is not installed")))
        .collect()
}

fn update_check(cx: &Context, ids: &[String]) -> Result<Reply, String> {
    let mut updates = Vec::new();
    for (id, entry) in selected(&Lock::load(&cx.lock)?, ids)?.iter().filter(|(_, e)| updatable(e)) {
        let Some(source) = entry_source(entry) else { continue };
        let latest = git::remote_commit(&source).map_err(|e| format!("{id}: {e}"))?;
        if entry.commit.as_deref() != Some(latest.as_str()) {
            updates.push(json!({"id": id, "ref": entry.reference, "current": entry.commit, "latest": latest}));
        }
    }
    reply(json!({"updates": updates}))
}

fn update(cx: &Context, ids: &[String]) -> Result<Reply, String> {
    let (mut updated, mut failed) = (Vec::new(), Vec::new());
    for (id, entry) in selected(&Lock::load(&cx.lock)?, ids)? {
        match update_one(cx, &id, &entry) {
            Ok(Some(entry)) => updated.push(entry),
            Ok(None) => {}
            Err(error) => failed.push(json!({"id": id, "error": error})),
        }
    }
    reply(json!({"updated": updated, "failed": failed}))
}

fn update_one(cx: &Context, id: &str, entry: &Entry) -> Result<Option<Json>, String> {
    let source = entry_source(entry).filter(|_| updatable(entry)).ok_or("it cannot be updated")?;
    if entry.commit.as_deref() == Some(git::remote_commit(&source)?.as_str()) {
        return Ok(None);
    }
    let fetched = git::fetch(&source, &cx.staging)?;
    let (new_id, version) = valid_manifest(&manifest::validate(&fetched.dir, cx.version.as_ref()))?;
    if new_id != id {
        return Err(format!("the manifest id changed to {new_id}"));
    }
    let _guard = Guard::acquire(&cx.lock)?;
    let mut lock = Lock::load(&cx.lock)?;
    let mut entry = lock.get(id).cloned().ok_or("it is no longer installed")?;
    cx.place_copy(&fetched.dir, id)?;
    remove_any(&fetched.dir)?;
    entry.commit = Some(fetched.commit);
    entry.version = version;
    entry.updated_at = lock::now();
    lock.set(id, entry.clone());
    lock.save(&cx.lock)?;
    Ok(Some(cx.entry_json(id, &entry)))
}

fn remove(cx: &Context, id: &str, purge: bool, links_only: bool) -> Result<Reply, String> {
    if !valid_id(id) {
        return Err(format!("{id} is not a plugin id"));
    }
    let _guard = Guard::acquire(&cx.lock)?;
    let mut lock = Lock::load(&cx.lock)?;
    cx.check_not_nix(id)?;
    let entry = lock.get(id).ok_or_else(|| format!("{id} is not installed"))?;
    if entry.source == "nix" {
        return Err(format!("{id} is managed by Nix"));
    }
    let is_link = entry.source == "link";
    if links_only && !is_link {
        return Err(format!("{id} is not a link"));
    }
    let dir = cx.plugins_dir.join(id);
    if !is_link || fs::symlink_metadata(&dir).is_ok_and(|m| m.is_symlink()) {
        remove_any(&dir)?;
    }
    remove_any(&cx.cache.join(id))?;
    if purge {
        remove_any(&cx.data.join(id))?;
    }
    lock.remove(id);
    lock.save(&cx.lock)?;
    reply(json!({"removed": id}))
}

fn link(cx: &Context, dir: &Path, force: bool) -> Result<Reply, String> {
    let target = fs::canonicalize(dir).map_err(|e| format!("cannot resolve {}: {e}", dir.display()))?;
    let (id, version) = valid_manifest(&manifest::validate(&target, cx.version.as_ref()))?;
    let _guard = Guard::acquire(&cx.lock)?;
    let mut lock = Lock::load(&cx.lock)?;
    cx.check_free(&lock, &id, force, |e| e.source == "link")?;
    fs::create_dir_all(&cx.plugins_dir).map_err(|e| format!("cannot create {}: {e}", cx.plugins_dir.display()))?;
    let tmp = cx.plugins_dir.join(format!(".tmp-{id}-{}", std::process::id()));
    remove_any(&tmp)?;
    symlink(&target, &tmp).map_err(|e| format!("cannot link {}: {e}", tmp.display()))?;
    cx.swap_into_place(&tmp, &id)?;
    let now = lock::now();
    let installed_at =
        lock.get(&id).filter(|e| e.source == "link").map_or_else(|| now.clone(), |e| e.installed_at.clone());
    let entry = Entry {
        source: "link".to_owned(),
        repo: None,
        url: None,
        reference: None,
        commit: None,
        version,
        installed_at,
        updated_at: now,
        dir: None,
    };
    lock.set(&id, entry.clone());
    lock.save(&cx.lock)?;
    reply(json!({"installed": cx.entry_json(&id, &entry)}))
}

impl Context {
    /// The entry as the commands print it, with its manifest read and checked again from disk
    fn entry_json(&self, id: &str, entry: &Entry) -> Json {
        let dir = entry.dir.clone().unwrap_or_else(|| self.plugins_dir.join(id));
        let validation = manifest::validate(&dir, self.version.as_ref());
        json!({
            "id": id,
            "dir": dir.display().to_string(),
            "source": entry.source,
            "repo": entry.repo,
            "url": entry.url,
            "ref": entry.reference,
            "commit": entry.commit,
            "version": validation.version().unwrap_or(&entry.version),
            "installedAt": entry.installed_at,
            "updatedAt": entry.updated_at,
            "manifest": validation.manifest,
            "problems": validation.errors.iter().map(manifest::Issue::to_json).collect::<Vec<_>>(),
        })
    }

    fn check_not_nix(&self, id: &str) -> Result<(), String> {
        match &self.extra_lock {
            Some(extra) if Lock::load(extra)?.get(id).is_some() => Err(format!("{id} is managed by Nix")),
            _ => Ok(()),
        }
    }

    /// Refuses to take over `id` from something that `replaceable` does not accept, unless forced
    fn check_free(
        &self,
        lock: &Lock,
        id: &str,
        force: bool,
        replaceable: impl Fn(&Entry) -> bool,
    ) -> Result<(), String> {
        self.check_not_nix(id)?;
        match lock.get(id) {
            Some(entry) if replaceable(entry) => Ok(()),
            Some(entry) if !force => {
                let origin =
                    entry.url.as_deref().unwrap_or(if entry.source == "link" { "a link" } else { "elsewhere" });
                Err(format!("{id} is already installed from {origin}; use --force to replace it"))
            }
            None if !force && fs::symlink_metadata(self.plugins_dir.join(id)).is_ok() => Err(format!(
                "{id} already exists in {} without being installed; use --force",
                self.plugins_dir.display()
            )),
            _ => Ok(()),
        }
    }

    /// Copies a staged tree to `<plugins-dir>/<id>`, replacing what is there
    fn place_copy(&self, tree: &Path, id: &str) -> Result<(), String> {
        let tmp = self.plugins_dir.join(format!(".tmp-{id}-{}", std::process::id()));
        remove_any(&tmp)?;
        if let Err(e) = copy_tree(tree, &tmp) {
            let _ = remove_any(&tmp);
            return Err(format!("cannot copy to {}: {e}", tmp.display()));
        }
        self.swap_into_place(&tmp, id)
    }

    /// Renames `tmp` to `<plugins-dir>/<id>`, keeping the old one aside until the new one is in
    fn swap_into_place(&self, tmp: &Path, id: &str) -> Result<(), String> {
        let dest = self.plugins_dir.join(id);
        let old = self.plugins_dir.join(format!(".old-{id}-{}", std::process::id()));
        let had_old = fs::symlink_metadata(&dest).is_ok();
        if had_old {
            fs::rename(&dest, &old).map_err(|e| format!("cannot replace {}: {e}", dest.display()))?;
        }
        if let Err(e) = fs::rename(tmp, &dest) {
            if had_old {
                let _ = fs::rename(&old, &dest);
            }
            let _ = remove_any(tmp);
            return Err(format!("cannot place {}: {e}", dest.display()));
        }
        if had_old { remove_any(&old) } else { Ok(()) }
    }
}
