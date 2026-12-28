//! The one-shot and streaming prayer commands. Both need no daemon or session bus.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use serde_json::Value;

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_serpantinum-core"))
}

fn dhaka_args() -> [&'static str; 10] {
    [
        "--latitude",
        "23.8103",
        "--longitude",
        "90.4125",
        "--timezone",
        "Asia/Dhaka",
        "--method",
        "karachi",
        "--madhab",
        "hanafi",
    ]
}

fn output(args: &[&str]) -> std::process::Output {
    binary().args(args).output().unwrap()
}

fn json(output: &std::process::Output) -> Value {
    let text = String::from_utf8(output.stdout.clone()).unwrap();
    assert!(text.ends_with('\n'), "snapshot output must end with a newline: {text:?}");
    assert_eq!(text.lines().count(), 1, "expected one JSON object: {text:?}");
    serde_json::from_str(&text).unwrap()
}

struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn one_shot_prayer_prints_the_snapshot_contract() {
    let mut args = vec!["prayer"];
    args.extend(dhaka_args());
    let output = output(&args);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    let snapshot = json(&output);
    assert_eq!(snapshot["valid"], true);
    assert_eq!(snapshot["timezone"], "Asia/Dhaka");
    assert_eq!(snapshot["calculation_method"], "karachi");
    assert_eq!(snapshot["madhab"], "hanafi");
    assert_eq!(snapshot["times"].as_array().unwrap().len(), 5);
    assert_eq!(snapshot["tomorrow_fajr"]["id"], "fajr");
    assert_eq!(snapshot["error"], Value::Null);
    assert_eq!(snapshot["message"], Value::Null);
    assert!(snapshot["generated_at_ms"].as_i64().unwrap() > 0);
    for time in snapshot["times"].as_array().unwrap() {
        assert!(time["timestamp_ms"].as_i64().unwrap() > 0);
        assert!(time["hour"].as_u64().unwrap() < 24);
        assert!(time["minute"].as_u64().unwrap() < 60);
        assert_eq!(time["date"].as_str().unwrap().len(), 10);
    }
}

#[test]
fn one_shot_prayer_reports_missing_and_invalid_location_as_json() {
    let missing = output(&["prayer"]);
    assert!(missing.status.success(), "{}", String::from_utf8_lossy(&missing.stderr));
    let snapshot = json(&missing);
    assert_eq!(snapshot["valid"], false);
    assert_eq!(snapshot["error"], "missing_location");
    assert_eq!(snapshot["message"], "Latitude and longitude are not configured");

    let bad_coordinate = output(&["prayer", "--latitude", "not-a-number", "--longitude", "90.4125"]);
    assert!(bad_coordinate.status.success(), "{}", String::from_utf8_lossy(&bad_coordinate.stderr));
    let snapshot = json(&bad_coordinate);
    assert_eq!(snapshot["valid"], false);
    assert_eq!(snapshot["error"], "invalid_location");

    let invalid_tz = output(&["prayer", "--latitude", "23.8103", "--longitude", "90.4125", "--timezone", "Not/AZone"]);
    assert!(invalid_tz.status.success(), "{}", String::from_utf8_lossy(&invalid_tz.stderr));
    assert_eq!(json(&invalid_tz)["error"], "invalid_timezone");
}

#[test]
fn one_shot_prayer_rejects_unknown_method_and_madhab_as_usage_errors() {
    let bad_method = output(&["prayer", "--latitude", "23.8103", "--longitude", "90.4125", "--method", "other"]);
    assert_eq!(bad_method.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_method.stderr).contains("unknown calculation method"));

    let bad_madhab = output(&["prayer", "--latitude", "23.8103", "--longitude", "90.4125", "--madhab", "maliki"]);
    assert_eq!(bad_madhab.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_madhab.stderr).contains("unknown madhab"));
}

#[test]
fn watch_prayer_prints_a_snapshot_and_stays_running() {
    let mut args = vec!["watch", "prayer"];
    args.extend(dhaka_args());
    let child = binary().args(&args).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut guard = Guard(child);
    let stdout = guard.0.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let snapshot: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(snapshot["valid"], true);
    assert_eq!(snapshot["times"].as_array().unwrap().len(), 5);
    assert!(guard.0.try_wait().unwrap().is_none(), "watch prayer exited after its first snapshot");
}
