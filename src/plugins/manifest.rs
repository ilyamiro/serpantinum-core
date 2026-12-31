//! The generic checks of `serpantinum-plugin.json` and of the plugin tree around it. What the
//! manifest's `contributes` holds is the shell's business, so only the files it points to are checked.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use semver::{Version, VersionReq};
use serde_json::{Map, Value as Json, json};

/// The file at the root of every plugin
pub const MANIFEST: &str = "serpantinum-plugin.json";
const MAX_TREE_BYTES: u64 = 50 * 1024 * 1024;
const PREVIEWS: &[&str] = &["preview.png", "preview.jpg", "preview.jpeg", "preview.webp"];
const MAX_PREVIEW_BYTES: u64 = 5 * 1024 * 1024;
const KNOWN_KEYS: &[&str] = &[
    "schema",
    "id",
    "name",
    "version",
    "api",
    "description",
    "license",
    "homepage",
    "icon",
    "main",
    "i18n",
    "authors",
    "tags",
    "serpantinum",
    "permissions",
    "programs",
    "contributes",
];
const CONTRIBUTIONS: &[&str] = &[
    "barModules",
    "widgets",
    "windows",
    "popups",
    "launcher",
    "quickActions",
    "settingsTabs",
    "settingsCards",
    "menuItems",
    "additions",
];
/// The pages of the settings a card can be on
const SETTINGS_PAGES: &[&str] = &[
    "general",
    "weather",
    "display",
    "lockscreen",
    "appearance",
    "wallpapers",
    "bar",
    "dock",
    "launcher",
    "osd",
    "notifications",
    "idle",
    "presets",
    "widgets",
    "app-themes",
    "bar-modules",
    "screenshot",
    "notification-styles",
    "wellbeing",
    "about",
];
/// The places in the shell's windows an addition can be in, and what it is there
const PLACES: &[(&str, Part)] = &[
    ("system.section", Part::File),
    ("system.toggle", Part::File),
    ("system.slider", Part::File),
    ("system.header", Part::Button(&[])),
    ("network.tab", Part::File),
    ("network.info", Part::File),
    ("volume.tab", Part::File),
    ("volume.header", Part::Button(&["output", "input", "app"])),
    ("volume.item", Part::Button(&["output", "input", "app"])),
    ("music.tab", Part::File),
    ("music.preset", Part::Bands),
    ("music.lyrics", Part::File),
    ("wallpaper.source", Part::File),
    ("wallpaper.filter", Part::File),
    ("wallpaper.item", Part::Button(&["image", "video"])),
    ("desktop.menu", Part::Button(&[])),
    ("dock.menu", Part::Button(&["app", "window"])),
    ("dock.item", Part::File),
    ("screenshot.tool", Part::Button(&[])),
    ("screenshot.qr", Part::Button(&[])),
];
const RESERVED_PREFIX: &str = "serpantinum.";
const RESERVED_OWNER: &str = "ilyamiro";
/// Names a widget setting cannot use: the shell keeps them for itself, or a face already has them as
/// an `Item` or `Widget`. It also skips every name that starts with `on` or ends with `Changed`
const RESERVED_SETTINGS: &[&str] = &[
    // What the shell stores with a placed widget
    "id",
    "wId",
    "type",
    "wType",
    "variant",
    "wVariant",
    "x",
    "y",
    "wX",
    "wY",
    "w",
    "h",
    "width",
    "height",
    "wWidth",
    "wHeight",
    "opacity",
    "wOpacity",
    "rotation",
    "wRotation",
    "imagePath",
    "wImagePath",
    "path",
    "stretchWidth",
    "wStretchWidth",
    "stretchHeight",
    "wStretchHeight",
    "offsetX",
    "offsetY",
    "anchor",
    "anchors",
    "anchorH",
    "anchorX",
    "horizontalAnchor",
    "hAnchor",
    "anchorHorizontal",
    "anchorV",
    "anchorY",
    "verticalAnchor",
    "vAnchor",
    "anchorVertical",
    "isRemoving",
    "wProps",
    // Members of every Item
    "objectName",
    "destroyed",
    "deleteLater",
    "parent",
    "data",
    "resources",
    "children",
    "childrenRect",
    "visibleChildren",
    "visible",
    "enabled",
    "z",
    "implicitWidth",
    "implicitHeight",
    "clip",
    "focus",
    "activeFocus",
    "activeFocusOnTab",
    "scale",
    "transform",
    "transformOrigin",
    "transformOriginPoint",
    "state",
    "states",
    "transitions",
    "left",
    "right",
    "top",
    "bottom",
    "horizontalCenter",
    "verticalCenter",
    "baseline",
    "baselineOffset",
    "smooth",
    "antialiasing",
    "layer",
    "containmentMask",
    // Members of the SDK's Widget
    "plugin",
    "previewMode",
    "editing",
    "lockScreen",
    "minWidth",
    "minHeight",
    "maxWidth",
    "maxHeight",
    "minAspect",
    "maxAspect",
    "isRound",
];
const FILE_EXTENSIONS: &[&str] = &[".qml", ".js", ".svg", ".png", ".jpg", ".jpeg", ".webp"];

/// What an addition is: a QML file, a button limited to some items, or an equalizer preset
enum Part {
    File,
    Button(&'static [&'static str]),
    Bands,
}

/// One thing wrong with a plugin, or worth a second look
pub struct Issue {
    pub field: String,
    pub message: String,
}

impl Issue {
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Issue { field: field.into(), message: message.into() }
    }

    pub fn to_json(&self) -> Json {
        json!({"field": self.field, "message": self.message})
    }
}

/// What checking a plugin directory found
pub struct Validation {
    pub manifest: Option<Json>,
    pub errors: Vec<Issue>,
    pub warnings: Vec<Issue>,
}

impl Validation {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// The verdict with its errors and warnings, and the manifest too when asked
    pub fn to_json(&self, with_manifest: bool) -> Json {
        let issues = |list: &[Issue]| Json::Array(list.iter().map(Issue::to_json).collect());
        let mut map = Map::new();
        map.insert("ok".to_owned(), Json::Bool(self.ok()));
        if with_manifest {
            map.insert("manifest".to_owned(), self.manifest.clone().unwrap_or(Json::Null));
        }
        map.insert("errors".to_owned(), issues(&self.errors));
        map.insert("warnings".to_owned(), issues(&self.warnings));
        Json::Object(map)
    }

    /// Warns an author that only the owner's repository can install a reserved id
    pub fn warn_reserved(&mut self) {
        if self.id().is_some_and(|id| id.starts_with(RESERVED_PREFIX)) {
            let message =
                format!("ids starting with {RESERVED_PREFIX} install only from {RESERVED_OWNER}'s repositories");
            self.warnings.push(Issue::new("id", message));
        }
    }

    /// Refuses a plugin fetched into `dir` that has no usable preview image
    pub fn require_preview(&mut self, dir: &Path) {
        if let Err(message) = check_preview(dir) {
            self.errors.push(Issue::new("preview", message));
        }
    }

    /// Warns the author of the plugin in `dir` that it needs a preview image to be published
    pub fn warn_preview(&mut self, dir: &Path) {
        if let Err(message) = check_preview(dir) {
            self.warnings.push(Issue::new("preview", format!("{message}; it is needed to publish")));
        }
    }

    /// The manifest's `permissions`
    pub fn permissions(&self) -> Option<Vec<Json>> {
        let manifest = self.manifest.as_ref()?;
        Some(manifest.get("permissions").and_then(Json::as_array).cloned().unwrap_or_default())
    }

    /// Refuses a reserved id of a plugin fetched from the GitHub repository `repo`, when it is not
    /// the owner's
    pub fn reserve(&mut self, repo: Option<&str>) {
        let owned = repo.and_then(|r| r.split_once('/')).is_some_and(|(o, _)| o.eq_ignore_ascii_case(RESERVED_OWNER));
        if !owned && self.id().is_some_and(|id| id.starts_with(RESERVED_PREFIX)) {
            self.errors.push(Issue::new("id", format!("ids starting with {RESERVED_PREFIX} are reserved")));
        }
    }

    /// The manifest's version, when it has one
    pub fn version(&self) -> Option<&str> {
        self.manifest.as_ref()?.get("version")?.as_str()
    }

    /// The errors on one line, for a refusal
    pub fn summary(&self) -> String {
        let issues: Vec<String> = self.errors.iter().map(|i| format!("{}: {}", i.field, i.message)).collect();
        issues.join("; ")
    }

    /// The plugin's id, when the manifest has a valid one
    pub fn id(&self) -> Option<&str> {
        self.manifest.as_ref()?.get("id")?.as_str().filter(|id| valid_id(id))
    }
}

/// Whether `id` is a dotted name of lowercase words, like `someone.pomodoro`
pub fn valid_id(id: &str) -> bool {
    let word = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    (3..=64).contains(&id.len()) && id.contains('.') && id.split('.').all(word)
}

/// Checks the plugin in `dir` against the manifest rules, and `host` against its `serpantinum`
/// requirement when given
pub fn validate(dir: &Path, host: Option<&Version>) -> Validation {
    let mut result = Validation { manifest: None, errors: Vec::new(), warnings: Vec::new() };
    let root = match dir.canonicalize() {
        Ok(root) if root.is_dir() => root,
        _ => {
            result.errors.push(Issue::new("dir", format!("{} is not a directory", dir.display())));
            return result;
        }
    };
    let text = match fs::read_to_string(root.join(MANIFEST)) {
        Ok(text) => text,
        Err(e) => {
            result.errors.push(Issue::new(MANIFEST, format!("cannot read it: {e}")));
            return result;
        }
    };
    match serde_json::from_str::<Json>(&text) {
        Ok(Json::Object(map)) => {
            check_fields(&map, &root, host, &mut result);
            result.manifest = Some(Json::Object(map));
        }
        Ok(_) => result.errors.push(Issue::new(MANIFEST, "is not a JSON object")),
        Err(e) => result.errors.push(Issue::new(MANIFEST, format!("is not valid JSON: {e}"))),
    }
    if result.manifest.is_some() {
        check_tree(&root, &mut result.errors);
    }
    result
}

fn check_fields(map: &Map<String, Json>, root: &Path, host: Option<&Version>, result: &mut Validation) {
    let errors = &mut result.errors;
    for key in map.keys().filter(|k| !KNOWN_KEYS.contains(&k.as_str())) {
        result.warnings.push(Issue::new(key, "unknown key"));
    }
    if map.get("schema").and_then(Json::as_u64) != Some(1) {
        errors.push(Issue::new("schema", "must be 1"));
    }
    match map.get("id").and_then(Json::as_str) {
        Some(id) if valid_id(id) => {}
        _ => errors
            .push(Issue::new("id", "must be a dotted lowercase name of 3 to 64 characters, like someone.pomodoro")),
    }
    if !map.get("name").and_then(Json::as_str).is_some_and(|n| !n.trim().is_empty()) {
        errors.push(Issue::new("name", "must be a non-empty string"));
    }
    if !map.get("version").and_then(Json::as_str).is_some_and(|v| Version::parse(v).is_ok()) {
        errors.push(Issue::new("version", "must be a semantic version"));
    }
    if !map.get("api").and_then(Json::as_u64).is_some_and(|api| api > 0) {
        errors.push(Issue::new("api", "must be a positive integer"));
    }
    for key in ["description", "license", "homepage", "icon", "main", "i18n"] {
        if map.get(key).is_some_and(|v| !v.is_string()) {
            errors.push(Issue::new(key, "must be a string"));
        }
    }
    for key in ["authors", "permissions", "tags"] {
        match map.get(key) {
            None => {}
            Some(Json::Array(items)) if items.iter().all(Json::is_string) => {}
            Some(_) => errors.push(Issue::new(key, "must be an array of strings")),
        }
    }
    if let Some(programs) = map.get("programs") {
        check_programs(programs, errors);
    }
    if map.get("contributes").is_some_and(|v| !v.is_object()) {
        errors.push(Issue::new("contributes", "must be an object"));
    }
    match map.get("serpantinum") {
        None => {}
        Some(Json::String(text)) => match VersionReq::parse(text) {
            Ok(req) => {
                if host.is_some_and(|version| !req.matches(version)) {
                    errors.push(Issue::new("serpantinum", format!("requires Serpantinum {req}")));
                }
            }
            Err(_) => errors.push(Issue::new("serpantinum", "must be a semantic version requirement")),
        },
        Some(_) => errors.push(Issue::new("serpantinum", "must be a string")),
    }

    if let Some(main) = map.get("main").and_then(Json::as_str) {
        check_path(root, "main", main, false, errors);
    }
    if let Some(i18n) = map.get("i18n").and_then(Json::as_str) {
        check_catalogue(root, i18n, errors);
    }
    if let Some(icon) = map.get("icon").and_then(Json::as_str).filter(|i| i.contains('.')) {
        check_path(root, "icon", icon, false, errors);
    }
    if let Some(contributes) = map.get("contributes") {
        check_contributed_files(root, "contributes", contributes, errors);
        check_contributions(contributes, errors, &mut result.warnings);
    }
}

/// The names of the programs a plugin runs, each alone or in an object that can say it is optional
fn check_programs(programs: &Json, errors: &mut Vec<Issue>) {
    let Json::Array(items) = programs else {
        errors.push(Issue::new("programs", "must be an array"));
        return;
    };
    let mut seen = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match program_name(item) {
            Some(name) if !seen.contains(&name) => seen.push(name),
            Some(_) => errors.push(Issue::new(format!("programs[{index}]"), "is used twice")),
            None => {
                let message = "must be the name of a program without its path, or an object with that name";
                errors.push(Issue::new(format!("programs[{index}]"), message));
            }
        }
        if item.get("optional").is_some_and(|v| !v.is_boolean()) {
            errors.push(Issue::new(format!("programs[{index}].optional"), "must be true or false"));
        }
    }
}

/// The program an entry of `programs` names, when it is one the shell accepts
pub fn program_name(item: &Json) -> Option<&str> {
    let name = if item.is_object() { item.get("name")? } else { item }.as_str()?;
    let rest = |b: u8| b.is_ascii_alphanumeric() || b"._+-".contains(&b);
    let start = name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
    (start && name.bytes().all(|b| rest(b) || b == b'_')).then_some(name)
}

/// Checks the known contributions for everything the shell would silently skip. Unknown ones are
/// left to the shell
fn check_contributions(contributes: &Json, errors: &mut Vec<Issue>, warnings: &mut Vec<Issue>) {
    for kind in CONTRIBUTIONS {
        let items = match contributes.get(kind) {
            None => continue,
            Some(Json::Array(items)) => items,
            Some(_) => {
                errors.push(Issue::new(format!("contributes.{kind}"), "must be an array"));
                continue;
            }
        };
        let mut seen = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let field = format!("contributes.{kind}[{index}]");
            match item.get("id").and_then(Json::as_str) {
                Some(id) if valid_local_id(id) && !seen.contains(&id) => seen.push(id),
                Some(id) if valid_local_id(id) => errors.push(Issue::new(format!("{field}.id"), "is used twice")),
                _ => errors.push(Issue::new(format!("{field}.id"), "must be lowercase letters, digits, _ or -")),
            }
            match *kind {
                "barModules" => check_faces(&field, item, "face", errors),
                "widgets" => {
                    check_faces(&field, item, "file", errors);
                    if let Some(settings) = item.get("settings") {
                        let field = format!("{field}.settings");
                        check_settings(&field, settings, errors);
                        check_reserved(&field, settings, errors);
                    }
                }
                "menuItems" => check_action(&field, item, contributes, errors),
                "additions" => check_addition(&field, item, contributes, errors, warnings),
                "settingsCards" => {
                    check_qml(&field, item, "file", true, errors);
                    match item.get("page").and_then(Json::as_str) {
                        Some(page) if SETTINGS_PAGES.contains(&page) => {}
                        Some(page) => {
                            let message = format!("no settings page is known as {page}, so the card may not show");
                            warnings.push(Issue::new(format!("{field}.page"), message));
                        }
                        None => errors.push(Issue::new(format!("{field}.page"), "must name a settings page")),
                    }
                }
                _ => check_qml(&field, item, "file", true, errors),
            }
        }
    }
    match contributes.get("settings") {
        None => {}
        Some(Json::String(path)) if path.ends_with(".qml") => {}
        Some(settings @ Json::Array(_)) => check_settings("contributes.settings", settings, errors),
        Some(_) => errors.push(Issue::new("contributes.settings", "must be a .qml file or an array")),
    }
}

/// An addition needs what its place takes: a file, an action or ten bands. A place that is not known
/// may be one of a newer shell
fn check_addition(field: &str, item: &Json, contributes: &Json, errors: &mut Vec<Issue>, warnings: &mut Vec<Issue>) {
    let Some(place) = item.get("place").and_then(Json::as_str) else {
        errors.push(Issue::new(format!("{field}.place"), "must name a place"));
        return;
    };
    let Some((_, part)) = PLACES.iter().find(|(name, _)| *name == place) else {
        let message = format!("no place is known as {place}, so it may not show");
        warnings.push(Issue::new(format!("{field}.place"), message));
        return;
    };
    let mut targets: &[&str] = &[];
    match part {
        Part::File => check_qml(field, item, "file", true, errors),
        Part::Button(items) => {
            targets = items;
            check_action(field, item, contributes, errors);
        }
        Part::Bands => {
            let fits = |band: &Json| band.as_f64().is_some_and(|b| b.abs() <= 12.0);
            if !item.get("bands").and_then(Json::as_array).is_some_and(|b| b.len() == 10 && b.iter().all(fits)) {
                errors.push(Issue::new(format!("{field}.bands"), "must be ten numbers from -12 to 12"));
            }
        }
    }
    let Some(chosen) = item.get("for") else { return };
    let known = |t: &Json| t.as_str().is_some_and(|t| targets.contains(&t));
    if targets.is_empty() {
        errors.push(Issue::new(format!("{field}.for"), format!("does not work in {place}")));
    } else if !chosen.as_array().is_some_and(|c| !c.is_empty() && c.iter().all(known)) {
        errors.push(Issue::new(format!("{field}.for"), format!("must be an array of {}", targets.join(", "))));
    }
}

/// `item[key]` must name a `.qml` file, and may be absent only when it is not `required`
fn check_qml(field: &str, item: &Json, key: &str, required: bool, errors: &mut Vec<Issue>) {
    match item.get(key) {
        None if !required => {}
        Some(Json::String(path)) if path.ends_with(".qml") => {}
        _ => errors.push(Issue::new(format!("{field}.{key}"), "must be a .qml file")),
    }
}

/// A bar module or a widget needs `key` or variants that have it, and `defaultVariant` must be one of
/// them. A widget with no variants has the one the shell calls `default`
fn check_faces(field: &str, item: &Json, key: &str, errors: &mut Vec<Issue>) {
    let variants = item.get("variants").filter(|v| !v.is_null());
    let bar = key == "face";
    check_qml(field, item, key, variants.is_none(), errors);
    let names: Vec<&str> = match variants {
        None if bar => Vec::new(),
        None => vec!["default"],
        Some(Json::Object(map)) => {
            for (name, variant) in map {
                let field = format!("{field}.variants.{name}");
                if !valid_local_id(name) {
                    errors.push(Issue::new(field.clone(), "must be named with lowercase letters, digits, _ or -"));
                }
                check_qml(&field, variant, key, true, errors);
            }
            if map.is_empty() && !(bar && item.get(key).is_some()) {
                errors.push(Issue::new(format!("{field}.variants"), "must not be empty"));
            }
            map.keys().map(String::as_str).collect()
        }
        Some(_) => {
            errors.push(Issue::new(format!("{field}.variants"), "must be an object"));
            return;
        }
    };
    if let Some(default) = item.get("defaultVariant")
        && !default.as_str().is_some_and(|d| names.contains(&d))
    {
        errors.push(Issue::new(format!("{field}.defaultVariant"), "must name one of the variants"));
    }
}

/// A menu item does one thing: an IPC call, or opening a window or popup the plugin declares
fn check_action(field: &str, item: &Json, contributes: &Json, errors: &mut Vec<Issue>) {
    let action = item.get("action");
    let kinds: Vec<(&str, &str)> = ["ipc", "window", "popup"]
        .into_iter()
        .filter_map(|kind| Some((kind, action?.get(kind)?.as_str().filter(|v| !v.is_empty())?)))
        .collect();
    let [(kind, target)] = kinds[..] else {
        errors.push(Issue::new(format!("{field}.action"), "must have exactly one of ipc, window or popup"));
        return;
    };
    if kind == "ipc" {
        if action.and_then(|a| a.get("args")).is_some_and(|args| !args.is_array()) {
            errors.push(Issue::new(format!("{field}.action.args"), "must be an array"));
        }
        return;
    }
    let declared = contributes.get(format!("{kind}s")).and_then(Json::as_array);
    if !declared.is_some_and(|items| items.iter().any(|i| i["id"] == target)) {
        errors.push(Issue::new(format!("{field}.action.{kind}"), format!("the plugin has no {kind} {target}")));
    }
}

/// A widget setting reaches the face as a property of its name, so the name must be free for one
fn check_reserved(field: &str, settings: &Json, errors: &mut Vec<Issue>) {
    let Json::Array(items) = settings else { return };
    for (index, item) in items.iter().enumerate() {
        let Some(key) = item.get("key").and_then(Json::as_str).filter(|key| valid_key(key)) else { continue };
        let message = if RESERVED_SETTINGS.contains(&key) || key.starts_with("on") || key.ends_with("Changed") {
            "is a name the shell reserves"
        } else if key.starts_with(|c: char| c.is_ascii_uppercase()) {
            "must start with a lowercase letter"
        } else {
            continue;
        };
        errors.push(Issue::new(format!("{field}[{index}].key"), message));
    }
}

fn valid_local_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn valid_key(key: &str) -> bool {
    key.starts_with(|c: char| c.is_ascii_alphabetic()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn check_settings(field: &str, settings: &Json, errors: &mut Vec<Issue>) {
    let Json::Array(items) = settings else {
        errors.push(Issue::new(field, "must be an array"));
        return;
    };
    let mut seen = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let mut fail = |name: &str, message: &str| {
            errors.push(Issue::new(format!("{field}[{index}].{name}"), message));
        };
        match item.get("key").and_then(Json::as_str).filter(|key| valid_key(key)) {
            Some(key) if !seen.contains(&key) => seen.push(key),
            Some(_) => fail("key", "is used twice"),
            None => fail("key", "must be a name of letters, digits and _ that starts with a letter"),
        }
        if !item.get("label").is_some_and(Json::is_string) {
            fail("label", "must be a string");
        }
        let default = item.get("default");
        let fits = match item.get("type").and_then(Json::as_str) {
            Some("switch") => default.is_some_and(Json::is_boolean),
            Some("text") => default.is_some_and(Json::is_string),
            Some("number") => {
                for bound in ["min", "max"] {
                    if !item.get(bound).is_some_and(Json::is_number) {
                        fail(bound, "must be a number");
                    }
                }
                default.is_some_and(Json::is_number)
            }
            Some("select") => {
                let options = item.get("options").and_then(Json::as_array).filter(|options| {
                    !options.is_empty()
                        && options.iter().all(|o| {
                            o.get("value").is_some_and(|v| v.is_string() || v.is_number() || v.is_boolean())
                                && o.get("label").is_some_and(Json::is_string)
                        })
                });
                if options.is_none() {
                    fail("options", "must be a non-empty array of objects with a value and a label");
                }
                options.is_none_or(|options| options.iter().any(|o| o.get("value") == default))
            }
            _ => {
                fail("type", "must be switch, number, text or select");
                true
            }
        };
        if !fits {
            fail("default", "must be a value of the setting's type");
        }
    }
}

/// Resolves the relative path `value` inside `root`, or says why it cannot be
fn resolve(root: &Path, value: &str) -> Result<PathBuf, &'static str> {
    let path = Path::new(value);
    if value.is_empty() {
        return Err("must not be empty");
    }
    if path.is_absolute() {
        return Err("must be a relative path");
    }
    if path.components().any(|c| c == Component::ParentDir) {
        return Err("must not contain ..");
    }
    let full = root.join(path).canonicalize().map_err(|_| "does not exist")?;
    if full.starts_with(root) { Ok(full) } else { Err("points outside the plugin") }
}

fn check_path(root: &Path, field: &str, value: &str, dir: bool, errors: &mut Vec<Issue>) -> Option<PathBuf> {
    match resolve(root, value) {
        Ok(full) if full.is_dir() == dir => Some(full),
        Ok(_) => {
            errors.push(Issue::new(field, if dir { "is not a directory" } else { "is not a file" }));
            None
        }
        Err(message) => {
            errors.push(Issue::new(field, message));
            None
        }
    }
}

fn check_catalogue(root: &Path, value: &str, errors: &mut Vec<Issue>) {
    let Some(dir) = check_path(root, "i18n", value, true, errors) else { return };
    let parsed = fs::read_to_string(dir.join("en.json"))
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str::<Json>(&text).map_err(|e| e.to_string()));
    if let Err(e) = parsed {
        errors.push(Issue::new("i18n", format!("en.json is not usable: {e}")));
    }
}

fn check_contributed_files(root: &Path, field: &str, value: &Json, errors: &mut Vec<Issue>) {
    match value {
        Json::String(text) => {
            let lower = text.to_ascii_lowercase();
            if FILE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
                check_path(root, field, text, false, errors);
            }
        }
        Json::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                check_contributed_files(root, &format!("{field}[{index}]"), item, errors);
            }
        }
        Json::Object(map) => {
            for (key, item) in map.iter().filter(|(key, item)| !(*key == "settings" && item.is_array())) {
                check_contributed_files(root, &format!("{field}.{key}"), item, errors);
            }
        }
        _ => {}
    }
}

/// The first of the preview files that exists must be a small enough image
fn check_preview(root: &Path) -> Result<(), String> {
    let (name, meta) = PREVIEWS
        .iter()
        .find_map(|name| Some((name, fs::symlink_metadata(root.join(name)).ok()?)))
        .ok_or_else(|| format!("there is no {}", PREVIEWS.join(", ")))?;
    if !meta.is_file() {
        return Err(format!("{name} is not a regular file"));
    }
    if meta.len() > MAX_PREVIEW_BYTES {
        return Err(format!("{name} is bigger than 5 MiB"));
    }
    let mut head = Vec::new();
    File::open(root.join(name))
        .and_then(|file| file.take(12).read_to_end(&mut head))
        .map_err(|e| format!("cannot read {name}: {e}"))?;
    let png = head.starts_with(b"\x89PNG\r\n\x1a\n");
    let jpeg = head.starts_with(b"\xff\xd8\xff");
    let webp = head.starts_with(b"RIFF") && head.get(8..) == Some(b"WEBP".as_slice());
    if png || jpeg || webp { Ok(()) } else { Err(format!("{name} is not a PNG, JPEG or WebP image")) }
}

/// Looks for links leading out of `root`, a `.gitmodules` file and a tree that is too big
fn check_tree(root: &Path, errors: &mut Vec<Issue>) {
    let mut total = 0u64;
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap_or(&path).display().to_string();
            let Ok(meta) = fs::symlink_metadata(&path) else { continue };
            if entry.file_name() == ".gitmodules" {
                errors.push(Issue::new(relative.clone(), "submodules are not allowed"));
            }
            if meta.is_symlink() {
                match path.canonicalize() {
                    Ok(target) if target.starts_with(root) => {}
                    Ok(_) => errors.push(Issue::new(relative, "is a link that points outside the plugin")),
                    Err(_) => errors.push(Issue::new(relative, "is a link that cannot be resolved")),
                }
            } else if meta.is_dir() {
                pending.push(path);
            } else {
                total += meta.len();
            }
        }
    }
    if total > MAX_TREE_BYTES {
        errors.push(Issue::new("dir", "is bigger than 50 MB"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_ids_belong_to_one_owner() {
        for (repo, allowed) in
            [(Some("ilyamiro/x"), true), (Some("IlyaMiro/x"), true), (Some("someone/x"), false), (None, false)]
        {
            let manifest = Some(json!({"id": "serpantinum.x"}));
            let mut validation = Validation { manifest, errors: Vec::new(), warnings: Vec::new() };
            validation.reserve(repo);
            assert_eq!(validation.ok(), allowed, "{repo:?}");
        }
    }
}
