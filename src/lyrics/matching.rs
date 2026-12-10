//! Which lyrics belong to what is playing: cleaning video-site titles, other names for the same
//! song, and one ranking for the candidates of every source.

use std::sync::LazyLock;

use regex::Regex;

/// Below this a candidate is not the song
pub const MIN_ACCEPT_SCORE: i32 = 55;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

/// What is playing, as the player names it and cleaned up for searching
#[derive(Clone, Debug, Default)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub raw_title: String,
    pub raw_artist: String,
    pub album: String,
    pub duration: f64,
}

impl Track {
    pub fn new(title: &str, artist: &str, album: &str, duration: f64) -> Self {
        let clean = clean_string(title);
        Self {
            title: if clean.is_empty() { title.to_owned() } else { clean },
            artist: clean_string(artist),
            raw_title: title.to_owned(),
            raw_artist: artist.to_owned(),
            album: clean_string(album),
            duration,
        }
    }
}

/// Another name for the same song found on the way (a 『Song』 by Artist title, an anime's
/// theme song, the kana/hangul name NetEase gives a romanised title)
#[derive(Clone, Debug, PartialEq)]
pub struct Alias {
    pub title: String,
    pub artist: String,
    /// "(X acoustic cover)": that singer's take, not the original's
    pub cover: bool,
}

/// One set of lyrics a source has for a song, with what it says about the recording
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    /// Time of the first sung line, when timed
    pub first: Option<f64>,
    pub synced: bool,
    pub has_plain: bool,
    pub word_sync: bool,
    pub instrumental: bool,
    /// Found as an anime's theme song: trusted on that alone
    pub theme_match: bool,
    /// The same artist and length under a title in another script (廻廻奇譚 for "Kaikai Kitan")
    pub native: bool,
}

static FEAT_GROUP: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\s*[(\[{](?:feat\.?|ft\.?|with|official|video|audio|lyrics?|remaster(?:ed)?|deluxe|version|live|radio\s*edit|explicit|clean|bonus|mono|stereo)[^)\]}]*[)\]}]",
    )
});
static VIDEO_TAIL: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\s*[-–—|/]\s*(?:official(?:\s+music)?\s+video|lyrics?\s+video|audio|visualizer|mv)\s*$"));
static DANGLING_SEP: LazyLock<Regex> = LazyLock::new(|| re(r"\s*[-–—|/]\s*$"));
static BAND_PREFIX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:группа|виа|the\s+band)\s+"));
static FILE_EXT: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\.(?:mp3|flac|wav|m4a|ogg|aac|wma|opus)$"));
static SPACES: LazyLock<Regex> = LazyLock::new(|| re(r"\s{2,}"));

/// A title or artist without "(feat. X)", "(Official Video)", " - Lyrics Video", file extensions
pub fn clean_string(s: &str) -> String {
    let s = FILE_EXT.replace(s, "");
    let s: String = s.chars().map(|c| if matches!(c, '‘' | '’' | '‚' | '‛' | '′' | '‵') { '\'' } else { c }).collect();
    let s = FEAT_GROUP.replace_all(&s, "");
    let s = VIDEO_TAIL.replace_all(&s, "");
    let s = DANGLING_SEP.replace_all(&s, "");
    let s = BAND_PREFIX.replace_all(&s, "");
    SPACES.replace_all(&s, " ").trim().to_owned()
}

// Video-site titles: "Song「曲名」歌ってみた【Singer】", "A - Song (X OST) [Sub Español] FMV"
static JUNK_GROUP: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\s*[(\[（][^)\]）]*?(?:\b(?:ost|sub|subs|subtitulad[oa]|traduc[a-zñóí]*|lyrics?|letra|romaji|english|eng|cover|official|oficial|m/?v|fmv|pv|video|audio|hd|4k|1080p)\b|espa[ñn]ol|歌ってみた)[^)\]）]*[)\]）]",
    )
});
// Tail junk, whole words only. Words that can end a real title ("Carta sin letra") are only
// dropped after a separator ("Song - Lyrics")
static JUNK_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)(?:\s*(?:[-–—|/]\s*)?\b(?:fmv|m/?v|pv)\b|\s*[-–—|/]\s*\b(?:lyrics?(?:\s+video)?|letra|sub\s+español)\b|\s+lyrics|\s*歌ってみた)\s*$",
    )
});
static LENTICULAR: LazyLock<Regex> = LazyLock::new(|| re(r"【[^】]*】|\[[^\]]*\]"));

/// A video-site title cleaned for searching (never empty when the title was not)
pub fn clean_video_title(s: &str) -> String {
    let mut t = LENTICULAR.replace_all(s, " ").into_owned();
    for _ in 0..3 {
        t = JUNK_GROUP.replace_all(&t, " ").into_owned();
    }
    for _ in 0..3 {
        t = JUNK_TAIL.replace(&t, "").into_owned();
    }
    let c = clean_string(&t);
    if c.is_empty() { clean_string(s) } else { c }
}

static QUOTED: LazyLock<Regex> = LazyLock::new(|| re(r"[「『]([^」』]+)[」』]"));
static DASH_SPLIT: LazyLock<Regex> = LazyLock::new(|| re(r"\s*[-–—]\s*|\s+[|｜]\s+"));
static ANY_GROUP: LazyLock<Regex> = LazyLock::new(|| re(r"\s*[(（][^)）]*[)）]"));

fn push_unique(out: &mut Vec<String>, t: &str) {
    let t = clean_string(t);
    if !t.is_empty() && !out.contains(&t) {
        out.push(t);
    }
}

/// Titles to try for one track: the cleaned title, and for 「…」/『…』 both the quoted name and
/// what is outside it ("Renai Circulation「恋愛サーキュレーション」")
pub fn title_variants(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let c = clean_video_title(raw);
    push_unique(&mut out, &c);
    if let Some(q) = QUOTED.captures(&c) {
        push_unique(&mut out, &q[1]);
        push_unique(&mut out, &QUOTED.replace(&c, " "));
    }
    if let Some((a, b)) = split_compound(&c) {
        push_unique(&mut out, &b);
        push_unique(&mut out, &a);
    }
    // "Song (Welcome to My World)": a subtitle no source writes, tried right after
    let mut all = Vec::new();
    for t in out {
        push_unique(&mut all, &t);
        push_unique(&mut all, &ANY_GROUP.replace_all(&t, " "));
    }
    all
}

/// "Artist - Song" as its two halves
pub fn split_compound(s: &str) -> Option<(String, String)> {
    let cleaned = clean_string(s);
    let parts: Vec<&str> = DASH_SPLIT.split(&cleaned).collect();
    if parts.len() >= 2 && !parts[0].trim().is_empty() && !parts[1].trim().is_empty() {
        return Some((clean_string(parts[0]), clean_string(&parts[1..].join(" - "))));
    }
    None
}

/// Latin letters without their accents ("Mí" = "mi"); kana and hangul stay as they are
fn strip_accents(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'À'..='Å' => 'A',
            'à'..='å' => 'a',
            'È'..='Ë' => 'E',
            'è'..='ë' => 'e',
            'Ì'..='Ï' => 'I',
            'ì'..='ï' => 'i',
            'Ò'..='Ö' | 'Ø' => 'O',
            'ò'..='ö' | 'ø' => 'o',
            'Ù'..='Ü' => 'U',
            'ù'..='ü' => 'u',
            'Ý' => 'Y',
            'ý' | 'ÿ' => 'y',
            'Ñ' => 'N',
            'ñ' => 'n',
            'Ç' => 'C',
            'ç' => 'c',
            _ => c,
        })
        .collect()
}

/// For comparing names: no accents, case, punctuation; full-width letters as plain ones
pub fn normalize(s: &str) -> String {
    let s = strip_accents(&clean_string(s)).to_lowercase();
    let s: String = s
        .chars()
        .map(
            |c| if ('\u{FF01}'..='\u{FF5E}').contains(&c) { char::from_u32(c as u32 - 0xFEE0).unwrap_or(c) } else { c },
        )
        .filter(|c| !"\u{FEFF}‘’‚‛′‵“”\"'!¡?¿.,;:~～・…".contains(*c))
        .collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn contains_either(a: &str, b: &str) -> bool {
    a.contains(b) || b.contains(a)
}

/// Title and artist against the wanted ones: -100 when either clearly differs
pub fn score_direct(title: &str, artist: &str, want_title: &str, want_artist: &str) -> i32 {
    let (t, a, wt, wa) = (normalize(title), normalize(artist), normalize(want_title), normalize(want_artist));
    let title_score = if !t.is_empty() && t == wt {
        40
    } else if !t.is_empty() && !wt.is_empty() && contains_either(&t, &wt) {
        18
    } else {
        0
    };
    let artist_score = if !a.is_empty() && a == wa {
        35
    } else if !a.is_empty() && !wa.is_empty() && contains_either(&a, &wa) {
        18
    } else {
        0
    };
    if (!wa.is_empty() && artist_score < 18) || (!wt.is_empty() && title_score < 18) {
        return -100;
    }
    title_score + artist_score
}

/// Like score_direct, also reading "Artist - Song" titles both ways round
pub fn score_title_artist(title: &str, artist: &str, want_title: &str, want_artist: &str) -> i32 {
    let mut best = score_direct(title, artist, want_title, want_artist);
    if let Some((a, b)) = split_compound(want_title) {
        best = best.max(score_direct(title, artist, &b, &a)).max(score_direct(title, artist, &a, &b));
    }
    best
}

pub fn score_duration(candidate: f64, target: f64) -> i32 {
    if !(candidate > 0.0 && target > 0.0) {
        return 0;
    }
    let diff = (candidate - target).abs();
    match diff {
        d if d <= 1.5 => 28,
        d if d <= 3.0 => 18,
        d if d <= 6.0 => 8,
        d if d > 15.0 => -40,
        d => -(d.min(24.0) as i32),
    }
}

// Words that mark a different recording of the same song (live, acoustic, remix…): its lyrics
// are timed for another audio
static OTHER_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)(オルゴール|カラオケ|\(inst\.?\)|\binst\.?$)|\b(en vivo|ao vivo|live|directo|concierto|concert|ac[uú]stic[oa]?|acoustic|unplugged|remix|mix|sped up|speed up|slowed|reverb|nightcore|karaoke|instrumental|off vocal|tv size|tv ver|piano|music box|cover|versi[oó]n|version|edit|demo|ensayo|session)\b",
    )
});

/// A live, remix… take when that is not what is playing. Checked against the raw title and the
/// album, so "Song (Live)" playing still prefers the live lyrics.
pub fn is_other_version(title: &str, album: &str, track: &Track) -> bool {
    let theirs = format!("{title} {album}");
    let Some(m) = OTHER_VERSION.captures(&theirs) else { return false };
    let mine = format!("{} {}", if track.raw_title.is_empty() { &track.title } else { &track.raw_title }, track.album);
    let (word, bounded) = match (m.get(1), m.get(2)) {
        (Some(w), _) => (w.as_str(), false),
        (None, Some(w)) => (w.as_str(), true),
        _ => return false,
    };
    let escaped = regex::escape(word);
    let pattern = if bounded { format!(r"(?i)\b{escaped}\b") } else { format!("(?i){escaped}") };
    !Regex::new(&pattern).is_ok_and(|r| r.is_match(&mine))
}

// Credit lines some sources put at 0:00 ("作词 : …", "Composer: …"): not sung
static CREDIT: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^\s*(作词|作詞|作曲|编曲|編曲|词|曲|制作人|製作人|监制|混音|母带|和声|吉他|贝斯|鼓|弦乐|录音|出品|发行|OP|SP|lyrics?|lyricist|composer|arranger|producer|written by|music by|vocals?)\s*[:：]",
    )
});

pub fn is_credit_line(text: &str) -> bool {
    CREDIT.is_match(text)
}

/// The singer is named in the video title or is the channel
fn artist_named(artist: &str, track: &Track) -> bool {
    static SPLIT: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\s*(?:,|&|/| x | feat\.? | ft\.? )\s*"));
    let place = format!(" {} ", normalize(&format!("{} {}", track.raw_title, track.raw_artist)));
    SPLIT.split(artist).any(|name| {
        let a = normalize(name);
        a.chars().count() >= 3 && place.contains(&format!(" {a} "))
    })
}

/// A video-site upload rather than a release: covers, 「quoted」 or 【tagged】 titles, site junk
fn looks_like_upload(raw: &str) -> bool {
    static MARKS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)[「『【】]|歌ってみた|\bcover\b|\|"));
    MARKS.is_match(raw) || clean_video_title(raw) != clean_string(raw)
}

/// Covers and uploads (歌ってみた, fan videos) name the uploader as artist: an exact title is
/// enough when the length fits
fn score_title_only(info: &Info, track: &Track) -> i32 {
    if !(info.duration > 0.0 && track.duration > 0.0 && (info.duration - track.duration).abs() <= 6.0) {
        return -100;
    }
    let raw = if track.raw_title.is_empty() { &track.title } else { &track.raw_title };
    // only for uploads: a plain title by a named artist is that artist's song ("Sueños" by one
    // band is not another band's "Sueños" of the same length)
    if !track.artist.is_empty() && !looks_like_upload(raw) {
        return -100;
    }
    let t = normalize(&info.title);
    // one half of "Robin | Sway to My Beat" alone is no title: the other half names the song or
    // the artist, and score_title_artist reads that pair
    let halves: Vec<String> = split_compound(&clean_video_title(raw))
        .map(|(a, b)| [a, b].iter().flat_map(|h| [normalize(h), normalize(&ANY_GROUP.replace_all(h, " "))]).collect())
        .unwrap_or_default();
    let fits = title_variants(raw).iter().map(|v| normalize(v)).any(|v| v == t && !halves.contains(&v));
    if !t.is_empty() && fits { 30 } else { -100 }
}

fn score_aliases(info: &Info, track: &Track, aliases: &[Alias]) -> i32 {
    let len_ok = info.duration > 0.0 && track.duration > 0.0 && (info.duration - track.duration).abs() <= 8.0;
    let mut best = -100;
    for al in aliases {
        let mut sc = -100;
        if !al.artist.is_empty() {
            sc = score_direct(&info.title, &info.artist, &al.title, &al.artist);
        }
        // the artist written another way (斉藤朱夏 / Shuka Saitou): title and length must fit
        if sc < 0 && len_ok && (normalize(&info.title) == normalize(&al.title) || same_sound(&info.title, &al.title, 3))
        {
            sc = 40;
        }
        best = best.max(sc);
    }
    best
}

/// How well a candidate fits the track, before the sources vote on timing
pub fn score_candidate(info: &Info, track: &Track, aliases: &[Alias]) -> i32 {
    if info.instrumental {
        return -50;
    }
    let mut score = score_title_artist(&info.title, &info.artist, &track.title, &track.artist);
    if score < 0 {
        score = score_title_only(info, track);
    }
    if score < 0 {
        score = score_aliases(info, track, aliases);
    }
    if score < 0 && (info.theme_match || info.native) {
        score = 40;
    }
    if score < 0 {
        return score;
    }
    let album = normalize(&info.album);
    if !album.is_empty() && album == normalize(&track.album) {
        score += 12;
    }
    score += score_duration(info.duration, track.duration);
    if info.synced || info.first.is_some() {
        score += 20;
    } else if info.has_plain {
        score += 2;
    }
    if is_other_version(&info.title, &info.album, track) {
        score -= 30;
    }
    if artist_named(&info.artist, track) {
        score += 15;
    }
    if aliases.iter().any(|al| al.cover && score_direct(&info.title, &info.artist, &al.title, &al.artist) > 0) {
        score += 30;
    }
    // the exact title as the player shows it ("Babel (feat. X)") marks the same release
    let raw = track.raw_title.trim().to_lowercase();
    if !raw.is_empty() && info.title.trim().to_lowercase() == raw {
        score += 6;
    }
    score
}

/// Candidates that fit, best first, as (index, score). Consensus: the first-line time most
/// uploads of this version agree on wins (live/remix uploads don't vote), and word-level timing
/// only counts as a bonus when it agrees with it. Ties go to the upload nearest the centre of
/// that consensus.
pub fn rank(infos: &[Info], track: &Track, aliases: &[Alias]) -> Vec<(usize, i32)> {
    let starts: Vec<Option<f64>> =
        infos.iter().map(|i| if is_other_version(&i.title, &i.album, track) { None } else { i.first }).collect();
    let mut ranked = Vec::new();
    for (i, info) in infos.iter().enumerate() {
        let mut score = score_candidate(info, track, aliases);
        let mut center = 0.0;
        if let Some(start) = starts[i] {
            let near: Vec<f64> = starts
                .iter()
                .enumerate()
                .filter_map(|(k, s)| s.filter(|s| k != i && (s - start).abs() <= 1.0))
                .collect();
            let agree = near.len() as i32;
            score += (agree * 4).min(30);
            if info.word_sync && agree > 0 {
                score += 8;
            }
            if agree > 0 {
                let mean = (start + near.iter().sum::<f64>()) / (near.len() + 1) as f64;
                center = (start - mean).abs();
            }
        }
        if score >= MIN_ACCEPT_SCORE {
            ranked.push((i, score, center));
        }
    }
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.total_cmp(&b.2)));
    ranked.into_iter().map(|(i, s, _)| (i, s)).collect()
}

/// Untimed lyrics (many worship songs are only that on LRCLIB): the best of them when nothing
/// timed was found. Their length may differ (live takes), so it does not count against them.
pub fn pick_plain(infos: &[Info], track: &Track, aliases: &[Alias]) -> Option<usize> {
    let raw = if track.raw_title.is_empty() { &track.title } else { &track.raw_title };
    let mut best = None;
    let mut best_score = 0;
    for (i, it) in infos.iter().enumerate() {
        if it.instrumental || !it.has_plain || is_other_version(&it.title, &it.album, track) {
            continue;
        }
        let mut sc = score_title_artist(&it.title, &it.artist, &track.title, &track.artist);
        for al in aliases.iter().filter(|a| !a.artist.is_empty()) {
            sc = sc.max(score_direct(&it.title, &it.artist, &al.title, &al.artist));
        }
        if sc < 0
            && artist_named(&it.artist, track)
            && title_variants(raw).iter().any(|v| normalize(v) == normalize(&it.title))
        {
            sc = 60;
        }
        if sc < 53 {
            continue;
        }
        if (it.duration - track.duration).abs() <= 6.0 {
            sc += 10;
        }
        if sc > best_score {
            best_score = sc;
            best = Some(i);
        }
    }
    best
}

/// LRCLIB searches for a track: "artist title", the cleaned video-site title, both halves of
/// "Artist - Song" titles, then the raw names
pub fn lrclib_queries(track: &Track) -> Vec<String> {
    let mut q = vec![format!("{} {}", track.artist, track.title)];
    q.extend(title_variants(if track.raw_title.is_empty() { &track.title } else { &track.raw_title }));
    q.push(format!("{} {}", track.title, track.artist));
    q.push(track.title.clone());
    if let Some((a, b)) = split_compound(&track.title) {
        q.extend([format!("{a} {b}"), format!("{b} {a}"), b, a]);
    }
    q.push(format!("{} {}", track.raw_artist, track.raw_title));
    q.push(track.raw_title.clone());
    unique(q)
}

/// NetEase searches: "artist title" and the cleaned title alone (the "artist" of a fan upload
/// is the channel, which NetEase won't know)
pub fn netease_queries(track: &Track) -> Vec<String> {
    let mut q = vec![format!("{} {}", track.artist, track.title)];
    q.extend(title_variants(if track.raw_title.is_empty() { &track.title } else { &track.raw_title }));
    let mut q = unique(q);
    q.truncate(3);
    q
}

fn unique(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in list {
        let s = s.trim().to_owned();
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// Other names written in the title: "…『Gift』 by Masayoshi Oishi", "Song by Singer con letra",
/// "Song | Singer | Anime FULL OP", "BTS (방탄소년단) 'Dynamite' MV", "Song - Artist (X acoustic cover)"
pub fn title_aliases(raw: &str) -> Vec<Alias> {
    static BY: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bby\s+([^\[(（【|]+?)\s*(?:[\[(（【|].*)?$"));
    static SONG_BY: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?i)^([^|\[(（【]+?)\s+by\s+([^|\[(（【]+?)(?:\s+(?:con|with|w/|letra|lyrics?|en\s+hd|hd|official|oficial)\b.*)?$",
        )
    });
    static PIPES: LazyLock<Regex> = LazyLock::new(|| re(r"\s+\|\s+"));
    static KPOP: LazyLock<Regex> = LazyLock::new(|| re(r#"^([^'‘’"“”]+?)\s*['‘’"“]([^'‘’"“”]{2,})['’"”]"#));
    static PARENS: LazyLock<Regex> = LazyLock::new(|| re(r"[(（][^)）]*[)）]"));
    static COVER: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?i)[(\[]\s*([^()\[\]]+?)\s+(?:acoustic\s+|piano\s+|ac[uú]stic[oa]\s+)?cover\s*[)\]]"));
    static COVER_BY: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bcover(?:ed)?\s+(?:by|de|por)\s+([^()\[\]|]+)"));
    static BRACKETS: LazyLock<Regex> = LazyLock::new(|| re(r"[(\[][^)\]]*[)\]]"));
    static SPACED_DASH: LazyLock<Regex> = LazyLock::new(|| re(r"\s+[-–—]\s+"));
    static FEAT_TAIL: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\s+(?:ft\.?|feat\.?|x|&)\s.*$"));
    static SPOTIFY: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\s+on\s+spotify.*$"));

    let mut out = Vec::new();
    let alias = |title: &str, artist: &str, cover: bool| Alias {
        title: clean_string(title),
        artist: clean_string(artist),
        cover,
    };
    let quoted = QUOTED.captures(raw);
    if let (Some(q), Some(by)) = (&quoted, BY.captures(raw)) {
        out.push(alias(&q[1], &by[1], false));
    }
    if quoted.is_none()
        && let Some(sb) = SONG_BY.captures(raw)
        && sb[1].split_whitespace().count() <= 6
        && sb[2].trim().chars().count() >= 4
    {
        out.push(alias(&sb[1], &sb[2], false));
    }
    let segs: Vec<String> = PIPES.split(raw).map(clean_video_title).filter(|s| !s.is_empty()).collect();
    if segs.len() >= 3 {
        out.push(alias(&segs[0], &segs[1], false));
        out.push(alias(&segs[1], &segs[0], false));
    }
    if let Some(k) = KPOP.captures(raw) {
        let artist = clean_string(&PARENS.replace_all(&k[1], " "));
        if !artist.is_empty() {
            out.push(alias(&k[2], &artist, false));
        }
    }
    let cover = COVER.captures(raw).or_else(|| COVER_BY.captures(raw)).map(|c| c[1].to_owned());
    let unbracketed = BRACKETS.replace_all(raw, " ");
    let parts: Vec<&str> = SPACED_DASH.split(&unbracketed).collect();
    if parts.len() >= 2
        && let Some(singer) = cover
    {
        let song = clean_string(parts[0]);
        let original = clean_string(&SPOTIFY.replace(&FEAT_TAIL.replace(parts[1], ""), ""));
        if !song.is_empty() {
            out.push(alias(&song, &singer, true));
            if !original.is_empty() {
                out.push(alias(&song, &original, false));
            }
        }
    }
    out.retain(|a| !a.title.is_empty());
    out
}

// ---- Romanised titles against kana/hangul ones ------------------------------------------------

/// A loose reading, only to compare a romanised title with its kana/hangul one ("Sarang Surowo" ↔
/// 사랑스러워, "Papapa" ↔ パパパ). Kanji cannot be read here.
pub fn loose_reading(s: &str) -> String {
    crate::lyrics::romanize::kana_hangul_loose(s)
}

/// Consonant outline that survives loose romanisations ("sarangseureowo" / "Sarang Surowo" → "srnksr")
fn sound_key(s: &str) -> String {
    let r = strip_accents(&loose_reading(s)).to_lowercase();
    if r.chars().any(|c| !c.is_ascii() && !c.is_whitespace() && !c.is_ascii_punctuation() && c.is_alphanumeric()) {
        return String::new();
    }
    let r: String = r.chars().filter(char::is_ascii_lowercase).collect();
    let r = r.replace("ch", "c").replace("sh", "s").replace("ts", "t").replace("ng", "n");
    let r: String = r
        .chars()
        .filter(|c| !"aeiouyhw".contains(*c))
        .map(|c| match c {
            'g' => 'k',
            'd' => 't',
            'b' | 'v' | 'f' => 'p',
            'l' => 'r',
            'j' => 'c',
            'z' => 's',
            c => c,
        })
        .collect();
    let mut out = String::new();
    for c in r.chars() {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

/// The same title written in another script? `min_key`: consonants the outline needs
pub fn same_sound(a: &str, b: &str, min_key: usize) -> bool {
    let ra: String = normalize(&loose_reading(a)).split_whitespace().collect();
    let rb: String = normalize(&loose_reading(b)).split_whitespace().collect();
    if !ra.is_empty() && ra == rb {
        return true;
    }
    let (ka, kb) = (sound_key(a), sound_key(b));
    ka.len() >= min_key && ka == kb
}

pub fn has_non_latin(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7A3}'))
}

/// The title's romanised parts ("Loveable (Sarang Surowo)" → both)
fn sound_variants(track: &Track) -> Vec<String> {
    static PAREN: LazyLock<Regex> = LazyLock::new(|| re(r"[(（]([^)）]+)[)）]"));
    let raw = if track.raw_title.is_empty() { &track.title } else { &track.raw_title };
    let mut out = title_variants(raw);
    out.extend(PAREN.captures_iter(&track.raw_title).map(|m| m[1].to_owned()));
    let halves: Vec<String> = out.iter().filter_map(|v| split_compound(v)).flat_map(|(a, b)| [a, b]).collect();
    out.extend(halves);
    out
}

/// A song by the same artist, as long as the track, titled in another script: kanji cannot be
/// read here, so the artist and the length have to say it is the song
pub fn native_title(info: &Info, track: &Track) -> bool {
    has_non_latin(&info.title)
        && !has_non_latin(&track.title)
        && !track.artist.is_empty()
        && info.artist.split(", ").any(|a| normalize(a) == normalize(&track.artist))
        && track.duration > 0.0
        && (info.duration - track.duration).abs() <= 3.0
}

/// A song NetEase returned whose kana/hangul name reads like the romanised title: its real name
pub fn native_alias(name: &str, artist: &str, track: &Track) -> Option<Alias> {
    let name = clean_string(name);
    if !has_non_latin(&name) {
        return None;
    }
    sound_variants(track).iter().any(|v| same_sound(&name, v, 5)).then(|| Alias {
        title: name.clone(),
        artist: artist.to_owned(),
        cover: false,
    })
}

// ---- Anime openings and endings ---------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct AnimeHint {
    /// Names of the anime to try, in order
    pub names: Vec<String>,
    /// "OP" or "ED"
    pub kind: &'static str,
    pub seq: u32,
}

/// "OreSuki - Opening Full // sub Español", "Hamefura op; Sub español", "LiSA - Gurenge (Demon
/// Slayer: Kimetsu no Yaiba OP)": the anime, OP/ED and its number
pub fn anime_hint(raw: &str) -> Option<AnimeHint> {
    static MARK: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?i)^(.*?)\s*[-–—|:;,/]?\s*(?:\b|/)(op|opening|ed|ending)\s*\.?\s*(\d{1,2})?(?:$|[\s.;:,\-–—|/『「(\[)\]）]|full|part)",
        )
    });
    static NAME_AFTER: LazyLock<Regex> = LazyLock::new(|| re(r"^\s+[A-Z][a-z]+"));
    static NOT_A_NAME: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?i)^\s+(full|part|ver|version|sub|subs|lyrics?|letra|rom|romaji|tv|ending|opening|theme|song|movie|season)\b",
        )
    });
    static PIECES: LazyLock<Regex> = LazyLock::new(|| re(r"[|(（]"));
    static VERSION_WORDS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(full|ver\.?|version|tv size)\b"));
    static EDGES: LazyLock<Regex> = LazyLock::new(|| re(r"^[\s\-–—:;,/]+|[\s\-–—|:;,/]+$"));
    static TRAILING_MARK: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(?:op|ed)$"));
    static BRACKETED: LazyLock<Regex> = LazyLock::new(|| re(r"\[([^\]]{6,})\]"));

    let s = LENTICULAR.replace_all(raw, " ");
    let m = MARK.captures(&s)?;
    let whole = m.get(0)?;
    // the regex consumed the character after the mark: look right after the mark itself
    let mark_end = m.get(3).or(m.get(2))?.end();
    let after = &s[mark_end..];
    if NAME_AFTER.is_match(after) && !NOT_A_NAME.is_match(after) {
        return None; // "Shape of You - Ed Sheeran": a name, not an ending
    }
    let _ = whole;
    let head = QUOTED.replace_all(&m[1], "|");
    let mut anime = String::new();
    for piece in PIECES.split(&head).collect::<Vec<_>>().into_iter().rev() {
        anime = EDGES.replace_all(&VERSION_WORDS.replace_all(piece, " "), "").trim().to_owned();
        if !anime.is_empty() {
            break;
        }
    }
    let anime = TRAILING_MARK.replace(&anime, "").trim().to_owned();
    if anime.chars().count() < 3 {
        return None;
    }
    let mut names = vec![anime.clone()];
    if let Some(b) = BRACKETED.captures(raw)
        && !JUNK_GROUP.is_match(&format!("[{}]", &b[1]))
    {
        names.push(b[1].trim().to_owned());
    }
    let words: Vec<&str> = anime.split_whitespace().collect();
    if words.len() >= 2 {
        names.push(words[..words.len() - 1].join(" "));
    }
    let kind = if m[2].to_lowercase().starts_with('o') { "OP" } else { "ED" };
    Some(AnimeHint { names, kind, seq: m.get(3).and_then(|n| n.as_str().parse().ok()).unwrap_or(0) })
}

pub fn theme_mark(kind: &str, text: &str) -> bool {
    static OP: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)(\bOP\d*\b|オープニング|片头曲|主题曲|主題歌|opening)"));
    static ED: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)(\bED\d*\b|エンディング|片尾曲|ending)"));
    if kind == "OP" { OP.is_match(text) } else { ED.is_match(text) }
}

pub fn is_version_word(text: &str) -> bool {
    OTHER_VERSION.is_match(text)
}

/// The start of an anime's name, to find it inside NetEase metadata
pub fn anime_core(name: &str) -> String {
    normalize(name).chars().filter(|c| !" 「」『』….・".contains(*c)).take(8).collect()
}

/// The anime named in the title is this one ("Neon Genesis Evangelion" ⊃ "Evangelion")
pub fn anime_name_fits(name: &str, want: &str) -> bool {
    let (n, w) = (normalize(name), normalize(want));
    !n.is_empty()
        && (n == w
            || (w.chars().count() >= 6 && n.starts_with(&w))
            || (n.chars().count() >= 6 && w.starts_with(&n))
            || (w.chars().count() >= 6 && format!(" {n} ").contains(&format!(" {w} "))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, artist: &str, duration: f64) -> Track {
        Track::new(title, artist, "", duration)
    }

    fn info(title: &str, artist: &str, duration: f64, first: Option<f64>) -> Info {
        Info {
            title: title.into(),
            artist: artist.into(),
            duration,
            first,
            synced: first.is_some(),
            ..Default::default()
        }
    }

    #[test]
    fn pipes_split_titles_and_subtitles_are_also_tried_without() {
        let v = title_variants("Robin (Chevy) | Sway to My Beat in Cosmos (Welcome to My World) Lyrics");
        assert!(v.contains(&"Sway to My Beat in Cosmos".to_owned()), "{v:?}");
        assert_eq!(clean_video_title("Carta sin letra"), "Carta sin letra");
    }

    #[test]
    fn video_titles_lose_their_junk_but_keep_real_words() {
        assert_eq!(clean_video_title("Song (Naruto OST) [Sub Español] FMV"), "Song");
        assert_eq!(clean_video_title("【MV】Gurenge"), "Gurenge");
        assert_eq!(clean_video_title("Take Cover"), "Take Cover");
        assert_eq!(clean_video_title("Undercover"), "Undercover");
        assert_eq!(clean_video_title("Carta sin letra"), "Carta sin letra");
        assert_eq!(clean_video_title("Carta - Letra"), "Carta");
    }

    #[test]
    fn quoted_titles_give_both_names() {
        let v = title_variants("Renai Circulation「恋愛サーキュレーション」");
        assert!(v.contains(&"恋愛サーキュレーション".to_owned()));
        assert!(v.contains(&"Renai Circulation".to_owned()));
    }

    #[test]
    fn accents_and_punctuation_do_not_split_titles() {
        assert_eq!(normalize("Hecha Pa' Mí"), normalize("Hecha pa mi"));
        assert_eq!(normalize("ＡＢＣ！"), "abc");
    }

    #[test]
    fn the_studio_take_wins_unless_the_live_one_plays() {
        let studio = track("Sueños", "Artist", 200.0);
        assert!(is_other_version("Sueños (En Vivo)", "", &studio));
        assert!(!is_other_version("Sueños", "", &studio));
        let live = track("Sueños (En Vivo)", "Artist", 200.0);
        assert!(!is_other_version("Sueños (En Vivo)", "", &live));
        // "Version" in a cleaned title does not hide that the player names a live take
        let live_raw = Track::new("Song (Live)", "A", "", 100.0);
        assert_eq!(live_raw.title, "Song");
        assert!(!is_other_version("Song (Live)", "", &live_raw));
    }

    #[test]
    fn consensus_picks_the_timing_most_sources_share() {
        let t = track("Song", "Artist", 180.0);
        let infos = vec![
            info("Song", "Artist", 180.0, Some(15.0)),
            info("Song", "Artist", 180.0, Some(10.0)),
            info("Song", "Artist", 180.5, Some(10.2)),
            info("Song", "Artist", 181.0, Some(9.9)),
        ];
        assert_ne!(rank(&infos, &t, &[])[0].0, 0);
    }

    #[test]
    fn a_wrong_artist_is_rejected() {
        let t = track("Hecha Pa' Mí", "Grupo Extra", 200.0);
        let wrong = info("Hecha Pa Mi", "Boza", 231.0, Some(10.0));
        let right = info("Hecha pa' mi", "Grupo Extra", 200.0, Some(10.0));
        let ranked = rank(&[wrong, right], &t, &[]);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].0, 1);
    }

    #[test]
    fn a_plain_title_by_another_artist_is_not_the_song() {
        let t = track("Sueños", "Miel San Marcos", 300.0);
        let other = info("Sueños", "Ivan Dancourt", 299.0, Some(8.0));
        assert!(score_candidate(&other, &t, &[]) < MIN_ACCEPT_SCORE);
    }

    #[test]
    fn covers_match_on_title_and_length() {
        let t = track("Gurenge 歌ってみた", "SomeChannel", 240.0);
        let ok = info("Gurenge", "LiSA", 241.0, Some(5.0));
        assert!(score_candidate(&ok, &t, &[]) >= MIN_ACCEPT_SCORE);
    }

    #[test]
    fn untimed_lyrics_are_a_fallback_for_the_right_song() {
        let t = track("Renuévame", "Marcos Witt", 300.0);
        let mut p = info("Renuévame", "Marcos Witt", 280.0, None);
        p.has_plain = true;
        let mut other = info("Otra", "Marcos Witt", 300.0, None);
        other.has_plain = true;
        assert_eq!(pick_plain(&[other, p], &t, &[]), Some(1));
    }

    #[test]
    fn aliases_come_from_the_title() {
        let a = title_aliases("【Gift】TVアニメ『Gift』 by Masayoshi Oishi");
        assert!(a.iter().any(|a| a.title == "Gift" && a.artist == "Masayoshi Oishi"));
        let k = title_aliases("BTS (방탄소년단) 'Dynamite' Official MV");
        assert!(k.iter().any(|a| a.title == "Dynamite" && a.artist == "BTS"));
        let c = title_aliases("Perfect - Ed Sheeran (Boyce Avenue acoustic cover)");
        assert!(c.iter().any(|a| a.cover && a.artist == "Boyce Avenue"));
        assert!(c.iter().any(|a| !a.cover && a.artist == "Ed Sheeran"));
    }

    #[test]
    fn romanised_titles_meet_their_native_spelling() {
        assert!(same_sound("사랑스러워", "Sarang Surowo", 5));
        assert!(same_sound("パパパ", "Papapa", 3));
        assert!(!same_sound("東京", "Tokyo", 3));
    }

    #[test]
    fn anime_openings_are_recognised_but_not_names() {
        let h = anime_hint("LiSA - Gurenge (Demon Slayer: Kimetsu no Yaiba OP)").unwrap();
        assert_eq!(h.kind, "OP");
        assert_eq!(h.names[0], "Demon Slayer: Kimetsu no Yaiba");
        let h = anime_hint("OreSuki - Opening Full // sub Español").unwrap();
        assert_eq!(h.names[0], "OreSuki");
        assert!(anime_hint("Shape of You - Ed Sheeran").is_none());
        assert_eq!(anime_hint("Hamefura ED 2 full").unwrap().seq, 2);
    }

    #[test]
    fn a_kanji_title_counts_when_artist_and_length_fit() {
        let t = track("Kaikai Kitan", "Eve", 221.0);
        let mut i = info("廻廻奇譚", "Eve", 221.5, Some(18.0));
        i.native = native_title(&i, &t);
        assert!(i.native);
        assert!(score_candidate(&i, &t, &[]) >= MIN_ACCEPT_SCORE);
        let mut far = info("廻廻奇譚", "Eve", 240.0, Some(18.0));
        far.native = native_title(&far, &t);
        assert!(!far.native);
    }

    #[test]
    fn credit_lines_are_not_sung() {
        assert!(is_credit_line("作词 : 某人"));
        assert!(is_credit_line("Composer: Someone"));
        assert!(!is_credit_line("Yeah, it's a composer song"));
    }
}
