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
        .map(|c| if ('\u{FF10}'..='\u{FF5A}').contains(&c) { char::from_u32(c as u32 - 0xFEE0).unwrap_or(c) } else { c })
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

/// Fills in `roman` for the lines in another script. `given`: readings the source sent, by line
/// time (NetEase's romaji); Korean ones are redone, the built-in reading follows the sound changes
pub fn fill(lines: &mut [Line], given: &[(f64, String)]) {
    let japanese = lines.iter().any(|l| l.text.chars().any(is_kana));
    for line in lines.iter_mut() {
        let text = line.text.trim();
        if text.is_empty() {
            continue;
        }
        let has = |f: fn(char) -> bool| text.chars().any(f);
        let sent = given.iter().find(|(t, _)| (t - line.time).abs() < 0.05).map(|(_, r)| r.trim());
        let roman = if has(is_hangul) {
            korean(text)
        } else if japanese && (has(is_kana) || has(is_han)) {
            match sent {
                Some(r) if !r.is_empty() => tidy(r),
                _ if !has(is_han) => kana(text),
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
