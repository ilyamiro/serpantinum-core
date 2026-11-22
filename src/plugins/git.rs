//! Fetching plugins with the `git` command: no prompts, no hooks, no submodules, and a time limit.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use super::source::Source;

const TIMEOUT: Duration = Duration::from_secs(120);
const STAGED_MAX_AGE: Duration = Duration::from_secs(24 * 3600);
const POLL: Duration = Duration::from_millis(20);
const SHALLOW: &[&str] = &["--depth", "1", "--no-recurse-submodules"];

/// A tree fetched into the staging directory
pub struct Fetched {
    pub commit: String,
    pub dir: PathBuf,
}

/// A git command that can never prompt, run hooks or use a credential helper
fn command(allow_file: bool) -> Command {
    let mut command = Command::new("git");
    command
        .args(["-c", "core.hooksPath=/dev/null", "-c", "credential.helper=", "-c", "core.askPass=true", "-c"])
        .arg(format!("protocol.file.allow={}", if allow_file { "always" } else { "never" }))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "true")
        .env("SSH_ASKPASS", "true")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Says what went wrong in git's words, except for the failures of a missing or private repository
fn explain(args: &[&str], stderr: &str) -> String {
    let lower = stderr.to_lowercase();
    let denied = [
        "repository not found",
        "could not read username",
        "could not read password",
        "authentication failed",
        "terminal prompts disabled",
    ];
    let missing = lower.contains("repository '") && lower.contains("not found");
    if missing || denied.iter().any(|needle| lower.contains(needle)) {
        let url = args.iter().find(|a| a.contains("://")).copied().unwrap_or_default();
        return format!("repository not found or not public: {url}");
    }
    format!("git {} failed: {}", args[0], stderr.trim())
}

fn git(args: &[&str], cwd: Option<&Path>, allow_file: bool) -> Result<String, String> {
    let mut command = command(allow_file);
    command.args(args);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn().map_err(|e| format!("cannot run git: {e}"))?;
    let drain = |mut pipe: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let stdout = drain(Box::new(child.stdout.take().ok_or("no git output")?));
    let stderr = drain(Box::new(child.stderr.take().ok_or("no git output")?));
    let started = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if started.elapsed() >= TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("git {} timed out after {} seconds", args[0], TIMEOUT.as_secs()));
            }
            None => sleep(POLL),
        }
    };
    let (stdout, stderr) = (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    if status.success() { Ok(stdout) } else { Err(explain(args, &stderr)) }
}

/// The commit the remote's reference points to, or its HEAD without one
pub fn remote_commit(source: &Source) -> Result<String, String> {
    let allow_file = source.kind == "url";
    let Some(reference) = &source.reference else {
        let output = git(&["ls-remote", "--", &source.url, "HEAD"], None, allow_file)?;
        return output.split_whitespace().next().map(str::to_owned).ok_or_else(|| "the remote has no HEAD".into());
    };
    let peeled = format!("{reference}^{{}}");
    let output = git(&["ls-remote", "--", &source.url, reference, &peeled], None, allow_file)?;
    let find =
        |name: String| output.lines().find_map(|l| l.split_once('\t').filter(|(_, n)| *n == name).map(|(c, _)| c));
    find(format!("refs/heads/{reference}"))
        .or_else(|| find(format!("refs/tags/{peeled}")))
        .or_else(|| find(format!("refs/tags/{reference}")))
        .map(str::to_owned)
        .ok_or_else(|| format!("the remote has no {reference}"))
}

/// Deletes the staged commit folders older than a day, except `keep`
pub fn prune(staging: &Path, keep: Option<&str>) {
    let Ok(entries) = fs::read_dir(staging) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|n| super::source::is_commit(n) && Some(*n) != keep) else { continue };
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|m| m.elapsed().is_ok_and(|age| age >= STAGED_MAX_AGE));
        if old {
            let _ = fs::remove_dir_all(staging.join(name));
        }
    }
}

/// Fetches `source` into `<staging>/<commit>` without its `.git`, and reuses the folder when the
/// source names a commit that is already there
pub fn fetch(source: &Source, staging: &Path) -> Result<Fetched, String> {
    if let Some(commit) = source.reference.as_deref().filter(|_| source.is_commit()) {
        let dir = staging.join(commit);
        if dir.is_dir() {
            return Ok(Fetched { commit: commit.to_owned(), dir });
        }
    }
    let cannot = |e: std::io::Error| format!("cannot write {}: {e}", staging.display());
    fs::create_dir_all(staging).map_err(cannot)?;
    let tmp = staging.join(format!(".tmp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let result = clone(source, &tmp).and_then(|commit| {
        fs::remove_dir_all(tmp.join(".git")).map_err(cannot)?;
        let dir = staging.join(&commit);
        if dir.is_dir() {
            fs::remove_dir_all(&tmp).map_err(cannot)?;
        } else {
            fs::rename(&tmp, &dir).map_err(cannot)?;
        }
        Ok(Fetched { commit, dir })
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&tmp);
    }
    result
}

fn clone(source: &Source, tmp: &Path) -> Result<String, String> {
    let allow_file = source.kind == "url";
    let target = tmp.to_str().ok_or("the staging path is not UTF-8")?;
    let url = source.url.as_str();
    match &source.reference {
        Some(commit) if source.is_commit() => {
            git(&["init", "--quiet", "--", target], None, allow_file)?;
            git(&["remote", "add", "origin", url], Some(tmp), allow_file)?;
            git(&[&["fetch", "--quiet"], SHALLOW, &["origin", commit]].concat(), Some(tmp), allow_file)?;
            git(&["checkout", "--quiet", "--detach", "FETCH_HEAD"], Some(tmp), allow_file)?;
        }
        Some(reference) => {
            let args = [&["clone", "--quiet"], SHALLOW, &["--branch", reference, "--", url, target]].concat();
            git(&args, None, allow_file)?;
        }
        None => {
            git(&[&["clone", "--quiet"], SHALLOW, &["--", url, target]].concat(), None, allow_file)?;
        }
    }
    Ok(git(&["rev-parse", "HEAD"], Some(tmp), allow_file)?.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn git_commands_cannot_prompt() {
        for (allow_file, policy) in [(false, "protocol.file.allow=never"), (true, "protocol.file.allow=always")] {
            let command = command(allow_file);
            let args: Vec<_> = command.get_args().filter_map(OsStr::to_str).collect();
            for setting in ["core.hooksPath=/dev/null", "credential.helper=", "core.askPass=true", policy] {
                assert!(args.contains(&setting), "{setting}");
            }
            let envs: Vec<_> = command.get_envs().filter_map(|(k, v)| Some((k.to_str()?, v?.to_str()?))).collect();
            for pair in [
                ("GIT_TERMINAL_PROMPT", "0"),
                ("GIT_ASKPASS", "true"),
                ("SSH_ASKPASS", "true"),
                ("SSH_ASKPASS_REQUIRE", "never"),
                ("GCM_INTERACTIVE", "never"),
                ("GIT_SSH_COMMAND", "ssh -o BatchMode=yes"),
            ] {
                assert!(envs.contains(&pair), "{pair:?}");
            }
        }
    }

    #[test]
    fn missing_and_private_repositories_get_one_message() {
        for stderr in [
            "remote: Repository not found.\nfatal: Authentication failed for 'https://x/'",
            "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
            "fatal: repository 'https://x/y/' not found",
        ] {
            let args = ["clone", "--", "https://x/y", "dir"];
            assert_eq!(explain(&args, stderr), "repository not found or not public: https://x/y");
        }
        assert_eq!(explain(&["clone"], "fatal: boom\n"), "git clone failed: fatal: boom");
    }
}
