//! The `plugins` commands.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::Path;

use serde_json::{Value as Json, json};

use super::lock::{self, Entry, Guard, Lock};
use super::manifest::{self, Validation, valid_id};
use super::registry::{self, Listing, Registry, revocation};
use super::source::{Source, is_commit, normalized};
use super::{Command, Context, Reply, git};

pub fn run(command: &Command, cx: &Context) -> Result<Reply, String> {
    match command {
        Command::List => list(cx),
        Command::Validate(dir) => {
            let mut validation = manifest::validate(dir, cx.version.as_ref());
            validation.warn_reserved();
            validation.warn_preview(dir);
            Ok(Reply { json: validation.to_json(true), ok: validation.ok() })
        }
        Command::Inspect(target) => inspect(cx, target),
        Command::Install { target, commit, force } => install(cx, target, commit.as_deref(), *force),
        Command::Update { ids, check: true, .. } => update_check(cx, ids),
        Command::Update { ids, commit, check: false, approved } => update(cx, ids, commit.as_deref(), *approved),
        Command::Remove { id, purge } => remove(cx, id, *purge, false),
        Command::Link { dir, force } => link(cx, dir, *force),
        Command::Unlink(id) => remove(cx, id, false, true),
        Command::Registry => reply(registry::run(cx)?),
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

/// What a TARGET names: a repository, and its listing when the marketplace decides the commit
struct Target {
    source: Source,
    listed: Option<Listing>,
}

/// Resolves a plugin id, or a git source, against the registry
fn resolve(cx: &Context, text: &str) -> Result<(Target, Registry), String> {
    if valid_id(text) {
        let registry = registry::load(cx);
        if !registry.ok() {
            let why = registry.error.as_deref().unwrap_or_default();
            return Err(format!("the marketplace is unavailable: {why}"));
        }
        let Some(listing) = registry.by_id(text).cloned() else {
            refuse_revoked(text, revocation(&registry.revoked(cx), text, None))?;
            return Err(format!("{text} is not in the marketplace"));
        };
        let source = Source::parse(&listing.repo, cx.any_host)?;
        return Ok((Target { source, listed: Some(listing) }, registry));
    }
    let source = Source::parse(text, cx.any_host)?;
    let registry = registry::load(cx);
    let listed = registry.by_repo(&source.url).next().filter(|_| source.reference.is_none()).cloned();
    Ok((Target { source, listed }, registry))
}

/// A fetched target, checked against the registry
struct Candidate {
    source: Source,
    fetched: git::Fetched,
    validation: Validation,
    approved: bool,
    listing: Option<Listing>,
    revoked: Option<String>,
}

/// Fetches `commit`, or else the commit the target stands for. Approval comes from what was fetched
fn candidate(cx: &Context, text: &str, commit: Option<&str>) -> Result<Candidate, String> {
    let (Target { source, listed }, registry) = resolve(cx, text)?;
    if valid_id(text) && commit.is_some_and(|c| listed.as_ref().is_some_and(|l| l.commit != c)) {
        return Err(format!("{text} has a newer checked version, try again"));
    }
    let pinned = commit.or(listed.as_ref().map(|l| l.commit.as_str()));
    let fetched = fetch(cx, &source, pinned)?;
    let mut validation = manifest::validate(&fetched.dir, cx.version.as_ref());
    validation.reserve(source.repo.as_deref());
    validation.require_preview(&fetched.dir);
    let id = validation.id().map(str::to_owned);
    let same = |l: &&Listing| l.commit == fetched.commit && Some(&l.id) == id.as_ref();
    let reviewed = match &listed {
        Some(listing) if listing.commit == fetched.commit => Some(listing),
        _ => registry.by_repo(&source.url).find(same),
    };
    if let Some(listing) = reviewed {
        check_listing(listing, &validation)?;
    }
    let approved = reviewed.is_some();
    let listing = reviewed
        .or_else(|| registry.by_repo(&source.url).find(|l| Some(&l.id) == id.as_ref()))
        .or_else(|| registry.by_repo(&source.url).next())
        .cloned();
    let revoked = id.and_then(|id| revocation(&registry.revoked(cx), &id, Some(&fetched.commit)));
    Ok(Candidate { source, fetched, validation, approved, listing, revoked })
}

/// Fetches the source, at exactly `commit` when there is one
fn fetch(cx: &Context, source: &Source, commit: Option<&str>) -> Result<git::Fetched, String> {
    let mut source = source.clone();
    if let Some(commit) = commit {
        source.reference = Some(commit.to_owned());
    }
    git::prune(&cx.staging, source.reference.as_deref().filter(|_| source.is_commit()));
    let fetched = git::fetch(&source, &cx.staging)?;
    match commit {
        Some(commit) if commit != fetched.commit => Err(format!("{commit} is not a commit of {}", source.url)),
        _ => Ok(fetched),
    }
}

/// A reviewed commit must hold the plugin and the version the registry says it does
fn check_listing(listing: &Listing, validation: &Validation) -> Result<(), String> {
    let manifest = validation.manifest.as_ref();
    for (key, expected) in [("id", &listing.id), ("version", &listing.version)] {
        let found = manifest.and_then(|m| m[key].as_str()).unwrap_or_default();
        if found != expected {
            return Err(format!("the manifest {key} is {found:?}, but the marketplace lists {expected:?}"));
        }
    }
    Ok(())
}

fn refuse_revoked(id: &str, revoked: Option<String>) -> Result<(), String> {
    match revoked {
        Some(reason) => Err(format!("{id} is revoked: {reason}")),
        None => Ok(()),
    }
}

fn revoked_json(reason: Option<String>) -> Json {
    reason.map_or(Json::Null, |reason| json!({"reason": reason}))
}

fn inspect(cx: &Context, text: &str) -> Result<Reply, String> {
    let Candidate { source, fetched, validation, approved, listing, revoked } = candidate(cx, text, None)?;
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
        "approved": approved,
        "registry": listing.map(|l| l.json),
        "revoked": revoked_json(revoked),
    }))
}

fn install(cx: &Context, text: &str, commit: Option<&str>, force: bool) -> Result<Reply, String> {
    let Candidate { source, fetched, validation, approved, revoked, .. } = candidate(cx, text, commit)?;
    let (id, version) = valid_manifest(&validation)?;
    refuse_revoked(&id, revoked)?;
    let _guard = Guard::acquire(&cx.lock)?;
    let mut lock = Lock::load(&cx.lock)?;
    let url = normalized(&source.url);
    let same_repo = |e: &Entry| e.source != "link" && e.url.as_deref().is_some_and(|u| normalized(u) == url);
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
        approved,
        installed_at,
        updated_at: now,
        dir: None,
    };
    lock.set(&id, entry.clone());
    lock.save(&cx.lock)?;
    reply(json!({"installed": cx.entry_json(&id, &entry)}))
}

/// The listing an installed plugin follows: the one of its id and repository
fn followed<'a>(registry: &'a Registry, id: &str, entry: &Entry) -> Option<&'a Listing> {
    if !matches!(entry.source.as_str(), "github" | "url") {
        return None;
    }
    registry.by_repo(entry.url.as_deref()?).find(|l| l.id == id)
}

/// The commit an installed plugin would be updated to
struct Plan {
    source: Source,
    commit: String,
    listing: Option<Listing>,
}

fn plan(
    cx: &Context,
    registry: &Registry,
    id: &str,
    entry: &Entry,
    wanted: Option<&str>,
) -> Result<Option<Plan>, String> {
    let listing = followed(registry, id, entry).cloned();
    let source = entry_source(entry).filter(|_| listing.is_some() || updatable(entry)).ok_or("it cannot be updated")?;
    let commit = match &listing {
        Some(l) if wanted.is_some_and(|w| w != l.commit) => {
            return Err(format!("it follows the marketplace, which has {}", l.commit));
        }
        Some(l) if entry.approved && entry.commit.as_ref() == Some(&l.commit) => return Ok(None),
        Some(l) => l.commit.clone(),
        None if entry.approved && !registry.ok() => return Err("the marketplace is unavailable".to_owned()),
        None => {
            let commit = match wanted {
                Some(commit) => commit.to_owned(),
                None => git::remote_commit(&source)?,
            };
            if entry.commit.as_ref() == Some(&commit) {
                return Ok(None);
            }
            commit
        }
    };
    refuse_revoked(id, revocation(&registry.revoked(cx), id, Some(&commit)))?;
    Ok(Some(Plan { source, commit, listing }))
}

/// The plan, or why the plugin is revoked when it was asked for by name and has no update
fn unless_revoked(
    cx: &Context,
    registry: &Registry,
    ids: &[String],
    id: &str,
    entry: &Entry,
    plan: Option<Plan>,
) -> Result<Option<Plan>, String> {
    if plan.is_none() && !ids.is_empty() {
        refuse_revoked(id, revocation(&registry.revoked(cx), id, entry.commit.as_deref()))?;
    }
    Ok(plan)
}

/// The registry, loaded only when an installed plugin could be in it
fn registry_for(cx: &Context, lock: &Lock) -> Registry {
    if lock.plugins.iter().any(|(_, e)| matches!(e.source.as_str(), "github" | "url")) {
        registry::load(cx)
    } else {
        Registry::default()
    }
}

fn selected(lock: &Lock, ids: &[String], all: impl Fn(&str, &Entry) -> bool) -> Result<Vec<(String, Entry)>, String> {
    if ids.is_empty() {
        return Ok(lock.plugins.iter().filter(|(id, e)| all(id, e)).cloned().collect());
    }
    ids.iter()
        .map(|id| lock.get(id).map(|e| (id.clone(), e.clone())).ok_or_else(|| format!("{id} is not installed")))
        .collect()
}

fn update_check(cx: &Context, ids: &[String]) -> Result<Reply, String> {
    let lock = Lock::load(&cx.lock)?;
    let registry = registry_for(cx, &lock);
    let checkable = |id: &str, e: &Entry| followed(&registry, id, e).is_some() || updatable(e);
    let (mut updates, mut failed) = (Vec::new(), Vec::new());
    for (id, entry) in selected(&lock, ids, checkable)?.iter().filter(|(id, e)| checkable(id, e)) {
        let planned = plan(cx, &registry, id, entry, None);
        match planned.and_then(|plan| unless_revoked(cx, &registry, ids, id, entry, plan)) {
            Ok(Some(plan)) => {
                let permissions =
                    plan.listing.as_ref().map(|l| l.json["permissions"].as_array().cloned().unwrap_or_default());
                let installed = manifest::validate(&cx.plugins_dir.join(id), None).permissions();
                let added = permissions
                    .as_ref()
                    .zip(installed)
                    .map(|(next, held)| next.iter().filter(|p| !held.contains(p)).cloned().collect::<Vec<_>>());
                updates.push(json!({
                    "id": id,
                    "current": entry.commit,
                    "latest": plan.commit,
                    "approved": plan.listing.is_some(),
                    "version": plan.listing.map(|l| l.version),
                    "permissions": permissions,
                    "newPermissions": added,
                }));
            }
            Ok(None) => {}
            Err(error) => failed.push(json!({"id": id, "error": error})),
        }
    }
    reply(json!({"updates": updates, "failed": failed}))
}

fn update(cx: &Context, ids: &[String], commit: Option<&str>, approved: bool) -> Result<Reply, String> {
    let lock = Lock::load(&cx.lock)?;
    let registry = registry_for(cx, &lock);
    let reviewed = |id: &str, e: &Entry| followed(&registry, id, e).is_some();
    let (mut updated, mut failed) = (Vec::new(), Vec::new());
    for (id, entry) in selected(&lock, ids, reviewed)? {
        let planned = if approved && !reviewed(&id, &entry) {
            Err("it has no checked update in the marketplace".to_owned())
        } else {
            plan(cx, &registry, &id, &entry, commit)
        };
        let result = match planned.and_then(|plan| unless_revoked(cx, &registry, ids, &id, &entry, plan)) {
            Ok(Some(plan)) => update_one(cx, &id, &entry, plan).map(Some),
            other => other.map(|_| None),
        };
        match result {
            Ok(Some(entry)) => updated.push(entry),
            Ok(None) => {}
            Err(error) => failed.push(json!({"id": id, "error": error})),
        }
    }
    reply(json!({"updated": updated, "failed": failed}))
}

fn update_one(cx: &Context, id: &str, old: &Entry, plan: Plan) -> Result<Json, String> {
    let fetched = fetch(cx, &plan.source, Some(&plan.commit))?;
    let mut validation = manifest::validate(&fetched.dir, cx.version.as_ref());
    validation.reserve(plan.source.repo.as_deref());
    validation.require_preview(&fetched.dir);
    let (new_id, version) = valid_manifest(&validation)?;
    if new_id != id {
        return Err(format!("the manifest id changed to {new_id}"));
    }
    if let Some(listing) = &plan.listing {
        check_listing(listing, &validation)?;
    }
    let _guard = Guard::acquire(&cx.lock)?;
    let mut lock = Lock::load(&cx.lock)?;
    let mut entry = lock.get(id).cloned().ok_or("it is no longer installed")?;
    if entry.url != old.url {
        return Err("it was reinstalled from elsewhere meanwhile".to_owned());
    }
    cx.place_copy(&fetched.dir, id)?;
    remove_any(&fetched.dir)?;
    entry.commit = Some(fetched.commit);
    entry.version = version;
    entry.approved = plan.listing.is_some();
    entry.updated_at = lock::now();
    lock.set(id, entry.clone());
    lock.save(&cx.lock)?;
    Ok(cx.entry_json(id, &entry))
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
    let mut validation = manifest::validate(&target, cx.version.as_ref());
    validation.warn_preview(&target);
    let (id, version) = valid_manifest(&validation)?;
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
        approved: false,
        installed_at,
        updated_at: now,
        dir: None,
    };
    lock.set(&id, entry.clone());
    lock.save(&cx.lock)?;
    let warnings: Vec<Json> = validation.warnings.iter().map(manifest::Issue::to_json).collect();
    reply(json!({"installed": cx.entry_json(&id, &entry), "warnings": warnings}))
}

impl Context {
    /// The entry as the commands print it, with its manifest read and checked again from disk
    fn entry_json(&self, id: &str, entry: &Entry) -> Json {
        let dir = entry.dir.clone().unwrap_or_else(|| self.plugins_dir.join(id));
        let validation = manifest::validate(&dir, self.version.as_ref());
        let revoked = revocation(&registry::cached_revoked(self), id, entry.commit.as_deref());
        json!({
            "id": id,
            "dir": dir.display().to_string(),
            "source": entry.source,
            "repo": entry.repo,
            "url": entry.url,
            "ref": entry.reference,
            "commit": entry.commit,
            "version": validation.version().unwrap_or(&entry.version),
            "approved": entry.approved,
            "revoked": revoked_json(revoked),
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
                Err(format!(
                    "{id} is already installed from {origin}; remove it first with `serpantinum plugin remove {id}`"
                ))
            }
            None if !force && fs::symlink_metadata(self.plugins_dir.join(id)).is_ok() => Err(format!(
                "{} exists without being installed; delete that folder first",
                self.plugins_dir.join(id).display()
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
