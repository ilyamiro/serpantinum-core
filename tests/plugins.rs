//! `plugins` against temporary directories and local bare git repositories. The commands need no
//! daemon, bus or network: sources are `file://` URLs, accepted with `--allow-any-host`.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
            .arg("--allow-any-host")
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

    fn publish_registry(&self, registry: &Value) {
        fs::write(self.work.join("registry.json"), registry.to_string()).unwrap();
        git(&self.work, &["add", "-A"]);
        git(&self.work, &["commit", "--quiet", "-m", "x"]);
        git(&self.work, &["push", "--quiet", "origin", "main"]);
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
    assert!(error.contains("already installed") && error.contains("--force"), "{error}");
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
    assert!(env.fails(&["install", &repo.url()]).contains("--force"));
    let forced = env.ok(&["install", &repo.url(), "--force"]);
    assert_eq!(forced["installed"]["source"], "url");
    assert!(!fs::symlink_metadata(env.plugin_dir().join(ID)).unwrap().is_symlink());
    assert!(source.join("Main.qml").is_file());

    let env = Env::new();
    copy_tree(&fixture(), &env.plugin_dir().join(ID));
    assert!(env.fails(&["install", &repo.url()]).contains("--force"));
    env.ok(&["install", &repo.url(), "--force"]);
}

#[test]
fn update_check_reports_a_new_commit() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.ok(&["install", &format!("{}@main", repo.url())]);
    assert_eq!(env.ok(&["update", "--check"]), json!({"updates": []}));
    let second = repo.version("1.1.0");
    let out = env.ok(&["update", "--check"]);
    assert_eq!(out, json!({"updates": [{"id": ID, "ref": "main", "current": first, "latest": second}]}));
    assert_eq!(env.ok(&["update", "--check", ID]), out);
    assert!(env.fails(&["update", "--check", "other.id"]).contains("not installed"));
}

#[test]
fn update_installs_the_new_commit() {
    let env = Env::new();
    let repo = env.repo("sample");
    repo.version("1.0.0");
    let installed = env.ok(&["install", &format!("{}@main", repo.url())]);
    assert_eq!(env.ok(&["update"]), json!({"updated": [], "failed": []}));
    let second = repo.version("1.1.0");
    let out = env.ok(&["update"]);
    let entry = &out["updated"][0];
    assert_eq!(out["failed"], json!([]));
    assert_eq!(
        (entry["id"].clone(), entry["commit"].clone(), entry["version"].clone()),
        (json!(ID), json!(second), json!("1.1.0"))
    );
    assert_eq!(entry["installedAt"], installed["installed"]["installedAt"]);
    assert_eq!(read_manifest(&env.plugin_dir().join(ID))["version"], "1.1.0");
    assert_eq!(env.lock()["plugins"][ID]["commit"], second);
    assert_eq!(env.ok(&["update", "--check"]), json!({"updates": []}));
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
    assert!(env.ok(&["update"])["failed"][0]["error"].as_str().unwrap().contains("validation failed"));

    fs::rename(&repo.bare, env.path("moved.git")).unwrap();
    assert_eq!(env.ok(&["update"])["failed"][0]["id"], ID);
    assert!(env.fails(&["update", "--check"]).contains(ID));
}

#[test]
fn commit_pinned_and_linked_plugins_are_not_updated() {
    let env = Env::new();
    let repo = env.repo("sample");
    let first = repo.version("1.0.0");
    env.ok(&["install", &format!("{}@{first}", repo.url())]);
    repo.version("1.1.0");
    assert_eq!(env.ok(&["update", "--check"]), json!({"updates": []}));
    assert_eq!(env.ok(&["update"]), json!({"updated": [], "failed": []}));
    let out = env.ok(&["update", ID]);
    assert_eq!(out["failed"][0]["id"], ID);
    assert_eq!(env.ok(&["update", "--check", ID]), json!({"updates": []}));

    let env = Env::new();
    let dev = env.copy_of_fixture("dev");
    env.ok(&["link", dev.to_str().unwrap()]);
    assert_eq!(env.ok(&["update", "--check"]), json!({"updates": []}));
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
    assert!(env.fails(&["link", dev.to_str().unwrap()]).contains("--force"));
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
        command.args(["plugins", "inspect", source]);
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
    for args in
        [&[][..], &["bogus"], &["install"], &["install", "a/b", "c/d"], &["remove"], &["--nope"], &["list", "--lock"]]
    {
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

fn entry(id: &str, name: &str) -> Value {
    json!({"id": id, "repo": "someone/thing", "name": name, "tags": ["a"]})
}

fn registry_file(env: &Env, name: &str, plugins: Value) -> String {
    let path = env.path(name);
    fs::write(&path, json!({"schema": 1, "plugins": plugins}).to_string()).unwrap();
    path.display().to_string()
}

fn registry(env: &Env, sources: &[&str], extra: &[&str]) -> Value {
    let mut args = vec!["registry", "--registry-cache"];
    let cache = env.path("registries").display().to_string();
    args.push(&cache);
    for source in sources {
        args.extend(["--registry", source]);
    }
    args.extend(extra);
    env.ok(&args)
}

#[test]
fn a_local_registry_is_read_and_invalid_entries_are_reported() {
    let env = Env::new();
    let file = registry_file(
        &env,
        "r.json",
        json!([
            entry("one.plugin", "One"),
            {"id": "BAD", "repo": "a/b", "name": "x"},
            {"id": "two.plugin", "repo": "a/b", "name": ""},
            {"id": "three.plugin", "repo": "not a repo", "name": "x"},
            {"id": "four.plugin", "repo": "https://example.com/x.git", "name": "Four", "authors": [1]},
            {"id": "five.plugin", "repo": "https://example.com/x.git", "name": "Five", "ref": null},
            7
        ]),
    );
    let out = registry(&env, &[&file], &[]);
    let ids: Vec<_> = out["plugins"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["one.plugin", "five.plugin"]);
    assert_eq!(out["plugins"][0]["registry"], file);
    assert_eq!(out["plugins"][0]["installed"], Value::Null);
    let source = &out["sources"][0];
    assert_eq!(
        (source["ok"].clone(), source["count"].clone(), source["stale"].clone()),
        (json!(true), json!(2), json!(false))
    );
    assert_eq!((source["error"].clone(), source["fetchedAt"].clone()), (Value::Null, Value::Null));
    let invalid: Vec<_> = source["invalid"].as_array().unwrap().iter().map(|i| i["index"].as_u64().unwrap()).collect();
    assert_eq!(invalid, [1, 2, 3, 4, 6]);
}

#[test]
fn a_missing_or_broken_local_registry_is_not_a_failure_of_the_command() {
    let env = Env::new();
    let broken = env.path("broken.json");
    fs::write(&broken, "{").unwrap();
    let missing = env.path("missing.json").display().to_string();
    let out = registry(&env, &[&missing, broken.to_str().unwrap()], &[]);
    assert_eq!(out["plugins"], json!([]));
    for source in out["sources"].as_array().unwrap() {
        assert_eq!(source["ok"], false);
        assert!(source["error"].is_string());
    }
}

#[test]
fn the_first_registry_wins_a_duplicate_id() {
    let env = Env::new();
    let first = registry_file(&env, "a.json", json!([entry("dup.plugin", "First"), entry("only.a", "A")]));
    let second = registry_file(&env, "b.json", json!([entry("dup.plugin", "Second"), entry("only.b", "B")]));
    let out = registry(&env, &[&first, &second], &[]);
    let names: Vec<_> = out["plugins"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["First", "A", "B"]);
    assert_eq!(out["plugins"][2]["registry"], second);
    assert_eq!(out["sources"][1]["count"], 2);
}

#[test]
fn a_git_registry_is_cached_refreshed_and_used_stale_when_the_remote_breaks() {
    let env = Env::new();
    let repo = env.repo("registry");
    repo.publish_registry(&json!({"schema": 1, "plugins": [entry("git.one", "One")]}));
    let source = repo.url();

    let out = registry(&env, &[&source], &[]);
    assert_eq!(out["plugins"][0]["id"], "git.one");
    let report = &out["sources"][0];
    assert_eq!((report["ok"].clone(), report["stale"].clone()), (json!(true), json!(false)));
    assert!(report["fetchedAt"].as_str().unwrap().ends_with('Z'));
    let dirs: Vec<_> = fs::read_dir(env.path("registries")).unwrap().flatten().collect();
    assert_eq!(dirs.len(), 1);
    assert_eq!(dirs[0].file_name().len(), 64);
    let mut kept: Vec<_> =
        fs::read_dir(dirs[0].path()).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
    kept.sort();
    assert_eq!(kept, ["fetched_at", "registry.json"]);

    repo.publish_registry(&json!({"schema": 1, "plugins": [entry("git.one", "One"), entry("git.two", "Two")]}));
    assert_eq!(registry(&env, &[&source], &[])["plugins"].as_array().unwrap().len(), 1);
    assert_eq!(registry(&env, &[&source], &["--refresh"])["plugins"].as_array().unwrap().len(), 2);

    fs::rename(&repo.bare, env.path("moved.git")).unwrap();
    assert_eq!(registry(&env, &[&source], &[])["sources"][0]["stale"], false);
    let out = registry(&env, &[&source], &["--refresh"]);
    let report = &out["sources"][0];
    assert_eq!((report["ok"].clone(), report["stale"].clone()), (json!(true), json!(true)));
    assert!(report["error"].is_string() && report["fetchedAt"].is_string());
    assert_eq!(out["plugins"].as_array().unwrap().len(), 2);
}

#[test]
fn a_git_registry_that_cannot_be_fetched_and_was_never_cached_fails_softly() {
    let env = Env::new();
    let gone = format!("file://{}", env.path("nowhere.git").display());
    let out = registry(&env, &[&gone], &[]);
    assert_eq!(out["sources"][0]["ok"], false);
    assert_eq!(out["plugins"], json!([]));

    let repo = env.repo("empty");
    repo.version("1.0.0");
    let out = registry(&env, &[&repo.url()], &[]);
    assert!(out["sources"][0]["error"].as_str().unwrap().contains("registry.json"));
}

#[test]
fn registry_entries_say_what_is_installed() {
    let env = Env::new();
    let repo = env.repo("sample");
    let commit = repo.version("1.0.0");
    env.ok(&["install", &repo.url()]);
    let file = registry_file(&env, "r.json", json!([entry(ID, "Sample"), entry("other.plugin", "Other")]));
    let out = registry(&env, &[&file], &[]);
    assert_eq!(out["plugins"][0]["installed"], json!({"commit": commit, "version": "1.0.0", "source": "url"}));
    assert_eq!(out["plugins"][1]["installed"], Value::Null);

    let extra = env.path("extra.json");
    fs::write(
        &extra,
        json!({"schema": 1, "plugins": {"other.plugin": {"source": "github", "version": "3.0.0"}}}).to_string(),
    )
    .unwrap();
    let out = registry(&env, &[&file], &["--extra-lock", extra.to_str().unwrap()]);
    assert_eq!(out["plugins"][1]["installed"], json!({"commit": null, "version": "3.0.0", "source": "nix"}));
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
    env.ok(&["update"]);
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
