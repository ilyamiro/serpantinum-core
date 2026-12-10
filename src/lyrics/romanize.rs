//! How lines in another script read, shown under them: Hepburn for kana, Revised Romanization
//! for Korean (with the sound changes inside a word), pinyin for Chinese, tables for Cyrillic and
//! Greek. Kanji need a dictionary, so Japanese lines with kanji only get the reading the source
//! sent (NetEase's romaji), when it sent one.

use std::collections::HashMap;
use std::sync::LazyLock;

use super::parse::Line;

fn is_kana(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}')
}

fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}')
}

fn is_hangul(c: char) -> bool {
    matches!(c, '\u{AC00}'..='\u{D7A3}')
}

fn is_cyrillic_greek(c: char) -> bool {
    matches!(c, '\u{0370}'..='\u{03FF}' | '\u{0400}'..='\u{04FF}')
}

// ---- Korean -----------------------------------------------------------------------------------

const KO_INI: [&str; 19] =
    ["g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t", "p", "h"];
const KO_VOW: [&str; 21] = [
    "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo", "we", "wi", "yu", "eu",
    "ui", "i",
];
const KO_FIN: [&str; 28] = [
    "", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "l", "l", "l", "p", "l", "m", "p", "p", "t", "t", "ng", "t",
    "t", "k", "t", "p", "t",
];

/// The final consonant carried to the next syllable when that starts with a vowel (ㅇ)
fn ko_liaison(fin: usize) -> Option<&'static str> {
    Some(match fin {
        1 => "g",
        2 => "kk",
        4 => "n",
        7 => "d",
        8 => "r",
        16 => "m",
        17 => "b",
        19 => "s",
        20 => "ss",
        22 => "j",
        23 => "ch",
        24 => "k",
        25 => "t",
        26 => "p",
        27 => "",
        _ => return None,
    })
}

fn ko_parts(c: char) -> Option<(usize, usize, usize)> {
    let x = (c as u32).checked_sub(0xAC00)? as usize;
    (x < 11172).then_some((x / 588, (x % 588) / 28, x % 28))
}

/// Revised Romanization, reading as pronounced inside a word (사랑해요 = saranghaeyo,
/// 합니다 = hamnida, 설날 = seollal)
pub fn korean(line: &str) -> String {
    let mut out = String::new();
    for (i, word) in line.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let syl: Vec<Result<(usize, usize, usize), char>> = word.chars().map(|c| ko_parts(c).ok_or(c)).collect();
        for (k, s) in syl.iter().enumerate() {
            let (ini, vow, fin) = match s {
                Ok(p) => *p,
                Err(c) => {
                    out.push(*c);
                    continue;
                }
            };
            let prev = k.checked_sub(1).and_then(|p| syl[p].ok());
            let next = syl.get(k + 1).and_then(|n| n.ok());
            let start = match prev {
                Some((_, _, pf)) if ini == 11 && ko_liaison(pf).is_some() => "",
                Some((_, _, 8)) if ini == 5 || ini == 2 => "l",
                Some((_, _, 4)) if ini == 5 => "l",
                _ => KO_INI[ini],
            };
            let end = match next {
                Some((11, _, _)) if fin != 0 && ko_liaison(fin).is_some() => ko_liaison(fin).unwrap_or(""),
                Some((ni, _, _)) if (ni == 2 || ni == 6) && matches!(KO_FIN[fin], "k" | "p" | "t") => {
                    match KO_FIN[fin] {
                        "k" => "ng",
                        "p" => "m",
                        _ => "n",
                    }
                }
                Some((5, _, _)) if fin == 4 => "l",
                _ => KO_FIN[fin],
            };
            out.push_str(start);
            out.push_str(KO_VOW[vow]);
            out.push_str(end);
        }
    }
    out
}

// ---- Japanese kana ----------------------------------------------------------------------------

static KANA: LazyLock<HashMap<char, &'static str>> = LazyLock::new(|| {
    let rows: [(&str, &[&str]); 17] = [
        ("あいうえお", &["a", "i", "u", "e", "o"]),
        ("かきくけこ", &["ka", "ki", "ku", "ke", "ko"]),
        ("がぎぐげご", &["ga", "gi", "gu", "ge", "go"]),
        ("さしすせそ", &["sa", "shi", "su", "se", "so"]),
        ("ざじずぜぞ", &["za", "ji", "zu", "ze", "zo"]),
        ("たちつてと", &["ta", "chi", "tsu", "te", "to"]),
        ("だぢづでど", &["da", "ji", "zu", "de", "do"]),
        ("なにぬねの", &["na", "ni", "nu", "ne", "no"]),
        ("はひふへほ", &["ha", "hi", "fu", "he", "ho"]),
        ("ばびぶべぼ", &["ba", "bi", "bu", "be", "bo"]),
        ("ぱぴぷぺぽ", &["pa", "pi", "pu", "pe", "po"]),
        ("まみむめも", &["ma", "mi", "mu", "me", "mo"]),
        ("やゆよ", &["ya", "yu", "yo"]),
        ("らりるれろ", &["ra", "ri", "ru", "re", "ro"]),
        ("わゐゑを", &["wa", "i", "e", "wo"]),
        ("ぁぃぅぇぉ", &["a", "i", "u", "e", "o"]),
        ("ゔん", &["vu", "n"]),
    ];
    let mut m = HashMap::new();
    for (row, sounds) in rows {
        for (c, s) in row.chars().zip(sounds.iter()) {
            m.insert(c, *s);
        }
    }
    m
});

fn small_y(c: char) -> Option<&'static str> {
    match c {
        'ゃ' => Some("a"),
        'ゅ' => Some("u"),
        'ょ' => Some("o"),
        _ => None,
    }
}

fn to_hiragana(c: char) -> char {
    if ('\u{30A1}'..='\u{30F6}').contains(&c) { char::from_u32(c as u32 - 0x60).unwrap_or(c) } else { c }
}

/// Hepburn for hiragana and katakana: きゃ = kya, っ doubles, ー lengthens
pub fn kana(text: &str) -> String {
    let t: Vec<char> = text.chars().map(to_hiragana).collect();
    let mut out = String::new();
    let mut i = 0;
    while i < t.len() {
        let c = t[i];
        let next = t.get(i + 1).copied();
        if let (Some(base), Some(y)) = (KANA.get(&c), next.and_then(small_y)) {
            let stem = &base[..base.len() - 1];
            if matches!(stem, "sh" | "ch" | "j") {
                out.push_str(stem);
            } else {
                out.push_str(stem);
                out.push('y');
            }
            out.push_str(y);
            i += 2;
            continue;
        }
        if c == 'っ'
            && let Some(r) = next.and_then(|n| KANA.get(&n))
        {
            out.push(if r.starts_with("ch") { 't' } else { r.chars().next().unwrap_or('t') });
        } else if c == 'ー' {
            if let Some(last) = out.chars().last() {
                out.push(last);
            }
        } else if let Some(r) = KANA.get(&c) {
            out.push_str(r);
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

/// Kana and hangul read loosely, the rest left as it is: only for comparing names
pub fn kana_hangul_loose(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if let Some((l, v, t)) = ko_parts(c) {
            out.push_str(KO_INI[l]);
            out.push_str(KO_VOW[v]);
            out.push_str(KO_FIN[t]);
        } else {
            out.push(c);
        }
    }
    kana(&out)
}

// ---- Cyrillic and Greek -----------------------------------------------------------------------

static TABLE: LazyLock<HashMap<char, &'static str>> = LazyLock::new(|| {
    let cyr = [
        "a", "b", "v", "g", "d", "e", "yo", "zh", "z", "i", "y", "k", "l", "m", "n", "o", "p", "r", "s", "t", "u", "f",
        "kh", "ts", "ch", "sh", "shch", "", "y", "", "e", "yu", "ya", "i", "yi", "ye", "g", "w",
    ];
    let grk = [
        "a", "v", "g", "d", "e", "z", "i", "th", "i", "k", "l", "m", "n", "x", "o", "p", "r", "s", "s", "t", "y", "f",
        "ch", "ps", "o", "á", "é", "í", "í", "ó", "ý", "ó", "i", "y", "í", "ý",
    ];
    let mut m = HashMap::new();
    m.extend("абвгдеёжзийклмнопрстуфхцчшщъыьэюяіїєґў".chars().zip(cyr));
    m.extend("αβγδεζηθικλμνξοπρσςτυφχψωάέήίόύώϊϋΐΰ".chars().zip(grk));
    m
});

/// Cyrillic and Greek by table, keeping the case of each letter
pub fn table(line: &str) -> String {
    let line = line.replace("ου", "ou").replace("ού", "oú").replace("ΟΥ", "OU").replace("Ου", "Ou");
    let mut out = String::new();
    for c in line.chars() {
        let low = c.to_lowercase().next().unwrap_or(c);
        match TABLE.get(&low) {
            Some(r) if c != low && !r.is_empty() => {
                let mut cs = r.chars();
                if let Some(f) = cs.next() {
                    out.extend(f.to_uppercase());
                    out.push_str(cs.as_str());
                }
            }
            Some(r) => out.push_str(r),
            None => out.push(c),
        }
    }
    out
}

// ---- Chinese ----------------------------------------------------------------------------------

/// Pinyin with tone marks, one syllable per character
pub fn chinese(line: &str) -> String {
    use pinyin::ToPinyin;
    let mut words: Vec<String> = Vec::new();
    let mut other = String::new();
    for c in line.chars() {
        match c.to_pinyin() {
            Some(p) => {
                if !other.trim().is_empty() {
                    words.push(other.trim().to_owned());
                }
                other.clear();
                words.push(p.with_tone().to_owned());
            }
            None => other.push(c),
        }
    }
    if !other.trim().is_empty() {
        words.push(other.trim().to_owned());
    }
    words.join(" ")
}

/// A line's text for matching it across sources: no spaces or punctuation, either width
pub fn text_key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .map(
            |c| if ('\u{FF10}'..='\u{FF5A}').contains(&c) { char::from_u32(c as u32 - 0xFEE0).unwrap_or(c) } else { c },
        )
        .flat_map(char::to_lowercase)
        .collect()
}

/// NetEase sends romaji one syllable per token ("kyo u ka ra"). Splitting it into words would
/// need a dictionary, so it stays syllable by syllable, as karaoke shows it, with long vowels and
/// a lone ん joined to their syllable: "kyou ka ra"
fn tidy(rom: &str) -> String {
    let mut sylls: Vec<String> = Vec::new();
    for t in rom.split_whitespace() {
        let joins = sylls.last().is_some_and(|prev: &String| {
            let last = prev.chars().last().unwrap_or(' ');
            prev.chars().all(|c| c.is_ascii_alphabetic())
                && ((t == "u" && (last == 'o' || last == 'u')) || (t == "i" && last == 'e') || t == "n")
        });
        match sylls.last_mut() {
            Some(prev) if joins => prev.push_str(t),
            _ => sylls.push(t.to_owned()),
        }
    }
    sylls.join(" ")
}

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    /// A letter the reading must have here (from kana or Latin text)
    Letter(char),
    /// A letter the reading may write or not: を is "o" or "wo", へ "e" or "he"
    Maybe(char),
    /// A っ that ends a word: the consonant the next word starts with
    Double,
    /// One kanji: the letters of a syllable or a few. `okurigana`: kana of the same word follow,
    /// so it may read as the start of a reading (泣く: 泣 = "na")
    Kanji { c: char, okurigana: bool },
}

const PARTICLES: &[&str] = &[
    "は", "が", "を", "に", "で", "と", "も", "の", "へ", "や", "か", "よ", "ね", "な", "ぞ", "さ", "わ", "だ", "から",
    "まで", "より", "だけ",
];

/// Words common in songs that the segmenter cuts ("あり|が|とう")
const WHOLE: &[&str] = &[
    "ありがとう",
    "さよなら",
    "さようなら",
    "ごめんなさい",
    "ごめんね",
    "おはよう",
    "おやすみ",
    "おかえり",
    "ただいま",
    "いつまでも",
    "どこまでも",
    "いつか",
    "きっと",
    "ずっと",
    "もっと",
    "やっぱり",
    "ちょっと",
    "だから",
    "けれど",
    "だけど",
];

/// The line's words, with the common ones kept whole
fn line_words(text: &str) -> Vec<String> {
    let words = crate::lyrics::segment::words(text);
    let chars: Vec<char> = text.chars().collect();
    // where each word starts, in characters
    let mut starts = Vec::with_capacity(words.len());
    let mut pos = 0;
    for w in &words {
        starts.push(pos);
        pos += w.chars().count();
    }
    let mut whole = vec![usize::MAX; chars.len()];
    for (id, word) in WHOLE.iter().enumerate() {
        let wc: Vec<char> = word.chars().collect();
        for at in 0..chars.len().saturating_sub(wc.len() - 1) {
            if chars[at..at + wc.len()] == wc[..] && whole[at..at + wc.len()].iter().all(|x| *x == usize::MAX) {
                whole[at..at + wc.len()].iter_mut().for_each(|x| *x = id * 10_000 + at);
            }
        }
    }
    let mut out: Vec<String> = Vec::new();
    for (k, w) in words.iter().enumerate() {
        let here = whole[starts[k]];
        let joined = k > 0 && here != usize::MAX && whole[starts[k] - 1] == here;
        match out.last_mut() {
            Some(last) if joined => last.push_str(w),
            _ => out.push(w.clone()),
        }
    }
    out
}

/// The units of one word
fn word_units(word: &str) -> Vec<Unit> {
    match word {
        "は" => return vec![Unit::Maybe('h'), Unit::Maybe('w'), Unit::Letter('a')],
        "へ" => return vec![Unit::Maybe('h'), Unit::Letter('e')],
        "を" => return vec![Unit::Maybe('w'), Unit::Letter('o')],
        _ => {}
    }
    let mut out = Vec::new();
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut Vec<Unit>| {
        if !run.is_empty() {
            out.extend(kana(run).chars().map(|c| if c == 'っ' { Unit::Double } else { Unit::Letter(c) }));
            run.clear();
        }
    };
    for c in word.chars() {
        if is_kana(c) || c == 'ー' {
            run.push(c);
            continue;
        }
        flush(&mut run, &mut out);
        if is_han(c) || c == '々' {
            out.push(Unit::Kanji { c, okurigana: false });
        } else if c.is_ascii_alphanumeric() {
            out.push(Unit::Letter(c.to_ascii_lowercase()));
        }
    }
    flush(&mut run, &mut out);
    for k in 0..out.len() {
        if let Unit::Kanji { c, .. } = out[k] {
            let okurigana = matches!(out.get(k + 1), Some(Unit::Letter(_) | Unit::Double));
            out[k] = Unit::Kanji { c, okurigana };
        }
    }
    out
}

/// How the common kanji read (Unihan), in romaji
static READINGS: LazyLock<HashMap<char, Vec<String>>> = LazyLock::new(|| {
    let mut m = HashMap::new();
    for line in include_str!("kanji_readings.txt").lines().filter(|l| !l.starts_with('#')) {
        let mut chars = line.chars();
        let Some(c) = chars.next() else { continue };
        m.insert(c, chars.as_str().split_whitespace().map(kana).collect());
    }
    m
});

/// The letters a kanji took are one of its readings: voiced at the start of a compound's second
/// part (rendaku: ka → ga), cut short before a doubled consonant (gaku → gak-), or the start of a
/// reading when okurigana follow. None for a kanji the table does not have.
fn reads_as(c: char, took: &str, okurigana: bool) -> Option<bool> {
    const VOICED: [(&str, &str); 10] = [
        ("k", "g"),
        ("sh", "j"),
        ("s", "z"),
        ("ch", "j"),
        ("ts", "z"),
        ("t", "d"),
        ("h", "b"),
        ("h", "p"),
        ("f", "b"),
        ("f", "p"),
    ];
    let readings = READINGS.get(&c)?;
    let took: String = took.chars().filter(char::is_ascii_alphabetic).map(|c| c.to_ascii_lowercase()).collect();
    if took.is_empty() {
        return Some(false);
    }
    Some(readings.iter().any(|r| {
        let mut forms = vec![r.clone()];
        forms.extend(VOICED.iter().filter_map(|(a, b)| r.strip_prefix(a).map(|rest| format!("{b}{rest}"))));
        forms.iter().any(|f| {
            *f == took
                || (okurigana && f.starts_with(&took))
                || ["tsu", "ku", "ki", "chi"].iter().any(|end| {
                    f.strip_suffix(end).is_some_and(|stem| {
                        took.strip_prefix(stem).is_some_and(|rest| rest.len() == 1 && !"aeiou".contains(rest))
                    })
                })
        })
    }))
}

/// Endings that belong to the word before them in romaji: "kikinareta", "nagasu", "itte"
fn joins_previous(word: &str, prev: &str) -> bool {
    if prev.is_empty() || PARTICLES.contains(&prev) {
        return false;
    }
    let ending = matches!(
        word,
        "た" | "て"
            | "ない"
            | "なく"
            | "ます"
            | "まし"
            | "ませ"
            | "たい"
            | "たく"
            | "れ"
            | "られ"
            | "せ"
            | "させ"
            | "ちゃ"
            | "っ"
            | "ん"
            | "う"
            | "よう"
            | "ず"
            | "ぬ"
            | "ば"
            | "的"
    );
    // a lone kana after a kanji is its okurigana (流|す)
    let okurigana = word.chars().count() == 1
        && word.chars().all(is_kana)
        && !PARTICLES.contains(&word)
        && prev.chars().last().is_some_and(is_han);
    ending || okurigana
}

/// NetEase's syllable romaji ("so re mo ta da yo ku a ru") cut into the line's words ("sore mo
/// tada yoku aru"): the kana of each word must meet their romaji, each kanji takes the syllables
/// between (one or two, rarely more, and not starting with a lone "i" or "u", which lengthen the
/// syllable before). None when the two do not line up, so the syllables are kept.
fn words_from_syllables(text: &str, rom: &str) -> Option<String> {
    aligned(text, rom, false)
}

/// `strict`: for a neighbour's reading, which must fit almost exactly. Backing vocals in
/// brackets ("(その通りです)") are often left out of the reading: the line is also tried without
/// them, and the closer fit wins.
fn aligned(text: &str, rom: &str, strict: bool) -> Option<String> {
    static BRACKETS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\s*[(（][^)）]*[)）]\s*").expect("valid regex"));
    let full = align_scored(text, rom, strict);
    let bare = BRACKETS.replace_all(text, " ");
    let bare = bare.trim();
    if bare == text.trim() || bare.is_empty() {
        return full.map(|x| x.0);
    }
    match (full, align_scored(bare, rom, strict)) {
        (Some(a), Some(b)) => Some(if b.1 < a.1 { b.0 } else { a.0 }),
        (a, b) => a.or(b).map(|x| x.0),
    }
}

/// The reading cut into words, with what the fit cost
fn align_scored(text: &str, rom: &str, strict: bool) -> Option<(String, u32)> {
    let words = line_words(text);
    let mut units: Vec<Unit> = Vec::new();
    let mut ends: Vec<usize> = Vec::new();
    for w in &words {
        units.extend(word_units(w));
        ends.push(units.len());
    }
    // the letters, where each syllable starts, and which syllables are a lone i/u
    let mut r: Vec<char> = Vec::new();
    let mut starts: Vec<bool> = Vec::new();
    let mut lone: Vec<bool> = Vec::new();
    for syl in rom.split_whitespace() {
        for (k, c) in syl.chars().enumerate() {
            r.push(c);
            starts.push(k == 0);
            lone.push(k == 0 && matches!(syl, "i" | "u"));
        }
    }
    starts.push(true);
    lone.push(false);
    let letters = units.iter().filter(|u| matches!(u, Unit::Letter(_))).count() as u32;
    let kanji = units.iter().filter(|u| matches!(u, Unit::Kanji { .. })).count() as u32;
    if units.is_empty() || r.is_empty() || letters + kanji == 0 {
        return None;
    }
    let (n, m) = (units.len(), r.len());
    // a wrong letter costs 4; a kanji's odd reading 1 or 2
    const WRONG: u32 = 4;
    const FAR: u32 = u32::MAX / 2;
    let mut cost = vec![vec![FAR; m + 1]; n + 1];
    let mut from = vec![vec![(0usize, 0usize); m + 1]; n + 1];
    cost[0][0] = 0;
    for i in 0..=n {
        for j in 0..=m {
            let c = cost[i][j];
            if c >= FAR {
                continue;
            }
            if c > 4 * WRONG * (n as u32 + 1) {
                continue;
            }
            let mut relax = |ni: usize, nj: usize, add: u32| {
                if ni <= n && nj <= m && c + add < cost[ni][nj] {
                    cost[ni][nj] = c + add;
                    from[ni][nj] = (i, j);
                }
            };
            // a letter of the reading no unit accounts for (an apostrophe is free)
            if j < m {
                relax(i, j + 1, if r[j].is_alphanumeric() { WRONG } else { 0 });
            }
            if i == n {
                continue;
            }
            match units[i] {
                Unit::Letter(want) => {
                    if j < m {
                        relax(i + 1, j + 1, if r[j].to_ascii_lowercase() == want { 0 } else { WRONG });
                    }
                    relax(i + 1, j, WRONG);
                }
                Unit::Maybe(want) => {
                    if j < m && r[j].to_ascii_lowercase() == want {
                        relax(i + 1, j + 1, 0);
                    }
                    relax(i + 1, j, 0);
                }
                Unit::Double => {
                    if j < m && r[j].is_ascii_alphabetic() && !"aeiou".contains(r[j].to_ascii_lowercase()) {
                        relax(i + 1, j + 1, 0);
                    }
                    relax(i + 1, j, WRONG);
                }
                Unit::Kanji { c: kc, okurigana } => {
                    let mut syllables = 0;
                    for k in 1..=10.min(m - j) {
                        if starts[j + k - 1] {
                            syllables += 1;
                        }
                        let end = j + k;
                        let mut add: u32 = match syllables {
                            0..=2 => 0,
                            3 => 1,
                            s => 2 * (s - 3),
                        };
                        if !starts[end] {
                            add += 2; // ends inside a syllable
                        }
                        if lone[end] {
                            add += 1; // the next syllable is the long vowel of this one
                        }
                        if !starts[j] {
                            add += 2; // starts inside a syllable
                        }
                        // no kanji reads as punctuation
                        add += WRONG * r[j..end].iter().filter(|c| !c.is_alphanumeric()).count() as u32;
                        // none of the readings this kanji has
                        if reads_as(kc, &r[j..end].iter().collect::<String>(), okurigana) == Some(false) {
                            add += 2;
                        }
                        relax(i + 1, end, add);
                    }
                    relax(i + 1, j, 2 * WRONG);
                }
            }
        }
    }
    let budget = if strict { WRONG * (letters / 10) + 2 * kanji } else { WRONG * (1 + letters / 5) + 4 * kanji };
    if cost[n][m] > budget {
        return None;
    }
    // what each unit reads as: kana in our own Hepburn (a source's typo, "gi yu" for ぎゅ, goes),
    // a kanji as the letters it took; punctuation in the reading stays where it was
    let mut said = vec![String::new(); n + 1];
    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        let (pi, pj) = from[i][j];
        if pi == i {
            if !r[pj].is_alphanumeric() {
                said[i].insert(0, r[pj]);
            }
        } else {
            let took: String = r[pj..j].iter().collect();
            let piece = match units[pi] {
                Unit::Letter(want) => match took.chars().next() {
                    Some(c) if c.to_ascii_lowercase() == want => c.to_string(),
                    _ => want.to_string(),
                },
                Unit::Maybe(_) | Unit::Double | Unit::Kanji { .. } => took,
            };
            said[pi].insert_str(0, &piece);
        }
        (i, j) = (pi, pj);
    }
    let mut out: Vec<String> = Vec::new();
    let mut prev = "";
    let mut first = 0;
    for (k, w) in words.iter().enumerate() {
        let mut piece: String = said[first..ends[k]].concat();
        if k + 1 == words.len() {
            piece.push_str(&said[n]);
        }
        first = ends[k];
        let w = w.trim();
        if piece.is_empty() {
            continue;
        }
        if w == "は" && piece.eq_ignore_ascii_case("ha") {
            piece = "wa".to_owned(); // the particle, as it is said
        }
        let kanji_only = |x: &str| !x.is_empty() && x.chars().all(|c| is_han(c) || c == '々');
        // 二|人: kanji the segmenter cut apart read as one word
        let compound = kanji_only(w) && kanji_only(prev) && w.chars().count() == 1 && prev.chars().count() == 1;
        match out.last_mut() {
            Some(last) if compound || joins_previous(w, prev) => last.push_str(&piece),
            _ => out.push(piece),
        }
        prev = w;
    }
    Some((tidy_spaces(&out.join(" ")), cost[n][m]))
}

/// No space before closing punctuation or after opening one: "tada、 yasashisa", "「suki da yo」"
fn tidy_spaces(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "、。，,.!?！？」』)）…・".contains(c) && out.ends_with(' ') {
            out.pop();
        }
        if c == ' ' && (out.ends_with(['「', '『', '(', '（', '・']) || out.is_empty()) {
            continue;
        }
        out.push(c);
        if "、，,".contains(c) {
            out.push(' ');
        }
    }
    // "are? nanka": a space after a question or an exclamation that a word follows
    let chars: Vec<char> = out.chars().collect();
    let mut spaced = String::new();
    for (k, c) in chars.iter().enumerate() {
        spaced.push(*c);
        if "?!？！".contains(*c) && chars.get(k + 1).is_some_and(|n| n.is_alphanumeric()) {
            spaced.push(' ');
        }
    }
    let mut res = String::new();
    for w in spaced.split_whitespace() {
        // n'a split at the n: the apostrophe means nothing at the start of a word
        let w = w.trim_start_matches('\'');
        if w.is_empty() {
            continue;
        }
        if !res.is_empty() {
            res.push(' ');
        }
        res.push_str(w);
    }
    res
}

/// A kana-only line read word by word: Hepburn for the whole line (っ and ゃ reach across the
/// segmenter's cuts), with は, へ and を read as particles where they stand alone, then cut
fn kana_words(text: &str) -> String {
    let mut said = String::new();
    for w in line_words(text) {
        said.push_str(match w.as_str() {
            "は" => "わ",
            "へ" => "え",
            "を" => "お",
            other => other,
        });
    }
    let reading = kana(&said);
    words_from_syllables(text, &reading).unwrap_or(reading)
}

/// A reading about as long as the line would be read: kana by their letters, a kanji ~2.5
fn about_as_long(text: &str, rom: &str) -> bool {
    let kana_letters = kana(&text.chars().filter(|c| is_kana(*c) || *c == 'ー').collect::<String>()).len() as f64;
    let kanji = text.chars().filter(|c| is_han(*c)).count() as f64;
    let want = kana_letters + 2.5 * kanji;
    let got = rom.chars().filter(|c| c.is_ascii_alphabetic()).count() as f64;
    want > 0.0 && got >= 0.65 * want && got <= 1.5 * want
}

/// Fills in `roman` for the lines in another script. `given`: readings the source sent, by line
/// time (NetEase's romaji); Korean ones are redone, the built-in reading follows the sound changes
pub fn fill(lines: &mut [Line], given: &[(f64, String)]) {
    let mut given = given.to_vec();
    given.sort_by(|a, b| a.0.total_cmp(&b.0));
    let given = &given[..];
    let japanese = lines.iter().any(|l| l.text.chars().any(is_kana));
    for line in lines.iter_mut() {
        let text = line.text.trim();
        if text.is_empty() {
            continue;
        }
        let has = |f: fn(char) -> bool| text.chars().any(f);
        let at = given.iter().position(|(t, _)| (t - line.time).abs() < 0.05);
        let sent = at.map(|k| given[k].1.trim());
        let roman = if has(is_hangul) {
            korean(text)
        } else if japanese && (has(is_kana) || has(is_han)) {
            match sent {
                // a source's readings can be one line off: the neighbour's may be this line's
                Some(r) if !r.is_empty() => words_from_syllables(text, r)
                    .or_else(|| {
                        let k = at?;
                        [k.checked_sub(1), Some(k + 1)]
                            .into_iter()
                            .flatten()
                            .filter_map(|k| given.get(k))
                            .find_map(|(_, r)| aligned(text, r.trim(), true))
                    })
                    .unwrap_or_else(|| {
                        if !has(is_han) {
                            kana_words(text)
                        } else if about_as_long(text, r) {
                            tidy(r)
                        } else {
                            String::new() // another line's reading: none is better
                        }
                    }),
                _ if !has(is_han) => kana_words(text),
                _ => String::new(),
            }
        } else if has(is_han) {
            match sent {
                Some(r) if !r.is_empty() => tidy(r),
                _ => chinese(text),
            }
        } else if has(is_cyrillic_greek) {
            table(text)
        } else {
            String::new()
        };
        let roman = roman.trim();
        line.roman = if roman.is_empty() || roman == text { String::new() } else { roman.to_owned() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn korean_reads_as_pronounced() {
        assert_eq!(korean("사랑해요"), "saranghaeyo");
        assert_eq!(korean("합니다"), "hamnida");
        assert_eq!(korean("설날"), "seollal");
        assert_eq!(korean("한국어 노래"), "hangugeo norae");
    }

    #[test]
    fn kana_follows_hepburn() {
        assert_eq!(kana("きゃりーぱみゅぱみゅ"), "kyariipamyupamyu");
        assert_eq!(kana("まって"), "matte");
        assert_eq!(kana("シャツ"), "shatsu");
        assert_eq!(kana("ちょっと"), "chotto");
    }

    #[test]
    fn cyrillic_keeps_case() {
        assert_eq!(table("Привет мир"), "Privet mir");
        assert_eq!(table("Ελλάδα"), "Elláda");
    }

    #[test]
    fn syllable_romaji_keeps_syllables_with_long_vowels_joined() {
        assert_eq!(tidy("fu byo u do u na ji n se i"), "fu byou dou na jin sei");
        assert_eq!(tidy("kimi  no na wa"), "kimi no na wa");
    }

    #[test]
    fn chinese_gets_pinyin() {
        assert_eq!(chinese("你好"), "nǐ hǎo");
    }

    #[test]
    fn lines_with_kanji_use_the_reading_the_source_sent() {
        let mut lines = vec![
            Line { time: 1.0, text: "君の名は".into(), words: vec![], roman: String::new() },
            Line { time: 2.0, text: "ありがとう".into(), words: vec![], roman: String::new() },
            Line { time: 3.0, text: "Hello".into(), words: vec![], roman: String::new() },
            Line { time: 4.0, text: "夢".into(), words: vec![], roman: String::new() },
        ];
        fill(&mut lines, &[(1.0, "kimi no na wa".into())]);
        assert_eq!(lines[0].roman, "kimi no na wa");
        assert_eq!(lines[1].roman, "arigatou");
        assert_eq!(lines[2].roman, "");
        assert_eq!(lines[3].roman, "");
    }
}

#[cfg(test)]
mod word_tests {
    use super::*;

    #[test]
    fn syllables_become_words() {
        let cases = [
            (
                "ライバルは星の数 泣いちゃいそう",
                "ra i ba ru wa ho shi no ka zu na i cha i sou",
                "raibaru wa hoshi no kazu naichai sou",
            ),
            ("これも大衆的恋愛でしょ", "ko re mo ta i shuu te ki re n'a i de sho", "kore mo taishuuteki ren'ai desho"),
            (
                "どうしよう やだ 運命の人 (その通りです)",
                "dou shi you ya da un mei no hi to",
                "doushiyou yada unmei no hito",
            ),
            (
                "それもただよくある聴き慣れたストーリーだ",
                "so re mo ta da yo ku a ru ki ki na re ta su too rii da",
                "sore mo tada yoku aru kikinareta sutoorii da",
            ),
            (
                "過ごした日々の痕一つも残さずに",
                "su go shi ta hi bi no a to hi to tsu mo no ko sa zu ni",
                "sugoshita hibi no ato hitotsu mo nokosazu ni",
            ),
            ("目を閉じたまま考えてた", "me wo to ji ta ma ma kan ga e te ta", "me wo toji tamama kangaeteta"),
            ("悪いのは誰だ", "wa ru i no wa da re da", "warui no wa dare da"),
            ("ただ、優しさの日々を", "ta da、ya sa shi sa no hi bi wo", "tada、 yasashisa no hibi wo"),
            ("「おかえり」", "「o ka e ri」", "「okaeri」"),
        ];
        assert_eq!(kana_words("いやだってしょうがないでしょう"), "iya datte shou ga nai deshou");
        assert_eq!(kana_words("ぎゅっと"), "gyutto");
        for (text, rom, want) in cases {
            assert_eq!(words_from_syllables(text, rom).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn a_reading_of_another_line_is_dropped() {
        let mut lines = vec![
            Line { time: 1.0, text: "でも そんなんじゃ だめ".into(), words: vec![], roman: String::new() },
            Line {
                time: 2.0, text: "心は進化するよ もっと もっと".into(), words: vec![], roman: String::new()
            },
        ];
        fill(&mut lines, &[(1.0, "see no tsu".into()), (2.0, "mou son nan ja ho ra".into())]);
        assert_eq!(lines[0].roman, "demo sonnanja dame");
        assert_eq!(lines[1].roman, "");
    }

    #[test]
    fn a_reading_of_another_line_is_not_cut() {
        assert_eq!(words_from_syllables("ちょっと 照れ臭いけれど", "ho ka ni na ni ni mo ho sshi ku na in da"), None);
    }
}
