//! Lyrics for what is playing. Every source is asked in parallel (LRCLIB's exact match and
//! searches, NetEase's best few songs, other names the title gives and an anime's theme song),
//! the answers are ranked together, and the best one is printed with how each line reads when it
//! is in another script. LRCLIB answers busy to bursts, so its requests run three at a time and
//! a busy answer is retried.

mod matching;
mod parse;
mod romanize;
mod segment;

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value as Json};

use matching::{Alias, AnimeHint, Info, Track};
use parse::Line;

/// How long a search may take before the answers so far decide
const DEADLINE: Duration = Duration::from_secs(12);
const WORKERS: usize = 8;
/// LRCLIB answers 503 to more at once
const LRCLIB_AT_ONCE: usize = 3;
const RETRIES: u32 = 3;
const LRCLIB_SEARCHES: usize = 8;
/// NetEase songs whose lyrics are fetched per search
const NETEASE_PICKS: usize = 3;
const ALTERNATIVES: usize = 5;

const NETEASE: &str = "https://music.163.com";
const LRCLIB: &str = "https://lrclib.net/api";
const ANIMETHEMES: &str = "https://api.animethemes.moe";
const ANILIST: &str = "https://graphql.anilist.co";
const USER_AGENT: &str =
    concat!("serpantinum-core/", env!("CARGO_PKG_VERSION"), " (https://github.com/ilyamiro/serpantinum-core)");

/// `lyrics find --title T [--artist A] [--album B] [--duration SECONDS]` or `lyrics file PATH`
pub fn command(args: &[String]) -> Result<String, String> {
    match args.first().map(String::as_str) {
        Some("find") => {
            let mut opts = std::collections::HashMap::new();
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                let name = a.strip_prefix("--").ok_or_else(|| format!("unexpected argument {a}"))?;
                if !matches!(name, "title" | "artist" | "album" | "duration") {
                    return Err(format!("unknown option --{name}"));
                }
                opts.insert(name, it.next().ok_or_else(|| format!("--{name} needs a value"))?.as_str());
            }
            let title = opts.get("title").copied().unwrap_or("").trim();
            if title.is_empty() {
                return Err("lyrics find needs --title".into());
            }
            let duration = match opts.get("duration") {
                Some(d) => d.parse::<f64>().map_err(|_| "--duration takes seconds".to_owned())?,
                None => 0.0,
            };
            let track = Track::new(
                title,
                opts.get("artist").copied().unwrap_or(""),
                opts.get("album").copied().unwrap_or(""),
                duration,
            );
            Ok(find(&track).to_string())
        }
        Some("file") if args.len() == 2 => {
            let text = std::fs::read_to_string(&args[1]).map_err(|e| format!("{}: {e}", args[1]))?;
            let mut lines = parse::word_level(&text).unwrap_or_else(|| parse::lrc(&text));
            let synced = !lines.is_empty();
            if !synced {
                lines = parse::plain(&text);
            }
            romanize::fill(&mut lines, &[]);
            let word = lines.iter().any(|l| !l.words.is_empty());
            let mut out = Map::new();
            out.insert("found".into(), (!lines.is_empty()).into());
            out.insert("synced".into(), synced.into());
            out.insert("word".into(), word.into());
            out.insert("lines".into(), Json::Array(lines.iter().map(Line::json).collect()));
            Ok(Json::Object(out).to_string())
        }
        _ => Err("usage: lyrics find --title T [--artist A] [--album B] [--duration S] | lyrics file PATH".into()),
    }
}

// ---- Search state -----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    Lrclib,
    NetEase,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Source::Lrclib => "LRCLIB",
            Source::NetEase => "NetEase",
        }
    }
}

/// One set of lyrics found
#[derive(Clone, Debug)]
struct Candidate {
    source: Source,
    info: Info,
    lines: Vec<Line>,
    /// Readings the source sent, by line time
    roman: Vec<(f64, String)>,
}

enum Job {
    LrclibGet,
    LrclibSearch(String),
    /// A NetEase search; `theme`: looking for an anime's theme song under its Japanese name
    NetEaseSearch {
        query: String,
        theme: bool,
    },
    NetEaseLyric {
        id: u64,
        info: Info,
    },
    Anime(usize),
    /// AniList: the anime's Japanese name, when AnimeThemes is down or does not know it
    AniList(usize),
}

impl Job {
    fn lrclib(&self) -> bool {
        matches!(self, Job::LrclibGet | Job::LrclibSearch(_))
    }
}

#[derive(Default)]
struct AnimePlan {
    songs: Vec<Alias>,
    jp_names: Vec<String>,
}

struct State {
    queue: VecDeque<Job>,
    /// Jobs queued or running
    pending: usize,
    lrclib_running: usize,
    timed: Vec<Candidate>,
    untimed: Vec<Candidate>,
    aliases: Vec<Alias>,
    seen: HashSet<String>,
    anime: Option<AnimeHint>,
    plan: AnimePlan,
}

struct Search {
    track: Track,
    deadline: Instant,
    state: Mutex<State>,
    wake: Condvar,
}

impl Search {
    fn push(&self, st: &mut State, job: Job, first: bool) {
        st.pending += 1;
        if first {
            st.queue.push_front(job)
        } else {
            st.queue.push_back(job)
        }
        self.wake.notify_one();
    }

    /// Search LRCLIB for `query`, once per search
    fn search_lrclib(&self, st: &mut State, query: &str, first: bool) {
        let q = query.trim();
        if !q.is_empty() && st.seen.insert(format!("q:{q}")) {
            self.push(st, Job::LrclibSearch(q.to_owned()), first);
        }
    }

    /// Another name for the song: score against it and look it up on LRCLIB too
    fn add_alias(&self, st: &mut State, alias: Alias) {
        if alias.title.is_empty() || !st.seen.insert(format!("a:{}|{}", alias.title, alias.artist).to_lowercase()) {
            return;
        }
        if !alias.artist.is_empty() {
            let first_artist = alias.artist.split(',').next().unwrap_or("").trim().to_owned();
            let query = format!("{} {first_artist}", alias.title);
            self.search_lrclib(st, &query, true);
            // NetEase too, for its romaji: "Gift Masayoshi Ooishi" finds ギフト by オーイシマサヨシ
            let asked = st.seen.iter().filter(|k| k.starts_with("na:")).count();
            if asked < 2 && st.seen.insert(format!("na:{query}")) {
                self.push(st, Job::NetEaseSearch { query, theme: false }, true);
            }
        }
        self.search_lrclib(st, &alias.title.clone(), true);
        st.aliases.push(alias);
    }
}

/// Searches every source and prints the best lyrics, or `{"found": false}`
fn find(track: &Track) -> Json {
    let search = Arc::new(Search {
        track: track.clone(),
        deadline: Instant::now() + DEADLINE,
        state: Mutex::new(State {
            queue: VecDeque::new(),
            pending: 0,
            lrclib_running: 0,
            timed: Vec::new(),
            untimed: Vec::new(),
            aliases: Vec::new(),
            seen: HashSet::new(),
            anime: matching::anime_hint(&track.raw_title),
            plan: AnimePlan::default(),
        }),
        wake: Condvar::new(),
    });
    {
        let mut st = search.state.lock().unwrap_or_else(|e| e.into_inner());
        if !track.artist.is_empty() {
            search.push(&mut st, Job::LrclibGet, false);
        }
        for q in matching::lrclib_queries(track).into_iter().take(LRCLIB_SEARCHES) {
            search.search_lrclib(&mut st, &q, false);
        }
        for q in matching::netease_queries(track) {
            search.push(&mut st, Job::NetEaseSearch { query: q, theme: false }, false);
        }
        // "…『Song』 by Artist": that pair first
        for alias in matching::title_aliases(&track.raw_title) {
            search.add_alias(&mut st, alias);
        }
        // an anime opening or ending: AnimeThemes names the song, NetEase files it under the
        // anime's Japanese name
        if st.anime.is_some() {
            search.push(&mut st, Job::Anime(0), true);
            search.push(&mut st, Job::AniList(0), true);
        }
    }
    let workers: Vec<_> = (0..WORKERS)
        .map(|_| {
            let s = Arc::clone(&search);
            thread::spawn(move || worker(&s))
        })
        .collect();
    {
        let mut st = search.state.lock().unwrap_or_else(|e| e.into_inner());
        while st.pending > 0 {
            let left = search.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            st = search.wake.wait_timeout(st, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
    let finished = {
        let st = search.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pending == 0
    };
    if finished {
        for w in workers {
            let _ = w.join();
        }
    }
    let st = search.state.lock().unwrap_or_else(|e| e.into_inner());
    decide(track, &st.timed, &st.untimed, &st.aliases)
}

fn worker(search: &Search) {
    loop {
        let job = {
            let mut st = search.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if Instant::now() >= search.deadline || st.pending == 0 {
                    search.wake.notify_all();
                    return;
                }
                let runnable = st.queue.iter().position(|j| !j.lrclib() || st.lrclib_running < LRCLIB_AT_ONCE);
                if let Some(i) = runnable {
                    let job = st.queue.remove(i).expect("queued job");
                    if job.lrclib() {
                        st.lrclib_running += 1;
                    }
                    break job;
                }
                let left = search.deadline.saturating_duration_since(Instant::now());
                st = search.wake.wait_timeout(st, left).unwrap_or_else(|e| e.into_inner()).0;
            }
        };
        let is_lrclib = job.lrclib();
        let result = run(search, &job);
        let mut st = search.state.lock().unwrap_or_else(|e| e.into_inner());
        if is_lrclib {
            st.lrclib_running -= 1;
        }
        if let Some(data) = result {
            handle(search, &mut st, job, data);
        }
        st.pending -= 1;
        search.wake.notify_all();
    }
}

// ---- Requests ---------------------------------------------------------------------------------

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// GET a JSON answer with curl, which every system running the shell has: a TLS stack of our
/// own would double the binary. Busy answers (429, 5xx) are retried with a growing pause; a failed
/// connection is not, so an offline search ends at once.
fn get_json(search: &Search, url: &str, headers: &[(&str, &str)]) -> Option<Json> {
    request_json(search, url, headers, None)
}

/// `get_json`, or a POST of `body` when there is one
fn request_json(search: &Search, url: &str, headers: &[(&str, &str)], body: Option<&str>) -> Option<Json> {
    for attempt in 0..=RETRIES {
        let left = search.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        let mut cmd = std::process::Command::new("curl");
        cmd.args(["-sL", "--compressed", "--max-time"]).arg(left.as_secs().clamp(1, 8).to_string()).args([
            "-A",
            USER_AGENT,
            "-w",
            "\n%{http_code}",
        ]);
        for (k, v) in headers {
            cmd.arg("-H").arg(format!("{k}: {v}"));
        }
        if let Some(body) = body {
            cmd.args(["-H", "Content-Type: application/json", "--data-binary"]).arg(body);
        }
        let out = cmd.arg(url).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let (body, code) = text.rsplit_once('\n')?;
        let status: u16 = code.trim().parse().ok()?;
        if status == 429 || status >= 500 {
            if attempt < RETRIES {
                thread::sleep(Duration::from_millis(500 * (u64::from(attempt) + 1)));
            }
            continue;
        }
        if status != 200 {
            return None;
        }
        return serde_json::from_str(body).ok();
    }
    None
}

const NETEASE_HEADERS: &[(&str, &str)] = &[("Referer", NETEASE), ("User-Agent", "Mozilla/5.0")];
const LRCLIB_HEADERS: &[(&str, &str)] = &[("Lrclib-Client", "serpantinum-shell")];

fn run(search: &Search, job: &Job) -> Option<Json> {
    let t = &search.track;
    match job {
        Job::LrclibGet => {
            let mut url = format!("{LRCLIB}/get?track_name={}&artist_name={}", encode(&t.title), encode(&t.artist));
            if t.duration > 1.0 {
                url.push_str(&format!("&duration={}", t.duration.round()));
            }
            get_json(search, &url, LRCLIB_HEADERS)
        }
        Job::LrclibSearch(q) => get_json(search, &format!("{LRCLIB}/search?q={}", encode(q)), LRCLIB_HEADERS),
        Job::NetEaseSearch { query, .. } => get_json(
            search,
            &format!("{NETEASE}/api/cloudsearch/pc?s={}&type=1&limit=10&offset=0", encode(query)),
            NETEASE_HEADERS,
        ),
        Job::NetEaseLyric { id, .. } => {
            get_json(search, &format!("{NETEASE}/api/song/lyric?id={id}&lv=1&kv=1&tv=-1&yv=1&rv=-1"), NETEASE_HEADERS)
        }
        Job::Anime(idx) => {
            let name = search.state.lock().ok()?.anime.as_ref()?.names.get(*idx)?.clone();
            let url = format!(
                "{ANIMETHEMES}/anime?q={}&include=animethemes.song.artists,synonyms&page%5Bsize%5D=4",
                encode(&name)
            );
            // AnimeThemes answers 403 without a User-Agent; curl sends ours
            get_json(search, &url, &[("Accept", "application/json")])
        }
        Job::AniList(idx) => {
            let name = search.state.lock().ok()?.anime.as_ref()?.names.get(*idx)?.clone();
            let body = serde_json::json!({
                "query": "query($s:String){Page(perPage:5){media(search:$s,type:ANIME){title{romaji english native} synonyms}}}",
                "variables": { "s": name },
            });
            request_json(search, ANILIST, &[("Accept", "application/json")], Some(&body.to_string()))
        }
    }
}

fn str_of<'a>(v: &'a Json, key: &str) -> &'a str {
    v.get(key).and_then(Json::as_str).unwrap_or("")
}

fn f64_of(v: &Json, key: &str) -> f64 {
    v.get(key).and_then(Json::as_f64).unwrap_or(0.0)
}

fn first_sung(lines: &[Line]) -> Option<f64> {
    lines.iter().find(|l| !l.text.trim().is_empty() && !matching::is_credit_line(&l.text)).map(|l| l.time)
}

fn handle(search: &Search, st: &mut State, job: Job, data: Json) {
    match job {
        Job::LrclibGet => add_lrclib(st, &data),
        Job::LrclibSearch(_) => {
            for item in data.as_array().into_iter().flatten() {
                add_lrclib(st, item);
            }
        }
        Job::NetEaseSearch { theme, .. } => {
            let songs = data.pointer("/result/songs").and_then(Json::as_array).cloned().unwrap_or_default();
            if theme {
                for (id, info, alias) in theme_songs(st, &songs, &search.track) {
                    search.add_alias(st, alias);
                    if st.seen.insert(format!("n:{id}")) {
                        search.push(st, Job::NetEaseLyric { id, info }, false);
                    }
                }
                return;
            }
            // kana/hangul names that read like the romanised title: LRCLIB files them so
            for s in &songs {
                if let Some(alias) = matching::native_alias(str_of(s, "name"), &netease_artist(s), &search.track) {
                    search.add_alias(st, alias);
                }
            }
            let mut scored: Vec<(u64, Info, i32)> = songs
                .iter()
                .filter_map(|s| {
                    let mut info = netease_info(s);
                    info.native = matching::native_title(&info, &search.track);
                    let score = matching::score_candidate(&info, &search.track, &st.aliases);
                    let id = s.get("id")?.as_u64()?;
                    (score >= matching::MIN_ACCEPT_SCORE - 20).then_some((id, info, score))
                })
                .collect();
            scored.sort_by_key(|x| -x.2);
            for (id, info, _) in scored.into_iter().take(NETEASE_PICKS) {
                if st.seen.insert(format!("n:{id}")) {
                    search.push(st, Job::NetEaseLyric { id, info }, false);
                }
            }
        }
        Job::NetEaseLyric { mut info, .. } => {
            let text = |k: &str| data.pointer(&format!("/{k}/lyric")).and_then(Json::as_str).unwrap_or("");
            let (lines, word) = match parse::word_level(text("yrc")).or_else(|| parse::word_level(text("klyric"))) {
                Some(l) => (l, true),
                None => (parse::lrc(text("lrc")), false),
            };
            let Some(first) = first_sung(&lines) else { return };
            info.first = Some(first);
            info.synced = true;
            info.word_sync = word;
            let roman = parse::lrc(text("romalrc")).into_iter().map(|l| (l.time, l.text)).collect();
            st.timed.push(Candidate { source: Source::NetEase, info, lines, roman });
        }
        Job::Anime(idx) => {
            let Some(hint) = st.anime.clone() else { return };
            let plan = anime_plan(&data, &hint, idx);
            if plan.songs.is_empty() && plan.jp_names.is_empty() {
                if idx + 1 < hint.names.len() {
                    search.push(st, Job::Anime(idx + 1), true);
                }
                return;
            }
            for song in &plan.songs {
                search.add_alias(st, song.clone());
                if !st.plan.songs.iter().any(|p| p.title == song.title) {
                    st.plan.songs.push(song.clone());
                }
            }
            add_jp_names(search, st, &hint, plan.jp_names);
        }
        Job::AniList(idx) => {
            let Some(hint) = st.anime.clone() else { return };
            let names = anilist_names(&data, &hint, idx);
            if names.is_empty() {
                if idx + 1 < hint.names.len() {
                    search.push(st, Job::AniList(idx + 1), true);
                }
                return;
            }
            add_jp_names(search, st, &hint, names);
        }
    }
}

/// The anime's Japanese names, from either AnimeThemes or AniList: NetEase files theme songs
/// under them ("TVアニメ「…」OPテーマ")
fn add_jp_names(search: &Search, st: &mut State, hint: &AnimeHint, names: Vec<String>) {
    for name in names {
        if st.plan.jp_names.contains(&name) || st.plan.jp_names.len() >= 3 {
            continue;
        }
        search.push(st, Job::NetEaseSearch { query: format!("{name} {}", hint.kind), theme: true }, true);
        st.plan.jp_names.push(name);
    }
}

/// From AniList's answer: the native names of the anime the title names
fn anilist_names(data: &Json, hint: &AnimeHint, idx: usize) -> Vec<String> {
    let want = hint.names.get(idx).map(String::as_str).unwrap_or("");
    let mut out = Vec::new();
    for media in data.pointer("/data/Page/media").and_then(Json::as_array).into_iter().flatten() {
        let title = media.get("title");
        let mut names: Vec<&str> = ["romaji", "english", "native"]
            .iter()
            .filter_map(|k| title.and_then(|t| t.get(*k)).and_then(Json::as_str))
            .collect();
        names.extend(media.get("synonyms").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str));
        if !names.iter().any(|n| matching::anime_name_fits(n, want)) {
            continue;
        }
        let native = title.and_then(|t| t.get("native")).and_then(Json::as_str).unwrap_or("").trim();
        if matching::has_non_latin(native) && !out.iter().any(|n: &String| n == native) {
            out.push(native.to_owned());
        }
        if out.len() == 2 {
            break;
        }
    }
    out
}

fn add_lrclib(st: &mut State, item: &Json) {
    let Some(id) = item.get("id").and_then(Json::as_u64) else { return };
    if !st.seen.insert(format!("l:{id}")) {
        return;
    }
    let synced = str_of(item, "syncedLyrics");
    let file = item.get("lyricsfile").or_else(|| item.get("lyricsFile")).and_then(Json::as_str).unwrap_or("");
    let plain = str_of(item, "plainLyrics");
    let mut info = Info {
        title: str_of(item, "trackName").to_owned(),
        artist: str_of(item, "artistName").to_owned(),
        album: str_of(item, "albumName").to_owned(),
        duration: f64_of(item, "duration"),
        instrumental: item.get("instrumental").and_then(Json::as_bool).unwrap_or(false),
        has_plain: !plain.trim().is_empty(),
        ..Default::default()
    };
    if synced.trim().is_empty() && !parse::file_is_timed(file) {
        // text only: kept in case nothing timed turns up
        if info.has_plain {
            st.untimed.push(Candidate { source: Source::Lrclib, info, lines: parse::plain(plain), roman: Vec::new() });
        }
        return;
    }
    let word =
        if parse::file_is_timed(file) { parse::word_level(file) } else { None }.or_else(|| parse::word_level(synced));
    let (lines, word_sync) = match word {
        Some(l) => (l, true),
        None => (parse::lrc(synced), false),
    };
    let Some(first) = first_sung(&lines) else { return };
    info.first = Some(first);
    info.synced = true;
    info.word_sync = word_sync;
    st.timed.push(Candidate { source: Source::Lrclib, info, lines, roman: Vec::new() });
}

fn netease_artist(song: &Json) -> String {
    let list = song.get("ar").or_else(|| song.get("artists")).and_then(Json::as_array);
    list.and_then(|a| a.first()).map(|a| str_of(a, "name").to_owned()).unwrap_or_default()
}

fn netease_info(song: &Json) -> Info {
    let artists = song.get("ar").or_else(|| song.get("artists")).and_then(Json::as_array);
    let album = song.get("al").or_else(|| song.get("album"));
    Info {
        title: str_of(song, "name").to_owned(),
        artist: artists.into_iter().flatten().map(|a| str_of(a, "name")).collect::<Vec<_>>().join(", "),
        album: album.map(|a| str_of(a, "name").to_owned()).unwrap_or_default(),
        duration: song.get("dt").or_else(|| song.get("duration")).and_then(Json::as_f64).unwrap_or(0.0) / 1000.0,
        ..Default::default()
    }
}

/// From the AnimeThemes answer: the theme songs of that type and the anime's Japanese names
fn anime_plan(data: &Json, hint: &AnimeHint, idx: usize) -> AnimePlan {
    let mut plan = AnimePlan::default();
    let want = hint.names.get(idx).map(String::as_str).unwrap_or("");
    for anime in data.get("anime").and_then(Json::as_array).into_iter().flatten() {
        let mut names = vec![str_of(anime, "name").to_owned()];
        for s in anime.get("synonyms").and_then(Json::as_array).into_iter().flatten() {
            names.push(str_of(s, "text").to_owned());
        }
        if !names.iter().any(|n| matching::anime_name_fits(n, want)) {
            continue;
        }
        for n in names.iter().filter(|n| matching::has_non_latin(n)) {
            if !plan.jp_names.contains(n) {
                plan.jp_names.push(n.clone());
            }
        }
        for theme in anime.get("animethemes").and_then(Json::as_array).into_iter().flatten() {
            let seq = theme.get("sequence").and_then(Json::as_u64).unwrap_or(0) as u32;
            let Some(song) = theme.get("song") else { continue };
            let title = str_of(song, "title");
            if str_of(theme, "type") != hint.kind || title.is_empty() || (hint.seq != 0 && seq != 0 && seq != hint.seq)
            {
                continue;
            }
            let artist = song
                .get("artists")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
                .map(|a| str_of(a, "name"))
                .collect::<Vec<_>>()
                .join(", ");
            if !plan.songs.iter().any(|p| p.title == title) {
                plan.songs.push(Alias { title: title.to_owned(), artist, cover: false });
            }
        }
    }
    plan.songs.truncate(4);
    plan.jp_names.truncate(2);
    plan
}

/// NetEase songs filed as that anime's theme: under its Japanese name, or named like the song
/// NetEase often files the theme under the anime's Chinese name only ("TV动画《…》片头曲"): then
/// one of the first answers to the Japanese-name search, marked as the theme and as long as
/// what is playing, is taken too
fn theme_songs(st: &State, songs: &[Json], track: &Track) -> Vec<(u64, Info, Alias)> {
    let Some(hint) = &st.anime else { return Vec::new() };
    let cores: Vec<String> =
        st.plan.jp_names.iter().map(|n| matching::anime_core(n)).filter(|c| c.chars().count() >= 3).collect();
    let mut out = Vec::new();
    for (rank, s) in songs.iter().enumerate() {
        let name = str_of(s, "name");
        let mut meta = vec![name.to_owned(), s.pointer("/al/name").and_then(Json::as_str).unwrap_or("").to_owned()];
        for k in ["alia", "tns"] {
            meta.extend(
                s.get(k).and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).map(str::to_owned),
            );
        }
        let meta = meta.join(" ");
        let flat: String = matching::normalize(&meta).chars().filter(|c| !" 「」『』….・".contains(*c)).collect();
        let named = st.plan.songs.iter().any(|p| matching::same_sound(name, &p.title, 3));
        let dur = s.get("dt").and_then(Json::as_f64).unwrap_or(0.0) / 1000.0;
        let top_and_fits = rank < 3 && track.duration > 30.0 && (dur - track.duration).abs() <= 8.0;
        if !named && !top_and_fits && !cores.iter().any(|c| flat.contains(c.as_str())) {
            continue;
        }
        if !matching::theme_mark(hint.kind, &meta) || matching::is_version_word(name) {
            continue;
        }
        let Some(id) = s.get("id").and_then(Json::as_u64) else { continue };
        let mut info = netease_info(s);
        info.theme_match = true;
        out.push((id, info, Alias { title: matching::clean_string(name), artist: netease_artist(s), cover: false }));
        if out.len() == 3 {
            break;
        }
    }
    out
}

// ---- The answer -------------------------------------------------------------------------------

/// Readings any source sent, by line text: LRCLIB sends none, NetEase sends romaji for the
/// same song, so its readings serve the lines LRCLIB has too
fn readings_by_text(timed: &[Candidate]) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for c in timed.iter().filter(|c| !c.roman.is_empty()) {
        for line in &c.lines {
            if let Some((_, r)) = c.roman.iter().find(|(t, _)| (t - line.time).abs() < 0.05)
                && !r.trim().is_empty()
            {
                map.entry(romanize::text_key(&line.text)).or_insert_with(|| r.clone());
            }
        }
    }
    map
}

/// A reading sung at the same moment in another source with the same timing: LRCLIB and NetEase
/// often write a line a little differently (spaces, punctuation, kana for kanji)
fn reading_at(time: f64, first: Option<f64>, timed: &[Candidate]) -> Option<String> {
    let first = first?;
    timed
        .iter()
        .filter(|o| !o.roman.is_empty() && o.info.first.is_some_and(|f| (f - first).abs() <= 1.0))
        .flat_map(|o| o.roman.iter())
        .filter(|(t, r)| (t - time).abs() <= 0.6 && !r.trim().is_empty())
        .min_by(|a, b| (a.0 - time).abs().total_cmp(&(b.0 - time).abs()))
        .map(|(_, r)| r.clone())
}

/// LRCLIB's line-timed lyrics are mostly tapped by hand while listening, so a line starts about
/// this much before its timestamp: measured against the singing in studio recordings (median 0.32 s
/// late, 0.12 s of which the measurement itself gives to word-timed NetEase lyrics)
const LRCLIB_LATE: f64 = 0.2;

fn earlier(lines: Vec<Line>, by: f64) -> Vec<Line> {
    lines
        .into_iter()
        .map(|mut l| {
            l.time = (l.time - by).max(0.0);
            l
        })
        .collect()
}

/// The lyrics from the first sung line on: sources put credits ("作词 : …") before it
fn without_leading_credits(lines: &[Line]) -> Vec<Line> {
    let start = lines
        .iter()
        .position(|l| !l.text.trim().is_empty() && !matching::is_credit_line(&l.text))
        .unwrap_or(lines.len());
    lines[start..].to_vec()
}

fn candidate_json(
    c: &Candidate,
    unsynced: bool,
    by_text: &std::collections::HashMap<String, String>,
    timed: &[Candidate],
) -> Map<String, Json> {
    let mut lines = without_leading_credits(&c.lines);
    let mut given = c.roman.clone();
    for line in &lines {
        if given.iter().any(|(t, _)| (t - line.time).abs() < 0.05) {
            continue;
        }
        let found = by_text
            .get(&romanize::text_key(&line.text))
            .cloned()
            .or_else(|| if unsynced { None } else { reading_at(line.time, c.info.first, timed) });
        if let Some(r) = found {
            given.push((line.time, r));
        }
    }
    romanize::fill(&mut lines, &given);
    if c.source == Source::Lrclib && !c.info.word_sync && !unsynced {
        lines = earlier(lines, LRCLIB_LATE);
    }
    let mut o = Map::new();
    o.insert("source".into(), c.source.name().into());
    o.insert("title".into(), c.info.title.clone().into());
    o.insert("artist".into(), c.info.artist.clone().into());
    o.insert("album".into(), c.info.album.clone().into());
    o.insert("duration".into(), c.info.duration.into());
    o.insert("first".into(), c.info.first.map_or(Json::Null, Json::from));
    o.insert("synced".into(), (!unsynced).into());
    o.insert("word".into(), c.info.word_sync.into());
    o.insert("lines".into(), Json::Array(lines.iter().map(Line::json).collect()));
    o
}

/// The best lyrics with up to four others that really differ (another start or length, not the
/// same upload five times); untimed ones only when nothing timed fits
fn decide(track: &Track, timed: &[Candidate], untimed: &[Candidate], aliases: &[Alias]) -> Json {
    let infos: Vec<Info> = timed.iter().map(|c| c.info.clone()).collect();
    let mut top: Vec<&Candidate> = Vec::new();
    for (i, _) in matching::rank(&infos, track, aliases) {
        let c = &timed[i];
        let dup = top.iter().any(|t| match (t.info.first, c.info.first) {
            (Some(a), Some(b)) => (a - b).abs() < 0.4 && (t.info.duration - c.info.duration).abs() < 3.0,
            _ => false,
        });
        if !dup {
            top.push(c);
        }
        if top.len() == ALTERNATIVES {
            break;
        }
    }
    let mut unsynced = false;
    if top.is_empty() {
        let plain: Vec<Info> = untimed.iter().map(|c| c.info.clone()).collect();
        if let Some(i) = matching::pick_plain(&plain, track, aliases) {
            top.push(&untimed[i]);
            unsynced = true;
        }
    }
    let Some(best) = top.first() else {
        let mut o = Map::new();
        o.insert("found".into(), false.into());
        return Json::Object(o);
    };
    let by_text = readings_by_text(timed);
    let mut out = candidate_json(best, unsynced, &by_text, timed);
    out.insert("found".into(), true.into());
    let others = top[1..].iter().map(|c| Json::Object(candidate_json(c, false, &by_text, timed)));
    out.insert("alternatives".into(), Json::Array(others.collect()));
    Json::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(source: Source, title: &str, first: f64, duration: f64) -> Candidate {
        Candidate {
            source,
            info: Info {
                title: title.into(),
                artist: "Artist".into(),
                duration,
                first: Some(first),
                synced: true,
                ..Default::default()
            },
            lines: vec![Line { time: first, text: "la".into(), words: vec![], roman: String::new() }],
            roman: Vec::new(),
        }
    }

    #[test]
    fn hand_timed_lines_move_earlier_but_not_before_zero() {
        let lines = vec![Line::new(0.1, "a".into(), Vec::new()), Line::new(10.0, "b".into(), Vec::new())];
        let moved = earlier(lines, LRCLIB_LATE);
        assert_eq!(moved[0].time, 0.0);
        assert!((moved[1].time - 9.8).abs() < 1e-9);
    }

    #[test]
    fn leading_credits_are_dropped() {
        let line = |t: f64, text: &str| Line::new(t, text.into(), Vec::new());
        let lines = [
            line(0.0, "作词 : Eve"),
            line(1.0, "编曲 : Numa"),
            line(12.0, "まだ止めないで"),
            line(20.0, "Lyrics: kept"),
        ];
        let kept = without_leading_credits(&lines);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].text, "まだ止めないで");
    }

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(encode("Hecha pa' mí"), "Hecha%20pa%27%20m%C3%AD");
    }

    #[test]
    fn duplicates_are_not_offered_as_alternatives() {
        let track = Track::new("Song", "Artist", "", 200.0);
        let list = vec![
            candidate(Source::Lrclib, "Song", 10.0, 200.0),
            candidate(Source::NetEase, "Song", 10.1, 200.0),
            candidate(Source::Lrclib, "Song", 14.0, 200.0),
        ];
        let out = decide(&track, &list, &[], &[]);
        assert_eq!(out["found"], true);
        assert_eq!(out["alternatives"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn untimed_lyrics_answer_only_when_nothing_timed_fits() {
        let track = Track::new("Renuévame", "Marcos Witt", "", 300.0);
        let mut plain = candidate(Source::Lrclib, "Renuévame", 0.0, 280.0);
        plain.info.artist = "Marcos Witt".into();
        plain.info.first = None;
        plain.info.synced = false;
        plain.info.has_plain = true;
        let out = decide(&track, &[], &[plain], &[]);
        assert_eq!(out["synced"], false);
        assert_eq!(out["source"], "LRCLIB");
    }

    #[test]
    fn nothing_found_says_so() {
        let track = Track::new("Song", "Artist", "", 200.0);
        assert_eq!(decide(&track, &[], &[], &[])["found"], false);
    }
}
