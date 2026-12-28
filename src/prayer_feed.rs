//! The daemon's prayer notification feed: wakes on a short interval, reloads the settings file when
//! it changes, and sends one reminder for each prayer inside its before-time and grace window. It
//! depends on no lease, so reminders arrive while the shell is closed, and failures only log.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use serde_json::{Value as Json, json};

use crate::notify::{self, Request};
use crate::prayer::{self, PrayerId, PrayerInstant, PrayerSettings};
use crate::screentime;

/// How long after a prayer time a missed reminder may still be sent
pub const GRACE_MS: i64 = 5 * 60 * 1000;
/// How often the feed looks at the clock and settings, even when nothing is due, so suspend,
/// clock changes and settings changes are noticed
pub const WAKE_INTERVAL: Duration = Duration::from_secs(10);
const NOTIFY_APP: &str = "Serpantinum";
const NOTIFY_ICON: &str = "appointment-soon";

/// The environment the daemon's feed reads, besides those `prayer` reads for the system timezone
pub const PRAYER_FEED_VARS: &[&str] =
    &["QS_SETTINGS", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "SERPANTINUM_DIR", "HOME", "LC_ALL", "LC_MESSAGES", "LANG"];

/// Where the feed finds the settings, the language files and its notification state
#[derive(Debug, Clone, PartialEq, Eq)]
struct Paths {
    settings: PathBuf,
    state: PathBuf,
    languages: PathBuf,
}

impl Paths {
    fn new(env: &HashMap<String, String>) -> Self {
        let var = |name: &str| env.get(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let home = var("HOME").unwrap_or_default();
        let config_home = var("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let state_home = var("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local/state"));
        Self {
            settings: var("QS_SETTINGS").unwrap_or_else(|| config_home.join("serpantinum/settings.json")),
            state: state_home.join("serpantinum/prayer_notified.json"),
            languages: var("SERPANTINUM_DIR").map(|dir| dir.join("assets/languages")).unwrap_or_default(),
        }
    }
}

/// Which prayers have been notified for the local date in `date`
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Notified {
    date: String,
    notified: BTreeSet<String>,
}

impl Notified {
    fn new(date: &str) -> Self {
        Self { date: date.to_owned(), notified: BTreeSet::new() }
    }

    fn load(path: &Path, date: &str) -> Self {
        let data: Json =
            std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        if data["date"].as_str() != Some(date) {
            return Self::new(date);
        }
        let notified = data["notified"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect();
        Self { date: date.to_owned(), notified }
    }

    fn contains(&self, id: PrayerId) -> bool {
        self.notified.contains(id.key())
    }

    fn mark(&mut self, id: PrayerId) {
        self.notified.insert(id.key().to_owned());
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let notified: Vec<&str> =
            PrayerId::ALL.into_iter().map(PrayerId::key).filter(|key| self.notified.contains(*key)).collect();
        let data = json!({"date": self.date, "notified": notified});
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, data.to_string())?;
        std::fs::rename(&temp, path)
    }
}

/// The settings file, read again whenever its mtime changes. Missing or malformed files keep the
/// feed disabled and are retried on the next wake-up.
#[derive(Default)]
struct Settings {
    modified: Option<SystemTime>,
    data: Json,
    valid: bool,
    problem: Option<String>,
}

impl Settings {
    fn refresh(&mut self, path: &Path) -> Option<String> {
        let modified = match std::fs::metadata(path).and_then(|meta| meta.modified()) {
            Ok(modified) => modified,
            Err(error) => {
                return self.fail(format!("cannot read prayer settings {}: {error}", path.display()));
            }
        };
        if self.valid && self.modified == Some(modified) {
            return None;
        }
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => return self.fail(format!("cannot read prayer settings {}: {error}", path.display())),
        };
        let data: Json = match serde_json::from_str(&text) {
            Ok(data) => data,
            Err(error) => return self.fail(format!("cannot parse prayer settings {}: {error}", path.display())),
        };
        self.modified = Some(modified);
        self.data = data;
        self.valid = true;
        self.problem = None;
        None
    }

    fn fail(&mut self, message: String) -> Option<String> {
        self.modified = None;
        self.data = Json::Null;
        self.valid = false;
        let message = format!("{message}; prayer notifications are disabled");
        if self.problem.as_deref() == Some(message.as_str()) {
            return None;
        }
        self.problem = Some(message.clone());
        Some(message)
    }
}

/// The time a reminder for a prayer becomes due, before the prayer by the configured offset
fn due_time_ms(prayer_timestamp_ms: i64, offset_minutes: i64) -> i64 {
    prayer_timestamp_ms.saturating_sub(offset_minutes.saturating_mul(60_000))
}

/// Whether `now_ms` is between the reminder's due time and five minutes after the prayer
fn in_notification_window(now_ms: i64, prayer_timestamp_ms: i64, offset_minutes: i64) -> bool {
    let due = due_time_ms(prayer_timestamp_ms, offset_minutes);
    now_ms >= due && now_ms <= prayer_timestamp_ms.saturating_add(GRACE_MS)
}

fn should_notify(now_ms: i64, instant: &PrayerInstant, offset_minutes: i64, notified: &Notified) -> bool {
    !notified.contains(instant.id) && in_notification_window(now_ms, instant.timestamp_ms, offset_minutes)
}

fn default_prayer_name(id: PrayerId) -> &'static str {
    match id {
        PrayerId::Fajr => "Fajr",
        PrayerId::Dhuhr => "Dhuhr",
        PrayerId::Asr => "Asr",
        PrayerId::Maghrib => "Maghrib",
        PrayerId::Isha => "Isha",
    }
}

fn notification_text(
    languages: &Path,
    settings: &Json,
    env: &HashMap<String, String>,
    instant: &PrayerInstant,
    now_ms: i64,
) -> (String, String) {
    let lang = screentime::language(settings, env);
    let name_key = format!("prayer.{}", instant.id.key());
    let name = screentime::translate(languages, &lang, &name_key, default_prayer_name(instant.id), &[]);
    let title =
        screentime::translate(languages, &lang, "prayer.notify.title", "{prayer} prayer", &[("prayer", name.as_str())]);
    let remaining_ms = instant.timestamp_ms.saturating_sub(now_ms);
    let time = format!("{:02}:{:02}", instant.hour, instant.minute);
    let body = if remaining_ms > 0 {
        let minutes = ((remaining_ms + 59_999) / 60_000).to_string();
        screentime::translate(
            languages,
            &lang,
            "prayer.notify.body_before",
            "{prayer} in {minutes} minutes",
            &[("prayer", name.as_str()), ("minutes", minutes.as_str()), ("time", time.as_str())],
        )
    } else {
        screentime::translate(
            languages,
            &lang,
            "prayer.notify.body",
            "At {time}",
            &[("prayer", name.as_str()), ("time", time.as_str())],
        )
    };
    (title, body)
}

fn notification_request(
    languages: &Path,
    settings: &Json,
    env: &HashMap<String, String>,
    instant: &PrayerInstant,
    now_ms: i64,
) -> Request {
    let (summary, body) = notification_text(languages, settings, env, instant, now_ms);
    Request { app: NOTIFY_APP.into(), urgency: 1, icon: NOTIFY_ICON.into(), actions: Vec::new(), summary, body }
}

fn save_state(path: &Path, state: &Notified) {
    if let Err(error) = state.save(path) {
        eprintln!("serpantinum-core: cannot write prayer notification state {}: {error}", path.display());
    }
}

pub struct PrayerFeed {
    env: HashMap<String, String>,
    paths: Paths,
    settings: Settings,
    state: Notified,
    warning: Option<String>,
}

impl Default for PrayerFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl PrayerFeed {
    pub fn new() -> Self {
        let env =
            PRAYER_FEED_VARS.iter().filter_map(|name| Some(((*name).to_owned(), std::env::var(name).ok()?))).collect();
        Self::with_env(env)
    }

    fn with_env(env: HashMap<String, String>) -> Self {
        let paths = Paths::new(&env);
        Self { env, paths, settings: Settings::default(), state: Notified::default(), warning: None }
    }

    pub fn run(mut self) {
        let mut send = |request: &Request| notify::send(request, false).map(|_| ()).map_err(|error| error.to_string());
        loop {
            let now = Utc::now();
            self.tick(now, &mut send);
            std::thread::sleep(WAKE_INTERVAL);
        }
    }

    fn tick(&mut self, now: DateTime<Utc>, send: &mut impl FnMut(&Request) -> Result<(), String>) {
        if let Some(problem) = self.settings.refresh(&self.paths.settings) {
            eprintln!("serpantinum-core: {problem}");
            self.warning = None;
        }
        if !self.settings.valid {
            self.warning = None;
            return;
        }

        let (prayer_settings, warnings) = PrayerSettings::from_json(&self.settings.data);
        let mut problems: Vec<String> =
            warnings.into_iter().map(|warning| format!("prayer settings: {warning}")).collect();
        if !prayer_settings.enabled {
            self.warning = None;
            return;
        }
        let snapshot = match prayer::calculate(&prayer_settings, now) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                problems.push(format!("prayer notifications disabled: {}", error.message()));
                self.report(problems);
                return;
            }
        };
        self.report(problems);

        let date = snapshot.date.format("%Y-%m-%d").to_string();
        if self.state.date != date {
            self.state = Notified::load(&self.paths.state, &date);
            save_state(&self.paths.state, &self.state);
        }

        let now_ms = now.timestamp_millis();
        let offset = prayer_settings.notification_offset_minutes;
        for instant in &snapshot.times {
            if !should_notify(now_ms, instant, offset, &self.state) {
                continue;
            }
            let request = notification_request(&self.paths.languages, &self.settings.data, &self.env, instant, now_ms);
            match send(&request) {
                Ok(()) => {
                    self.state.mark(instant.id);
                    save_state(&self.paths.state, &self.state);
                }
                Err(error) => {
                    eprintln!("serpantinum-core: cannot show prayer notification ({}): {error}", instant.id.key());
                }
            }
        }
    }

    fn report(&mut self, problems: Vec<String>) {
        let message = (!problems.is_empty()).then(|| problems.join("; "));
        if self.warning == message {
            return;
        }
        if let Some(message) = &message {
            eprintln!("serpantinum-core: {message}");
        }
        self.warning = message;
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;
    use tempfile::tempdir;

    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect()
    }

    fn instant(id: PrayerId, timestamp_ms: i64, hour: u32, minute: u32) -> PrayerInstant {
        PrayerInstant { id, timestamp_ms, date: "2026-12-24".into(), hour, minute }
    }

    fn utc(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&Utc)
    }

    fn utc_ms(ms: i64) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(ms).unwrap()
    }

    fn feed_settings() -> Json {
        json!({
            "general": {
                "language": "en",
                "location": {"latitude": 23.8103, "longitude": 90.4125, "timezone": "Asia/Dhaka"}
            },
            "prayer": {
                "enabled": true,
                "calculation_method": "karachi",
                "madhab": "hanafi",
                "notification_offset_minutes": 10
            }
        })
    }

    fn write_settings(path: &Path, text: &str, seconds: u64) {
        fs::write(path, text).unwrap();
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seconds);
        fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
    }

    fn prayer_at(data: &Json, date: &str, id: PrayerId) -> PrayerInstant {
        let (settings, _) = PrayerSettings::from_json(data);
        let snapshot = prayer::calculate(&settings, utc(&format!("{date}T06:00:00Z"))).unwrap();
        snapshot.times.into_iter().find(|instant| instant.id == id).unwrap()
    }

    #[test]
    fn notification_window_starts_at_due_time_and_closes_five_minutes_after_prayer() {
        let prayer = 1_800_000_000_000_i64;
        let offset = 10;
        let due = prayer - offset * 60_000;
        let close = prayer + GRACE_MS;

        assert_eq!(due_time_ms(prayer, offset), due);
        assert!(!in_notification_window(due - 1, prayer, offset));
        assert!(in_notification_window(due, prayer, offset));
        assert!(in_notification_window(prayer, prayer, offset));
        assert!(in_notification_window(close, prayer, offset));
        assert!(!in_notification_window(close + 1, prayer, offset));

        // No offset: the reminder starts at the prayer time and still has the grace window
        assert_eq!(due_time_ms(prayer, 0), prayer);
        assert!(!in_notification_window(prayer - 1, prayer, 0));
        assert!(in_notification_window(prayer, prayer, 0));
        assert!(in_notification_window(close, prayer, 0));
        assert!(!in_notification_window(close + 1, prayer, 0));

        // The largest offset opens three hours before the prayer
        assert!(in_notification_window(prayer - 180 * 60_000, prayer, 180));
        assert!(!in_notification_window(prayer - 180 * 60_000 - 1, prayer, 180));

        // Suspend/resume inside the grace window still notifies; later wake-ups do not
        assert!(in_notification_window(prayer + GRACE_MS - 1, prayer, offset));
        assert!(!in_notification_window(prayer + GRACE_MS + 1, prayer, offset));
    }

    #[test]
    fn dedupe_suppresses_same_day_duplicates_and_resets_on_a_new_date() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state/prayer_notified.json");
        let prayer = 1_800_000_000_000_i64;
        let fajr = instant(PrayerId::Fajr, prayer, 5, 17);
        let dhuhr = instant(PrayerId::Dhuhr, prayer + 2 * 60 * 60 * 1000, 12, 0);
        let now = prayer - 10 * 60_000;

        let mut state = Notified::new("2026-12-24");
        assert!(should_notify(now, &fajr, 10, &state));
        state.mark(PrayerId::Fajr);
        assert!(!should_notify(now, &fajr, 10, &state));
        assert!(should_notify(dhuhr.timestamp_ms - 10 * 60_000, &dhuhr, 10, &state));

        state.save(&path).unwrap();
        let loaded = Notified::load(&path, "2026-12-24");
        assert_eq!(loaded, state);
        assert!(!should_notify(now, &fajr, 10, &loaded));

        // Loading for the next local date resets the list, allowing the same prayer again
        let next_day = Notified::load(&path, "2026-12-25");
        assert_eq!(next_day, Notified::new("2026-12-25"));
        assert!(should_notify(now, &fajr, 10, &next_day));
    }

    #[test]
    fn state_file_is_written_atomically_with_the_documented_format() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nested/state/prayer_notified.json");
        let mut state = Notified::new("2026-12-24");
        state.mark(PrayerId::Maghrib);
        state.mark(PrayerId::Fajr);
        state.mark(PrayerId::Dhuhr);
        state.save(&path).unwrap();

        let saved: Json = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved, json!({"date": "2026-12-24", "notified": ["fajr", "dhuhr", "maghrib"]}));
        assert!(!path.with_extension("json.tmp").exists());
        assert_eq!(Notified::load(&path, "2026-12-24"), state);

        // Malformed and missing state files start empty for the day
        fs::write(&path, "{broken").unwrap();
        assert_eq!(Notified::load(&path, "2026-12-24"), Notified::new("2026-12-24"));
        assert_eq!(Notified::load(&dir.path().join("missing.json"), "2026-12-24"), Notified::new("2026-12-24"));

        // A path under a file cannot be created, and save reports the failure
        let blocker = dir.path().join("blocker");
        fs::write(&blocker, "").unwrap();
        assert!(state.save(&blocker.join("prayer_notified.json")).is_err());
    }

    #[test]
    fn settings_refresh_tracks_mtime_and_retries_missing_or_bad_files() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut settings = Settings::default();

        let missing = settings.refresh(&path).expect("missing settings should warn once");
        assert!(missing.contains("cannot read prayer settings"));
        assert!(!settings.valid);
        assert!(settings.refresh(&path).is_none());

        write_settings(&path, r#"{"general":{"language":"bn"}}"#, 1);
        assert!(settings.refresh(&path).is_none());
        assert!(settings.valid);
        assert_eq!(settings.data["general"]["language"], "bn");
        assert!(settings.refresh(&path).is_none());

        write_settings(&path, "{ broken", 2);
        let error = settings.refresh(&path).expect("invalid JSON should warn once");
        assert!(error.contains("cannot parse prayer settings"));
        assert!(!settings.valid);
        assert!(settings.data.is_null());
        assert!(settings.refresh(&path).is_none());

        write_settings(&path, r#"{"general":{"language":"de"}}"#, 3);
        assert!(settings.refresh(&path).is_none());
        assert!(settings.valid);
        assert_eq!(settings.data["general"]["language"], "de");
    }

    #[test]
    fn paths_follow_environment_overrides_and_home_fallbacks() {
        let env = env_of(&[
            ("QS_SETTINGS", "/tmp/custom-settings.json"),
            ("XDG_STATE_HOME", "/var/state"),
            ("SERPANTINUM_DIR", "/opt/serpantinum"),
            ("HOME", "/home/alice"),
            ("XDG_CONFIG_HOME", "/home/alice/.custom-config"),
        ]);
        let paths = Paths::new(&env);
        assert_eq!(paths.settings, PathBuf::from("/tmp/custom-settings.json"));
        assert_eq!(paths.state, PathBuf::from("/var/state/serpantinum/prayer_notified.json"));
        assert_eq!(paths.languages, PathBuf::from("/opt/serpantinum/assets/languages"));

        let env = env_of(&[("HOME", "/home/alice")]);
        let paths = Paths::new(&env);
        assert_eq!(paths.settings, PathBuf::from("/home/alice/.config/serpantinum/settings.json"));
        assert_eq!(paths.state, PathBuf::from("/home/alice/.local/state/serpantinum/prayer_notified.json"));
        assert_eq!(paths.languages, PathBuf::new());

        let env = env_of(&[
            ("HOME", "/home/alice"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_STATE_HOME", "/state"),
            ("QS_SETTINGS", ""),
            ("SERPANTINUM_DIR", ""),
        ]);
        let paths = Paths::new(&env);
        assert_eq!(paths.settings, PathBuf::from("/cfg/serpantinum/settings.json"));
        assert_eq!(paths.state, PathBuf::from("/state/serpantinum/prayer_notified.json"));
        assert_eq!(paths.languages, PathBuf::new());
    }

    #[test]
    fn notification_text_localizes_and_falls_back_to_english() {
        let dir = tempdir().unwrap();
        let languages = dir.path().join("languages");
        fs::create_dir_all(&languages).unwrap();
        fs::write(
            languages.join("en.json"),
            json!({
                "prayer": {
                    "fajr": "Fajr",
                    "notify": {
                        "title": "{prayer} prayer",
                        "body": "At {time}",
                        "body_before": "{prayer} in {minutes} minutes"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            languages.join("bn.json"),
            json!({
                "prayer": {
                    "fajr": "ফজর",
                    "notify": {
                        "title": "{prayer} নামাজ",
                        "body": "{time} টায়",
                        "body_before": "{prayer} {minutes} মিনিট পর"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let prayer = instant(PrayerId::Fajr, 1_800_000_000_000, 5, 17);
        let before = prayer.timestamp_ms - 10 * 60_000;
        let env = env_of(&[("LANG", "bn_BD.UTF-8")]);
        let bn = json!({"general": {"language": "bn"}});
        assert_eq!(
            notification_text(&languages, &bn, &env, &prayer, before),
            ("ফজর নামাজ".into(), "ফজর 10 মিনিট পর".into())
        );
        assert_eq!(
            notification_text(&languages, &bn, &env, &prayer, prayer.timestamp_ms),
            ("ফজর নামাজ".into(), "05:17 টায়".into())
        );
        assert_eq!(
            notification_text(&languages, &bn, &env, &prayer, prayer.timestamp_ms - 1),
            ("ফজর নামাজ".into(), "ফজর 1 মিনিট পর".into())
        );

        // A language without a file falls back to the English keys, with placeholders filled
        let fr = json!({"general": {"language": "fr"}});
        assert_eq!(
            notification_text(&languages, &fr, &env, &prayer, before),
            ("Fajr prayer".into(), "Fajr in 10 minutes".into())
        );
        assert_eq!(notification_text(&languages, &fr, &env, &prayer, prayer.timestamp_ms).1, "At 05:17");

        // Missing language files fall back to built-in English defaults
        let none = dir.path().join("none");
        let env = env_of(&[("LANG", "en_US.UTF-8")]);
        assert_eq!(
            notification_text(&none, &bn, &env, &prayer, before),
            ("Fajr prayer".into(), "Fajr in 10 minutes".into())
        );
        assert_eq!(notification_text(&none, &bn, &env, &prayer, prayer.timestamp_ms).1, "At 05:17");
    }

    #[test]
    fn notification_request_uses_the_core_notification_style() {
        let prayer = instant(PrayerId::Fajr, 1_800_000_000_000, 5, 17);
        let before = prayer.timestamp_ms - 10 * 60_000;
        let request = notification_request(Path::new(""), &json!({}), &HashMap::new(), &prayer, before);
        assert_eq!(request.app, "Serpantinum");
        assert_eq!(request.urgency, 1);
        assert_eq!(request.icon, "appointment-soon");
        assert!(request.actions.is_empty());
        assert_eq!(request.summary, "Fajr prayer");
        assert_eq!(request.body, "Fajr in 10 minutes");
    }

    #[test]
    fn missing_or_invalid_settings_disable_without_crashing_or_notifying() {
        let dir = tempdir().unwrap();
        let env = env_of(&[
            ("QS_SETTINGS", dir.path().join("settings.json").to_str().unwrap()),
            ("XDG_STATE_HOME", dir.path().join("state").to_str().unwrap()),
        ]);
        let mut feed = PrayerFeed::with_env(env);
        let now = utc("2026-12-24T06:00:00Z");
        let mut sends = 0;
        let mut send = |_: &Request| {
            sends += 1;
            Ok(())
        };

        feed.tick(now, &mut send);
        assert!(feed.state.date.is_empty());
        assert!(feed.warning.is_none());

        write_settings(&feed.paths.settings, "{}", 1);
        feed.tick(now, &mut send);
        assert!(feed.state.date.is_empty());
        assert!(feed.warning.is_none());

        write_settings(&feed.paths.settings, r#"{"prayer": {"enabled": true}}"#, 2);
        feed.tick(now, &mut send);
        assert!(feed.state.date.is_empty());
        assert!(feed.warning.as_deref().unwrap_or("").contains("Latitude and longitude"));

        write_settings(&feed.paths.settings, "{ broken", 3);
        feed.tick(now, &mut send);
        assert!(feed.state.date.is_empty());
        assert!(feed.warning.is_none());
        assert!(!feed.paths.state.exists());

        write_settings(
            &feed.paths.settings,
            &json!({
                "general": {"location": {"latitude": 23.81, "longitude": 90.41, "timezone": "Not/AZone"}},
                "prayer": {"enabled": true}
            })
            .to_string(),
            4,
        );
        feed.tick(now, &mut send);
        assert!(feed.state.date.is_empty());
        assert!(feed.warning.as_deref().unwrap_or("").contains("Timezone"));
        assert!(!feed.paths.state.exists());
        assert_eq!(sends, 0);
    }

    #[test]
    fn feed_sends_once_persists_dedupe_across_restart_and_resets_on_next_day() {
        let dir = tempdir().unwrap();
        let settings_path = dir.path().join("settings.json");
        let data = feed_settings();
        write_settings(&settings_path, &data.to_string(), 1);
        let state_path = dir.path().join("state/serpantinum/prayer_notified.json");
        let env = env_of(&[
            ("QS_SETTINGS", settings_path.to_str().unwrap()),
            ("XDG_STATE_HOME", dir.path().join("state").to_str().unwrap()),
        ]);

        let dhuhr = prayer_at(&data, "2026-12-24", PrayerId::Dhuhr);
        let due = utc_ms(dhuhr.timestamp_ms - 10 * 60_000);
        let mut feed = PrayerFeed::with_env(env.clone());
        let mut sent: Vec<(String, String)> = Vec::new();

        feed.tick(due, &mut |request| {
            sent.push((request.summary.clone(), request.body.clone()));
            Ok(())
        });
        assert_eq!(sent, vec![("Dhuhr prayer".to_owned(), "Dhuhr in 10 minutes".to_owned())]);
        let stored: Json = serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(stored, json!({"date": "2026-12-24", "notified": ["dhuhr"]}));

        feed.tick(due, &mut |request| {
            sent.push((request.summary.clone(), request.body.clone()));
            Ok(())
        });
        assert_eq!(sent.len(), 1);

        let mut restarted = PrayerFeed::with_env(env);
        restarted.tick(due, &mut |request| {
            sent.push((request.summary.clone(), request.body.clone()));
            Ok(())
        });
        assert_eq!(sent.len(), 1, "a daemon restart must not repeat today's notification");

        let tomorrow = prayer_at(&data, "2026-12-25", PrayerId::Dhuhr);
        let next_due = utc_ms(tomorrow.timestamp_ms - 10 * 60_000);
        restarted.tick(next_due, &mut |request| {
            sent.push((request.summary.clone(), request.body.clone()));
            Ok(())
        });
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].0, "Dhuhr prayer");
        let stored: Json = serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(stored, json!({"date": "2026-12-25", "notified": ["dhuhr"]}));
    }

    #[test]
    fn failed_notification_retries_within_grace_and_is_marked_only_after_success() {
        let dir = tempdir().unwrap();
        let settings_path = dir.path().join("settings.json");
        let data = feed_settings();
        write_settings(&settings_path, &data.to_string(), 1);
        let state_path = dir.path().join("state/serpantinum/prayer_notified.json");
        let env = env_of(&[
            ("QS_SETTINGS", settings_path.to_str().unwrap()),
            ("XDG_STATE_HOME", dir.path().join("state").to_str().unwrap()),
        ]);
        let dhuhr = prayer_at(&data, "2026-12-24", PrayerId::Dhuhr);
        let due = dhuhr.timestamp_ms - 10 * 60_000;
        let mut feed = PrayerFeed::with_env(env);

        let mut attempts = 0;
        feed.tick(utc_ms(due), &mut |_| {
            attempts += 1;
            Err("notification server unavailable".to_owned())
        });
        assert_eq!(attempts, 1);
        assert!(!feed.state.contains(PrayerId::Dhuhr));
        let stored: Json = serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(stored, json!({"date": "2026-12-24", "notified": []}));

        feed.tick(utc_ms(due + 15_000), &mut |request| {
            attempts += 1;
            assert_eq!(request.summary, "Dhuhr prayer");
            assert_eq!(request.body, "Dhuhr in 10 minutes");
            Ok(())
        });
        assert_eq!(attempts, 2);
        assert!(feed.state.contains(PrayerId::Dhuhr));
        let stored: Json = serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(stored, json!({"date": "2026-12-24", "notified": ["dhuhr"]}));

        feed.tick(utc_ms(due + 25_000), &mut |_| {
            attempts += 1;
            Ok(())
        });
        assert_eq!(attempts, 2);
    }

    #[test]
    fn feed_reloads_settings_when_mtime_changes() {
        let dir = tempdir().unwrap();
        let settings_path = dir.path().join("settings.json");
        let data = feed_settings();
        write_settings(&settings_path, &data.to_string(), 1);
        let env = env_of(&[
            ("QS_SETTINGS", settings_path.to_str().unwrap()),
            ("XDG_STATE_HOME", dir.path().join("state").to_str().unwrap()),
        ]);
        let mut feed = PrayerFeed::with_env(env);
        let dhuhr = prayer_at(&data, "2026-12-24", PrayerId::Dhuhr);

        // Load the settings before any reminder is due
        feed.tick(utc_ms(dhuhr.timestamp_ms - 60 * 60_000), &mut |_| Ok(()));
        assert!(feed.warning.is_none());

        // Change the offset to zero: five minutes before the prayer is now outside the window
        let mut changed = data;
        changed["prayer"]["notification_offset_minutes"] = json!(0);
        write_settings(&settings_path, &changed.to_string(), 2);
        let mut sends = 0;
        feed.tick(utc_ms(dhuhr.timestamp_ms - 5 * 60_000), &mut |_| {
            sends += 1;
            Ok(())
        });
        assert_eq!(sends, 0);

        // At the prayer time the reminder fires and uses the "At {time}" body
        feed.tick(utc_ms(dhuhr.timestamp_ms), &mut |request| {
            sends += 1;
            assert_eq!(request.body, format!("At {:02}:{:02}", dhuhr.hour, dhuhr.minute));
            Ok(())
        });
        assert_eq!(sends, 1);
    }

    #[test]
    fn disabled_prayer_times_send_nothing_until_enabled_again() {
        let dir = tempdir().unwrap();
        let settings_path = dir.path().join("settings.json");
        let mut data = feed_settings();
        data["prayer"]["enabled"] = json!(false);
        write_settings(&settings_path, &data.to_string(), 1);
        let env = env_of(&[
            ("QS_SETTINGS", settings_path.to_str().unwrap()),
            ("XDG_STATE_HOME", dir.path().join("state").to_str().unwrap()),
        ]);
        let mut feed = PrayerFeed::with_env(env);
        let dhuhr = prayer_at(&data, "2026-12-24", PrayerId::Dhuhr);
        let mut sends = 0;
        let mut send = |_: &Request| {
            sends += 1;
            Ok(())
        };

        feed.tick(utc_ms(dhuhr.timestamp_ms - 5 * 60_000), &mut send);
        assert!(feed.warning.is_none());
        assert!(!dir.path().join("state/serpantinum/prayer_notified.json").exists());

        data["prayer"]["enabled"] = json!(true);
        write_settings(&settings_path, &data.to_string(), 2);
        feed.tick(utc_ms(dhuhr.timestamp_ms - 4 * 60_000), &mut send);
        assert_eq!(sends, 1);
    }
}
