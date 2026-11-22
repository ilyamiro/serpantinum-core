//! The plugin package manager behind `plugins`: it fetches plugins from git, checks their
//! manifests, places them in the plugins directory and keeps a lock file of what came from where.
//! It needs no daemon.

mod git;
mod lock;
mod manifest;
mod ops;
mod registry;
mod source;

use std::collections::HashSet;
use std::env;
use std::path::{Path, PathBuf};

use semver::Version;
use serde_json::Value as Json;

/// What a `plugins` command asks for
pub enum Command {
    List,
    Validate(PathBuf),
    Inspect(String),
    Install { source: String, force: bool },
    Update { ids: Vec<String>, check: bool },
    Remove { id: String, purge: bool },
    Link { dir: PathBuf, force: bool },
    Unlink(String),
    Registry { sources: Vec<String>, refresh: bool },
}

/// The directories and settings every command works with
pub struct Context {
    plugins_dir: PathBuf,
    lock: PathBuf,
    staging: PathBuf,
    data: PathBuf,
    cache: PathBuf,
    registry_cache: PathBuf,
    version: Option<Version>,
    extra_lock: Option<PathBuf>,
    any_host: bool,
}

/// A parsed `plugins` command line
pub struct Request {
    command: Command,
    context: Context,
}

/// What a command prints, and whether it counts as a success
pub struct Reply {
    pub json: Json,
    pub ok: bool,
}

const VALUE_OPTIONS: &[&str] = &[
    "plugins-dir",
    "lock",
    "staging-dir",
    "data-dir",
    "cache-dir",
    "serpantinum-version",
    "extra-lock",
    "registry",
    "registry-cache",
];
const FLAGS: &[&str] = &["force", "check", "purge", "allow-any-host", "refresh"];

/// Reads the arguments after `plugins`: options with values and flags in any position, and the
/// command with its operands
pub fn parse(args: &[String]) -> Result<Request, String> {
    let (mut positional, mut values, mut flags) = (Vec::new(), Vec::<(&str, &str)>::new(), HashSet::new());
    let mut iter = args.iter().map(String::as_str);
    while let Some(arg) = iter.next() {
        match arg.strip_prefix("--") {
            Some(name) if VALUE_OPTIONS.contains(&name) => {
                let value = iter.next().ok_or_else(|| format!("--{name} needs a value"))?;
                values.push((name, value));
            }
            Some(name) if FLAGS.contains(&name) => {
                flags.insert(name);
            }
            Some(name) => return Err(format!("unknown option --{name}")),
            None => positional.push(arg),
        }
    }
    let value = |name: &str| values.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| *v);
    let path = |name: &str, var: &str, home: &str, tail: &str| -> Result<PathBuf, String> {
        let path = match value(name) {
            Some(path) => PathBuf::from(path),
            None => xdg(var, home)?.join(tail),
        };
        std::path::absolute(&path).map_err(|e| format!("bad --{name}: {e}"))
    };
    let version = value("serpantinum-version")
        .map(|v| Version::parse(v).map_err(|e| format!("bad --serpantinum-version: {e}")))
        .transpose()?;
    let context = Context {
        plugins_dir: path("plugins-dir", "XDG_DATA_HOME", ".local/share", "serpantinum/plugins")?,
        lock: path("lock", "XDG_STATE_HOME", ".local/state", "serpantinum/plugins.lock.json")?,
        staging: path("staging-dir", "XDG_CACHE_HOME", ".cache", "serpantinum/plugin-staging")?,
        data: path("data-dir", "XDG_DATA_HOME", ".local/share", "serpantinum/plugin-data")?,
        cache: path("cache-dir", "XDG_CACHE_HOME", ".cache", "serpantinum/plugins")?,
        registry_cache: path("registry-cache", "XDG_CACHE_HOME", ".cache", "serpantinum/plugin-registries")?,
        version,
        extra_lock: value("extra-lock").map(PathBuf::from),
        any_host: flags.contains("allow-any-host"),
    };
    let (force, check, purge) = (flags.contains("force"), flags.contains("check"), flags.contains("purge"));
    let command = match positional.as_slice() {
        ["list"] => Command::List,
        ["validate", dir] => Command::Validate(PathBuf::from(dir)),
        ["inspect", source] => Command::Inspect((*source).to_owned()),
        ["install", source] => Command::Install { source: (*source).to_owned(), force },
        ["update", ids @ ..] => Command::Update { ids: ids.iter().map(|id| (*id).to_owned()).collect(), check },
        ["remove", id] => Command::Remove { id: (*id).to_owned(), purge },
        ["link", dir] => Command::Link { dir: PathBuf::from(dir), force },
        ["unlink", id] => Command::Unlink((*id).to_owned()),
        ["registry"] => Command::Registry {
            sources: values.iter().filter(|(n, _)| *n == "registry").map(|(_, v)| (*v).to_owned()).collect(),
            refresh: flags.contains("refresh"),
        },
        [] => return Err("plugins needs a command".to_owned()),
        other => return Err(format!("unknown plugins command: {}", other.join(" "))),
    };
    Ok(Request { command, context })
}

fn xdg(var: &str, home_tail: &str) -> Result<PathBuf, String> {
    if let Some(dir) = env::var_os(var).map(PathBuf::from).filter(|dir| dir.is_absolute()) {
        return Ok(dir);
    }
    let home = env::var_os("HOME").filter(|home| !home.is_empty()).ok_or("HOME is not set")?;
    Ok(Path::new(&home).join(home_tail))
}

/// Runs the command
pub fn run(request: &Request) -> Result<Reply, String> {
    ops::run(&request.command, &request.context)
}
