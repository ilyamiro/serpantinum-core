//! `plugins` against temporary directories, local bare git repositories and registry files. The
//! commands need no daemon, bus or network: sources are `file://` URLs, accepted with
//! `--allow-any-host`, and the only HTTP server is one of the test on this computer.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};
use tempfile::TempDir;

const ID: &str = "test.sample";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plugins/valid")
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "protocol.file.allow=always"])
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn read_manifest(dir: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(dir.join("serpantinum-plugin.json")).unwrap()).unwrap()
}

fn write_manifest(dir: &Path, manifest: &Value) {
    fs::write(dir.join("serpantinum-plugin.json"), serde_json::to_string_pretty(manifest).unwrap()).unwrap();
}

struct Env {
    root: TempDir,
}

impl Env {
    fn new() -> Self {
        Env { root: TempDir::new().unwrap() }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn plugin_dir(&self) -> PathBuf {
        self.path("plugins")
    }

    fn lock(&self) -> Value {
        match fs::read_to_string(self.path("state/plugins.lock.json")) {
            Ok(text) => serde_json::from_str(&text).unwrap(),
            Err(_) => json!({"plugins": {}}),
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        let path = |name: &str| self.path(name).display().to_string();
        Command::new(env!("CARGO_BIN_EXE_serpantinum-core"))
            .arg("plugins")
            .args(args)
            .args(["--plugins-dir", &path("plugins"), "--lock", &path("state/plugins.lock.json")])
            .args(["--staging-dir", &path("staging"), "--data-dir", &path("data"), "--cache-dir", &path("cache")])
            .args(["--registry-cache", &path("registries")])
            .arg("--allow-any-host")
            .env("SERPANTINUM_PLUGIN_REGISTRY", self.path("registry.json"))
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1")
            .env("HOME", self.root.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.ends_with('\n') && text.matches('\n').count() == 1, "not one line: {text}");
        serde_json::from_str(&text).unwrap()
    }

    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?} should fail");
        String::from_utf8(output.stderr).unwrap()
    }

    /// Writes the registry the commands read by default
    fn registry(&self, plugins: Value, revoked: Value) {
        let registry = json!({"schema": 1, "plugins": plugins, "revoked": revoked});
        fs::write(self.path("registry.json"), registry.to_string()).unwrap();
    }

    fn list_at(&self, repo: &Repo, commit: &str, version: &str) {
        self.registry(json!([listing(ID, &repo.url(), commit, version)]), json!([]));
    }

    fn repo(&self, name: &str) -> Repo {
        let (bare, work) = (self.path(&format!("{name}.git")), self.path(&format!("{name}-work")));
        fs::create_dir_all(&bare).unwrap();
        fs::create_dir_all(&work).unwrap();
        git(&bare, &["init", "--bare", "--quiet", "-b", "main"]);
        git(&work, &["init", "--quiet", "-b", "main"]);
        git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        Repo { bare, work }
    }

    fn copy_of_fixture(&self, name: &str) -> PathBuf {
        let dir = self.path(name);
        copy_tree(&fixture(), &dir);
        dir
    }

    fn validate(&self, dir: &Path, extra: &[&str]) -> (Value, i32) {
        let args = [&["validate", dir.to_str().unwrap()], extra].concat();
        let output = self.run(&args);
        (serde_json::from_slice(&output.stdout).unwrap(), output.status.code().unwrap())
    }
}

struct Repo {
    bare: PathBuf,
    work: PathBuf,
}

impl Repo {
    fn url(&self) -> String {
        format!("file://{}", self.bare.display())
    }

    fn publish(&self, edit: impl FnOnce(&mut Value)) -> String {
        for entry in fs::read_dir(&self.work).unwrap().flatten().filter(|e| e.file_name() != ".git") {
            let path = entry.path();
            if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }.unwrap();
        }
        copy_tree(&fixture(), &self.work);
        let mut manifest = read_manifest(&self.work);
        edit(&mut manifest);
        write_manifest(&self.work, &manifest);
        git(&self.work, &["add", "-A"]);
        git(&self.work, &["commit", "--quiet", "-m", "x"]);
        git(&self.work, &["push", "--quiet", "origin", "main"]);
        git(&self.work, &["rev-parse", "HEAD"])
    }

    fn version(&self, version: &'static str) -> String {
        self.publish(|m| m["version"] = json!(version))
    }
}

#[test]
fn the_fixture_is_valid() {
    let env = Env::new();
    let (report, code) = env.validate(&fixture(), &["--serpantinum-version", "1.2.3"]);
    assert_eq!((code, report["ok"].clone()), (0, json!(true)));
    assert_eq!(report["manifest"]["id"], ID);
    assert_eq!(report["errors"], json!([]));
}

fn mutated(env: &Env, edit: impl FnOnce(&mut Value)) -> PathBuf {
    let dir = env.copy_of_fixture("subject");
    let mut manifest = read_manifest(&dir);
    edit(&mut manifest);
    write_manifest(&dir, &manifest);
    dir
}

fn error_fields(report: &Value) -> Vec<String> {
    report["errors"].as_array().unwrap().iter().map(|e| e["field"].as_str().unwrap().to_owned()).collect()
}

type Edit = Box<dyn Fn(&mut Value)>;

#[test]
fn every_manifest_rule_is_enforced() {
    let cases: Vec<(&str, Edit)> = vec![
        ("schema", Box::new(|m| m["schema"] = json!(2))),
        ("id", Box::new(|m| m["id"] = json!("nodot"))),
        ("id", Box::new(|m| m["id"] = json!("Upper.case"))),
        ("id", Box::new(|m| m["id"] = json!("a.b_c"))),
        ("id", Box::new(|m| m["id"] = json!(format!("a.{}", "b".repeat(64))))),
        ("id", Box::new(|m| m["id"] = json!(7))),
        ("name", Box::new(|m| m["name"] = json!(" "))),
        ("version", Box::new(|m| m["version"] = json!("1.0"))),
        ("api", Box::new(|m| m["api"] = json!(0))),
        ("api", Box::new(|m| m["api"] = json!("1"))),
        ("description", Box::new(|m| m["description"] = json!(5))),
        ("license", Box::new(|m| m["license"] = json!([]))),
        ("authors", Box::new(|m| m["authors"] = json!([1]))),
        ("tags", Box::new(|m| m["tags"] = json!("music"))),
        ("permissions", Box::new(|m| m["permissions"] = json!("media"))),
        ("contributes", Box::new(|m| m["contributes"] = json!([]))),
        ("serpantinum", Box::new(|m| m["serpantinum"] = json!("not a requirement"))),
        ("main", Box::new(|m| m["main"] = json!("../Main.qml"))),
        ("main", Box::new(|m| m["main"] = json!("/etc/passwd"))),
        ("main", Box::new(|m| m["main"] = json!("Missing.qml"))),
        ("main", Box::new(|m| m["main"] = json!("i18n"))),
        ("i18n", Box::new(|m| m["i18n"] = json!("ui"))),
        ("i18n", Box::new(|m| m["i18n"] = json!("Main.qml"))),
        ("icon", Box::new(|m| m["icon"] = json!("missing.png"))),
        ("contributes.windows[0].file", Box::new(|m| m["contributes"]["windows"][0]["file"] = json!("Nope.qml"))),
        ("contributes.settings", Box::new(|m| m["contributes"]["settings"] = json!("../Settings.qml"))),
        (
            "contributes.barModules[0].variants.pill.face",
            Box::new(|m| m["contributes"]["barModules"][0]["variants"]["pill"]["face"] = json!("ui/Gone.qml")),
        ),
        ("contributes.logo", Box::new(|m| m["contributes"]["logo"] = json!("logo.PNG"))),
    ];
    for (field, edit) in cases {
        let env = Env::new();
        let dir = mutated(&env, edit);
        let (report, code) = env.validate(&dir, &[]);
        assert_eq!(code, 1, "{field}");
        assert_eq!(report["ok"], json!(false), "{field}");
        assert!(error_fields(&report).contains(&field.to_owned()), "{field}: {:?}", report["errors"]);
    }
}

#[test]
fn the_serpantinum_requirement_is_checked_against_the_given_version() {
    let env = Env::new();
    let dir = mutated(&env, |m| m["serpantinum"] = json!(">=2.6.0"));
    let (report, code) = env.validate(&dir, &["--serpantinum-version", "2.5.9"]);
    assert_eq!(code, 1);
    assert_eq!(report["errors"][0]["field"], "serpantinum");
    assert_eq!(report["errors"][0]["message"], "requires Serpantinum >=2.6.0");
    assert_eq!(env.validate(&dir, &["--serpantinum-version", "2.6.0"]).1, 0);
    assert_eq!(env.validate(&dir, &[]).1, 0);
}

#[test]
fn unknown_keys_only_warn() {
    let env = Env::new();
    let dir = mutated(&env, |m| m["extra"] = json!(true));
    let (report, code) = env.validate(&dir, &[]);
    assert_eq!(code, 0);
    assert_eq!(report["warnings"], json!([{"field": "extra", "message": "unknown key"}]));
}

#[test]
fn a_missing_or_broken_manifest_is_reported() {
    let env = Env::new();
    let empty = env.path("empty");
    fs::create_dir(&empty).unwrap();
    let (report, code) = env.validate(&empty, &[]);
    assert_eq!((code, report["manifest"].clone()), (1, Value::Null));
    for text in ["{nope", "[1]"] {
        fs::write(empty.join("serpantinum-plugin.json"), text).unwrap();
        let (report, code) = env.validate(&empty, &[]);
        assert_eq!((code, report["ok"].clone()), (1, json!(false)), "{text}");
    }
    assert_eq!(env.validate(&env.path("absent"), &[]).1, 1);
}

#[test]
fn an_unparseable_catalogue_is_an_error() {
    let env = Env::new();
    let dir = env.copy_of_fixture("subject");
    fs::write(dir.join("i18n/en.json"), "{").unwrap();
    assert!(error_fields(&env.validate(&dir, &[]).0).contains(&"i18n".to_owned()));
}

#[test]
fn the_tree_rules_are_enforced() {
    let env = Env::new();

    let dir = env.copy_of_fixture("escape");
    symlink("/etc", dir.join("out")).unwrap();
    let (report, code) = env.validate(&dir, &[]);
    assert_eq!((code, error_fields(&report)), (1, vec!["out".to_owned()]));

    let dir = env.copy_of_fixture("dangling");
    symlink("nowhere", dir.join("gone")).unwrap();
    assert_eq!(env.validate(&dir, &[]).1, 1);

    let dir = env.copy_of_fixture("inside");
    symlink("Main.qml", dir.join("alias.qml")).unwrap();
    assert_eq!(env.validate(&dir, &[]).1, 0);

    let dir = env.copy_of_fixture("manifest-link");
    let manifest = dir.join("serpantinum-plugin.json");
    fs::rename(&manifest, env.path("elsewhere.json")).unwrap();
    symlink(env.path("elsewhere.json"), &manifest).unwrap();
    assert_eq!(env.validate(&dir, &[]).1, 1);

    let dir = env.copy_of_fixture("modules");
    fs::write(dir.join(".gitmodules"), "").unwrap();
    let (report, code) = env.validate(&dir, &[]);
    assert_eq!((code, error_fields(&report)), (1, vec![".gitmodules".to_owned()]));

    let dir = env.copy_of_fixture("big");
    fs::File::create(dir.join("blob.bin")).unwrap().set_len(51 * 1024 * 1024).unwrap();
    let (report, code) = env.validate(&dir, &[]);
    assert_eq!((code, error_fields(&report)), (1, vec!["dir".to_owned()]));
}

#[test]
fn install_places_the_plugin_and_records_it() {
    let env = Env::new();
    let repo = env.repo("sample");
    let commit = repo.version("1.0.0");
    let out = env.ok(&["install", &repo.url()]);
    let entry = &out["installed"];
    let dir = env.plugin_dir().join(ID);
    assert_eq!(entry["id"], ID);
    assert_eq!(entry["dir"], dir.display().to_string());
    assert_eq!(entry["source"], "url");
    assert_eq!((entry["repo"].clone(), entry["ref"].clone()), (Value::Null, Value::Null));
    assert_eq!(entry["url"], repo.url());
    assert_eq!(entry["commit"], commit);
    assert_eq!(entry["version"], "1.0.0");
    assert_eq!(entry["manifest"]["name"], "@plugin.name");
    assert_eq!(entry["problems"], json!([]));
    assert!(
        entry["installedAt"].as_str().unwrap().ends_with('Z') && entry["installedAt"].as_str().unwrap().len() == 20
    );
    assert!(dir.join("Main.qml").is_file() && !dir.join(".git").exists());
    let lock = env.lock();
    assert_eq!(lock["schema"], 1);
    assert_eq!(lock["plugins"][ID]["commit"], commit);
    assert_eq!(lock["plugins"][ID]["version"], "1.0.0");
    assert_eq!(env.ok(&["list"])["plugins"][0]["id"], ID);
    let leftovers: Vec<_> = fs::read_dir(env.plugin_dir()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(leftovers, [ID]);
}

#[test]
fn install_accepts_a_tag_a_branch_and_a_commit() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    git(&repo.work, &["tag", "v1"]);
    git(&repo.work, &["push", "--quiet", "origin", "v1"]);
    let second = repo.version("2.0.0");
    let source = |reference: &str| format!("{}@{reference}", repo.url());

    let by_tag = env.ok(&["install", &source("v1")]);
    assert_eq!(
        (by_tag["installed"]["commit"].clone(), by_tag["installed"]["ref"].clone()),
        (json!(first), json!("v1"))
    );
    let by_branch = env.ok(&["install", &source("main")]);
    assert_eq!(by_branch["installed"]["commit"], second);
    assert_eq!(by_branch["installed"]["version"], "2.0.0");
    let by_commit = env.ok(&["install", &source(&first)]);
    assert_eq!(by_commit["installed"]["commit"], first);
    assert_eq!(by_commit["installed"]["version"], "1.0.0");
}

#[test]
fn inspect_stages_the_tree_and_reports_what_is_installed() {
    let env = Env::new();
    let repo = env.repo("sample");
    let commit = repo.version("1.0.0");
    let out = env.ok(&["inspect", &format!("{}@main", repo.url())]);
    assert_eq!(out["id"], ID);
    assert_eq!(
        (out["source"].clone(), out["ref"].clone(), out["commit"].clone()),
        (json!("url"), json!("main"), json!(commit))
    );
    assert_eq!(out["manifest"]["version"], "1.0.0");
    assert_eq!(out["validation"]["ok"], true);
    assert!(out["validation"].get("manifest").is_none());
    assert_eq!(out["installed"], Value::Null);
    let staged = env.path("staging").join(&commit);
    assert!(staged.join("serpantinum-plugin.json").is_file() && !staged.join(".git").exists());
    assert!(!env.plugin_dir().join(ID).exists());

    env.ok(&["install", &repo.url()]);
    let again = env.ok(&["inspect", &repo.url()]);
    assert_eq!(again["installed"], json!({"commit": commit, "version": "1.0.0"}));
}

#[test]
fn inspect_reports_an_invalid_plugin_without_failing() {
    let env = Env::new();
    let repo = env.repo("broken");
    repo.publish(|m| m["api"] = json!(0));
    let out = env.ok(&["inspect", &repo.url()]);
    assert_eq!(out["validation"]["ok"], false);
    assert_eq!(out["validation"]["errors"][0]["field"], "api");
}

#[test]
fn install_by_commit_reuses_the_staged_tree() {
    let env = Env::new();
    let repo = env.repo("sample");
    let commit = repo.version("1.0.0");
    env.ok(&["inspect", &repo.url()]);
    fs::rename(&repo.bare, env.path("moved.git")).unwrap();
    let out = env.ok(&["install", &format!("{}@{commit}", repo.url())]);
    assert_eq!(out["installed"]["commit"], commit);
}

#[test]
fn install_refuses_an_invalid_plugin() {
    let env = Env::new();
    let repo = env.repo("broken");
    repo.publish(|m| m["id"] = json!("bad"));
    let error = env.fails(&["install", &repo.url()]);
    assert!(error.contains("validation failed") && error.contains("id"), "{error}");
    assert!(!env.plugin_dir().join("bad").exists() && env.lock()["plugins"].as_object().unwrap().is_empty());
}

#[test]
fn install_refuses_a_plugin_that_needs_a_newer_shell() {
    let env = Env::new();
    let repo = env.repo("future");
    repo.publish(|m| m["serpantinum"] = json!(">=9.0.0"));
    let error = env.fails(&["install", &repo.url(), "--serpantinum-version", "2.6.0"]);
    assert!(error.contains("requires Serpantinum >=9.0.0"), "{error}");
}

#[test]
fn reinstalling_replaces_the_plugin() {
    let env = Env::new();
    let repo = env.repo("sample");
    repo.version("1.0.0");
    let first = env.ok(&["install", &repo.url()]);
    let stray = env.plugin_dir().join(ID).join("stray.txt");
    fs::write(&stray, "x").unwrap();
    repo.version("1.1.0");
    let second = env.ok(&["install", &repo.url()]);
    assert!(!stray.exists());
    assert_eq!(second["installed"]["version"], "1.1.0");
    assert_eq!(second["installed"]["installedAt"], first["installed"]["installedAt"]);
    assert_eq!(env.lock()["plugins"].as_object().unwrap().len(), 1);
}

#[test]
fn an_id_from_another_repository_needs_force() {
    let env = Env::new();
    let (one, two) = (env.repo("one"), env.repo("two"));
    one.version("1.0.0");
    two.version("2.0.0");
    env.ok(&["install", &one.url()]);
    let error = env.fails(&["install", &two.url()]);
    assert!(error.contains("already installed") && error.contains("serpantinum plugin remove test.sample"), "{error}");
    assert_eq!(env.lock()["plugins"][ID]["url"], one.url());
    assert_eq!(read_manifest(&env.plugin_dir().join(ID))["version"], "1.0.0");

    let forced = env.ok(&["install", &two.url(), "--force"]);
    assert_eq!(forced["installed"]["version"], "2.0.0");
    assert_eq!(env.lock()["plugins"][ID]["url"], two.url());
}

#[test]
fn an_id_installed_as_a_link_or_by_hand_needs_force() {
    let env = Env::new();
    let repo = env.repo("sample");
    repo.version("1.0.0");
    let source = env.copy_of_fixture("dev");
    env.ok(&["link", source.to_str().unwrap()]);
    assert!(env.fails(&["install", &repo.url()]).contains("serpantinum plugin remove test.sample"));
    let forced = env.ok(&["install", &repo.url(), "--force"]);
    assert_eq!(forced["installed"]["source"], "url");
    assert!(!fs::symlink_metadata(env.plugin_dir().join(ID)).unwrap().is_symlink());
    assert!(source.join("Main.qml").is_file());

    let env = Env::new();
    copy_tree(&fixture(), &env.plugin_dir().join(ID));
    assert!(env.fails(&["install", &repo.url()]).contains("delete that folder"));
    env.ok(&["install", &repo.url(), "--force"]);
}

#[test]
fn update_check_reports_a_new_commit() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.ok(&["install", &format!("{}@main", repo.url())]);
    assert_eq!(env.ok(&["update", "--check"]), none_to_update());
    let second = repo.version("1.1.0");
    let out = env.ok(&["update", "--check"]);
    let update = json!({"id": ID, "current": first, "latest": second, "approved": false, "version": null,
        "permissions": null, "newPermissions": null});
    assert_eq!(out, json!({"updates": [update], "failed": []}));
    assert_eq!(env.ok(&["update", "--check", ID]), out);
    assert!(env.fails(&["update", "--check", "other.id"]).contains("not installed"));
}

#[test]
fn update_installs_the_new_commit() {
    let env = Env::new();
    let repo = env.repo("sample");
    repo.version("1.0.0");
    let installed = env.ok(&["install", &format!("{}@main", repo.url())]);
    assert_eq!(env.ok(&["update", ID]), json!({"updated": [], "failed": []}));
    let second = repo.version("1.1.0");
    assert_eq!(env.ok(&["update"]), json!({"updated": [], "failed": []}));
    let out = env.ok(&["update", ID]);
    let entry = &out["updated"][0];
    assert_eq!(out["failed"], json!([]));
    assert_eq!(
        (entry["id"].clone(), entry["commit"].clone(), entry["version"].clone()),
        (json!(ID), json!(second), json!("1.1.0"))
    );
    assert_eq!(entry["installedAt"], installed["installed"]["installedAt"]);
    assert_eq!(read_manifest(&env.plugin_dir().join(ID))["version"], "1.1.0");
    assert_eq!(env.lock()["plugins"][ID]["commit"], second);
    assert_eq!(env.ok(&["update", "--check"]), none_to_update());
}

#[test]
fn update_by_id_and_failures() {
    let env = Env::new();
    let repo = env.repo("sample");
    repo.version("1.0.0");
    env.ok(&["install", &repo.url()]);
    repo.publish(|m| m["id"] = json!("test.renamed"));
    let out = env.ok(&["update", ID]);
    assert_eq!(out["updated"], json!([]));
    assert_eq!(out["failed"][0]["id"], ID);
    assert!(out["failed"][0]["error"].as_str().unwrap().contains("test.renamed"));
    assert_eq!(read_manifest(&env.plugin_dir().join(ID))["id"], ID);

    repo.publish(|m| m["api"] = json!(0));
    assert!(env.ok(&["update", ID])["failed"][0]["error"].as_str().unwrap().contains("validation failed"));

    fs::rename(&repo.bare, env.path("moved.git")).unwrap();
    assert_eq!(env.ok(&["update", ID])["failed"][0]["id"], ID);
    assert_eq!(env.ok(&["update", "--check"])["failed"][0]["id"], ID);
}

#[test]
fn commit_pinned_and_linked_plugins_are_not_updated() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.ok(&["install", &format!("{}@{first}", repo.url())]);
    repo.version("1.1.0");
    assert_eq!(env.ok(&["update", "--check"]), none_to_update());
    assert_eq!(env.ok(&["update"]), json!({"updated": [], "failed": []}));
    let out = env.ok(&["update", ID]);
    assert_eq!(out["failed"][0]["id"], ID);
    assert_eq!(env.ok(&["update", "--check", ID]), none_to_update());

    let env = Env::new();
    let dev = env.copy_of_fixture("dev");
    env.ok(&["link", dev.to_str().unwrap()]);
    assert_eq!(env.ok(&["update", "--check"]), none_to_update());
    assert_eq!(env.ok(&["update"]), json!({"updated": [], "failed": []}));
}

#[test]
fn remove_deletes_the_plugin_and_its_cache_and_purge_its_data() {
    let env = Env::new();
    let repo = env.repo("sample");
    repo.version("1.0.0");
    let (data, cache) = (env.path("data").join(ID), env.path("cache").join(ID));
    let prepare = || {
        env.ok(&["install", &repo.url()]);
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(data.join("state"), "x").unwrap();
        fs::write(cache.join("tmp"), "x").unwrap();
    };

    prepare();
    assert_eq!(env.ok(&["remove", ID]), json!({"removed": ID}));
    assert!(!env.plugin_dir().join(ID).exists() && !cache.exists() && data.join("state").exists());
    assert!(env.lock()["plugins"].as_object().unwrap().is_empty());
    assert_eq!(env.ok(&["list"]), json!({"plugins": []}));

    prepare();
    env.ok(&["remove", ID, "--purge"]);
    assert!(!env.plugin_dir().join(ID).exists() && !cache.exists() && !data.exists());
}

#[test]
fn remove_refuses_what_is_not_installed() {
    let env = Env::new();
    assert!(env.fails(&["remove", ID]).contains("not installed"));
    assert!(env.fails(&["remove", "../x"]).contains("not a plugin id"));
}

#[test]
fn link_unlink_and_remove_keep_the_source_folder() {
    let env = Env::new();
    let dev = env.copy_of_fixture("dev");
    let out = env.ok(&["link", dev.to_str().unwrap()]);
    let entry = &out["installed"];
    let slot = env.plugin_dir().join(ID);
    assert_eq!((entry["id"].clone(), entry["source"].clone()), (json!(ID), json!("link")));
    assert_eq!((entry["commit"].clone(), entry["url"].clone()), (Value::Null, Value::Null));
    assert_eq!(fs::read_link(&slot).unwrap(), dev.canonicalize().unwrap());
    assert_eq!(env.ok(&["list"])["plugins"][0]["source"], "link");

    env.ok(&["link", dev.to_str().unwrap()]);
    assert_eq!(env.ok(&["unlink", ID]), json!({"removed": ID}));
    assert!(fs::symlink_metadata(&slot).is_err() && dev.join("Main.qml").is_file());
    assert!(env.lock()["plugins"].as_object().unwrap().is_empty());

    env.ok(&["link", dev.to_str().unwrap()]);
    env.ok(&["remove", ID, "--purge"]);
    assert!(fs::symlink_metadata(&slot).is_err() && dev.join("Main.qml").is_file());
}

#[test]
fn unlink_refuses_an_installed_plugin_and_link_refuses_an_invalid_one() {
    let env = Env::new();
    let repo = env.repo("sample");
    repo.version("1.0.0");
    env.ok(&["install", &repo.url()]);
    assert!(env.fails(&["unlink", ID]).contains("not a link"));
    assert!(env.plugin_dir().join(ID).join("Main.qml").is_file());

    let dev = env.copy_of_fixture("dev");
    assert!(env.fails(&["link", dev.to_str().unwrap()]).contains("serpantinum plugin remove"));
    env.ok(&["link", dev.to_str().unwrap(), "--force"]);
    assert_eq!(env.lock()["plugins"][ID]["source"], "link");

    let broken = mutated(&env, |m| m["schema"] = json!(9));
    assert!(env.fails(&["link", broken.to_str().unwrap(), "--force"]).contains("validation failed"));
    assert_eq!(env.lock()["plugins"][ID]["source"], "link");
}

#[test]
fn list_reads_manifests_again_and_adds_the_extra_lock() {
    let env = Env::new();
    let dev = env.copy_of_fixture("dev");
    env.ok(&["link", dev.to_str().unwrap()]);
    let mut manifest = read_manifest(&dev);
    manifest["api"] = json!(0);
    write_manifest(&dev, &manifest);

    let nix = env.copy_of_fixture("nix-plugin");
    let mut nix_manifest = read_manifest(&nix);
    nix_manifest["id"] = json!("test.nixed");
    write_manifest(&nix, &nix_manifest);
    let extra = env.path("extra.lock.json");
    let extra_lock = json!({"schema": 1, "plugins": {
        "test.nixed": {"source": "github", "version": "0.1.0", "dir": nix.display().to_string()},
        ID: {"source": "github", "version": "9.9.9"}
    }});
    fs::write(&extra, extra_lock.to_string()).unwrap();

    let out = env.ok(&["list", "--extra-lock", extra.to_str().unwrap()]);
    let plugins = out["plugins"].as_array().unwrap();
    assert_eq!(plugins.len(), 2);
    assert_eq!(plugins[0]["id"], ID);
    assert_eq!(plugins[0]["source"], "link");
    assert_eq!(plugins[0]["problems"][0]["field"], "api");
    assert_eq!((plugins[1]["id"].clone(), plugins[1]["source"].clone()), (json!("test.nixed"), json!("nix")));
    assert_eq!(plugins[1]["dir"], nix.display().to_string());
    assert_eq!(plugins[1]["problems"], json!([]));

    let error = env.fails(&["remove", "test.nixed", "--extra-lock", extra.to_str().unwrap()]);
    assert!(error.contains("managed by Nix"), "{error}");
    let repo = env.repo("sample");
    repo.publish(|m| m["id"] = json!("test.nixed"));
    let error = env.fails(&["install", &repo.url(), "--extra-lock", extra.to_str().unwrap(), "--force"]);
    assert!(error.contains("managed by Nix"), "{error}");
}

#[test]
fn sources_are_restricted() {
    let env = Env::new();
    let run = |source: &str, any_host: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_serpantinum-core"));
        command.args(["plugins", "inspect", source]).env("HOME", env.root.path());
        for (flag, name) in
            [("--plugins-dir", "p"), ("--lock", "l"), ("--staging-dir", "s"), ("--data-dir", "d"), ("--cache-dir", "c")]
        {
            command.arg(flag).arg(env.path(name));
        }
        if any_host {
            command.arg("--allow-any-host");
        }
        let output = command.output().unwrap();
        (output.status.code(), String::from_utf8(output.stderr).unwrap())
    };
    for source in ["https://example.com/a/b", "file:///tmp/nowhere"] {
        let (code, error) = run(source, false);
        assert_eq!(code, Some(1), "{source}");
        assert!(error.contains("--allow-any-host"), "{error}");
    }
    for source in [
        "ssh://git@github.com/a/b",
        "http://github.com/a/b",
        "a",
        "a/b/c",
        "a/b@",
        "a/b@-x",
        "a/b@x y",
        "a b/c",
        "https://github.com/a",
    ] {
        let (code, error) = run(source, true);
        assert_eq!(code, Some(1), "{source}: {error}");
        assert!(!error.contains("git "), "{source}: {error}");
    }
    assert!(!env.path("s").exists());
}

#[test]
fn usage_errors_exit_with_2() {
    let env = Env::new();
    let sha = "a".repeat(40);
    for args in [
        &[][..],
        &["bogus"],
        &["install"],
        &["install", "a/b", "c/d"],
        &["install", "a/b", "--commit", "abc"],
        &["update", "--commit", &sha],
        &["update", "a.b", "--commit", &sha, "--check"],
        &["remove"],
        &["--nope"],
        &["list", "--lock"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_serpantinum-core"))
            .arg("plugins")
            .args(args)
            .env("HOME", env.root.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn default_paths_follow_the_xdg_variables() {
    let env = Env::new();
    let list = |state: Option<&Path>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_serpantinum-core"));
        command.args(["plugins", "list"]).env("HOME", env.path("home")).env_remove("XDG_STATE_HOME");
        if let Some(state) = state {
            command.env("XDG_STATE_HOME", state);
        }
        command.output().unwrap()
    };
    let output = list(None);
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "{\"plugins\":[]}\n");

    for (state, lock) in [
        (Some(env.path("state")), env.path("state/serpantinum/plugins.lock.json")),
        (None, env.path("home/.local/state/serpantinum/plugins.lock.json")),
    ] {
        fs::create_dir_all(lock.parent().unwrap()).unwrap();
        fs::write(&lock, "{").unwrap();
        let output = list(state.as_deref());
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8(output.stderr).unwrap().contains(lock.to_str().unwrap()));
    }
}

fn none_to_update() -> Value {
    json!({"updates": [], "failed": []})
}

fn listing(id: &str, repo: &str, commit: &str, version: &str) -> Value {
    json!({"id": id, "repo": repo, "commit": commit, "version": version, "name": "Sample", "tags": ["a"]})
}

fn approval(out: &Value) -> (Value, Value) {
    (out["installed"]["commit"].clone(), out["installed"]["approved"].clone())
}

fn error_of(out: &Value) -> &str {
    out["failed"][0]["error"].as_str().unwrap()
}

#[test]
fn an_id_and_a_listed_repository_mean_the_reviewed_commit() {
    let env = Env::new();
    let repo = env.repo("sample");
    let reviewed = repo.version("1.0.0");
    git(&repo.work, &["tag", "v1"]);
    git(&repo.work, &["push", "--quiet", "origin", "v1"]);
    env.list_at(&repo, &reviewed, "1.0.0");
    let newer = repo.version("2.0.0");
    git(&repo.work, &["tag", "--force", "v1"]);
    git(&repo.work, &["push", "--quiet", "--force", "origin", "v1"]);

    for target in [ID.to_owned(), repo.url()] {
        let seen = env.ok(&["inspect", &target]);
        assert_eq!((seen["commit"].clone(), seen["approved"].clone()), (json!(reviewed), json!(true)), "{target}");
        assert_eq!((seen["ref"].clone(), seen["revoked"].clone()), (Value::Null, Value::Null));
        assert_eq!(seen["registry"]["commit"], reviewed);
        let out = env.ok(&["install", &target]);
        assert_eq!(approval(&out), (json!(reviewed), json!(true)), "{target}");
        assert_eq!(
            (out["installed"]["ref"].clone(), out["installed"]["version"].clone()),
            (Value::Null, json!("1.0.0"))
        );
    }
    assert_eq!(env.lock()["plugins"][ID]["approved"], true);
    assert_eq!(env.ok(&["list"])["plugins"][0]["approved"], true);

    for reference in ["main", "v1"] {
        let out = env.ok(&["install", &format!("{}@{reference}", repo.url())]);
        assert_eq!(approval(&out), (json!(newer), json!(false)), "{reference}");
    }
    let out = env.ok(&["install", &format!("{}@{reviewed}", repo.url())]);
    assert_eq!(approval(&out), (json!(reviewed), json!(true)));
    assert_eq!(out["installed"]["ref"], reviewed);
}

#[test]
fn an_id_must_be_listed() {
    let env = Env::new();
    env.registry(json!([]), json!([]));
    for command in ["inspect", "install"] {
        let error = env.fails(&[command, "no.such"]);
        assert!(error.contains("no.such is not in the marketplace"), "{error}");
    }
}

#[test]
fn a_reviewed_commit_must_hold_the_listed_id_and_version() {
    let env = Env::new();
    let repo = env.repo("sample");
    let commit = repo.version("1.0.0");

    env.registry(json!([listing("other.plugin", &repo.url(), &commit, "1.0.0")]), json!([]));
    for target in ["other.plugin".to_owned(), repo.url()] {
        let error = env.fails(&["install", &target]);
        assert!(error.contains("manifest id"), "{error}");
        assert!(env.fails(&["inspect", &target]).contains("manifest id"));
    }
    let out = env.ok(&["install", &format!("{}@main", repo.url())]);
    assert_eq!(out["installed"]["approved"], false);
    env.ok(&["remove", ID]);

    env.list_at(&repo, &commit, "9.0.0");
    for target in [ID.to_owned(), repo.url(), format!("{}@main", repo.url())] {
        let error = env.fails(&["install", &target]);
        assert!(error.contains("manifest version"), "{error}");
    }
    assert!(env.lock()["plugins"].as_object().unwrap().is_empty());
}

#[test]
fn install_by_commit_keeps_the_ref_so_it_can_be_updated() {
    let env = Env::new();
    let repo = env.repo("sample");
    let seen = repo.version("1.0.0");
    let main = format!("{}@main", repo.url());
    assert_eq!(env.ok(&["inspect", &main])["commit"], seen);
    let newer = repo.version("1.1.0");
    let out = env.ok(&["install", &main, "--commit", &seen]);
    assert_eq!(approval(&out), (json!(seen), json!(false)));
    assert_eq!(out["installed"]["ref"], "main");
    assert_eq!(env.ok(&["update", ID])["updated"][0]["commit"], newer);
}

#[test]
fn a_commit_other_than_the_reviewed_one_is_unchecked() {
    let env = Env::new();
    let repo = env.repo("sample");
    let reviewed = repo.version("1.0.0");
    let other = repo.version("1.1.0");
    env.list_at(&repo, &reviewed, "1.0.0");
    let out = env.ok(&["install", &repo.url(), "--commit", &other]);
    assert_eq!(approval(&out), (json!(other), json!(false)));
    let out = env.ok(&["install", ID, "--commit", &reviewed]);
    assert_eq!(approval(&out), (json!(reviewed), json!(true)));
}

#[test]
fn an_id_is_not_installed_at_a_commit_the_registry_no_longer_lists() {
    let env = Env::new();
    let repo = env.repo("sample");
    let seen = repo.version("1.0.0");
    let newer = repo.version("1.1.0");
    env.list_at(&repo, &newer, "1.1.0");
    let error = env.fails(&["install", ID, "--commit", &seen]);
    assert!(error.contains("test.sample has a newer checked version, try again"), "{error}");
    assert!(env.lock()["plugins"].as_object().unwrap().is_empty() && !env.plugin_dir().join(ID).exists());
}

#[test]
fn update_approved_applies_only_reviewed_commits() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.list_at(&repo, &first, "1.0.0");
    env.ok(&["install", ID]);
    assert_eq!(env.ok(&["update", ID, "--approved"]), json!({"updated": [], "failed": []}));
    let second = repo.version("1.1.0");

    env.registry(json!([]), json!([]));
    let out = env.ok(&["update", ID, "--approved"]);
    assert_eq!(out["updated"], json!([]));
    assert!(error_of(&out).contains("no checked update"), "{out}");
    assert_eq!(env.lock()["plugins"][ID]["commit"], first);
    assert_eq!(env.lock()["plugins"][ID]["approved"], true);

    env.list_at(&repo, &second, "1.1.0");
    let out = env.ok(&["update", ID, "--approved"]);
    assert_eq!(
        (out["updated"][0]["commit"].clone(), out["updated"][0]["approved"].clone()),
        (json!(second), json!(true))
    );
}

#[test]
fn an_approved_plugin_follows_the_registry() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.list_at(&repo, &first, "1.0.0");
    env.ok(&["install", ID]);
    let second = repo.version("1.1.0");
    repo.version("1.2.0");
    assert_eq!(env.ok(&["update", "--check"]), none_to_update());

    env.list_at(&repo, &second, "1.1.0");
    let update = json!({"id": ID, "current": first, "latest": second, "approved": true, "version": "1.1.0",
        "permissions": [], "newPermissions": []});
    assert_eq!(env.ok(&["update", "--check"]), json!({"updates": [update], "failed": []}));
    assert!(error_of(&env.ok(&["update", ID, "--commit", &first])).contains("follows the marketplace"));
    let out = env.ok(&["update"]);
    assert_eq!(
        (out["updated"][0]["commit"].clone(), out["updated"][0]["approved"].clone()),
        (json!(second), json!(true))
    );

    fs::remove_file(env.path("registry.json")).unwrap();
    fs::remove_dir_all(env.path("registries")).unwrap();
    assert!(error_of(&env.ok(&["update", ID])).contains("marketplace is unavailable"));
    assert_eq!(env.lock()["plugins"][ID]["commit"], second);
}

#[test]
fn update_without_ids_never_installs_unchecked_code() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.ok(&["install", &format!("{}@main", repo.url())]);
    let second = repo.version("1.1.0");
    assert_eq!(env.ok(&["update"]), json!({"updated": [], "failed": []}));
    assert_eq!(env.lock()["plugins"][ID]["commit"], first);
    repo.version("1.2.0");
    let out = env.ok(&["update", ID, "--commit", &second]);
    assert_eq!(
        (out["updated"][0]["commit"].clone(), out["updated"][0]["approved"].clone()),
        (json!(second), json!(false))
    );
}

#[test]
fn an_unchecked_install_becomes_approved_when_it_is_listed() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.ok(&["install", &format!("{}@main", repo.url())]);

    env.list_at(&repo, &first, "1.0.0");
    let update = json!({"id": ID, "current": first, "latest": first, "approved": true, "version": "1.0.0",
        "permissions": [], "newPermissions": []});
    assert_eq!(env.ok(&["update", "--check"])["updates"], json!([update]));
    assert_eq!(env.ok(&["update"])["updated"][0]["approved"], true);
    assert_eq!(env.ok(&["update", "--check"]), none_to_update());

    env.registry(json!([]), json!([]));
    env.ok(&["install", &format!("{}@main", repo.url())]);
    let second = repo.version("1.1.0");
    env.list_at(&repo, &second, "1.1.0");
    let out = env.ok(&["update"]);
    assert_eq!(
        (out["updated"][0]["commit"].clone(), out["updated"][0]["approved"].clone()),
        (json!(second), json!(true))
    );
}

#[test]
fn an_approved_install_over_another_repository_needs_force() {
    let env = Env::new();
    let (one, two) = (env.repo("one"), env.repo("two"));
    one.version("1.0.0");
    let commit = two.version("2.0.0");
    env.ok(&["install", &one.url()]);
    env.list_at(&two, &commit, "2.0.0");
    assert!(env.fails(&["install", ID]).contains("serpantinum plugin remove"));
    assert_eq!(env.ok(&["update", "--check"]), none_to_update());
    assert_eq!(env.ok(&["install", ID, "--force"])["installed"]["approved"], true);
}

#[test]
fn revoked_plugins_are_reported_and_refused() {
    for by_commit in [false, true] {
        let env = Env::new();
        let repo = env.repo("sample");
        let first = repo.version("1.0.0");
        env.list_at(&repo, &first, "1.0.0");
        env.ok(&["install", ID]);
        let second = repo.version("1.1.0");

        let commit = if by_commit { json!(second) } else { Value::Null };
        let revoked = json!([{"id": ID, "commit": commit, "reason": "Steals passwords"}]);
        env.registry(json!([listing(ID, &repo.url(), &second, "1.1.0")]), revoked.clone());
        assert_eq!(env.ok(&["inspect", ID])["revoked"], json!({"reason": "Steals passwords"}));
        assert!(env.fails(&["install", ID]).contains("Steals passwords"));
        assert!(error_of(&env.ok(&["update"])).contains("Steals passwords"));
        assert!(error_of(&env.ok(&["update", ID])).contains("Steals passwords"));
        assert!(error_of(&env.ok(&["update", "--check"])).contains("Steals passwords"));
        assert_eq!(env.lock()["plugins"][ID]["commit"], first);
        assert_eq!(env.ok(&["registry"])["revoked"], revoked);

        fs::remove_file(env.path("registry.json")).unwrap();
        let listed = env.ok(&["list"])["plugins"][0]["revoked"].clone();
        let expected = if by_commit { Value::Null } else { json!({"reason": "Steals passwords"}) };
        assert_eq!(listed, expected);
    }
}

#[test]
fn a_plugin_that_was_removed_from_the_registry_and_revoked_says_so() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.list_at(&repo, &first, "1.0.0");
    env.ok(&["install", ID]);
    env.registry(json!([]), json!([{"id": ID, "commit": null, "reason": "Steals passwords"}]));
    assert!(env.fails(&["install", ID]).contains("Steals passwords"));
    assert!(error_of(&env.ok(&["update", "--check", ID])).contains("Steals passwords"));
    assert_eq!(env.ok(&["update", "--check"]), none_to_update());
}

#[test]
fn reserved_ids_are_refused() {
    let env = Env::new();
    let repo = env.repo("sample");
    repo.publish(|m| m["id"] = json!("serpantinum.sample"));
    assert!(env.fails(&["install", &repo.url()]).contains("reserved"));
    assert_eq!(env.ok(&["inspect", &repo.url()])["validation"]["ok"], false);
    let dir = mutated(&env, |m| m["id"] = json!("serpantinum.sample"));
    let (report, code) = env.validate(&dir, &[]);
    assert_eq!((code, report["warnings"][0]["field"].clone()), (0, json!("id")), "{report}");
    env.ok(&["link", dir.to_str().unwrap()]);
}

#[test]
fn local_ids_and_settings_are_checked() {
    let settings = json!([
        {"key": "on", "type": "switch", "label": "On", "default": true},
        {"key": "minutes", "type": "number", "label": "@m", "default": 25, "min": 5, "max": 90},
        {"key": "title", "type": "text", "label": "T", "default": "icon.png.missing.png"},
        {"key": "mode_2", "type": "select", "label": "M", "default": "a", "options": [{"value": "a", "label": "A"}]}
    ]);
    let env = Env::new();
    let dir = mutated(&env, |m| {
        m["contributes"]["settings"] = settings.clone();
        m["contributes"]["widgets"][0]["settings"] = settings.clone();
        m["contributes"]["widgets"][0]["settings"][0]["key"] = json!("shown");
        m["contributes"]["somethingNew"] = json!([{"id": "Any"}]);
    });
    let (report, code) = env.validate(&dir, &[]);
    assert_eq!(code, 0, "{report}");

    let one = |setting: Value| -> Edit { Box::new(move |m| m["contributes"]["settings"] = json!([setting])) };
    let cases: Vec<(&str, Edit)> = vec![
        ("contributes.barModules[0].id", Box::new(|m| m["contributes"]["barModules"][0]["id"] = json!("Clock"))),
        ("contributes.windows[0].id", Box::new(|m| m["contributes"]["windows"][0]["id"] = json!("a.b"))),
        ("contributes.windows[1].id", Box::new(|m| m["contributes"]["windows"] = json!([{"id": "a"}, {"id": "a"}]))),
        ("contributes.settings", Box::new(|m| m["contributes"]["settings"] = json!("logo"))),
        ("contributes.settings", Box::new(|m| m["contributes"]["settings"] = json!({}))),
        ("contributes.widgets[0].settings", Box::new(|m| m["contributes"]["widgets"][0]["settings"] = json!("x"))),
        ("contributes.settings[0].key", one(json!({"key": "1a", "type": "text", "label": "L", "default": ""}))),
        ("contributes.settings[0].type", one(json!({"key": "a", "type": "color", "label": "L", "default": ""}))),
        ("contributes.settings[0].label", one(json!({"key": "a", "type": "text", "default": ""}))),
        ("contributes.settings[0].default", one(json!({"key": "a", "type": "switch", "label": "L", "default": 1}))),
        ("contributes.settings[0].default", one(json!({"key": "a", "type": "text", "label": "L"}))),
        (
            "contributes.settings[0].max",
            one(json!({"key": "a", "type": "number", "label": "L", "default": 1, "min": 0})),
        ),
        (
            "contributes.settings[0].options",
            one(json!({"key": "a", "type": "select", "label": "L", "default": "a", "options": []})),
        ),
        (
            "contributes.settings[1].key",
            Box::new(|m| {
                let setting = json!({"key": "a", "type": "text", "label": "L", "default": ""});
                m["contributes"]["settings"] = json!([setting.clone(), setting]);
            }),
        ),
    ];
    for (field, edit) in cases {
        let env = Env::new();
        let dir = mutated(&env, edit);
        let (report, code) = env.validate(&dir, &[]);
        assert!(code == 1 && error_fields(&report).contains(&field.to_owned()), "{field}: {report}");
    }
}

#[test]
fn an_update_names_the_permissions_it_adds() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.list_at(&repo, &first, "1.0.0");
    env.ok(&["install", ID]);
    let second = repo.version("1.1.0");
    let mut entry = listing(ID, &repo.url(), &second, "1.1.0");
    entry["permissions"] = json!(["media", "network"]);
    env.registry(json!([entry]), json!([]));
    let update = env.ok(&["update", "--check"])["updates"][0].clone();
    assert_eq!(update["permissions"], json!(["media", "network"]));
    assert_eq!(update["newPermissions"], json!(["network"]));

    fs::remove_file(env.plugin_dir().join(ID).join("serpantinum-plugin.json")).unwrap();
    let update = env.ok(&["update", "--check"])["updates"][0].clone();
    assert_eq!(update["newPermissions"], Value::Null);
}

#[test]
fn what_the_shell_would_skip_is_an_error() {
    let cases: Vec<(&str, Edit)> = vec![
        ("contributes.barModules", Box::new(|m| m["contributes"]["barModules"] = json!({}))),
        ("contributes.barModules[0].face", Box::new(|m| m["contributes"]["barModules"] = json!([{"id": "a"}]))),
        ("contributes.barModules[0].face", Box::new(|m| m["contributes"]["barModules"][0]["face"] = json!("icon.svg"))),
        (
            "contributes.barModules[0].variants.pill.face",
            Box::new(|m| m["contributes"]["barModules"][0]["variants"]["pill"] = json!({})),
        ),
        (
            "contributes.barModules[0].variants.Big",
            Box::new(|m| m["contributes"]["barModules"][0]["variants"]["Big"] = json!({"face": "ui/BarPill.qml"})),
        ),
        (
            "contributes.barModules[0].defaultVariant",
            Box::new(|m| m["contributes"]["barModules"][0]["defaultVariant"] = json!("gone")),
        ),
        ("contributes.widgets[0].file", Box::new(|m| m["contributes"]["widgets"] = json!([{"id": "a"}]))),
        ("contributes.widgets[0].variants", Box::new(|m| m["contributes"]["widgets"][0]["variants"] = json!({}))),
        ("contributes.widgets[0].variants", Box::new(|m| m["contributes"]["widgets"][0]["variants"] = json!([]))),
        (
            "contributes.widgets[0].variants.ring.file",
            Box::new(|m| m["contributes"]["widgets"][0]["variants"]["ring"]["file"] = json!("icon.svg")),
        ),
        (
            "contributes.widgets[0].defaultVariant",
            Box::new(|m| m["contributes"]["widgets"][0]["defaultVariant"] = json!("default")),
        ),
        ("contributes.windows[0].file", Box::new(|m| m["contributes"]["windows"] = json!([{"id": "a"}]))),
        ("contributes.popups[0].file", Box::new(|m| m["contributes"]["popups"] = json!([{"id": "a"}]))),
        ("contributes.launcher[0].file", Box::new(|m| m["contributes"]["launcher"] = json!([{"id": "a"}]))),
        ("contributes.quickActions[0].file", Box::new(|m| m["contributes"]["quickActions"] = json!([{"id": "a"}]))),
    ];
    let menu = |action: Value| -> Edit {
        Box::new(move |m| m["contributes"]["menuItems"] = json!([{"id": "a", "action": action}]))
    };
    let actions = [
        ("contributes.menuItems[0].action", menu(json!({}))),
        ("contributes.menuItems[0].action", menu(json!({"ipc": ""}))),
        ("contributes.menuItems[0].action", menu(json!({"ipc": "a", "window": "panel"}))),
        ("contributes.menuItems[0].action.window", menu(json!({"window": "gone"}))),
        ("contributes.menuItems[0].action.popup", menu(json!({"popup": "panel"}))),
        ("contributes.menuItems[0].action.args", menu(json!({"ipc": "a", "args": "b"}))),
    ];
    for (field, edit) in cases.into_iter().chain(actions) {
        let env = Env::new();
        let dir = mutated(&env, edit);
        let (report, code) = env.validate(&dir, &[]);
        assert!(code == 1 && error_fields(&report).contains(&field.to_owned()), "{field}: {report}");
    }

    let env = Env::new();
    let dir = mutated(&env, |m| {
        m["contributes"]["widgets"] = json!([{"id": "a", "file": "WidgetRing.qml", "defaultVariant": "default"}]);
        m["contributes"]["menuItems"] = json!([
            {"id": "a", "action": {"window": "panel"}},
            {"id": "b", "action": {"ipc": "go", "args": []}}
        ]);
    });
    let (report, code) = env.validate(&dir, &[]);
    assert_eq!(code, 0, "{report}");
}

#[test]
fn widget_settings_cannot_take_reserved_names() {
    let setting = |key: &str| json!([{"key": key, "type": "text", "label": "L", "default": ""}]);
    let names =
        ["id", "width", "anchors", "state", "plugin", "variant", "isRound", "onClick", "online", "textChanged", "Big"];
    for name in names {
        let env = Env::new();
        let dir = mutated(&env, |m| m["contributes"]["widgets"][0]["settings"] = setting(name));
        let (report, code) = env.validate(&dir, &[]);
        let field = "contributes.widgets[0].settings[0].key".to_owned();
        assert!(code == 1 && error_fields(&report).contains(&field), "{name}: {report}");
    }
    let env = Env::new();
    let dir = mutated(&env, |m| {
        m["contributes"]["settings"] = setting("width");
        m["contributes"]["widgets"][0]["settings"] = setting("color");
    });
    let (report, code) = env.validate(&dir, &[]);
    assert_eq!(code, 0, "{report}");
}

fn preview_issues(report: &Value, list: &str) -> Vec<String> {
    let issues = report[list].as_array().unwrap().iter().filter(|i| i["field"] == "preview");
    issues.map(|i| i["message"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn a_preview_is_required_of_repositories_and_advised_to_authors() {
    let png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut big = png.clone();
    big.resize(5 * 1024 * 1024 + 1, 0);
    type Case = (&'static str, Option<&'static str>, Vec<u8>, Option<&'static str>);
    let cases: Vec<Case> = vec![
        ("missing", None, Vec::new(), Some("there is no preview.png")),
        ("content", Some("preview.png"), b"<svg/>".to_vec(), Some("is not a PNG, JPEG or WebP image")),
        ("large", Some("preview.png"), big, Some("is bigger than 5 MiB")),
        ("png", Some("preview.png"), png, None),
        ("jpg", Some("preview.jpg"), b"\xff\xd8\xff\xe0".to_vec(), None),
        ("jpeg", Some("preview.jpeg"), b"\xff\xd8\xff\xe1".to_vec(), None),
        ("webp", Some("preview.webp"), b"RIFF\0\0\0\0WEBPVP8 ".to_vec(), None),
    ];
    for (case, name, bytes, problem) in cases {
        let env = Env::new();
        let dir = env.copy_of_fixture("subject");
        fs::remove_file(dir.join("preview.png")).unwrap();
        if let Some(name) = name {
            fs::write(dir.join(name), &bytes).unwrap();
        }
        let (report, code) = env.validate(&dir, &[]);
        assert_eq!((code, preview_issues(&report, "errors").len()), (0, 0), "{case}: {report}");
        let warnings = preview_issues(&report, "warnings");
        let linked = env.ok(&["link", dir.to_str().unwrap()]);
        assert_eq!(preview_issues(&linked, "warnings"), warnings, "{case}");
        assert_eq!(linked["installed"]["problems"], json!([]), "{case}");
        match problem {
            Some(problem) => {
                assert!(warnings[0].contains(problem) && warnings[0].contains("needed to publish"), "{warnings:?}")
            }
            None => assert!(warnings.is_empty(), "{case}: {warnings:?}"),
        }

        let repo = env.repo("sample");
        repo.version("1.0.0");
        fs::remove_file(repo.work.join("preview.png")).unwrap();
        if let Some(name) = name {
            fs::write(repo.work.join(name), &bytes).unwrap();
        }
        git(&repo.work, &["add", "-A"]);
        git(&repo.work, &["commit", "--quiet", "--allow-empty", "-m", "x"]);
        git(&repo.work, &["push", "--quiet", "origin", "main"]);
        let seen = env.ok(&["inspect", &repo.url()]);
        assert_eq!(preview_issues(&seen["validation"], "errors").len(), usize::from(problem.is_some()), "{case}");
        match problem {
            Some(problem) => {
                let error = env.fails(&["install", &repo.url(), "--force"]);
                assert!(error.contains("preview") && error.contains(problem), "{case}: {error}");
            }
            None => assert_eq!(env.ok(&["install", &repo.url(), "--force"])["installed"]["source"], "url"),
        }
    }
}

#[test]
fn a_linked_preview_does_not_count() {
    let env = Env::new();
    let dir = env.copy_of_fixture("subject");
    fs::rename(dir.join("preview.png"), dir.join("shot.png")).unwrap();
    symlink("shot.png", dir.join("preview.png")).unwrap();
    let warnings = preview_issues(&env.validate(&dir, &[]).0, "warnings");
    assert!(warnings[0].contains("not a regular file"), "{warnings:?}");
}

#[test]
fn an_update_without_a_preview_is_not_installed() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.ok(&["install", &format!("{}@main", repo.url())]);
    fs::remove_file(repo.work.join("preview.png")).unwrap();
    git(&repo.work, &["commit", "--quiet", "-am", "x"]);
    git(&repo.work, &["push", "--quiet", "origin", "main"]);
    assert!(error_of(&env.ok(&["update", ID])).contains("preview"));
    assert_eq!(env.lock()["plugins"][ID]["commit"], first);
}

#[test]
fn old_lock_files_read_as_unchecked() {
    let env = Env::new();
    let lock = env.path("state/plugins.lock.json");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, json!({"schema": 1, "plugins": {ID: {"source": "github", "version": "1.0.0"}}}).to_string())
        .unwrap();
    let entry = env.ok(&["list"])["plugins"][0].clone();
    assert_eq!((entry["approved"].clone(), entry["revoked"].clone()), (json!(false), Value::Null));
}

#[test]
fn invalid_registry_entries_are_reported() {
    let env = Env::new();
    let sha = "a".repeat(40);
    let good = listing("one.plugin", "someone/one", &sha, "1.0.0");
    let with = |key: &str, value: Value| {
        let mut entry = listing("bad.plugin", "someone/bad", &sha, "1.0.0");
        entry[key] = value;
        entry
    };
    env.registry(
        json!([
            good,
            with("id", json!("BAD")),
            with("name", json!("")),
            with("repo", json!("https://github.com/a/b")),
            with("repo", json!("a/b@main")),
            with("commit", json!("A".repeat(40))),
            with("commit", json!("abc")),
            with("version", Value::Null),
            with("authors", json!([1])),
            good,
            7
        ]),
        json!([]),
    );
    let out = env.ok(&["registry"]);
    assert_eq!(
        (out["ok"].clone(), out["stale"].clone(), out["error"].clone()),
        (json!(true), json!(false), Value::Null)
    );
    assert_eq!(out["plugins"].as_array().unwrap().len(), 1);
    assert_eq!(out["plugins"][0]["installed"], Value::Null);
    assert!(out["fetchedAt"].as_str().unwrap().ends_with('Z'));
    let invalid: Vec<_> = out["invalid"].as_array().unwrap().iter().map(|i| i["index"].as_u64().unwrap()).collect();
    assert_eq!(invalid, (1..11).collect::<Vec<_>>());
}

#[test]
fn registry_entries_say_what_is_installed() {
    let env = Env::new();
    let repo = env.repo("sample");
    let commit = repo.version("1.0.0");
    env.ok(&["install", &repo.url()]);
    env.registry(
        json!([listing(ID, &repo.url(), &commit, "1.0.0"), listing("other.plugin", "a/b", &commit, "1.0.0")]),
        json!([]),
    );
    let out = env.ok(&["registry"]);
    let installed = json!({"commit": commit, "version": "1.0.0", "source": "url", "approved": false});
    assert_eq!(out["plugins"][0]["installed"], installed);
    assert_eq!(out["plugins"][1]["installed"], Value::Null);

    let extra = env.path("extra.json");
    fs::write(
        &extra,
        json!({"schema": 1, "plugins": {"other.plugin": {"source": "github", "version": "3.0.0"}}}).to_string(),
    )
    .unwrap();
    let out = env.ok(&["registry", "--extra-lock", extra.to_str().unwrap()]);
    let installed = json!({"commit": null, "version": "3.0.0", "source": "nix", "approved": false});
    assert_eq!(out["plugins"][1]["installed"], installed);
}

#[test]
fn a_cached_registry_is_used_stale_and_only_for_its_own_source() {
    let env = Env::new();
    let repo = env.repo("sample");
    let commit = repo.version("1.0.0");

    let out = env.ok(&["registry"]);
    assert_eq!((out["ok"].clone(), out["plugins"].clone()), (json!(false), json!([])));
    assert!(out["error"].is_string() && out["fetchedAt"].is_null());
    assert!(env.fails(&["install", ID]).contains("marketplace is unavailable"));
    assert_eq!(env.ok(&["install", &repo.url()])["installed"]["approved"], false);

    env.list_at(&repo, &commit, "1.0.0");
    env.ok(&["registry"]);
    fs::remove_file(env.path("registry.json")).unwrap();
    let out = env.ok(&["registry"]);
    assert_eq!((out["ok"].clone(), out["stale"].clone()), (json!(true), json!(true)));
    assert!(out["error"].is_string() && out["fetchedAt"].is_string());
    assert_eq!(env.ok(&["install", ID])["installed"]["approved"], true);

    let other = env.path("other.json").display().to_string();
    for source in [other.as_str(), "registry.json", "http://example.com/r.json"] {
        let out = env.ok(&["registry", "--registry", source]);
        assert_eq!((out["ok"].clone(), out["plugins"].clone()), (json!(false), json!([])), "{source}");
    }
}

/// Answers every request with the status and body it holds at that moment
fn serve(answer: Arc<Mutex<(u16, String)>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}/registry.json", listener.local_addr().unwrap().port());
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            while lines.next().is_some_and(|line| line.is_ok_and(|line| !line.is_empty())) {}
            let (status, body) = answer.lock().unwrap().clone();
            let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body.as_bytes()));
        }
    });
    url
}

#[test]
fn an_http_registry_is_cached_refreshed_and_limited() {
    let env = Env::new();
    let sha = "a".repeat(40);
    let body = |ids: &[&str]| {
        let plugins: Vec<_> = ids.iter().map(|id| listing(id, "someone/x", &sha, "1.0.0")).collect();
        json!({"schema": 1, "plugins": plugins}).to_string()
    };
    let answer = Arc::new(Mutex::new((200, body(&["one.plugin"]))));
    let url = serve(answer.clone());
    let count = |extra: &[&str]| {
        let out = env.ok(&[&["registry", "--registry", &url][..], extra].concat());
        (out["ok"].clone(), out["plugins"].as_array().unwrap().len(), out["stale"].clone())
    };
    assert_eq!(count(&[]), (json!(true), 1, json!(false)));
    *answer.lock().unwrap() = (200, body(&["one.plugin", "two.plugin"]));
    assert_eq!(count(&[]), (json!(true), 1, json!(false)));
    assert_eq!(count(&["--refresh"]), (json!(true), 2, json!(false)));

    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7 * 3600);
    let stamp = fs::File::options().write(true).open(env.path("registries/fetched_at")).unwrap();
    *answer.lock().unwrap() = (500, String::new());
    assert_eq!(count(&[]), (json!(true), 2, json!(false)));
    stamp.set_modified(old).unwrap();
    assert_eq!(count(&[]), (json!(true), 2, json!(true)));

    *answer.lock().unwrap() = (200, " ".repeat(6 * 1024 * 1024));
    assert_eq!(count(&["--refresh"]), (json!(true), 2, json!(true)));

    let output = Command::new(env!("CARGO_BIN_EXE_serpantinum-core"))
        .args(["plugins", "registry", "--registry", &url, "--registry-cache"])
        .arg(env.path("strict"))
        .env("HOME", env.root.path())
        .env_remove("XDG_STATE_HOME")
        .output()
        .unwrap();
    let out: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(out["ok"], false);
}

#[test]
fn install_removes_its_staged_tree_and_inspect_keeps_it_for_a_pinned_install() {
    let env = Env::new();
    let repo = env.repo("sample");
    let commit = repo.version("1.0.0");
    let staged = env.path("staging").join(&commit);

    env.ok(&["inspect", &repo.url()]);
    assert!(staged.is_dir());
    env.ok(&["install", &format!("{}@{commit}", repo.url())]);
    assert!(!staged.exists());

    let second = repo.version("1.1.0");
    env.ok(&["install", &format!("{}@main", repo.url())]);
    assert!(!env.path("staging").join(&second).exists());
    let third = repo.version("1.2.0");
    env.ok(&["update", ID]);
    assert!(!env.path("staging").join(&third).exists());
    assert_eq!(read_manifest(&env.plugin_dir().join(ID))["version"], "1.2.0");
}

#[test]
fn old_staged_trees_are_deleted_at_the_start_of_inspect_and_install() {
    let env = Env::new();
    let repo = env.repo("sample");
    let commit = repo.version("1.0.0");
    let staging = env.path("staging");
    let day = std::time::Duration::from_secs(25 * 3600);
    let old_time = std::time::SystemTime::now() - day;
    let make = |name: &str, old: bool| {
        let dir = staging.join(name);
        fs::create_dir_all(&dir).unwrap();
        if old {
            fs::File::open(&dir).unwrap().set_modified(old_time).unwrap();
        }
        dir
    };
    let (old, fresh, other) = (make(&"a".repeat(40), true), make(&"b".repeat(40), false), make("not-a-commit", true));
    env.ok(&["inspect", &repo.url()]);
    assert!(!old.exists() && fresh.exists() && other.exists());

    let pinned = make(&"c".repeat(40), true);
    let staged = staging.join(&commit);
    fs::File::open(&staged).unwrap().set_modified(old_time).unwrap();
    env.ok(&["install", &format!("{}@{commit}", repo.url())]);
    assert!(!pinned.exists() && !staged.exists() && fresh.exists());
}
