//! Prayer times: offline calculation, configured timezone conversion and the JSON snapshot
//! shared by the CLI watcher and the daemon's notification feed.

use std::path::Path;

use chrono::{DateTime, NaiveDate, Timelike, Utc};
use chrono_tz::Tz;
use salah::{
    Configuration, Coordinates, Madhab as SalahMadhab, Method as SalahMethod, Parameters, Prayer as SalahPrayer,
    PrayerTimes,
};
use serde_json::{Value as Json, json};

pub const DEFAULT_NOTIFICATION_OFFSET_MINUTES: i64 = 10;
#[allow(dead_code)] // used by the notification feed
pub const MAX_NOTIFICATION_OFFSET_MINUTES: i64 = 180;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Coordinate {
    Missing,
    Invalid,
    Valid(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrayerId {
    Fajr,
    Dhuhr,
    Asr,
    Maghrib,
    Isha,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalculationMethod {
    MuslimWorldLeague,
    Egyptian,
    Karachi,
    UmmAlQura,
    Dubai,
    MoonsightingCommittee,
    NorthAmerica,
    Kuwait,
    Qatar,
    Singapore,
    Tehran,
    Turkey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Madhab {
    Shafi,
    Hanafi,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrayerSettings {
    pub enabled: bool,
    pub latitude: Coordinate,
    pub longitude: Coordinate,
    pub timezone: Option<String>,
    pub calculation_method: CalculationMethod,
    pub madhab: Madhab,
    pub notification_offset_minutes: i64,
}

impl Default for PrayerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            latitude: Coordinate::Missing,
            longitude: Coordinate::Missing,
            timezone: None,
            calculation_method: CalculationMethod::MuslimWorldLeague,
            madhab: Madhab::Shafi,
            notification_offset_minutes: DEFAULT_NOTIFICATION_OFFSET_MINUTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrayerInstant {
    pub id: PrayerId,
    pub timestamp_ms: i64,
    pub date: String,
    pub hour: u32,
    pub minute: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrayerSnapshot {
    pub date: NaiveDate,
    pub timezone: Tz,
    pub calculation_method: CalculationMethod,
    pub madhab: Madhab,
    pub generated_at_ms: i64,
    pub times: Vec<PrayerInstant>,
    pub tomorrow_fajr: PrayerInstant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrayerError {
    MissingLocation,
    InvalidLocation,
    InvalidTimezone,
    CalculationFailed,
}

impl PrayerId {
    pub const ALL: [PrayerId; 5] = [PrayerId::Fajr, PrayerId::Dhuhr, PrayerId::Asr, PrayerId::Maghrib, PrayerId::Isha];

    pub fn key(self) -> &'static str {
        match self {
            PrayerId::Fajr => "fajr",
            PrayerId::Dhuhr => "dhuhr",
            PrayerId::Asr => "asr",
            PrayerId::Maghrib => "maghrib",
            PrayerId::Isha => "isha",
        }
    }

    fn prayer(self) -> SalahPrayer {
        match self {
            PrayerId::Fajr => SalahPrayer::Fajr,
            PrayerId::Dhuhr => SalahPrayer::Dhuhr,
            PrayerId::Asr => SalahPrayer::Asr,
            PrayerId::Maghrib => SalahPrayer::Maghrib,
            PrayerId::Isha => SalahPrayer::Isha,
        }
    }
}

impl CalculationMethod {
    #[allow(dead_code)] // used by the notification feed
    pub const ALL: [CalculationMethod; 12] = [
        CalculationMethod::MuslimWorldLeague,
        CalculationMethod::Egyptian,
        CalculationMethod::Karachi,
        CalculationMethod::UmmAlQura,
        CalculationMethod::Dubai,
        CalculationMethod::MoonsightingCommittee,
        CalculationMethod::NorthAmerica,
        CalculationMethod::Kuwait,
        CalculationMethod::Qatar,
        CalculationMethod::Singapore,
        CalculationMethod::Tehran,
        CalculationMethod::Turkey,
    ];

    pub fn parse(text: &str) -> Option<Self> {
        let key = text.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        match key.as_str() {
            "muslim_world_league" => Some(CalculationMethod::MuslimWorldLeague),
            "egyptian" => Some(CalculationMethod::Egyptian),
            "karachi" => Some(CalculationMethod::Karachi),
            "umm_al_qura" => Some(CalculationMethod::UmmAlQura),
            "dubai" => Some(CalculationMethod::Dubai),
            "moonsighting_committee" => Some(CalculationMethod::MoonsightingCommittee),
            "north_america" => Some(CalculationMethod::NorthAmerica),
            "kuwait" => Some(CalculationMethod::Kuwait),
            "qatar" => Some(CalculationMethod::Qatar),
            "singapore" => Some(CalculationMethod::Singapore),
            "tehran" => Some(CalculationMethod::Tehran),
            "turkey" => Some(CalculationMethod::Turkey),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            CalculationMethod::MuslimWorldLeague => "muslim_world_league",
            CalculationMethod::Egyptian => "egyptian",
            CalculationMethod::Karachi => "karachi",
            CalculationMethod::UmmAlQura => "umm_al_qura",
            CalculationMethod::Dubai => "dubai",
            CalculationMethod::MoonsightingCommittee => "moonsighting_committee",
            CalculationMethod::NorthAmerica => "north_america",
            CalculationMethod::Kuwait => "kuwait",
            CalculationMethod::Qatar => "qatar",
            CalculationMethod::Singapore => "singapore",
            CalculationMethod::Tehran => "tehran",
            CalculationMethod::Turkey => "turkey",
        }
    }

    pub fn salah_method(self) -> SalahMethod {
        match self {
            CalculationMethod::MuslimWorldLeague => SalahMethod::MuslimWorldLeague,
            CalculationMethod::Egyptian => SalahMethod::Egyptian,
            CalculationMethod::Karachi => SalahMethod::Karachi,
            CalculationMethod::UmmAlQura => SalahMethod::UmmAlQura,
            CalculationMethod::Dubai => SalahMethod::Dubai,
            CalculationMethod::MoonsightingCommittee => SalahMethod::MoonsightingCommittee,
            CalculationMethod::NorthAmerica => SalahMethod::NorthAmerica,
            CalculationMethod::Kuwait => SalahMethod::Kuwait,
            CalculationMethod::Qatar => SalahMethod::Qatar,
            CalculationMethod::Singapore => SalahMethod::Singapore,
            CalculationMethod::Tehran => SalahMethod::Tehran,
            CalculationMethod::Turkey => SalahMethod::Turkey,
        }
    }
}

impl Madhab {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "shafi" => Some(Madhab::Shafi),
            "hanafi" => Some(Madhab::Hanafi),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Madhab::Shafi => "shafi",
            Madhab::Hanafi => "hanafi",
        }
    }

    pub fn salah_madhab(self) -> SalahMadhab {
        match self {
            Madhab::Shafi => SalahMadhab::Shafi,
            Madhab::Hanafi => SalahMadhab::Hanafi,
        }
    }
}

impl Coordinate {
    pub fn parse(text: &str) -> Self {
        let text = text.trim();
        if text.is_empty() {
            return Coordinate::Missing;
        }
        match text.parse::<f64>() {
            Ok(value) if value.is_finite() => Coordinate::Valid(value),
            _ => Coordinate::Invalid,
        }
    }

    #[allow(dead_code)] // used by the notification feed
    fn from_json(value: Option<&Json>) -> Self {
        match value {
            None | Some(Json::Null) => Coordinate::Missing,
            Some(Json::Number(number)) => number.as_f64().map_or(Coordinate::Invalid, |value| {
                if value.is_finite() { Coordinate::Valid(value) } else { Coordinate::Invalid }
            }),
            Some(Json::String(text)) => Coordinate::parse(text),
            Some(_) => Coordinate::Invalid,
        }
    }
}

impl PrayerError {
    pub fn code(self) -> &'static str {
        match self {
            PrayerError::MissingLocation => "missing_location",
            PrayerError::InvalidLocation => "invalid_location",
            PrayerError::InvalidTimezone => "invalid_timezone",
            PrayerError::CalculationFailed => "calculation_failed",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            PrayerError::MissingLocation => "Latitude and longitude are not configured",
            PrayerError::InvalidLocation => "Latitude and longitude are invalid",
            PrayerError::InvalidTimezone => "Timezone is not a valid IANA name",
            PrayerError::CalculationFailed => "Prayer times could not be calculated for this date and location",
        }
    }
}

impl PrayerSettings {
    #[allow(dead_code)] // used by the notification feed
    pub fn from_json(data: &Json) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let location = &data["general"]["location"];
        let prayer = &data["prayer"];

        let enabled = parse_enabled(prayer.get("enabled"), &mut warnings);
        let latitude = Coordinate::from_json(location.get("latitude"));
        let longitude = Coordinate::from_json(location.get("longitude"));
        let timezone = parse_timezone(location.get("timezone"), &mut warnings);
        let calculation_method = parse_calculation_method(prayer.get("calculation_method"), &mut warnings);
        let madhab = parse_madhab(prayer.get("madhab"), &mut warnings);
        let notification_offset_minutes =
            parse_notification_offset(prayer.get("notification_offset_minutes"), &mut warnings);

        let settings =
            Self { enabled, latitude, longitude, timezone, calculation_method, madhab, notification_offset_minutes };

        (settings, warnings)
    }

    pub fn coordinates(&self) -> Result<(f64, f64), PrayerError> {
        match (self.latitude, self.longitude) {
            (Coordinate::Missing, Coordinate::Missing) => Err(PrayerError::MissingLocation),
            (Coordinate::Invalid, _) | (_, Coordinate::Invalid) => Err(PrayerError::InvalidLocation),
            (Coordinate::Missing, _) | (_, Coordinate::Missing) => Err(PrayerError::MissingLocation),
            (Coordinate::Valid(latitude), Coordinate::Valid(longitude)) => {
                if latitude.is_finite()
                    && longitude.is_finite()
                    && (-90.0..=90.0).contains(&latitude)
                    && (-180.0..=180.0).contains(&longitude)
                {
                    Ok((latitude, longitude))
                } else {
                    Err(PrayerError::InvalidLocation)
                }
            }
        }
    }
}

#[allow(dead_code)] // used by the notification feed
fn parse_enabled(value: Option<&Json>, warnings: &mut Vec<String>) -> bool {
    match value {
        None | Some(Json::Null) => false,
        Some(Json::Bool(enabled)) => *enabled,
        Some(value) => {
            warnings.push(format!("ignoring invalid prayer.enabled {value}; using false"));
            false
        }
    }
}

fn parse_timezone(value: Option<&Json>, warnings: &mut Vec<String>) -> Option<String> {
    match value {
        None | Some(Json::Null) => None,
        Some(Json::String(text)) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        }
        Some(other) => {
            warnings
                .push(format!("ignoring invalid general.location.timezone {other}; expected an IANA timezone name"));
            Some(other.to_string())
        }
    }
}

#[allow(dead_code)] // used by the notification feed
fn parse_calculation_method(value: Option<&Json>, warnings: &mut Vec<String>) -> CalculationMethod {
    let default = CalculationMethod::MuslimWorldLeague;
    match value {
        None | Some(Json::Null) => default,
        Some(Json::String(text)) => CalculationMethod::parse(text).unwrap_or_else(|| {
            warnings.push(format!("ignoring invalid prayer.calculation_method {text:?}; using {}", default.key()));
            default
        }),
        Some(other) => {
            warnings.push(format!("ignoring invalid prayer.calculation_method {other}; using {}", default.key()));
            default
        }
    }
}

#[allow(dead_code)] // used by the notification feed
fn parse_madhab(value: Option<&Json>, warnings: &mut Vec<String>) -> Madhab {
    let default = Madhab::Shafi;
    match value {
        None | Some(Json::Null) => default,
        Some(Json::String(text)) => Madhab::parse(text).unwrap_or_else(|| {
            warnings.push(format!("ignoring invalid prayer.madhab {text:?}; using {}", default.key()));
            default
        }),
        Some(other) => {
            warnings.push(format!("ignoring invalid prayer.madhab {other}; using {}", default.key()));
            default
        }
    }
}

#[allow(dead_code)] // used by the notification feed
fn parse_notification_offset(value: Option<&Json>, warnings: &mut Vec<String>) -> i64 {
    let Some(value) = value else { return DEFAULT_NOTIFICATION_OFFSET_MINUTES };
    if value.is_null() {
        return DEFAULT_NOTIFICATION_OFFSET_MINUTES;
    }
    let parsed = match value {
        Json::Number(number) => number.as_i64().or_else(|| {
            let number = number.as_f64()?;
            (number.is_finite() && number.fract() == 0.0 && number >= i64::MIN as f64 && number <= i64::MAX as f64)
                .then_some(number as i64)
        }),
        Json::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    };
    let Some(value) = parsed else {
        warnings.push(format!(
            "ignoring invalid prayer.notification_offset_minutes {value}; using {DEFAULT_NOTIFICATION_OFFSET_MINUTES}"
        ));
        return DEFAULT_NOTIFICATION_OFFSET_MINUTES;
    };
    if value < 0 {
        warnings.push(format!("prayer.notification_offset_minutes {value} is below 0; using 0"));
        0
    } else if value > MAX_NOTIFICATION_OFFSET_MINUTES {
        warnings.push(format!(
            "prayer.notification_offset_minutes {value} is above {MAX_NOTIFICATION_OFFSET_MINUTES}; using {MAX_NOTIFICATION_OFFSET_MINUTES}"
        ));
        MAX_NOTIFICATION_OFFSET_MINUTES
    } else {
        value
    }
}

impl PrayerSnapshot {
    pub fn to_json(&self) -> Json {
        json!({
            "valid": true,
            "date": self.date.format("%Y-%m-%d").to_string(),
            "timezone": self.timezone.name(),
            "calculation_method": self.calculation_method.key(),
            "madhab": self.madhab.key(),
            "generated_at_ms": self.generated_at_ms,
            "times": self.times.iter().map(PrayerInstant::to_json).collect::<Vec<_>>(),
            "tomorrow_fajr": self.tomorrow_fajr.to_json(),
            "error": Json::Null,
            "message": Json::Null,
        })
    }
}

impl PrayerInstant {
    fn from_utc(id: PrayerId, utc: DateTime<Utc>, timezone: Tz) -> Self {
        let local = utc.with_timezone(&timezone);
        Self {
            id,
            timestamp_ms: utc.timestamp_millis(),
            date: local.date_naive().format("%Y-%m-%d").to_string(),
            hour: local.hour(),
            minute: local.minute(),
        }
    }

    fn to_json(&self) -> Json {
        json!({
            "id": self.id.key(),
            "hour": self.hour,
            "minute": self.minute,
            "timestamp_ms": self.timestamp_ms,
            "date": self.date,
        })
    }
}

pub fn resolve_timezone(configured: Option<&str>) -> Result<Tz, PrayerError> {
    match configured.map(str::trim).filter(|timezone| !timezone.is_empty()) {
        Some(timezone) => timezone_from_spec(timezone).ok_or(PrayerError::InvalidTimezone),
        None => Ok(system_timezone()),
    }
}

fn timezone_from_spec(text: &str) -> Option<Tz> {
    let text = text.trim().strip_prefix(':').unwrap_or(text.trim());
    if let Ok(timezone) = text.parse::<Tz>() {
        return Some(timezone);
    }
    let path = Path::new(text);
    let path = if path.is_absolute() && path.exists() {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    timezone_from_zoneinfo_path(&path)
}

fn timezone_from_zoneinfo_path(path: &Path) -> Option<Tz> {
    let text = path.to_string_lossy();
    let (_, tail) = text.split_once("zoneinfo/")?;
    let tail = tail.strip_prefix("posix/").or_else(|| tail.strip_prefix("right/")).unwrap_or(tail);
    tail.parse::<Tz>().ok()
}

fn system_timezone() -> Tz {
    let env_tz = std::env::var("TZ").ok();
    let localtime = std::fs::canonicalize("/etc/localtime").ok();
    let etc_timezone = std::fs::read_to_string("/etc/timezone").ok();
    system_timezone_from(env_tz.as_deref(), localtime.as_deref(), etc_timezone.as_deref())
}

fn system_timezone_from(env_tz: Option<&str>, localtime: Option<&Path>, etc_timezone: Option<&str>) -> Tz {
    if let Some(timezone) = env_tz.and_then(timezone_from_spec) {
        return timezone;
    }
    if let Some(timezone) = localtime.and_then(timezone_from_zoneinfo_path) {
        return timezone;
    }
    if let Some(timezone) = etc_timezone.and_then(|text| text.trim().parse::<Tz>().ok()) {
        return timezone;
    }
    Tz::UTC
}

pub fn local_date(settings: &PrayerSettings, now: DateTime<Utc>) -> NaiveDate {
    let timezone = resolve_timezone(settings.timezone.as_deref()).unwrap_or_else(|_| system_timezone());
    now.with_timezone(&timezone).date_naive()
}

fn catch_schedule(
    date: NaiveDate,
    coordinates: Coordinates,
    parameters: Parameters,
) -> Result<PrayerTimes, PrayerError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| PrayerTimes::new(date, coordinates, parameters)))
        .map_err(|_| PrayerError::CalculationFailed)
}

pub fn calculate(settings: &PrayerSettings, now: DateTime<Utc>) -> Result<PrayerSnapshot, PrayerError> {
    let (latitude, longitude) = settings.coordinates()?;
    let timezone = resolve_timezone(settings.timezone.as_deref())?;
    let today = now.with_timezone(&timezone).date_naive();
    let tomorrow = today.succ_opt().ok_or(PrayerError::CalculationFailed)?;
    let coordinates = Coordinates::new(latitude, longitude);
    let parameters = Configuration::with(settings.calculation_method.salah_method(), settings.madhab.salah_madhab());
    let today_times = catch_schedule(today, coordinates, parameters)?;
    let tomorrow_times = catch_schedule(tomorrow, coordinates, parameters)?;
    let times = PrayerId::ALL
        .into_iter()
        .map(|id| PrayerInstant::from_utc(id, today_times.time(id.prayer()), timezone))
        .collect();
    let tomorrow_fajr = PrayerInstant::from_utc(PrayerId::Fajr, tomorrow_times.time(SalahPrayer::Fajr), timezone);
    Ok(PrayerSnapshot {
        date: today,
        timezone,
        calculation_method: settings.calculation_method,
        madhab: settings.madhab,
        generated_at_ms: now.timestamp_millis(),
        times,
        tomorrow_fajr,
    })
}

pub fn snapshot(settings: &PrayerSettings, now: DateTime<Utc>) -> Json {
    match calculate(settings, now) {
        Ok(snapshot) => snapshot.to_json(),
        Err(error) => error_snapshot(error, now),
    }
}

pub fn snapshot_now(settings: &PrayerSettings) -> Json {
    snapshot(settings, Utc::now())
}

pub fn error_snapshot(error: PrayerError, now: DateTime<Utc>) -> Json {
    json!({
        "valid": false,
        "error": error.code(),
        "message": error.message(),
        "generated_at_ms": now.timestamp_millis(),
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use chrono::TimeZone;
    use serde_json::json;

    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, minute, 0).single().unwrap()
    }

    fn tz(name: &str) -> Tz {
        name.parse().unwrap()
    }

    fn settings(
        latitude: f64,
        longitude: f64,
        timezone: &str,
        method: CalculationMethod,
        madhab: Madhab,
    ) -> PrayerSettings {
        PrayerSettings {
            enabled: true,
            latitude: Coordinate::Valid(latitude),
            longitude: Coordinate::Valid(longitude),
            timezone: Some(timezone.to_owned()),
            calculation_method: method,
            madhab,
            notification_offset_minutes: DEFAULT_NOTIFICATION_OFFSET_MINUTES,
        }
    }

    fn instant(id: PrayerId, timestamp_ms: i64, date: &str, hour: u32, minute: u32) -> PrayerInstant {
        PrayerInstant { id, timestamp_ms, date: date.into(), hour, minute }
    }

    #[test]
    fn new_york_hanafi_golden_uses_configured_timezone() {
        let settings = settings(35.7750, -78.6336, "America/New_York", CalculationMethod::NorthAmerica, Madhab::Hanafi);
        let snapshot = calculate(&settings, at(2015, 7, 12, 12, 0)).unwrap();
        assert_eq!(snapshot.date, NaiveDate::from_ymd_opt(2015, 7, 12).unwrap());
        assert_eq!(snapshot.timezone, tz("America/New_York"));
        assert_eq!(snapshot.calculation_method, CalculationMethod::NorthAmerica);
        assert_eq!(snapshot.madhab, Madhab::Hanafi);
        assert_eq!(snapshot.generated_at_ms, 1_436_702_400_000);
        assert_eq!(
            snapshot.times,
            vec![
                instant(PrayerId::Fajr, 1_436_690_520_000, "2015-07-12", 4, 42),
                instant(PrayerId::Dhuhr, 1_436_721_660_000, "2015-07-12", 13, 21),
                instant(PrayerId::Asr, 1_436_739_720_000, "2015-07-12", 18, 22),
                instant(PrayerId::Maghrib, 1_436_747_520_000, "2015-07-12", 20, 32),
                instant(PrayerId::Isha, 1_436_752_620_000, "2015-07-12", 21, 57),
            ]
        );
        assert_eq!(snapshot.tomorrow_fajr, instant(PrayerId::Fajr, 1_436_776_980_000, "2015-07-13", 4, 43));
    }

    #[test]
    fn madhab_changes_only_asr() {
        let hanafi = settings(35.7750, -78.6336, "America/New_York", CalculationMethod::NorthAmerica, Madhab::Hanafi);
        let shafi = PrayerSettings { madhab: Madhab::Shafi, ..hanafi.clone() };
        let now = at(2015, 7, 12, 12, 0);
        let hanafi = calculate(&hanafi, now).unwrap();
        let shafi = calculate(&shafi, now).unwrap();
        assert_eq!(shafi.times[0], hanafi.times[0]);
        assert_eq!(shafi.times[1], hanafi.times[1]);
        assert_eq!(shafi.times[3], hanafi.times[3]);
        assert_eq!(shafi.times[4], hanafi.times[4]);
        assert_eq!(shafi.times[2], instant(PrayerId::Asr, 1_436_735_340_000, "2015-07-12", 17, 9));
        assert!(shafi.times[2].timestamp_ms < hanafi.times[2].timestamp_ms);
        assert_eq!(shafi.tomorrow_fajr, hanafi.tomorrow_fajr);
    }

    #[test]
    fn dhaka_karachi_hanafi_golden() {
        let settings = settings(23.8103, 90.4125, "Asia/Dhaka", CalculationMethod::Karachi, Madhab::Hanafi);
        let snapshot = calculate(&settings, at(2026, 12, 24, 0, 0)).unwrap();
        assert_eq!(snapshot.date, NaiveDate::from_ymd_opt(2026, 12, 24).unwrap());
        assert_eq!(
            snapshot.times,
            vec![
                instant(PrayerId::Fajr, 1_798_067_820_000, "2026-12-24", 5, 17),
                instant(PrayerId::Dhuhr, 1_798_091_940_000, "2026-12-24", 11, 59),
                instant(PrayerId::Asr, 1_798_105_320_000, "2026-12-24", 15, 42),
                instant(PrayerId::Maghrib, 1_798_111_080_000, "2026-12-24", 17, 18),
                instant(PrayerId::Isha, 1_798_115_940_000, "2026-12-24", 18, 39),
            ]
        );
        assert_eq!(snapshot.tomorrow_fajr, instant(PrayerId::Fajr, 1_798_154_220_000, "2026-12-25", 5, 17));
    }

    #[test]
    fn london_winter_golden() {
        let settings = settings(51.5074, -0.1278, "Europe/London", CalculationMethod::MuslimWorldLeague, Madhab::Shafi);
        let snapshot = calculate(&settings, at(2026, 12, 24, 12, 0)).unwrap();
        assert_eq!(
            snapshot.times,
            vec![
                instant(PrayerId::Fajr, 1_798_092_060_000, "2026-12-24", 6, 1),
                instant(PrayerId::Dhuhr, 1_798_113_660_000, "2026-12-24", 12, 1),
                instant(PrayerId::Asr, 1_798_119_540_000, "2026-12-24", 13, 39),
                instant(PrayerId::Maghrib, 1_798_127_700_000, "2026-12-24", 15, 55),
                instant(PrayerId::Isha, 1_798_134_780_000, "2026-12-24", 17, 53),
            ]
        );
        assert_eq!(snapshot.tomorrow_fajr, instant(PrayerId::Fajr, 1_798_178_460_000, "2026-12-25", 6, 1));
    }

    #[test]
    fn dst_transitions_use_the_configured_timezone_offset() {
        let settings = settings(40.7128, -74.0060, "America/New_York", CalculationMethod::NorthAmerica, Madhab::Shafi);

        let spring = calculate(&settings, at(2026, 3, 8, 12, 0)).unwrap();
        assert_eq!(
            spring.times,
            vec![
                instant(PrayerId::Fajr, 1_772_964_240_000, "2026-03-08", 6, 4),
                instant(PrayerId::Dhuhr, 1_772_989_680_000, "2026-03-08", 13, 8),
                instant(PrayerId::Asr, 1_773_001_380_000, "2026-03-08", 16, 23),
                instant(PrayerId::Maghrib, 1_773_010_500_000, "2026-03-08", 18, 55),
                instant(PrayerId::Isha, 1_773_015_000_000, "2026-03-08", 20, 10),
            ]
        );

        let fall = calculate(&settings, at(2026, 11, 1, 12, 0)).unwrap();
        assert_eq!(
            fall.times,
            vec![
                instant(PrayerId::Fajr, 1_793_527_800_000, "2026-11-01", 5, 10),
                instant(PrayerId::Dhuhr, 1_793_551_260_000, "2026-11-01", 11, 41),
                instant(PrayerId::Asr, 1_793_561_280_000, "2026-11-01", 14, 28),
                instant(PrayerId::Maghrib, 1_793_569_920_000, "2026-11-01", 16, 52),
                instant(PrayerId::Isha, 1_793_574_540_000, "2026-11-01", 18, 9),
            ]
        );
    }

    #[test]
    fn local_date_boundary_follows_configured_timezone() {
        let settings = settings(23.8103, 90.4125, "Asia/Dhaka", CalculationMethod::Karachi, Madhab::Hanafi);
        let now = at(2026, 12, 24, 20, 0);
        assert_eq!(local_date(&settings, now), NaiveDate::from_ymd_opt(2026, 12, 25).unwrap());
        let snapshot = calculate(&settings, now).unwrap();
        assert_eq!(snapshot.date, NaiveDate::from_ymd_opt(2026, 12, 25).unwrap());
        assert!(snapshot.times.iter().all(|time| time.date == "2026-12-25"));
        assert_eq!(snapshot.tomorrow_fajr.date, "2026-12-26");
    }

    #[test]
    fn impossible_library_calculation_is_reported_not_panicked() {
        let settings = settings(51.5074, -0.1278, "Europe/London", CalculationMethod::MuslimWorldLeague, Madhab::Shafi);
        let now = at(2026, 6, 24, 12, 0);
        assert_eq!(calculate(&settings, now), Err(PrayerError::CalculationFailed));
        let snapshot = snapshot(&settings, now);
        assert_eq!(snapshot["valid"], false);
        assert_eq!(snapshot["error"], "calculation_failed");
        assert_eq!(snapshot["message"], PrayerError::CalculationFailed.message());
        assert_eq!(snapshot["generated_at_ms"], now.timestamp_millis());
    }

    #[test]
    fn snapshot_json_has_the_documented_contract() {
        let settings = settings(23.8103, 90.4125, "Asia/Dhaka", CalculationMethod::Karachi, Madhab::Hanafi);
        let now = at(2026, 12, 24, 0, 0);
        let json = snapshot(&settings, now);
        assert_eq!(json["valid"], true);
        assert_eq!(json["date"], "2026-12-24");
        assert_eq!(json["timezone"], "Asia/Dhaka");
        assert_eq!(json["calculation_method"], "karachi");
        assert_eq!(json["madhab"], "hanafi");
        assert_eq!(json["generated_at_ms"], now.timestamp_millis());
        assert_eq!(json["error"], Json::Null);
        assert_eq!(json["message"], Json::Null);
        assert_eq!(json["times"].as_array().unwrap().len(), 5);
        let ids: Vec<&str> =
            json["times"].as_array().unwrap().iter().map(|time| time["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["fajr", "dhuhr", "asr", "maghrib", "isha"]);
        assert_eq!(
            json["times"][0],
            json!({
                "id": "fajr",
                "hour": 5,
                "minute": 17,
                "timestamp_ms": 1_798_067_820_000i64,
                "date": "2026-12-24",
            })
        );
        assert_eq!(
            json["tomorrow_fajr"],
            json!({
                "id": "fajr",
                "hour": 5,
                "minute": 17,
                "timestamp_ms": 1_798_154_220_000i64,
                "date": "2026-12-25",
            })
        );
    }

    #[test]
    fn coordinates_parse_numbers_numeric_strings_and_reject_bad_values() {
        let (settings, warnings) = PrayerSettings::from_json(&json!({
            "general": {"location": {"latitude": "23.8103", "longitude": 90.4125, "timezone": "Asia/Dhaka"}}
        }));
        assert!(warnings.is_empty());
        assert_eq!(settings.latitude, Coordinate::Valid(23.8103));
        assert_eq!(settings.longitude, Coordinate::Valid(90.4125));
        assert_eq!(settings.coordinates(), Ok((23.8103, 90.4125)));

        for text in ["", "  "] {
            assert_eq!(Coordinate::parse(text), Coordinate::Missing);
        }
        for text in ["abc", "NaN", "inf", "-inf"] {
            assert_eq!(Coordinate::parse(text), Coordinate::Invalid, "{text}");
        }
        assert_eq!(Coordinate::parse("90"), Coordinate::Valid(90.0));
        assert_eq!(Coordinate::parse("-180"), Coordinate::Valid(-180.0));

        let bad = PrayerSettings { latitude: Coordinate::Valid(90.1), ..settings.clone() };
        assert_eq!(bad.coordinates(), Err(PrayerError::InvalidLocation));
        let bad = PrayerSettings { longitude: Coordinate::Valid(-180.1), ..settings.clone() };
        assert_eq!(bad.coordinates(), Err(PrayerError::InvalidLocation));
        let bad = PrayerSettings { latitude: Coordinate::Valid(f64::NAN), ..settings.clone() };
        assert_eq!(bad.coordinates(), Err(PrayerError::InvalidLocation));
        let partial = PrayerSettings { longitude: Coordinate::Missing, ..settings };
        assert_eq!(partial.coordinates(), Err(PrayerError::MissingLocation));
        assert_eq!(PrayerSettings::default().coordinates(), Err(PrayerError::MissingLocation));
    }

    #[test]
    fn missing_invalid_and_timezone_errors_produce_error_snapshots() {
        let now = at(2026, 12, 24, 0, 0);
        let missing = snapshot(&PrayerSettings::default(), now);
        assert_eq!(
            missing,
            json!({
                "valid": false,
                "error": "missing_location",
                "message": "Latitude and longitude are not configured",
                "generated_at_ms": now.timestamp_millis(),
            })
        );

        let invalid = settings(95.0, 90.4125, "Asia/Dhaka", CalculationMethod::Karachi, Madhab::Hanafi);
        let invalid = snapshot(&invalid, now);
        assert_eq!(invalid["valid"], false);
        assert_eq!(invalid["error"], "invalid_location");
        assert_eq!(invalid["message"], PrayerError::InvalidLocation.message());

        let timezone = settings(23.8103, 90.4125, "Mars/Olympus", CalculationMethod::Karachi, Madhab::Hanafi);
        let timezone = snapshot(&timezone, now);
        assert_eq!(timezone["valid"], false);
        assert_eq!(timezone["error"], "invalid_timezone");
        assert_eq!(timezone["message"], PrayerError::InvalidTimezone.message());
        assert_eq!(timezone["generated_at_ms"], now.timestamp_millis());
    }

    #[test]
    fn prayer_settings_parse_from_the_shell_schema() {
        let (settings, warnings) = PrayerSettings::from_json(&json!({
            "general": {"location": {
                "latitude": 23.8103,
                "longitude": 90.4125,
                "timezone": "Asia/Dhaka",
            }},
            "prayer": {
                "calculation_method": "karachi",
                "madhab": "hanafi",
                "notification_offset_minutes": 15,
            }
        }));
        assert!(warnings.is_empty());
        assert_eq!(settings.latitude, Coordinate::Valid(23.8103));
        assert_eq!(settings.longitude, Coordinate::Valid(90.4125));
        assert_eq!(settings.timezone.as_deref(), Some("Asia/Dhaka"));
        assert_eq!(settings.calculation_method, CalculationMethod::Karachi);
        assert_eq!(settings.madhab, Madhab::Hanafi);
        assert_eq!(settings.notification_offset_minutes, 15);

        let (defaults, warnings) = PrayerSettings::from_json(&json!({}));
        assert!(warnings.is_empty());
        assert_eq!(defaults, PrayerSettings::default());

        let (empty_tz, warnings) = PrayerSettings::from_json(&json!({
            "general": {"location": {"timezone": "  "}}
        }));
        assert!(warnings.is_empty());
        assert_eq!(empty_tz.timezone, None);
    }

    #[test]
    fn invalid_method_madhab_and_offset_fall_back_with_warnings() {
        let (settings, warnings) = PrayerSettings::from_json(&json!({
            "prayer": {
                "calculation_method": "other",
                "madhab": "maliki",
                "notification_offset_minutes": "not a number",
            }
        }));
        assert_eq!(settings.calculation_method, CalculationMethod::MuslimWorldLeague);
        assert_eq!(settings.madhab, Madhab::Shafi);
        assert_eq!(settings.notification_offset_minutes, DEFAULT_NOTIFICATION_OFFSET_MINUTES);
        assert_eq!(warnings.len(), 3);
        assert!(warnings.iter().any(|warning| warning.contains("calculation_method")));
        assert!(warnings.iter().any(|warning| warning.contains("madhab")));
        assert!(warnings.iter().any(|warning| warning.contains("notification_offset_minutes")));
    }

    #[test]
    fn prayer_times_are_disabled_until_switched_on() {
        let enabled = |prayer: Json| {
            let (settings, warnings) = PrayerSettings::from_json(&json!({"prayer": prayer}));
            (settings.enabled, warnings.len())
        };
        assert_eq!(enabled(json!({})), (false, 0));
        assert_eq!(enabled(json!({"enabled": true})), (true, 0));
        assert_eq!(enabled(json!({"enabled": false})), (false, 0));
        assert_eq!(enabled(json!({"enabled": "no"})), (false, 1));
    }

    #[test]
    fn notification_offset_is_clamped_to_the_supported_window() {
        let parse = |value: Json| {
            let (settings, warnings) = PrayerSettings::from_json(&json!({
                "prayer": {"notification_offset_minutes": value}
            }));
            (settings.notification_offset_minutes, warnings.len())
        };
        assert_eq!(parse(json!(0)), (0, 0));
        assert_eq!(parse(json!(10)), (10, 0));
        assert_eq!(parse(json!(180)), (180, 0));
        assert_eq!(parse(json!("15")), (15, 0));
        assert_eq!(parse(json!(15.0)), (15, 0));
        assert_eq!(parse(json!(-5)), (0, 1));
        assert_eq!(parse(json!(200)), (180, 1));
        assert_eq!(parse(json!(10.5)), (10, 1));
        assert_eq!(parse(json!("bad")), (10, 1));
        assert_eq!(parse(Json::Null), (10, 0));
    }

    #[test]
    fn timezone_resolution_uses_explicit_value_or_system_fallback() {
        assert_eq!(resolve_timezone(Some("Asia/Dhaka")), Ok(tz("Asia/Dhaka")));
        assert_eq!(resolve_timezone(Some("Not/AZone")), Err(PrayerError::InvalidTimezone));
        assert!(resolve_timezone(None).is_ok());
        assert!(resolve_timezone(Some("")).is_ok());

        let dhaka = tz("Asia/Dhaka");
        let london = tz("Europe/London");
        let new_york = tz("America/New_York");
        assert_eq!(system_timezone_from(Some("Asia/Dhaka"), None, None), dhaka);
        assert_eq!(system_timezone_from(Some(":Europe/London"), None, None), london);
        assert_eq!(system_timezone_from(None, Some(Path::new("/usr/share/zoneinfo/America/New_York")), None), new_york);
        assert_eq!(system_timezone_from(None, None, Some("Asia/Dhaka\n")), dhaka);
        assert_eq!(
            system_timezone_from(Some("Invalid/Zone"), Some(Path::new("/usr/share/zoneinfo/Europe/London")), None),
            london
        );
        assert_eq!(system_timezone_from(None, None, None), Tz::UTC);
    }

    #[test]
    fn every_calculation_method_key_round_trips() {
        let keys = [
            "muslim_world_league",
            "egyptian",
            "karachi",
            "umm_al_qura",
            "dubai",
            "moonsighting_committee",
            "north_america",
            "kuwait",
            "qatar",
            "singapore",
            "tehran",
            "turkey",
        ];
        assert_eq!(CalculationMethod::ALL.len(), keys.len());
        for (method, key) in CalculationMethod::ALL.into_iter().zip(keys) {
            assert_eq!(method.key(), key);
            assert_eq!(CalculationMethod::parse(key), Some(method));
        }
        assert_eq!(CalculationMethod::parse("KARACHI"), Some(CalculationMethod::Karachi));
        assert_eq!(CalculationMethod::parse("other"), None);
        assert_eq!(CalculationMethod::parse(""), None);
        assert_eq!(CalculationMethod::Karachi.salah_method(), SalahMethod::Karachi);
        assert_eq!(CalculationMethod::UmmAlQura.salah_method(), SalahMethod::UmmAlQura);
        assert_eq!(CalculationMethod::MoonsightingCommittee.salah_method(), SalahMethod::MoonsightingCommittee);
        assert_eq!(CalculationMethod::Turkey.salah_method(), SalahMethod::Turkey);

        assert_eq!(Madhab::parse("shafi"), Some(Madhab::Shafi));
        assert_eq!(Madhab::parse("HANAFI"), Some(Madhab::Hanafi));
        assert_eq!(Madhab::parse("maliki"), None);
        assert_eq!(Madhab::Shafi.key(), "shafi");
        assert_eq!(Madhab::Hanafi.key(), "hanafi");
        assert_eq!(Madhab::Shafi.salah_madhab(), SalahMadhab::Shafi);
        assert_eq!(Madhab::Hanafi.salah_madhab(), SalahMadhab::Hanafi);
    }
}
