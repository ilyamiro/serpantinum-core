//! The lyric formats the sources send, read into timed lines: plain LRC, LRC with `<mm:ss>` word
//! stamps, NetEase's YRC (`[start,dur](start,dur,0)word`) and LRCLIB's JSON lyrics file.

use serde_json::{Map, Value as Json};

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub time: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub time: f64,
    pub text: String,
    pub words: Vec<Word>,
    /// How the line reads, for lines in another script
    pub roman: String,
}

impl Line {
    pub(super) fn new(time: f64, text: String, words: Vec<Word>) -> Self {
        Self { time, text, words, roman: String::new() }
    }

    pub fn json(&self) -> Json {
        let mut line = Map::new();
        line.insert("time".into(), round(self.time).into());
        line.insert("text".into(), self.text.clone().into());
        let words = self.words.iter().map(|w| {
            let mut word = Map::new();
            word.insert("time".into(), round(w.time).into());
            word.insert("endTime".into(), round(w.end).into());
            word.insert("text".into(), w.text.clone().into());
            Json::Object(word)
        });
        line.insert("words".into(), Json::Array(words.collect()));
        if !self.roman.is_empty() {
            line.insert("roman".into(), self.roman.clone().into());
        }
        Json::Object(line)
    }
}

fn round(t: f64) -> f64 {
    (t * 1000.0).round() / 1000.0
}

/// `mm:ss`, `mm:ss.x`, `mm:ss.xx` or `mm:ss.xxx` as seconds
fn clock(stamp: &str) -> Option<f64> {
    let (min, sec) = stamp.split_once(':')?;
    if min.is_empty() || min.len() > 3 || !min.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (whole, frac) = sec.split_once('.').unwrap_or((sec, ""));
    if whole.is_empty() || whole.len() > 2 || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(min.parse::<f64>().ok()? * 60.0 + format!("{whole}.{frac}0").parse::<f64>().ok()?)
}

/// The `[mm:ss.xx]` stamps at the start of an LRC line and the text after them
fn lrc_stamps(line: &str) -> (Vec<f64>, &str) {
    let mut times = Vec::new();
    let mut rest = line.trim_start();
    while let Some(inner) = rest.strip_prefix('[') {
        let Some(close) = inner.find(']') else { break };
        let Some(t) = clock(&inner[..close]) else { break };
        times.push(t);
        rest = &inner[close + 1..];
    }
    (times, rest)
}

/// Plain LRC: one line per stamp (a line may carry several), sorted by time
pub fn lrc(text: &str) -> Vec<Line> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let (times, rest) = lrc_stamps(raw.trim());
        let content = strip_word_stamps(rest);
        for t in times {
            out.push(Line::new(t, content.clone(), Vec::new()));
        }
    }
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    out
}

/// Untimed lyrics: every line at time 0 (the view scrolls them with the track)
pub fn plain(text: &str) -> Vec<Line> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| Line::new(0.0, l.to_owned(), Vec::new()))
        .collect()
}

fn strip_word_stamps(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let tail = &rest[open + 1..];
        match tail.find('>') {
            Some(close) if clock(&tail[..close]).is_some() => {
                out.push(' ');
                rest = &tail[close + 1..];
            }
            _ => {
                out.push('<');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Word-level lyrics in whichever format they came: YRC, a JSON lyrics file, or enhanced LRC.
/// None when nothing in it is timed word by word.
pub fn word_level(raw: &str) -> Option<Vec<Line>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    yrc(raw).or_else(|| json_file(raw)).or_else(|| enhanced_lrc(raw))
}

fn digits(s: &str) -> Option<f64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

/// NetEase YRC: `[start_ms,dur_ms](word_start_ms,word_dur_ms,0)word…`, or `<start,dur>word`
fn yrc(text: &str) -> Option<Vec<Line>> {
    let mut out = Vec::new();
    let mut any_word = false;
    for raw in text.lines() {
        let line = raw.trim();
        let Some(inner) = line.strip_prefix('[') else { continue };
        let Some(close) = inner.find(']') else { continue };
        let head = &inner[..close];
        let content = &inner[close + 1..];
        let line_time = match head.split_once(',') {
            Some((start, _)) => match digits(start) {
                Some(ms) => ms / 1000.0,
                None => continue,
            },
            None => match clock(head) {
                Some(t) => t,
                None => continue,
            },
        };
        let mut words = yrc_words(content, '(', ')', line_time);
        if words.is_empty() {
            words = yrc_words(content, '<', '>', line_time);
        }
        let mut clean = strip_marks(content, '(', ')');
        clean = strip_marks(&clean, '<', '>').trim().to_owned();
        if clean.is_empty() && !words.is_empty() {
            clean = words.iter().map(|w| w.text.as_str()).collect::<String>().trim().to_owned();
        }
        if !words.is_empty() {
            any_word = true;
            out.push(Line::new(line_time, clean, words));
        } else if !clean.is_empty() {
            out.push(Line::new(line_time, clean, Vec::new()));
        }
    }
    if !any_word || out.is_empty() {
        return None;
    }
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    Some(out)
}

/// `(start,dur[,x])` marks with numbers only
fn mark_numbers(mark: &str) -> Option<(f64, f64)> {
    let mut parts = mark.split(',');
    let start = digits(parts.next()?)?;
    let dur = digits(parts.next()?)?;
    match parts.next() {
        None => {}
        Some(x) if digits(x).is_some() && parts.next().is_none() => {}
        _ => return None,
    }
    Some((start, dur))
}

fn yrc_words(content: &str, open: char, close: char, line_time: f64) -> Vec<Word> {
    let mut words = Vec::new();
    let mut rest = content;
    while let Some(o) = rest.find(open) {
        let tail = &rest[o + 1..];
        let Some(c) = tail.find(close) else { break };
        let Some((start, dur)) = mark_numbers(&tail[..c]) else {
            rest = tail;
            continue;
        };
        let after = &tail[c + 1..];
        let end_text = after.find(['(', '<', '[', '\n', '\r']).unwrap_or(after.len());
        let text = &after[..end_text];
        let (start, dur) = (start / 1000.0, dur / 1000.0);
        let time = if start < line_time { line_time + start } else { start };
        if !text.is_empty() {
            words.push(Word { time, end: time + if dur > 0.0 { dur } else { 0.25 }, text: text.to_owned() });
        }
        rest = after;
    }
    words
}

fn strip_marks(text: &str, open: char, close: char) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(o) = rest.find(open) {
        out.push_str(&rest[..o]);
        let tail = &rest[o + 1..];
        match tail.find(close) {
            Some(c) if mark_numbers(&tail[..c]).is_some() => rest = &tail[c + 1..],
            _ => {
                out.push(open);
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

/// LRC with `<mm:ss.xx>` before each word
fn enhanced_lrc(text: &str) -> Option<Vec<Line>> {
    let mut out = Vec::new();
    let mut any_word = false;
    for raw in text.lines() {
        let line = raw.trim();
        let Some(inner) = line.strip_prefix('[') else { continue };
        let Some(close) = inner.find(']') else { continue };
        let Some(line_time) = clock(&inner[..close]) else { continue };
        let content = inner[close + 1..].trim();
        let mut words: Vec<Word> = Vec::new();
        let mut rest = content;
        while let Some(o) = rest.find('<') {
            let tail = &rest[o + 1..];
            let Some(c) = tail.find('>') else { break };
            let Some(t) = clock(&tail[..c]) else {
                rest = tail;
                continue;
            };
            let after = &tail[c + 1..];
            let text = after[..after.find('<').unwrap_or(after.len())].trim();
            if !text.is_empty() {
                words.push(Word { time: t, end: t + 0.3, text: text.to_owned() });
            }
            rest = after;
        }
        for i in 1..words.len() {
            words[i - 1].end = words[i].time;
        }
        if !words.is_empty() {
            any_word = true;
            out.push(Line::new(line_time, strip_word_stamps(content), words));
        } else {
            out.push(Line::new(line_time, content.to_owned(), Vec::new()));
        }
    }
    if !any_word || out.is_empty() {
        return None;
    }
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    Some(out)
}

fn num(v: Option<&Json>) -> Option<f64> {
    match v? {
        Json::Number(n) => n.as_f64(),
        Json::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Seconds, or milliseconds when the number is too large to be seconds
fn secs_or_ms(v: Option<&Json>) -> Option<f64> {
    num(v).map(|x| if x > 1000.0 { x / 1000.0 } else { x })
}

fn json_time(o: &Map<String, Json>) -> Option<f64> {
    num(o.get("time"))
        .or_else(|| num(o.get("start_ms")).map(|ms| ms / 1000.0))
        .or_else(|| num(o.get("startTime")).map(|ms| ms / 1000.0))
        .or_else(|| secs_or_ms(o.get("start")))
}

/// LRCLIB's JSON lyrics file and similar: `{lines: [{start_ms, text, words: [{start_ms, end_ms, text}]}]}`
fn json_file(text: &str) -> Option<Vec<Line>> {
    if !text.starts_with('{') && !text.starts_with('[') {
        return None;
    }
    let data: Json = serde_json::from_str(text).ok()?;
    let lines = match &data {
        Json::Array(a) => a,
        Json::Object(o) => ["lines", "lyrics", "sync"].iter().find_map(|k| o.get(*k)?.as_array())?,
        _ => return None,
    };
    let mut out = Vec::new();
    for l in lines {
        let Some(l) = l.as_object() else { continue };
        let mut line_time = json_time(l).unwrap_or(0.0);
        let mut text = l.get("text").or_else(|| l.get("line")).and_then(Json::as_str).unwrap_or("").to_owned();
        let mut words: Vec<Word> = Vec::new();
        let list = l.get("words").or_else(|| l.get("syllables")).and_then(Json::as_array);
        for w in list.into_iter().flatten() {
            let Some(w) = w.as_object() else { continue };
            let time = json_time(w).unwrap_or(line_time);
            let end = secs_or_ms(w.get("endTime"))
                .or_else(|| num(w.get("end_ms")).map(|ms| ms / 1000.0))
                .or_else(|| secs_or_ms(w.get("duration")).map(|d| time + d))
                .unwrap_or(time + 0.3);
            let word = w.get("text").or_else(|| w.get("word")).and_then(Json::as_str).unwrap_or("");
            if !word.is_empty() {
                words.push(Word { time, end, text: word.to_owned() });
            }
        }
        for i in 1..words.len() {
            if words[i - 1].end <= words[i - 1].time {
                words[i - 1].end = words[i].time;
            }
        }
        if !words.is_empty() && text.is_empty() {
            text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ").trim().to_owned();
        }
        if !words.is_empty() || !text.is_empty() {
            if !words.is_empty() && line_time == 0.0 {
                line_time = words[0].time;
            }
            out.push(Line::new(line_time, text, words));
        }
    }
    if !out.iter().any(|l| !l.words.is_empty()) {
        return None;
    }
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    Some(out)
}

/// Whether an LRCLIB lyrics file is timed: it is sent for untimed lyrics too, then with no start_ms
pub fn file_is_timed(file: &str) -> bool {
    file.contains("start_ms")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lrc_lines_with_several_stamps_repeat_and_sort() {
        let lines = lrc("[00:12.50]Second\n[00:01.00][00:20]Chorus\nno stamp\n");
        let got: Vec<_> = lines.iter().map(|l| (l.time, l.text.as_str())).collect();
        assert_eq!(got, [(1.0, "Chorus"), (12.5, "Second"), (20.0, "Chorus")]);
    }

    #[test]
    fn clock_reads_every_fraction_width() {
        assert_eq!(clock("01:02.5"), Some(62.5));
        assert_eq!(clock("01:02.05"), Some(62.05));
        assert_eq!(clock("01:02.005"), Some(62.005));
        assert_eq!(clock("ar:Someone"), None);
    }

    #[test]
    fn yrc_words_are_timed_from_their_own_stamps() {
        let lines = word_level("[1000,2000](1000,500,0)Hel(1500,500,0)lo\n").unwrap();
        assert_eq!(lines[0].text, "Hello");
        assert_eq!(lines[0].words.len(), 2);
        assert_eq!(lines[0].words[1].time, 1.5);
        assert_eq!(lines[0].words[1].end, 2.0);
    }

    #[test]
    fn a_line_in_brackets_is_not_a_word_stamp() {
        let lines = word_level("[1000,2000](1000,500,0)Hi (yeah)\n").unwrap();
        assert_eq!(lines[0].text, "Hi (yeah)");
    }

    #[test]
    fn enhanced_lrc_ends_each_word_at_the_next() {
        let lines = word_level("[00:01.00]<00:01.00>One <00:01.80>two\n").unwrap();
        assert_eq!(lines[0].text, "One two");
        assert_eq!(lines[0].words[0].end, 1.8);
    }

    #[test]
    fn lrclib_json_file_reads_milliseconds() {
        let file = r#"{"lines":[{"start_ms":2000,"text":"Hi","words":[{"start_ms":2000,"end_ms":2400,"text":"Hi"}]}]}"#;
        let lines = word_level(file).unwrap();
        assert_eq!((lines[0].time, lines[0].words[0].end), (2.0, 2.4));
        assert!(file_is_timed(file));
        assert!(!file_is_timed(r#"{"lines":[]}"#));
    }

    #[test]
    fn plain_lrc_is_not_word_level() {
        assert!(word_level("[00:01.00]Just a line").is_none());
    }
}
