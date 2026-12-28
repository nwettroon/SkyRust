//! Lightweight Arabic/English command understanding that needs no model call:
//! search queries, "new YouTube tab", unfinished voice fragments, and explicit repetition.

use crate::input::{try_fast_command, url_encode_query, Action};
use std::time::Duration;

/// How long an unfinished voice command waits for the rest of the sentence.
pub const VOICE_JOIN_WINDOW: Duration = Duration::from_secs(8);

#[derive(Debug, Clone)]
pub struct Word {
    /// As spoken/typed, without surrounding punctuation.
    pub orig: String,
    /// Lower-case, Arabic letter variants unified.
    pub norm: String,
}

fn normalize_word(w: &str) -> String {
    w.to_lowercase()
        .chars()
        .filter(|c| !matches!(*c, '\u{064B}'..='\u{0652}' | '\u{0640}'))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            other => other,
        })
        .collect()
}

pub fn words(text: &str) -> Vec<Word> {
    const PUNCT: &[char] = &['.', ',', '!', '?', '"', '\'', ':', ';', '؟', '،', '؛', '…', '«', '»'];
    let mut out: Vec<Word> = Vec::new();
    for w in text.split_whitespace() {
        let orig = w.trim_matches(PUNCT).to_string();
        if orig.is_empty() {
            continue;
        }
        let norm = normalize_word(&orig);
        // "يوت يوب" / "يوت ويب" / "you tube" are one word
        if let Some(prev) = out.last_mut() {
            let joined = match (prev.norm.as_str(), norm.as_str()) {
                ("يوت" | "اليوت", "يوب" | "ويب") => Some("يوتيوب"),
                ("you", "tube") => Some("youtube"),
                _ => None,
            };
            if let Some(j) = joined {
                prev.orig = j.to_string();
                prev.norm = j.to_string();
                continue;
            }
        }
        out.push(Word { orig, norm });
    }
    out
}

fn is_youtube(w: &str) -> bool {
    matches!(
        w,
        "youtube" | "يوتيوب" | "اليوتيوب" | "باليوتيوب" | "بيوتيوب" | "لليوتيوب" | "ويوتيوب"
    )
}

fn seq_at(tokens: &[Word], at: usize, seq: &[&str]) -> bool {
    tokens.len() >= at + seq.len() && seq.iter().zip(&tokens[at..]).all(|(s, t)| *s == t.norm)
}

const SEARCH_BOX: &[&[&str]] = &[
    &["in", "the", "search", "bar"],
    &["in", "the", "search", "box"],
    &["the", "search", "bar"],
    &["the", "search", "box"],
    &["search", "bar"],
    &["search", "box"],
    &["في", "شريط", "البحث"],
    &["في", "خانه", "البحث"],
    &["في", "مربع", "البحث"],
    &["شريط", "البحث"],
    &["خانه", "البحث"],
    &["مربع", "البحث"],
];

const PLACE: &[&[&str]] = &[
    &["in", "the", "youtube", "tab"],
    &["in", "the", "youtube", "app"],
    &["on", "the", "youtube"],
    &["in", "the", "youtube"],
    &["the", "youtube", "tab"],
    &["on", "youtube"],
    &["in", "youtube"],
    &["حق", "اليوتيوب"],
    &["حق", "يوتيوب"],
    &["في", "اليوتيوب"],
    &["في", "يوتيوب"],
    &["علي", "اليوتيوب"],
    &["علي", "يوتيوب"],
    &["باليوتيوب"],
    &["بيوتيوب"],
];

const SEARCH_MARKERS: &[&[&str]] = &[
    &["search", "for"],
    &["search"],
    &["look", "up"],
    &["ابحث", "لي", "عن"],
    &["ابحث", "عن"],
    &["وابحث", "عن"],
    &["يبحث", "عن"],
    &["تبحث", "عن"],
    &["ويبحث", "عن"],
    &["وتبحث", "عن"],
    &["بحث", "عن"],
    &["دور", "لي", "علي"],
    &["دور", "علي"],
    &["ودور", "علي"],
    &["ابحث"],
];

const TYPE_MARKERS: &[&[&str]] = &[&["type"], &["write"], &["اكتب"], &["يكتب"], &["تكتب"]];

fn match_len(tokens: &[Word], at: usize, list: &[&[&str]]) -> Option<usize> {
    list.iter().find(|s| seq_at(tokens, at, s)).map(|s| s.len())
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchIntent {
    pub query: String,
    /// More work is requested after the search ("... and open the first video").
    pub followup: bool,
    pub youtube: bool,
    /// Nothing before the search needs doing except optionally opening YouTube.
    pub simple: bool,
    pub new_tab: bool,
}

/// How many words at the end only say where: "on YouTube", "in a new tab". And: on YouTube, new tab.
pub fn place_at_end(t: &[Word]) -> Option<(usize, bool, bool)> {
    let end: Vec<&str> = t.iter().rev().take(4).map(|w| w.norm.as_str()).collect();
    let at = |w: &str| matches!(w, "on" | "in" | "from" | "علي" | "في" | "من");
    let tab = |w: &str| is_tab(w) || matches!(w, "page" | "صفحه");
    let side = |w: &str| matches!(w, "left" | "right" | "اليسار" | "اليمين");
    Some(match end[..] {
        [w, n, "a" | "the", p] if tab(w) && is_new(n) && at(p) => (4, false, true),
        [w, n, p, ..] if tab(w) && is_new(n) && at(p) => (3, false, true),
        [n, w, p, ..] if tab(w) && is_new(n) && at(p) => (3, false, true),
        [w, "the", p, ..] if (is_youtube(w) || side(w)) && at(p) => (3, is_youtube(w), false),
        [w, p, ..] if (is_youtube(w) || side(w)) && at(p) => (2, is_youtube(w), false),
        ["please" | "now" | "الحين", _, ..] => (1, false, false),
        _ => return None,
    })
}

pub fn parse_search(goal: &str) -> Option<SearchIntent> {
    let all = words(goal);
    let youtube = all.iter().any(|t| is_youtube(&t.norm));
    let mut has_box = false;

    // Remove "in the search bar" anywhere, and "on YouTube" wherever it is not inside the query.
    let mut tokens: Vec<Word> = Vec::new();
    let mut i = 0;
    while i < all.len() {
        if let Some(n) = match_len(&all, i, SEARCH_BOX) {
            has_box = true;
            i += n;
            continue;
        }
        tokens.push(all[i].clone());
        i += 1;
    }
    let mut cleaned: Vec<Word> = Vec::new();
    let mut i = 0;
    let mut seen_query_word = false;
    while i < tokens.len() {
        if let Some(n) = match_len(&tokens, i, PLACE) {
            if !seen_query_word || i + n == tokens.len() {
                i += n;
                continue;
            }
        }
        if matches!(tokens[i].norm.as_str(), "for" | "عن" | "type" | "اكتب") {
            seen_query_word = true;
        }
        cleaned.push(tokens[i].clone());
        i += 1;
    }
    let mut tokens = cleaned;
    // "... type minecraft and search": the last words only say to submit it
    if has_box && (0..tokens.len()).any(|p| match_len(&tokens, p, TYPE_MARKERS).is_some()) {
        let n = tokens.len();
        if n > 3 && tokens[n - 1].norm == "search" && tokens[n - 2].norm == "and" {
            tokens.truncate(n - 2);
        } else if n > 2 && tokens[n - 1].norm == "وابحث" {
            tokens.truncate(n - 1);
        }
    }

    let find = |list: &[&[&str]]| {
        (0..tokens.len()).find_map(|p| match_len(&tokens, p, list).map(|n| (p, p + n)))
    };
    let (start, mut q0) = find(SEARCH_MARKERS).or_else(|| {
        if has_box {
            find(TYPE_MARKERS)
        } else {
            None
        }
    })?;

    let before = &tokens[..start];
    if before.iter().any(|t| {
        matches!(
            t.norm.as_str(),
            "press" | "click" | "close" | "اضغط" | "اقفل" | "سكر" | "اغلق"
        )
    }) {
        return None; // "press the search button" is not a search
    }
    // "search YouTube for X", "search google for X"
    let mut other_site = false;
    while q0 < tokens.len() {
        let w = tokens[q0].norm.as_str();
        let next_is_for = tokens.get(q0 + 1).is_some_and(|t| t.norm == "for");
        let next_site = tokens.get(q0 + 1).is_some_and(|t| is_youtube(&t.norm));
        if w == "for" || w == "عن" || (is_youtube(w) && next_is_for) || (w == "the" && next_site) {
            q0 += 1;
        } else if w == "google" && next_is_for {
            other_site = true;
            q0 += 1;
        } else if (is_youtube(w) || matches!(w, "yeah" | "uh" | "um")) && q0 + 1 < tokens.len() {
            q0 += 1; // "search youtube minecraft"
        } else {
            break;
        }
    }

    const NEXT_VERBS: &[&str] = &[
        "open", "click", "play", "watch", "press", "like", "scroll", "close", "subscribe", "go",
        "then", "select", "choose", "start", "run", "put", "turn", "افتح", "اضغط", "شغل", "ادخل", "اختار", "انزل", "حط", "تفتح",
        "يفتح", "يضغط", "تضغط",
    ];
    const NEXT_JOINED: &[&str] = &[
        "وافتحها", "وافتحه", "وشغلها", "وشغله", "وافتح", "واضغط", "وشغل", "وادخل", "واختار", "وانزل", "وحط", "ويفتح", "وتفتح", "ويشغل",
        "ويضغط",
    ];
    let mut end = tokens.len();
    let mut followup = false;
    for p in q0..tokens.len() {
        let w = tokens[p].norm.as_str();
        let next = tokens.get(p + 1).map(|t| t.norm.as_str()).unwrap_or("");
        if matches!(w, "then" | "ثم" | "بعدين" | "وبعدين" | "وبعدها")
            || NEXT_JOINED.contains(&w)
            || (matches!(w, "and" | "و") && NEXT_VERBS.contains(&next))
        {
            end = p;
            followup = true;
            break;
        }
    }
    // "Search for X on a new tab on YouTube": the place was typed into the search box
    let mut in_new_tab = false;
    while let Some((n, _, tab)) = place_at_end(&tokens[q0..end]).filter(|p| p.0 < end - q0) {
        end -= n;
        in_new_tab |= tab;
    }
    while end > q0 + 1 && matches!(tokens[end - 1].norm.as_str(), "and" | "uh" | "um") {
        end -= 1;
    }
    let query = tokens[q0..end]
        .iter()
        .filter(|t| !matches!(t.norm.as_str(), "uh" | "um"))
        .map(|t| t.orig.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if query.is_empty() || query.chars().count() > 100 {
        return None;
    }

    const FILLER: &[&str] = &[
        "open", "the", "and", "in", "on", "go", "to", "i", "want", "you", "can", "please", "now",
        "a", "tab", "app", "ok", "okay", "افتح", "و", "في", "ابغاك", "ابيك", "ابغي", "ابي",
        "الحين", "روح", "طيب", "ممكن", "لي",
    ];
    let new_tab = in_new_tab || before.iter().any(|t| is_new(&t.norm));
    let simple = !other_site
        && !tokens
            .iter()
            .any(|t| matches!(t.norm.as_str(), "google" | "قوقل" | "جوجل"))
        && before.iter().all(|t| {
            FILLER.contains(&t.norm.as_str()) || is_youtube(&t.norm) || is_new(&t.norm) || is_tab(&t.norm)
        });
    Some(SearchIntent {
        query,
        followup,
        youtube,
        simple,
        new_tab,
    })
}

/// A search that runs directly from start to end, so it must not be cut into steps.
pub fn is_plain_search(goal: &str) -> bool {
    parse_search(goal).is_some_and(|s| s.simple && !s.followup && s.youtube)
}

/// The start of a spoken text already contains an instruction.
pub fn looks_like_command(text: &str) -> bool {
    // "Opens Steam app"
    if words(text).first().is_some_and(|w| w.norm.strip_suffix('s').is_some_and(|v| v.len() > 3 && VERBS.contains(&v))) {
        return true;
    }
    let t = words(text);
    t.iter()
        .filter(|w| {
            !matches!(
                w.norm.as_str(),
                "please" | "ok" | "okay" | "now" | "can" | "you" | "i" | "want" | "to" | "hey" | "طيب" | "ابغاك"
                    | "ابيك" | "ممكن" | "الحين" | "يلا" | "بعدين"
            )
        })
        .take(1)
        .any(|w| VERBS.contains(&w.norm.as_str()) || matches!(w.norm.as_str(), "العب" | "تفتح" | "تقفل" | "تبحث" | "تكتب"))
        && t.len() >= 2
}

/// Asks to end whatever is running: "stop playing", "خلاص وقف اللعب".
pub fn stops_long_task(text: &str) -> bool {
    let t = words(text);
    (1..=6).contains(&t.len())
        && t.iter().any(|w| {
            matches!(
                w.norm.as_str(),
                "stop" | "cancel" | "enough" | "quit" | "وقف" | "توقف" | "قف" | "اوقف" | "خلاص" | "الغاء" | "يكفي" | "كافي"
            )
        })
}

/// Only a sound of thinking, picked up by the open microphone.
pub fn is_filler_speech(text: &str) -> bool {
    words(text).iter().all(|w| {
        matches!(
            w.norm.trim_end_matches('-'),
            "uh" | "um" | "uhh" | "umm" | "hmm" | "hm" | "mm" | "ah" | "eh" | "oh" | "er" | "اه" | "امم" | "ام" | "همم" | "ااه"
        )
    })
}

/// "Type hello" with no field named: goes to whatever has the keyboard focus.
pub fn text_to_type(goal: &str) -> Option<String> {
    let t = words(goal);
    if t.len() < 2 || !matches!(t[0].norm.as_str(), "type" | "write" | "اكتب") || parse_type_into(goal).is_some() {
        return None;
    }
    let body = goal.trim().split_once(char::is_whitespace)?.1.trim();
    let text = body.trim_matches(|c| matches!(c, '"' | '“' | '”' | '«' | '»'));
    (!text.is_empty()).then(|| text.to_string())
}

#[derive(Debug, Clone, PartialEq)]
pub struct SelectText {
    pub from: String,
    pub to: Option<String>,
    /// Shortcut letter used with ctrl afterwards: "c" to copy, "x" to cut.
    pub then: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LineQuery {
    /// Counted from the top of the text.
    Number(usize),
    Containing(String),
}

/// "Select the line with X", "وين السطر الثالث", "حط خط على السطر اللي فيه كذا". The flag is true
/// when the line has to be selected, not only pointed at.
pub fn parse_line(goal: &str) -> Option<(LineQuery, bool)> {
    let t = words(goal);
    let first = t.first()?.norm.as_str();
    let selects = matches!(first, "select" | "highlight" | "حدد" | "ظلل");
    let points = matches!(
        first,
        "where" | "where's" | "وين" | "فين" | "point" | "show" | "underline" | "draw" | "put" | "mark" | "اشر" | "حط" | "ارسم" | "سوي"
    );
    if !selects && !points {
        return None;
    }
    let ordinal = |w: &str| {
        Some(match w {
            "first" | "الاول" => 1,
            "second" | "الثاني" => 2,
            "third" | "الثالث" => 3,
            "fourth" | "الرابع" => 4,
            "fifth" | "الخامس" => 5,
            "sixth" | "السادس" => 6,
            "seventh" | "السابع" => 7,
            "eighth" | "الثامن" => 8,
            "ninth" | "التاسع" => 9,
            "tenth" | "العاشر" => 10,
            _ => w.parse::<usize>().ok().filter(|n| (1..5000).contains(n))?,
        })
    };
    let drawn = t.iter().any(|w| matches!(w.norm.as_str(), "خط" | "بخط" | "underline"));
    for i in (1..t.len()).filter(|i| matches!(t[*i].norm.as_str(), "line" | "سطر" | "السطر")) {
        if let Some(n) = ordinal(&t[i - 1].norm) {
            return Some((LineQuery::Number(n), selects && !drawn));
        }
        let mut rest = &t[i + 1..];
        if rest.first().is_some_and(|w| matches!(w.norm.as_str(), "number" | "رقم")) {
            rest = &rest[1..];
        }
        if let Some(n) = rest.first().and_then(|w| ordinal(&w.norm)) {
            return Some((LineQuery::Number(n), selects && !drawn));
        }
        let lead = rest
            .iter()
            .take_while(|w| {
                matches!(
                    w.norm.as_str(),
                    "with" | "that" | "which" | "has" | "says" | "containing" | "contains" | "where" | "it" | "the" | "word"
                        | "اللي" | "الذي" | "فيه" | "مكتوب" | "يقول" | "كلمه" | "به" | "حق" | "عليه"
                )
            })
            .count();
        // "draw a line under the title": here the line is the mark
        if lead > 0 && lead < rest.len() && !matches!(rest[0].norm.as_str(), "the" | "it") {
            let what = rest[lead..].iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ");
            return Some((LineQuery::Containing(what), selects && !drawn));
        }
    }
    None
}

/// "Select from X to Y", "حدد الكلام من كذا إلى كذا", "select the word X".
pub fn parse_select_text(goal: &str) -> Option<SelectText> {
    let t = words(goal);
    let then = match t.first()?.norm.as_str() {
        "select" | "highlight" | "mark" | "حدد" | "ظلل" => None,
        "copy" | "انسخ" => Some("c"),
        "cut" | "قص" => Some("x"),
        _ => return None,
    };
    let text = |p: &[Word]| {
        let skip = p
            .iter()
            .take_while(|w| matches!(w.norm.as_str(), "the" | "word" | "words" | "كلمه" | "كلمة" | "عند"))
            .count();
        let s = p[skip.min(p.len().saturating_sub(1))..].iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ");
        (!s.is_empty()).then_some(s)
    };
    let noun = |w: &str| {
        matches!(
            w,
            "the" | "text" | "word" | "words" | "sentence" | "everything" | "all" | "علي" | "الكلام" | "كلام" | "النص"
                | "نص" | "كلمه" | "الكلمه" | "جمله" | "الجمله" | "كل" | "شي"
        )
    };
    let start = 1 + t[1..].iter().take_while(|w| noun(&w.norm)).count();
    if matches!(t.get(start)?.norm.as_str(), "from" | "من") {
        let to = (start + 2..t.len()).find(|i| {
            matches!(t[*i].norm.as_str(), "to" | "until" | "till" | "الي" | "الين" | "لين" | "حتي" | "ل")
        })?;
        return Some(SelectText { from: text(&t[start + 1..to])?, to: Some(text(&t[to + 1..])?), then });
    }
    // One word or sentence, only when it was called that: "select the red button" is a click
    let named = t[1..start].iter().any(|w| {
        matches!(w.norm.as_str(), "text" | "word" | "words" | "sentence" | "كلمه" | "الكلمه" | "جمله" | "الجمله" | "نص" | "النص")
    });
    if !named {
        return None;
    }
    Some(SelectText { from: text(&t[start..])?, to: None, then })
}
/// "Where is X", "وين كذا", "حط دائرة على كذا": what to point at, and the shape if one was named.
pub fn parse_where(goal: &str) -> Option<(String, Option<crate::mark::Shape>)> {
    use crate::mark::Shape;
    let mut t = words(goal);
    let shape_of = |w: &str| {
        Some(match w {
            "circle" | "دائره" | "دايره" | "بدائره" | "بدايره" => Shape::Circle,
            "square" | "box" | "rectangle" | "مربع" | "بمربع" | "مستطيل" => Shape::Square,
            "triangle" | "مثلث" | "بمثلث" => Shape::Triangle,
            "line" | "underline" | "خط" | "بخط" => Shape::Line,
            "arrow" | "سهم" | "بسهم" => Shape::Arrow,
            _ => return None,
        })
    };
    let polite = |w: &str| matches!(w, "please" | "ok" | "okay" | "طيب" | "ابغاك" | "ممكن" | "now" | "الحين" | "and" | "و" | "can" | "could" | "you" | "just");
    while t.first().is_some_and(|w| polite(&w.norm)) {
        t.remove(0);
    }
    let first = t.first()?.norm.clone();
    let asks = matches!(first.as_str(), "where" | "where's" | "wheres" | "وين" | "فين" | "اين" | "وينه" | "point" | "اشر" | "تاشر");
    let draws = matches!(first.as_str(), "draw" | "put" | "mark" | "ارسم" | "حط" | "سوي" | "ترسم" | "تحط" | "حدد");
    let mut shape = None;
    let named = (1..t.len()).find(|i| {
        shape_of(&t[*i].norm).is_some()
            && if asks {
                // "... with an arrow", "... بسهم": otherwise the shape is what the user looks for
                t[*i].norm.starts_with('ب')
                    || (*i > 2 && matches!(t[*i - 1].norm.as_str(), "with" | "a" | "an") && t[..*i].iter().any(|w| w.norm == "with"))
            } else {
                draws && *i <= 3
            }
    });
    if let Some(i) = named {
        shape = shape_of(&t[i].norm);
        t.remove(i);
    }
    // Without a named shape "draw" and "put" mean something else, and drawing needs a target
    let around = t.iter().position(|w| matches!(w.norm.as_str(), "around" | "on" | "over" | "under" | "at" | "علي" | "حول" | "تحت"));
    let rest = if asks {
        &t[1..]
    } else if draws && shape.is_some() {
        &t[around? + 1..]
    } else if first == "mark" && !t.iter().any(|w| matches!(w.norm.as_str(), "text" | "line" | "word" | "words" | "sentence" | "paragraph" | "all" | "as" | "it" | "that")) {
        // "Mark the legacy launcher" clicked it
        &t[1..]
    } else {
        return None;
    };
    const LEAD: &[&str] = &[
        "is", "are", "the", "a", "to", "at", "me", "my", "can", "i", "find", "with", "on", "لي", "علي", "مكان", "هو", "هي",
        "القي", "احصل", "الاقي", "الشي", "حق", "بـ",
    ];
    let start = rest.iter().position(|w| !LEAD.contains(&w.norm.as_str()))?;
    let mut what = &rest[start..];
    while what.last().is_some_and(|w| matches!(w.norm.as_str(), "with" | "a" | "an" | "please" | "ب" | "الحين" | "here" | "هنا")) {
        what = &what[..what.len() - 1];
    }
    // "where are you", "وينك"
    if what.is_empty() || what.len() > 10 || matches!(what[0].norm.as_str(), "you" | "we" | "انت") {
        return None;
    }
    Some((what.iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" "), shape))
}

/// Answer to "is it this one?": yes, no, or something else entirely.
pub fn yes_or_no(text: &str) -> Option<bool> {
    let t: Vec<String> = words(text).into_iter().map(|w| w.norm).collect();
    let s = t.join(" ");
    // "No, it's not the second one" is longer than a plain answer, but still one
    let most = if t.first().is_some_and(|w| matches!(w.as_str(), "no" | "nope" | "لا")) { 8 } else { 5 };
    if t.is_empty() || t.len() > most {
        return None;
    }
    let no = [
        "no", "nope", "not this", "not that", "wrong", "next", "another one", "the next one", "the other one", "لا", "لاا",
        "مو هذا", "مب هذا", "مهو هذا", "ليس هذا", "غلط", "غيره", "اللي بعده", "التالي", "الثاني", "مو هو",
    ];
    let yes = [
        "yes", "yeah", "yep", "yup", "correct", "right", "that's it", "that is it", "this one", "that one", "sure",
        "exactly", "نعم", "ايه", "اي", "ايوه", "ايوا", "اه", "صح", "صحيح", "هذا هو", "هو", "هذا", "هو هذا", "تمام",
        "اكيد", "بالضبط", "افتحه", "اضغطه", "ok", "okay",
    ];
    let starts = |list: &[&str]| list.iter().any(|w| s == *w || s.starts_with(&format!("{w} ")));
    let has_verb = t.iter().skip(1).any(|w| VERBS.contains(&w.as_str()) && !matches!(w.as_str(), "is" | "like"));
    if has_verb {
        return None;
    }
    if starts(&no) {
        Some(false)
    } else if starts(&yes) {
        Some(true)
    } else {
        None
    }
}

/// "Number two", "the third one", "رقم ٢": which of the numbered things is meant. Only for when
/// the numbers are on the screen, so "to" and "for" count as well.
pub fn pick_number(text: &str) -> Option<usize> {
    const FILL: &[&str] = &[
        "number", "the", "one", "it", "it's", "its", "is", "button", "option", "choose", "click", "press", "select", "pick", "i", "want",
        "mean", "please", "yes", "ok", "okay", "open", "on", "take", "رقم", "الرقم", "اختار", "اختر", "اضغط", "ابغي", "ابي", "علي", "زر",
        "الزر", "هو", "ايه", "طيب", "افتح",
    ];
    let value = |w: &str| -> Option<usize> {
        Some(match w {
            "first" | "1st" | "واحد" | "الاول" | "اول" => 1,
            "two" | "second" | "2nd" | "اثنين" | "ثنين" | "الثاني" | "ثاني" => 2,
            "three" | "third" | "3rd" | "ثلاثه" | "الثالث" | "ثالث" => 3,
            "four" | "fourth" | "4th" | "اربعه" | "الرابع" | "رابع" => 4,
            "five" | "fifth" | "5th" | "خمسه" | "الخامس" | "خامس" => 5,
            "six" | "sixth" | "6th" | "سته" | "السادس" => 6,
            "seven" | "seventh" | "7th" | "سبعه" | "السابع" => 7,
            "eight" | "eighth" | "8th" | "ثمانيه" | "الثامن" => 8,
            "nine" | "ninth" | "9th" | "تسعه" | "التاسع" => 9,
            _ => {
                let latin: String = w.chars().map(|c| if ('٠'..='٩').contains(&c) { char::from(b'0' + (c as u32 - '٠' as u32) as u8) } else { c }).collect();
                latin.parse::<usize>().ok().filter(|n| (1..100).contains(n))?
            }
        })
    };
    let t: Vec<String> = words(text).into_iter().map(|w| w.norm).collect();
    let t: Vec<&str> = t.iter().map(String::as_str).collect();
    // How a lone number gets written down
    if let [w] | ["number", w] = t[..] {
        match w {
            "one" | "won" => return Some(1),
            "to" | "too" => return Some(2),
            "tree" | "free" => return Some(3),
            "for" | "fore" => return Some(4),
            _ => {}
        }
    }
    if t.is_empty() || t.len() > 7 || t.iter().any(|w| value(w).is_none() && !FILL.contains(w)) {
        return None;
    }
    let mut said: Vec<usize> = t.iter().filter_map(|w| value(w)).collect();
    said.dedup();
    match said[..] {
        [n] => Some(n),
        [] if t.contains(&"one") => Some(1),
        _ => None,
    }
}

/// "No, go back, not that button": the last click was wrong. Not when it says what to do instead.
pub fn wrong_click(text: &str) -> bool {
    let t: Vec<String> = words(text).into_iter().map(|w| w.norm).collect();
    let instead = ["click", "press", "should", "open", "اضغط", "افتح", "لازم", "المفروض"];
    if t.len() > 12 || t.iter().any(|w| instead.contains(&w.as_str())) {
        return false;
    }
    let s = format!(" {} ", t.join(" "));
    [
        "not that", "not this", "wrong button", "wrong one", "wrong link", "wrong place", "مو هذا", "مب هذا", "مو ذا", "مو هذي", "مو هو",
        "غلط", "الغلط",
    ]
    .iter()
    .any(|p| s.contains(&format!(" {p} ")))
}

/// Label of the button that starts a game or a new round.
pub fn starts_game(label: &str) -> bool {
    let l = words(label).into_iter().map(|w| w.norm).collect::<Vec<_>>().join(" ");
    [
        "start", "play", "restart", "start game", "new game", "play again", "play game", "try again", "retry", "continue",
        "resume", "play now", "ابدا", "العب", "ابدا اللعبه", "اعاده", "العب مره اخري", "حاول مره اخري", "لعبه جديده", "استمرار", "متابعه",
    ]
    .contains(&l.as_str())
}

/// Just "yes" or "no", nothing to act on.
/// "Okay, now scroll down" -> "scroll down". Text that is nothing but such words stays as it is.
pub fn strip_opening(goal: &str) -> &str {
    let full = goal.trim();
    // "Again 2 times" is a command of its own
    if parse_repeat(full).is_some() {
        return full;
    }
    let mut rest = full;
    loop {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (first, after) = (&rest[..end], rest[end..].trim_start());
        let w = words(first).pop().map(|w| w.norm).unwrap_or_default();
        let filler = w.is_empty()
            || matches!(
                w.as_str(),
                "ok" | "okay" | "alright" | "so" | "well" | "now" | "yes" | "yeah" | "yep" | "hey" | "please" | "um" | "uh" | "and"
                    | "then" | "again" | "طيب" | "اوكي" | "اوك" | "اوكيه" | "ايوه" | "ايوا" | "ايه" | "نعم" | "الحين" | "ذحين"
                    | "خلاص" | "يلا" | "و"
            );
        if words(after).is_empty() {
            // "Okay now": nothing to do in it
            return if filler { full } else { rest };
        }
        if !filler {
            return rest;
        }
        rest = after;
    }
}

/// "Again", "repeat the last command 3 times", "مرة ثانية", "كرر آخر أمر": how many times.
pub fn parse_repeat(goal: &str) -> Option<u32> {
    let t = words(goal);
    let w: Vec<&str> = t.iter().map(|w| w.norm.as_str()).collect();
    if w.is_empty() || w.len() > 18 {
        return None;
    }
    let pair = |a: &[&str], b: &[&str]| w.windows(2).any(|p| a.contains(&p[0]) && b.contains(&p[1]));
    let last_command = pair(&["last", "previous", "same"], &["command", "action", "step", "order", "thing", "one"])
        || pair(&["اخر", "نفس"], &["امر", "الامر", "شي", "الشي", "خطوه", "الخطوه", "حركه", "الحركه"])
        || pair(&["الامر", "الخطوه"], &["الاخير", "الاخيره", "السابق", "السابقه"]);
    let redo = |w: &&str| {
        matches!(*w, "repeat" | "again" | "do" | "كرر" | "كرره" | "كررها" | "تكرر" | "اعد" | "اعده" | "اعدها" | "عيد" | "عيده" | "عيدها" | "سوي" | "سو" | "سويه" | "سويها")
    };
    const SMALL: &[&str] = &[
        "the", "it", "that", "this", "please", "one", "more", "once", "twice", "time", "times", "just", "another", "for", "me", "can", "you",
        "last", "previous", "same", "command", "action", "step", "order", "thing", "مره", "مرات", "مرتين", "ثانيه", "ثاني", "اخري", "كمان", "بعد",
        "اخر", "نفس", "امر", "الامر", "شي", "الشي", "خطوه", "الخطوه", "حركه", "الحركه", "الاخير", "الاخيره", "السابق", "السابقه", "لي", "بس",
    ];
    let number = |w: &str| crate::plan::number(w).filter(|n| n.fract() == 0.0).map(|n| n as u32);
    let only = w.iter().all(|x| redo(x) || SMALL.contains(x) || number(x).is_some());
    let means = w.iter().any(|x| redo(x) && *x != "do" && !x.starts_with("سو"))
        || last_command
        || pair(&["one"], &["more"])
        || pair(&["once"], &["more"])
        || pair(&["مره"], &["ثانيه", "اخري", "كمان"]);
    // Inside a longer sentence only the clear form counts
    if !(means && (only || (last_command && w.iter().any(redo) && !is_question(goal)))) {
        return None;
    }
    let times = w.windows(2).find_map(|p| matches!(p[1], "times" | "time" | "مرات").then(|| number(p[0])).flatten());
    let twice = w.iter().any(|x| matches!(*x, "twice" | "مرتين"));
    Some(times.unwrap_or(if twice { 2 } else { 1 }).clamp(1, 20))
}

/// Some live models write the bare command as their thought: "search for Minecraft".
/// "Click on the plus icon" is their own idea of the next step and does not count.
pub fn plain_command(thought: &str) -> Option<String> {
    let first = thought.split(['\n', ';']).next()?.split(". ").next()?;
    let said = strip_opening(first).trim_end_matches('.');
    let t = words(said);
    let at = |i: usize| t.get(i).map(|w| w.norm.as_str()).unwrap_or("");
    let box_then_type = matches!(at(0), "click" | "go")
        && t.windows(2).any(|p| p[0].norm == "search" && matches!(p[1].norm.as_str(), "bar" | "box" | "field"))
        && t.iter().any(|w| matches!(w.norm.as_str(), "type" | "write"));
    let clear = matches!(at(0), "search" | "scroll" | "refresh" | "close" | "minimize" | "maximize" | "pause")
        || (at(0) == "open" && t.len() > 1)
        || (at(0) == "go" && at(1) == "back");
    ((clear || box_then_type) && t.len() <= 16).then(|| said.to_string())
}

pub fn bare_answer(text: &str) -> bool {
    let t: Vec<String> = words(text).into_iter().map(|w| w.norm).collect();
    !t.is_empty()
        && t.iter().all(|w| {
            matches!(w.as_str(), "yes" | "yeah" | "yep" | "no" | "nope" | "ok" | "okay" | "لا" | "نعم" | "ايه" | "ايوه" | "ايوا" | "تمام" | "طيب" | "صح")
        })
}

/// Common shortcuts said in words: "save it", "refresh the page", "ارجع".
fn shortcut(goal: &str, title: &str) -> Option<(Action, &'static str, &'static str)> {
    let t = words(goal);
    let mut w: Vec<&str> = t.iter().map(|w| w.norm.as_str()).collect();
    w.retain(|w| !matches!(*w, "please" | "now" | "ok" | "okay" | "طيب" | "الحين" | "لي"));
    let hot = |keys: &[&str]| Action::Hotkey { keys: keys.iter().map(|k| k.to_string()).collect() };
    let pages = is_browser_title(title) || title.contains("File Explorer") || title.contains("مستكشف الملفات");
    let paint = title.ends_with("Paint") || title.ends_with("الرسام");
    Some(match w.join(" ").as_str() {
        "save" | "save it" | "save the file" | "احفظ" | "احفظه" | "احفظ الملف" => {
            (hot(&["ctrl", "s"]), "تم الحفظ.", "Saved.")
        }
        "copy" | "copy it" | "انسخ" | "انسخه" => (hot(&["ctrl", "c"]), "تم النسخ.", "Copied."),
        "cut" | "cut it" | "قص" | "قصه" => (hot(&["ctrl", "x"]), "تم القص.", "Cut."),
        "paste" | "paste it" | "الصق" | "الصقه" => (hot(&["ctrl", "v"]), "تم اللصق.", "Pasted."),
        "select all" | "حدد الكل" => (hot(&["ctrl", "a"]), "تم تحديد الكل.", "Selected everything."),
        "zoom in" | "zoom in more" | "zoom in please" | "قرب الصفحه" | "زوم" => (if paint { hot(&["ctrl", "pageup"]) } else { hot(&["ctrl", "="]) }, "كبرت.", "Zoomed in."),
        "zoom out" | "zoom out more" | "zoom out please" | "بعد الصفحه" => (if paint { hot(&["ctrl", "pagedown"]) } else { hot(&["ctrl", "-"]) }, "صغرت.", "Zoomed out."),
        "undo" | "تراجع" => (hot(&["ctrl", "z"]), "تم التراجع.", "Undone."),
        "refresh" | "refresh the page" | "refresh page" | "حدث الصفحه" if pages => {
            (Action::KeyPress { key: "f5".into() }, "تم تحديث الصفحة.", "Refreshed.")
        }
        "go back" | "back" | "go back in the page" | "go back in the screen" | "go back in the browser" | "go back in this page"
        | "go back in this tab" | "go back one page" | "go back a page" | "go back to the previous page" | "go to the previous page"
        | "return" | "ارجع" | "ارجع ورا" | "ارجع للخلف" | "ارجع للصفحه السابقه" | "ارجع الصفحه السابقه" | "رجعني"
            if pages =>
        {
            (hot(&["alt", "left"]), "رجعت للصفحة السابقة.", "Went back.")
        }
        _ => return None,
    })
}

fn is_tab(w: &str) -> bool {
    // "tap" is how speech recognition often writes it
    matches!(w, "tab" | "tap" | "تبويب" | "تبويبه" | "التبويب" | "تاب" | "صفحه")
}

fn is_new(w: &str) -> bool {
    matches!(w, "new" | "another" | "جديد" | "جديده" | "ثاني" | "ثانيه")
}

/// "Open a new tab" and nothing else. Returns whether it should be a YouTube tab.
fn new_tab_request(goal: &str) -> Option<bool> {
    const FILLER: &[&str] = &[
        "open", "a", "the", "in", "please", "i", "want", "you", "to", "can", "me", "now", "for",
        "of", "ok", "on", "with", "افتح", "تفتح", "يفتح", "فتح", "لي", "في", "حق", "ابغاك",
        "ابيك", "ابغي", "ابي", "الحين", "طيب", "ممكن", "علي", "browser", "chrome", "المتصفح",
        "google", "okay", "جوجل", "كروم", "قوقل",
    ];
    let t = words(goal);
    let matches = t.iter().any(|t| is_tab(&t.norm))
        && t.iter().any(|t| is_new(&t.norm))
        && t.iter().all(|t| {
            is_tab(&t.norm)
                || is_new(&t.norm)
                || is_youtube(&t.norm)
                || FILLER.contains(&t.norm.as_str())
        });
    matches.then(|| t.iter().any(|t| is_youtube(&t.norm)))
}

/// Only "scroll down (a bit) (on the page)" style commands. Returns the wheel delta.
fn scroll_request(goal: &str) -> Option<i32> {
    const FILLER: &[&str] = &[
        "scroll", "go", "page", "the", "a", "bit", "little", "please", "just", "one", "time",
        "once", "more", "again", "on", "in", "this", "ثاني", "ثانيه", "مرر", "في", "الصفحه", "صفحه", "شوي", "شويه",
        "قليلا", "مره", "بعد", "طيب", "لي", "نزل", "نزلي",
    ];
    const MOVE: &[&str] = &[
        "up", "down", "فوق", "لفوق", "اطلع", "للاعلي", "تحت", "لتحت", "انزل", "للاسفل",
    ];
    let t = words(goal);
    let only_scroll = t
        .iter()
        .all(|w| FILLER.contains(&w.norm.as_str()) || MOVE.contains(&w.norm.as_str()));
    let small = t
        .iter()
        .any(|w| matches!(w.norm.as_str(), "bit" | "little" | "شوي" | "شويه" | "قليلا"));
    if !only_scroll {
        return None;
    }
    scroll_direction(goal).map(|d| d * if small { 3 } else { 5 })
}

/// "Close this tab" while that tab is in front; anything naming other tabs is left to the model.
fn closes_current_tab(goal: &str, title: &str) -> bool {
    const FILLER: &[&str] = &[
        "the", "this", "current", "please", "now", "هذا", "هذي", "الحالي", "الحين", "لي", "حق",
        "طيب",
    ];
    let t = words(goal);
    let close = |w: &str| matches!(w, "close" | "اقفل" | "قفل" | "سكر" | "اغلق");
    let names_youtube = t.iter().any(|w| is_youtube(&w.norm));
    is_browser_title(title)
        && (!names_youtube || is_youtube_browser_title(title))
        && t.first().is_some_and(|w| close(&w.norm))
        && t.iter().any(|w| is_tab(&w.norm))
        && t.iter().all(|w| {
            close(&w.norm)
                || is_tab(&w.norm)
                || is_youtube(&w.norm)
                || FILLER.contains(&w.norm.as_str())
        })
}

/// "Close the file", "اقفل المجلد", "close Steam": which window the user means.
#[derive(Debug, Clone, PartialEq)]
pub struct CloseRequest {
    /// Words that should appear in the window title; empty when none were said.
    pub names: Vec<String>,
    /// A file or folder was mentioned.
    pub file: bool,
    /// It was a folder, so only File Explorer can be meant.
    pub folder: bool,
    /// The word "window" was said, so a browser is closed whole instead of one tab.
    pub window: bool,
    /// "Close them", "close the folders": all that were opened.
    pub many: bool,
    /// "Close all the ... windows": every window of that name.
    pub all: bool,
}

pub fn close_request(goal: &str) -> Option<CloseRequest> {
    const CLOSE: &[&str] = &[
        "close", "shut", "closing", "اقفل", "قفل", "سكر", "اغلق", "يقفل", "تقفل", "يسكر", "تسكر",
        "يغلق", "اغلاق", "اقفله", "قفله", "سكره", "اغلقه", "يقفله", "تقفله", "يسكره", "اقفلها",
        "سكرها", "اغلقها", "قفلها", "يقفلها", "تقفلها", "يسكرها", "تسكرها", "اقفلهم", "سكرهم", "قفلهم", "اغلقهم",
    ];
    const FILE: &[&str] = &[
        "file", "folder", "explorer", "الملف", "ملف", "المجلد", "مجلد", "الفولدر", "فولدر", "files", "folders", "الملفات", "ملفات", "المجلدات",
        "مجلدات", "الفولدرات",
    ];
    // "Open the files" and then "close them"
    const MANY: &[&str] = &[
        "files", "folders", "them", "those", "these", "الملفات", "ملفات", "المجلدات", "مجلدات", "الفولدرات", "هذول", "هاذول", "ذولا", "هذولي", "كلهم",
        "اقفلهم", "سكرهم", "قفلهم", "اغلقهم",
    ];
    const WINDOW: &[&str] = &[
        "window", "app", "program", "النافذه", "نافذه", "البرنامج", "التطبيق", "برنامج", "windows", "النوافذ", "نوافذ",
    ];
    const ALL: &[&str] = &["all", "every", "كل", "جميع", "of"];
    const FILLER: &[&str] = &[
        "the", "a", "it", "this", "that", "now", "please", "ok", "okay", "can", "could", "you",
        "i", "want", "to", "said", "for", "me", "my", "on", "in", "desktop", "named", "called",
        "down", "video", "هذا", "هذي", "هذه", "الحين", "الان", "لي", "طيب", "ابغاك", "ابيك",
        "ابغي", "ابي", "اللي", "اسمه", "باسم", "حق", "علي", "في", "سطح", "المكتب", "الفيديو",
        "الفديو", "قلت", "لك", "خلاص", "uh", "um", "just", "again", "your", "mouse", "with", "use", "using",
    ];
    let mut t = words(goal);
    // "File explorator"
    for w in t.iter_mut().filter(|w| w.norm.starts_with("explor") || w.norm.starts_with("filex")) {
        w.norm = "explorer".into();
    }
    let many = t.iter().any(|w| MANY.contains(&w.norm.as_str()));
    let start = t.iter().position(|w| CLOSE.contains(&w.norm.as_str()))?;
    if t[..start].iter().any(|w| !FILLER.contains(&w.norm.as_str())) {
        return None;
    }
    t.drain(..=start);
    // "close the file, it didn't close"
    let complaint = |w: &str| {
        matches!(w, "not" | "ما" | "لا" | "مو" | "مش" | "why" | "ليش")
            || w.ends_with("n't")
            || w.ends_with("n’t")
    };
    if let Some(p) = t.iter().position(|w| complaint(&w.norm)) {
        t.truncate(p);
    }
    let has = |list: &[&str]| t.iter().any(|w| list.contains(&w.norm.as_str()));
    if t.iter().any(|w| is_tab(&w.norm) || matches!(w.norm.as_str(), "tabs" | "taps" | "التبويبات" | "تبويبات"))
        || has(&["and", "then", "و", "ثم", "بعدين", "وبعدين"])
    {
        return None;
    }
    let all = has(&["all", "every", "كل", "جميع"]);
    // Parts of a page, not windows: the model has to look for those
    const INSIDE: &[&str] = &[
        "ad", "ads", "popup", "pop", "dialog", "menu", "message", "notification", "panel", "banner",
        "اعلان", "الاعلان", "رساله", "الرساله", "قائمه", "القائمه", "اشعار", "الاشعار",
    ];
    if has(INSIDE) {
        return None;
    }
    let names: Vec<String> = t
        .iter()
        .map(|w| w.norm.clone())
        .filter(|w| ![CLOSE, FILE, WINDOW, FILLER, MANY].iter().any(|l| l.contains(&w.as_str())) && !(all && ALL.contains(&w.as_str())))
        .collect();
    let machine = |w: &String| matches!(w.as_str(), "computer" | "pc" | "laptop" | "device" | "machine" | "الجهاز" | "جهازي" | "الكمبيوتر" | "كمبيوتري" | "اللابتوب");
    // "Shut down the computer in one hour", but the device manager is a program
    let whole = names.first().is_some_and(machine)
        && names.get(1).is_none_or(|w| crate::plan::number(w).is_some() || matches!(w.as_str(), "after" | "at" | "within" | "tonight" | "بعد" | "الساعه"));
    if names.len() > 4 || whole && !has(WINDOW) {
        return None;
    }
    let explorer = has(&["folder", "explorer", "المجلد", "مجلد", "الفولدر", "فولدر", "folders", "المجلدات", "مجلدات", "الفولدرات"]);
    // Every window there is: too much to close on one word that may be misheard
    let plural = has(&["windows", "النوافذ", "نوافذ"]);
    if (all || plural) && !explorer && (names.is_empty() || all && !has(WINDOW)) {
        return None;
    }
    Some(CloseRequest {
        names,
        file: has(FILE),
        folder: explorer,
        window: has(WINDOW),
        many: many || all || plural,
        all: all || plural,
    })
}

/// A question about the screen: it needs an answer, never a click.
pub fn is_question(goal: &str) -> bool {
    let t = words(goal);
    let Some(first) = t.first() else { return false };
    // "هل تقدر تفتح يوتيوب" / "is it possible to open..." are polite commands
    const ASKED_TO_ACT: &[&str] = &[
        "open", "click", "close", "play", "type", "search", "scroll", "تفتح", "تقفل", "تسكر",
        "تشغل", "تضغط", "تكتب", "تبحث", "تدور", "تنزل", "تحط", "تسوي", "افتح", "اضغط", "اقفل",
    ];
    let acts = t.iter().any(|w| ASKED_TO_ACT.contains(&w.norm.as_str()));
    match first.norm.as_str() {
        "what" | "what's" | "whats" | "which" | "who" | "why" | "how" | "describe" => true,
        "is" | "are" | "وش" | "ايش" | "شو" | "ماذا" | "ما" | "كم" | "هل" | "مين" | "ليش" | "اوصف" => !acts,
        _ => false,
    }
}

/// "Click X" and nothing else: finished after one click that did something.
pub fn is_single_click(goal: &str) -> bool {
    let t = words(goal);
    let first = t.iter().find(|w| !matches!(w.norm.as_str(), "please" | "طيب" | "now" | "ok" | "okay"));
    first.is_some_and(|w| matches!(w.norm.as_str(), "click" | "press" | "tap" | "اضغط" | "انقر" | "اكبس"))
        && !wants_repetition(goal)
        && !t.iter().any(|w| matches!(w.norm.as_str(), "and" | "then" | "و" | "ثم" | "بعدين" | "وبعدين")
            || VERBS.iter().any(|v| w.norm.strip_prefix('و') == Some(*v)))
}

/// "Click on the search box" -> "the search box". Not for keys ("press enter") or for what only the talk before explains.
pub fn click_what(goal: &str) -> Option<String> {
    if !is_single_click(goal) {
        return None;
    }
    let t = words(goal);
    let at = t.iter().position(|w| matches!(w.norm.as_str(), "click" | "tap" | "اضغط" | "انقر"))?;
    let on = t.get(at + 1).is_some_and(|w| matches!(w.norm.as_str(), "on" | "علي" | "على"));
    if t[at].norm == "اضغط" && !on {
        return None;
    }
    let rest = &t[at + 1 + usize::from(on)..];
    let unclear = |w: &str| {
        matches!(
            w,
            "it" | "this" | "that" | "here" | "there" | "again" | "enter" | "escape" | "esc" | "space" | "key" | "tab" | "ctrl" | "alt"
                | "هذا" | "هذي" | "هنا" | "هناك" | "ثاني" | "انتر" | "مسافه" | "كنترول"
        )
    };
    if rest.is_empty() || rest.iter().any(|w| unclear(&w.norm)) {
        return None;
    }
    Some(rest.iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" "))
}

#[test]
fn a_plain_click_names_its_target() {
    for (said, what) in [
        ("click the search box", Some("the search box")),
        ("please click on the menu button", Some("the menu button")),
        ("اضغط على زر البحث", Some("زر البحث")),
        ("press enter", None),
        ("click it again", None),
        ("اضغط انتر", None),
        ("اضغط على هذا", None),
        ("click the search box and type cats", None),
        ("open youtube", None),
    ] {
        assert_eq!(click_what(said).as_deref(), what, "{said}");
    }
}

/// "Type Ahmed in the Name box" -> ("Ahmed", ["name"]).
pub fn parse_type_into(goal: &str) -> Option<(String, Vec<String>)> {
    const FIELD: &[&str] = &["box", "field", "input", "خانه", "الخانه", "حقل", "الحقل", "مربع"];
    let t = words(goal);
    if !matches!(t.first()?.norm.as_str(), "type" | "write" | "enter" | "اكتب")
        || t.iter().any(|w| matches!(w.norm.as_str(), "then" | "ثم" | "بعدين" | "وبعدين"))
    {
        return None;
    }
    let at = t.iter().rposition(|w| matches!(w.norm.as_str(), "in" | "into" | "في"))?;
    // Without "box" or "field" the last words may simply belong to the text
    if at < 2 || !t[at + 1..].iter().any(|w| FIELD.contains(&w.norm.as_str())) {
        return None;
    }
    let field: Vec<String> = t[at + 1..]
        .iter()
        .map(|w| w.norm.clone())
        .filter(|w| w != "the" && w != "text" && !FIELD.contains(&w.as_str()))
        .collect();
    if field.is_empty() || field.iter().any(|w| w == "and" || w == "و") {
        return None;
    }
    let text = t[1..at].iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ");
    Some((text, field))
}

/// Names of the same program in both languages and as shown in its window title.
const SAME_APP: &[&[&str]] = &[
    &["calculator", "calc", "الحاسبه", "حاسبه", "الاله", "calculatorapp"],
    &["settings", "setting", "الاعدادات", "اعدادات", "systemsettings"],
    &["notepad", "المفكره", "مفكره"],
    &["paint", "mspaint", "الرسام", "رسام"],
    &["photos", "photo", "الصور"],
    &["store", "المتجر", "winstore"],
    &["chrome", "كروم"],
    &["edge", "msedge", "ايدج"],
    &["browser", "المتصفح", "متصفح", "chrome", "msedge", "firefox"],
    &["discord", "ديسكورد"],
    &["steam", "ستيم", "steamwebhelper"],
    &["spotify", "سبوتيفاي"],
    &["word", "winword", "وورد"],
    &["excel", "اكسل"],
    &["youtube", "يوتيوب", "اليوتيوب"],
    &["whatsapp", "واتساب"],
    &["task", "manager", "taskmgr", "مدير", "المهام", "مهام", "اداره"],
];

/// Whether a window with this title, belonging to this program, is what `names` refers to.
pub fn names_window(names: &[String], title: &str, exe: &str) -> bool {
    let mut have: Vec<String> = words(title).into_iter().map(|w| w.norm).collect();
    have.push(normalize_word(exe));
    names.iter().all(|n| {
        have.contains(n)
            || SAME_APP
                .iter()
                .any(|g| g.contains(&n.as_str()) && g.iter().any(|a| have.iter().any(|h| h == a)))
    })
}

/// "Open a new tab for minecraft": the search text, and whether it is meant for YouTube.
fn new_tab_query(goal: &str) -> Option<(String, bool)> {
    let t = words(goal);
    let tab = t.iter().position(|w| is_tab(&w.norm))?;
    if !t.iter().any(|w| is_new(&w.norm)) || t.iter().any(|w| matches!(w.norm.as_str(), "close" | "اقفل" | "سكر")) {
        return None;
    }
    let at = (tab..t.len()).find(|i| matches!(t[*i].norm.as_str(), "for" | "about" | "عن"))?;
    let mut q = &t[at + 1..];
    // "... in the browser", "... on YouTube"
    const PLACE_END: &[&str] = &["browser", "chrome", "google", "المتصفح", "كروم", "قوقل"];
    let is_place = |w: &str| PLACE_END.contains(&w) || is_youtube(w);
    if q.len() > 1 && is_place(&q[q.len() - 1].norm) {
        q = &q[..q.len() - 1];
        while q.last().is_some_and(|w| matches!(w.norm.as_str(), "in" | "on" | "the" | "في" | "علي")) {
            q = &q[..q.len() - 1];
        }
    }
    if q.is_empty() || (q.len() == 1 && is_place(&q[0].norm)) || needs_plan(goal) {
        return None;
    }
    if q.iter().any(|w| matches!(w.norm.as_str(), "and" | "then" | "و" | "ثم")) {
        return None;
    }
    let text = q.iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ");
    Some((text, t.iter().any(|w| is_youtube(&w.norm))))
}

/// Where the user wants to look something up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    /// The search box of Windows itself, not a web page.
    Windows,
    /// The folder open in File Explorer.
    Folder,
    /// The text of the open file or page.
    File,
}

/// "Search for X in the folder", "ابحث في شريط ويندوز عن X": the text and the place.
pub fn find_in_place(goal: &str) -> Option<(String, Place)> {
    let t = words(goal);
    let verb = t.iter().position(|w| {
        matches!(w.norm.as_str(), "search" | "find" | "look" | "ابحث" | "دور" | "تبحث" | "تدور")
    })?;
    if verb > 3 {
        return None;
    }
    let place = |w: &str| {
        Some(match w {
            "desktop" | "windows" | "taskbar" | "ويندوز" | "الويندوز" | "المهام" | "المكتب" => Place::Windows,
            "folder" | "المجلد" | "الفولدر" => Place::Folder,
            "file" | "document" | "page" | "الملف" | "المستند" | "الصفحه" => Place::File,
            _ => return None,
        })
    };
    let glue = |w: &str| {
        matches!(
            w,
            "in" | "on" | "the" | "this" | "search" | "bar" | "box" | "menu" | "inside" | "please"
                | "في" | "علي" | "هذا" | "هذي" | "شريط" | "بحث" | "البحث" | "داخل" | "سطح" | "خانه" | "مربع"
        )
    };
    let about = |w: &str| matches!(w, "for" | "عن" | "علي");
    let rest = &t[verb + 1..];
    let at = rest.iter().rposition(|w| place(&w.norm).is_some())?;
    let kind = place(&rest[at].norm)?;
    let all_glue = |part: &[Word]| part.iter().all(|w| glue(&w.norm) || place(&w.norm).is_some());
    // The place first: "search the folder for X"
    let first = rest.iter().position(|w| about(&w.norm)).filter(|p| *p > at && all_glue(&rest[..*p]));
    let mut q: &[Word] = if let Some(p) = first {
        &rest[p + 1..]
    } else {
        // The place last: "search for X in the folder"
        if !all_glue(&rest[at + 1..]) {
            return None;
        }
        let prep = rest[..at]
            .iter()
            .rposition(|w| matches!(w.norm.as_str(), "in" | "on" | "inside" | "في" | "علي" | "داخل" | "من"))?;
        &rest[..prep]
    };
    while let Some(w) = q.first() {
        if about(&w.norm) || matches!(w.norm.as_str(), "the" | "word" | "كلمه" | "ملف") {
            q = &q[1..];
        } else {
            break;
        }
    }
    if q.is_empty() || q.len() > 8 || q.iter().any(|w| matches!(w.norm.as_str(), "and" | "then" | "و" | "ثم" | "بعدين" | "وبعدين")) {
        return None;
    }
    Some((q.iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" "), kind))
}

/// "Press escape", "اضغط ctrl+s": a key, which small models look for on the screen instead.
fn press_key(goal: &str) -> Option<Action> {
    let t = words(goal);
    if !matches!(t.first()?.norm.as_str(), "press" | "hit" | "اضغط" | "اكبس") {
        return None;
    }
    let keys: Vec<&str> = t[1..]
        .iter()
        .map(|w| w.norm.as_str())
        .filter(|w| !matches!(*w, "the" | "key" | "button" | "please" | "زر" | "مفتاح" | "علي"))
        .flat_map(|w| w.split('+'))
        .filter(|w| !w.is_empty())
        .collect();
    let named = |k: &str| {
        Some(match k {
            "escape" | "esc" | "اسكيب" | "ايسكيب" => "esc",
            "enter" | "انتر" => "enter",
            "tab" | "تاب" => "tab",
            "space" | "spacebar" | "مسافه" | "المسافه" => "space",
            "backspace" => "backspace",
            "end" => "end",
            "home" => "home",
            "delete" | "del" => "delete",
            "win" | "windows" | "ويندوز" => "win",
            "f1" => "f1", "f2" => "f2", "f3" => "f3", "f4" => "f4", "f5" => "f5", "f6" => "f6",
            "f7" => "f7", "f8" => "f8", "f9" => "f9", "f10" => "f10", "f11" => "f11", "f12" => "f12",
            _ => return None,
        })
    };
    let modifier = |k: &str| match k {
        "ctrl" | "control" | "كنترول" => Some("ctrl"),
        "alt" => Some("alt"),
        "shift" | "شفت" => Some("shift"),
        "win" | "windows" => Some("win"),
        _ => None,
    };
    match keys.as_slice() {
        [one] => named(one).map(|k| Action::KeyPress { key: k.into() }),
        [mods @ .., last] if !mods.is_empty() && mods.len() <= 3 => {
            let mut out: Vec<String> = Vec::new();
            for m in mods {
                out.push(modifier(m)?.into());
            }
            let single = last.len() == 1 && last.chars().all(|c| c.is_ascii_alphanumeric());
            out.push(if single { (*last).into() } else { named(last)?.into() });
            // Closing a window or locking the PC has its own, safer commands
            let combo = out.join("+");
            (combo != "alt+f4" && combo != "win+l").then_some(Action::Hotkey { keys: out })
        }
        _ => None,
    }
}
const GAME_LETTERS: &[&str] = &["w", "a", "s", "d", "e", "q", "r", "f", "c", "x", "z", "v", "g", "1", "2", "3", "4", "5"];

/// "Hold w and shift for 3 seconds", "امش واقفز", "اضغط كليك يسار مطول": keys and mouse buttons held
/// together. Every word must belong to that, anything else is a different command.
pub fn parse_combo(goal: &str) -> Option<Action> {
    let t: Vec<Word> = words(goal)
        .into_iter()
        .flat_map(|w| {
            let parts: Vec<Word> =
                w.norm.split('+').filter(|p| !p.is_empty()).map(|p| Word { orig: p.into(), norm: p.into() }).collect();
            parts
        })
        .collect();
    let clicks = |w: &str| matches!(w, "click" | "mouse" | "button" | "كليك" | "كلك" | "الماوس" | "ماوس");
    let side = |w: &str| match w {
        "left" | "يسار" | "اليسار" | "ايسر" | "الايسر" => Some("left"),
        "right" | "يمين" | "اليمين" | "ايمن" | "الايمن" => Some("right"),
        _ => None,
    };
    let mut held: Vec<&'static str> = Vec::new();
    let (mut mouse, mut ms): (&'static str, Option<u64>) = ("", None);
    let (mut long, mut together, mut moves, mut presses, mut sideways) = (false, false, false, false, false);
    let mut i = 0;
    while i < t.len() {
        if let Some((d, n)) = crate::plan::duration_at(&t, i) {
            ms = Some(d.as_millis() as u64);
            i += n;
            continue;
        }
        let raw = t[i].norm.as_str();
        // "واقفز" is "و" + "اقفز"
        let w = raw.strip_prefix('و').filter(|r| r.chars().count() > 2).unwrap_or(raw);
        let next = t.get(i + 1).map(|w| w.norm.as_str()).unwrap_or("");
        if clicks(w) || (side(w).is_some() && clicks(next)) {
            mouse = side(w).or(side(next)).unwrap_or(if mouse.is_empty() { "left" } else { mouse });
            i += if side(w).is_some() || side(next).is_some() { 2 } else { 1 };
            while t.get(i).is_some_and(|w| clicks(&w.norm)) {
                i += 1;
            }
            continue;
        }
        i += 1;
        let go: &[&'static str] = match w {
            "walk" | "forward" | "امش" | "امشي" | "تمشي" | "يمشي" | "قدام" | "للامام" | "تقدم" => &["w"],
            "run" | "sprint" | "اركض" | "تركض" | "يركض" => &["w", "shift"],
            "jump" | "اقفز" | "تقفز" | "يقفز" | "نط" => &["space"],
            _ => &[],
        };
        // Directions mean movement keys only beside a movement: "go back", "press left" do not
        let aside: &[&'static str] = match w {
            "back" | "backward" | "backwards" | "ورا" | "وراء" | "للخلف" => &["s"],
            "left" | "يسار" | "لليسار" => &["a"],
            "right" | "يمين" | "لليمين" => &["d"],
            _ => &[],
        };
        moves |= !go.is_empty();
        sideways |= !aside.is_empty();
        let key: Option<&'static str> = match w {
            "shift" | "شفت" | "الشفت" => Some("shift"),
            "ctrl" | "control" | "كنترول" => Some("ctrl"),
            "space" | "مسافه" | "المسافه" | "سبيس" => Some("space"),
            "enter" | "انتر" => Some("enter"),
            "tab" | "تاب" => Some("tab"),
            "up" => Some("up"),
            "down" => Some("down"),
            "a" if !presses => None,
            k => GAME_LETTERS.iter().copied().find(|g| *g == k),
        };
        let new: Vec<&'static str> = go.iter().chain(aside).copied().chain(key).collect();
        if !new.is_empty() {
            for k in new {
                if !held.contains(&k) {
                    held.push(k);
                }
            }
            continue;
        }
        match w {
            "press" | "اضغط" | "تضغط" | "اكبس" => presses = true,
            "hold" | "keep" | "holding" | "امسك" | "تمسك" => (presses, long) = (true, true),
            "together" | "بعض" => together = true,
            "مطول" | "مطوله" | "long" | "باستمرار" => long = true,
            "and" | "و" | "مع" | "the" | "key" | "keys" | "for" | "زر" | "علي" | "at" | "same" | "time" | "while" | "with" | "لمده"
            | "لي" | "please" | "طيب" | "في" | "نفس" | "الوقت" | "وانت" | "انت" => {}
            _ => return None,
        }
    }
    let count = held.len() + usize::from(!mouse.is_empty());
    // Ctrl with a letter is a shortcut unless it is meant to be held
    let shortcut = held.contains(&"ctrl") && !together && ms.is_none() && !moves;
    // One key or one click pressed for a moment is an ordinary press
    let special = count > 1 || long || ms.is_some() || moves || held.iter().any(|k| GAME_LETTERS.contains(k));
    if count == 0 || count > 5 || shortcut || !special || !(presses || moves) || (sideways && !moves) {
        return None;
    }
    let default = if long { 2000 } else if moves { 1000 } else { 300 };
    Some(Action::Combo {
        x: 500,
        y: 500,
        keys: held.into_iter().map(String::from).collect(),
        mouse: mouse.into(),
        ms: ms.unwrap_or(default).min(60_000),
    })
}

/// Voice models hear the command themselves and only report it, e.g. `The user said 'close it'`.
/// Returns the possible commands in that report, best first.
pub fn reported_commands(thought: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = thought.chars().collect();
    let letter = |i: Option<usize>| i.and_then(|i| chars.get(i)).is_some_and(|c| c.is_alphanumeric());
    // Everything between quotes; an apostrophe inside a word does not count
    let marks: Vec<usize> = (0..chars.len())
        .filter(|&i| {
            matches!(chars[i], '\'' | '"' | '‘' | '’' | '“' | '”' | '«' | '»')
                && !(letter(i.checked_sub(1)) && letter(Some(i + 1)))
        })
        .collect();
    let lower = thought.to_lowercase();
    // "The user asked what is on the screen"
    if let Some(p) = ["asked what ", "asks what ", "asking what "].iter().find_map(|s| lower.find(s)) {
        let q = &lower[p..];
        let q = &q[q.find("what").unwrap_or(0)..];
        out.push(q.split(". ").next().unwrap_or(q).trim_end_matches('.').to_string());
    }
    if let [a, b, ..] = marks[..] {
        if ["said", "says", "say", "قال", "يقول"].iter().any(|v| lower.contains(v)) {
            out.push(chars[a + 1..b].iter().collect::<String>());
        }
    }
    for lead in [
        "asked me to ", "asked to ", "asks to ", "wants to ", "wants me to ", "want to ", "طلب ",
        "يريد ", "يبي ", "يبغى ",
    ] {
        if let Some(p) = lower.find(lead) {
            let rest = &lower[p + lead.len()..];
            let end = [". ", "—", ";", "\n"].iter().filter_map(|s| rest.find(s)).min();
            out.push(rest[..end.unwrap_or(rest.len())].trim_end_matches('.').to_string());
        }
    }
    out.iter()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .collect()
}

pub struct FastPlan {
    pub actions: Vec<Action>,
    pub reply_ar: String,
    pub reply_en: String,
    /// Text the active window title must show before the task counts as finished.
    pub verify_title: Option<String>,
}

pub fn is_browser_title(title: &str) -> bool {
    ["Google Chrome", "Edge", "Firefox", "Brave", "Opera", "Vivaldi"]
        .iter()
        .any(|b| title.contains(b))
}

pub fn is_youtube_browser_title(title: &str) -> bool {
    title.contains("YouTube") && is_browser_title(title)
}

/// Clearly meant for the browser or the desktop, even while game mode is on.
pub fn leaves_game(goal: &str) -> bool {
    let t = words(goal);
    let verb = t.first().is_some_and(|w| {
        matches!(w.norm.as_str(), "open" | "close" | "search" | "go" | "افتح" | "اقفل" | "سكر" | "ابحث" | "دور" | "روح" | "ادخل" | "شغل")
    });
    verb && t.iter().any(|w| {
        is_youtube(&w.norm)
            || is_tab(&w.norm)
            || matches!(
                w.norm.as_str(),
                "google" | "chrome" | "browser" | "website" | "folder" | "file" | "video" | "desktop" | "قوقل" | "جوجل" | "كروم"
                    | "المتصفح" | "موقع" | "الموقع" | "مجلد" | "المجلد" | "ملف" | "الملف" | "فيديو" | "الفيديو"
            )
    })
}

/// Repairs what speech recognition makes of an Arabic accent: p sounds like b, "guest" like "ghost".
/// Every line was found in a real log. Only phrases that mean nothing else in a command.
pub fn fix_heard(text: &str) -> String {
    let clean = crate::mend::without_fillers(text);
    let text = clean.as_str();
    const PARTS: &[(&str, &str)] = &[
        ("your tube", "YouTube"),
        ("u tube", "YouTube"),
        ("your youtube", "YouTube"),
        ("youtube and in your tab", "YouTube in a new tab"),
        ("youtube and in a new tab", "YouTube in a new tab"),
        ("youtube and a new tab", "YouTube in a new tab"),
        ("youtube in your tab", "YouTube in a new tab"),
        ("high tail", "Hytale"),
        ("high tale", "Hytale"),
        ("hi tail", "Hytale"),
        ("hightail", "Hytale"),
        ("continue as a ghost", "continue as a guest"),
        ("continue as ghost", "continue as guest"),
        ("continue as it goes", "continue as a guest"),
        ("continue as a guess", "continue as a guest"),
        ("gobi chrome", "Google Chrome"),
        ("chrome tap", "Chrome tab"),
        ("new tap", "new tab"),
        ("youtube tap", "YouTube tab"),
        ("this tap", "this tab"),
        ("unbose", "unpause"),
        ("unboss", "unpause"),
        ("unpose", "unpause"),
        ("un pause", "unpause"),
        ("blay", "play"),
        ("bress", "press"),
        ("but us the", "press the"),
        ("dress the", "press the"),
        ("ethiopia value", "YouTube volume"),
        ("youtube value", "YouTube volume"),
        ("value up", "volume up"),
        ("value down", "volume down"),
        ("value to", "volume to"),
        ("brace the", "press the"),
        ("blease", "please"),
        ("يوبي", "يوتيوب"),
        ("اليوتيوبي", "اليوتيوب"),
        ("تبويمة", "تبويب"),
        ("ما ينكرافت", "ماينكرافت"),
    ];
    // Only as the whole command: "both the video and the song" stays
    const WHOLE: &[(&str, &str)] = &[
        ("go buck", "go back"),
        ("go bak", "go back"),
        ("go bag", "go back"),
        ("no go back", "go back"),
        // "Press it" and "copy it" in an Arabic accent
        ("bracette", "press it"),
        ("brosit", "press it"),
        ("bracid", "press it"),
        ("brasit", "press it"),
        ("bressit", "press it"),
        ("presset", "press it"),
        ("brace it", "press it"),
        ("bras it", "press it"),
        ("bruce it", "press it"),
        ("breast it", "press it"),
        ("dress it", "press it"),
        ("kobe", "copy it"),
        ("cobit", "copy it"),
        ("لا ارجع", "ارجع"),
        ("beat again", "again"),
        ("repeat again", "again"),
    ];
    const PAUSE: &[&str] = &["vow", "browse", "both", "boss", "bose", "bows", "pose", "paws", "vows", "pours", "bause"];
    const PRESS: &[&str] = &["brus", "bruss", "bress", "brace", "pres"];
    let mut w: Vec<String> = words(text).into_iter().map(|w| w.orig).collect();
    let mut changed = false;
    let same = |a: &[String], b: &[&str]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.eq_ignore_ascii_case(b));
    for (from, to) in PARTS {
        let from: Vec<&str> = from.split(' ').collect();
        if let Some(i) = w.windows(from.len()).position(|p| same(p, &from)) {
            w.splice(i..i + from.len(), to.split(' ').map(str::to_string));
            changed = true;
        }
    }
    // "Use uh I mean choose student": only what comes after it was meant
    if let Some(p) = w.windows(2).position(|p| same(p, &["i", "mean"])).filter(|p| *p > 0 && *p < 4 && w.len() > p + 3) {
        if !w[..p].iter().any(|x| ["what", "do", "you", "know"].contains(&x.to_lowercase().as_str())) {
            w.drain(..p + 2);
            changed = true;
        }
    }
    // "No, I said open YouTube": what follows is the command
    let mut from = 0;
    if w.first().is_some_and(|x| x.eq_ignore_ascii_case("no")) {
        from = 1;
    }
    for said in [&["i", "told", "you", "to"][..], &["i", "told", "you"], &["i", "said"]] {
        if w.len() > from + said.len() && same(&w[from..from + said.len()], said) {
            let next = w[from + said.len()].to_lowercase();
            let verb = matches!(next.as_str(), "open" | "close" | "search" | "go" | "scroll" | "pause" | "unpause" | "press" | "click");
            if verb || PAUSE.contains(&next.as_str()) {
                w.drain(..from + said.len());
                changed = true;
            }
            break;
        }
    }
    let low: Vec<String> = w.iter().map(|x| x.to_lowercase()).collect();
    let low: Vec<&str> = low.iter().map(String::as_str).collect();
    let whole = match low[..] {
        [p, "the", "video"] if PAUSE.contains(&p) => Some("pause the video".to_string()),
        [p, key] if PRESS.contains(&p) && key.len() == 1 => Some(format!("press {key}")),
        _ => WHOLE.iter().find(|(a, _)| *a == low.join(" ")).map(|(_, b)| b.to_string()),
    };
    match whole {
        Some(s) => s,
        None if changed => w.join(" "),
        None => text.to_string(),
    }
}

/// Commands that are unambiguous enough to run without asking the vision model.
pub fn fast_command(goal: &str, foreground_title: &str) -> Option<FastPlan> {
    if let Some(delta) = scroll_request(goal) {
        return Some(FastPlan {
            actions: vec![Action::Scroll {
                delta,
                x: Some(500),
                y: Some(500),
            }],
            reply_ar: "تم التمرير.".into(),
            reply_en: "Scrolled.".into(),
            verify_title: None,
        });
    }
    if closes_current_tab(goal, foreground_title) {
        return Some(FastPlan {
            actions: vec![Action::Hotkey {
                keys: vec!["ctrl".into(), "w".into()],
            }],
            reply_ar: "تم إغلاق التبويب.".into(),
            reply_en: "Closed the tab.".into(),
            verify_title: None,
        });
    }
    if let Some((query, youtube)) = new_tab_query(goal) {
        let base = if youtube {
            "https://www.youtube.com/results?search_query="
        } else {
            "https://www.google.com/search?q="
        };
        return Some(FastPlan {
            actions: vec![Action::OpenUrl {
                url: format!("{base}{}", url_encode_query(&query)),
            }],
            reply_ar: format!("فتحت تبويب جديد عن: {query}"),
            reply_en: format!("Opened a new tab for: {query}"),
            verify_title: Some(query),
        });
    }
    if let Some((action, ar, en)) = shortcut(goal, foreground_title) {
        return Some(FastPlan {
            actions: vec![action],
            reply_ar: ar.into(),
            reply_en: en.into(),
            verify_title: None,
        });
    }
    if let Some(key) = press_key(goal) {
        let what = match &key {
            Action::Hotkey { keys } => keys.join("+"),
            Action::KeyPress { key } => key.clone(),
            _ => String::new(),
        };
        return Some(FastPlan {
            actions: vec![key],
            reply_ar: format!("ضغطت {what}"),
            reply_en: format!("Pressed {what}"),
            verify_title: None,
        });
    }
    if let Some((query, Place::Windows)) = find_in_place(goal) {
        return Some(FastPlan {
            actions: vec![
                Action::KeyPress { key: "win".into() },
                Action::Wait { ms: 700 },
                Action::TypeText { text: query.clone() },
            ],
            reply_ar: format!("بحثت في ويندوز عن: {query}"),
            reply_en: format!("Searched Windows for: {query}"),
            verify_title: None,
        });
    }
    let new_tab = new_tab_request(goal);
    if new_tab == Some(false) {
        // Without a browser in front the keys would go to some other program
        let action = if is_browser_title(foreground_title) {
            Action::Hotkey { keys: vec!["ctrl".into(), "t".into()] }
        } else {
            Action::OpenUrl { url: "https://www.google.com".into() }
        };
        return Some(FastPlan {
            actions: vec![action],
            reply_ar: "تم فتح تبويب جديد.".into(),
            reply_en: "Opened a new tab.".into(),
            verify_title: None,
        });
    }
    if new_tab == Some(true) {
        return Some(FastPlan {
            actions: vec![Action::OpenUrl {
                url: "https://www.youtube.com".into(),
            }],
            reply_ar: "تم فتح تبويب يوتيوب جديد.".into(),
            reply_en: "Opened a new YouTube tab.".into(),
            verify_title: None,
        });
    }
    if let Some(s) = parse_search(goal) {
        let on_youtube = is_youtube_browser_title(foreground_title);
        if s.followup || !s.simple || !(s.youtube || on_youtube) {
            return None;
        }
        let url = format!(
            "https://www.youtube.com/results?search_query={}",
            url_encode_query(&s.query)
        );
        let actions = if on_youtube && !s.new_tab {
            // Reuse the YouTube tab the user is already on
            vec![
                Action::Hotkey {
                    keys: vec!["ctrl".into(), "l".into()],
                },
                Action::TypeText { text: url },
                // Removes any inline autocomplete the browser appended
                Action::KeyPress {
                    key: "delete".into(),
                },
                Action::KeyPress {
                    key: "enter".into(),
                },
            ]
        } else {
            vec![Action::OpenUrl { url }]
        };
        return Some(FastPlan {
            actions,
            reply_ar: format!("تم البحث في يوتيوب عن: {}", s.query),
            reply_en: format!("Searched YouTube for: {}", s.query),
            verify_title: Some(s.query),
        });
    }

    let (actions, reply_ar, reply_en) = try_fast_command(goal)?;
    if let [Action::OpenApp { app }] = actions.as_slice() {
        // "open the YouTube settings" must not open Windows Settings
        const OK: &[&str] = &[
            "i", "want", "you", "can", "open", "go", "to", "show", "me", "the", "my", "windows",
            "setting", "settings", "for", "of", "this", "device", "computer", "pc", "please",
            "افتح", "ادخل", "روح", "اذهب", "الي", "لي", "علي", "الاعدادات", "اعدادات",
            "الكمبيوتر", "الجهاز", "ويندوز", "الويندوز",
        ];
        if app == "settings" && !words(goal).iter().all(|t| OK.contains(&t.norm.as_str())) {
            return None;
        }
    }
    Some(FastPlan {
        actions,
        reply_ar,
        reply_en,
        verify_title: None,
    })
}

/// True when the active window title proves that results for `query` are showing.
pub fn title_shows_query(title: &str, query: &str) -> bool {
    let flat = |s: &str| {
        words(s)
            .into_iter()
            .map(|t| t.norm)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let q = flat(query);
    !q.is_empty() && format!(" {} ", flat(title)).contains(&format!(" {q} "))
}

/// "Scroll down the terminal output" is done after one scroll: the live model went on for seven.
pub fn is_single_scroll(goal: &str) -> bool {
    let t = words(goal);
    let has = |list: &[&str]| t.iter().any(|w| list.contains(&w.norm.as_str()));
    scroll_direction(goal).is_some()
        && t.len() <= 8
        && !wants_repetition(goal)
        && !has(&["and", "then", "to", "till", "find", "see", "bottom", "top", "end", "ثم", "بعدين", "وبعدين", "الي", "اخر", "نهايه", "open", "click", "افتح", "اضغط"])
        && !t.iter().any(|w| VERBS.iter().any(|v| w.norm.strip_prefix('و') == Some(*v)))
}

/// The user explicitly asked for the same thing several times.
pub fn wants_repetition(goal: &str) -> bool {
    words(goal).iter().any(|t| {
        matches!(
            t.norm.as_str(),
            "times" | "twice" | "repeat" | "repeatedly" | "keep" | "until" | "all" | "every"
                | "each" | "مرات" | "مرتين" | "كرر" | "استمر" | "حتي" | "لين" | "كل" | "جميع"
                | "كلها"
        )
    })
}

/// Direction the user asked to scroll: 1 = up, -1 = down, `None` when not stated or ambiguous.
pub fn scroll_direction(goal: &str) -> Option<i32> {
    let t = words(goal);
    let has = |list: &[&str]| t.iter().any(|w| list.contains(&w.norm.as_str()));
    let up = has(&["up", "فوق", "لفوق", "اطلع", "للاعلي"]);
    // "نزل" alone also means download
    let down = has(&["down", "تحت", "لتحت", "انزل", "للاسفل"]) || (has(&["نزل", "نزلي"]) && has(&["الصفحه", "صفحه"]));
    match (up, down) {
        (true, false) => Some(1),
        (false, true) => Some(-1),
        _ => None,
    }
}

/// Real multi-step commands worth a separate planning call.
pub fn needs_plan(goal: &str) -> bool {
    let t = words(goal);
    let mut connectors = 0;
    for (i, tok) in t.iter().enumerate().skip(1) {
        match tok.norm.as_str() {
            "then" | "after" | "ثم" | "بعدين" | "وبعدين" | "وبعدها" => connectors += 2,
            "and" | "و" | "وافتح" | "وابحث" | "واكتب" | "وانسخ" | "واحفظ" | "واضغط" | "وشغل"
                if i + 1 < t.len() =>
            {
                connectors += 1
            }
            _ => {}
        }
    }
    connectors >= 2
}

const VERBS: &[&str] = &[
    "open", "close", "search", "type", "write", "click", "press", "scroll", "play", "pause",
    "stop", "go", "minimize", "maximize", "start", "launch", "show", "move", "find", "delete",
    "copy", "paste", "save", "select", "like", "look", "make", "put", "is", "are", "do", "what",
    "how", "افتح", "اقفل", "سكر", "اغلق", "ابحث", "دور", "اكتب", "اضغط", "انزل", "اطلع", "شغل",
    "وقف", "روح", "انسخ", "احفظ", "احذف", "امسح", "ارجع", "وش", "ايش", "كم", "هل",
];

/// A single word that is no command we know: better asked about than guessed with clicks.
pub fn unknown_word(goal: &str) -> bool {
    const KNOWN: &[&str] = &[
        "العب", "العبها", "next", "back", "skip", "continue", "previous", "undo", "redo", "refresh", "home", "yes", "no", "ok", "التالي", "السابق",
        "تخطي", "كمل", "تحت", "فوق", "تراجع", "حدث", "تحديث", "الرئيسيه", "نعم", "لا", "ايه", "تمام",
    ];
    let t = words(goal);
    let [w] = t.as_slice() else { return false };
    let w = w.norm.as_str();
    !w.contains('.') && !KNOWN.contains(&w) && !VERBS.contains(&w)
}

/// Only a trailing piece of a sentence, e.g. "on it", "for Minecraft", "in the search bar".
fn is_leading_fragment(text: &str) -> bool {
    let t = words(text);
    let Some(first) = t.first() else { return false };
    matches!(
        first.norm.as_str(),
        "in" | "on" | "for" | "from" | "with" | "about" | "في" | "علي" | "عن" | "من" | "باسم"
    ) && t.len() <= 7
        && !t.iter().enumerate().any(|(i, w)| {
            let box_word = w.norm == "search"
                && t.get(i + 1)
                    .is_some_and(|n| matches!(n.norm.as_str(), "bar" | "box"));
            VERBS.contains(&w.norm.as_str()) && !box_word
        })
}

/// The sentence stops where something is clearly still missing, e.g. "in the YouTube tab search for".
fn is_dangling(text: &str) -> bool {
    let mut t = words(text);
    // "I raise the quality to uh ..." was carried out as it stood, and made the video louder
    while t.last().is_some_and(|w| matches!(w.norm.as_str(), "uh" | "um" | "uhh" | "umm" | "ah" | "er" | "امم" | "ااه")) {
        t.pop();
    }
    let tail: Vec<&str> = t.iter().rev().take(4).rev().map(|w| w.norm.as_str()).collect();
    if matches!(tail.as_slice(), ["search", "for", "the" | "a", "song" | "video" | "word" | "name"]) {
        return true;
    }
    let Some(last) = t.last() else { return false };
    let last = last.norm.as_str();
    // "What video are you talking about?" ends like that
    let asks = t.len() > 2 && matches!(t[0].norm.as_str(), "what" | "who" | "which" | "where" | "how" | "why" | "do" | "does" | "did" | "is" | "are" | "ايش" | "وش");
    if asks && matches!(last, "for" | "to" | "with" | "from" | "about" | "called") || text.trim_end().ends_with(['?', '؟']) && t.len() > 2 {
        return false;
    }
    // "Show me the game you are talking about", "the video I asked for": the end of a whole sentence
    let told = |w: &str| matches!(w, "talking" | "talked" | "speaking" | "spoke" | "told" | "asked" | "asking" | "thinking" | "mentioned" | "looking" | "looked" | "searched" | "wanted");
    let who = |w: &str| matches!(w, "you" | "i" | "we" | "he" | "she" | "they");
    let near: Vec<&str> = t.iter().rev().skip(1).take(4).map(|w| w.norm.as_str()).collect();
    if matches!(last, "about" | "for" | "to" | "with") && near.iter().take(2).any(|w| told(w)) && near.iter().any(|w| who(w)) && t.iter().rposition(|w| who(&w.norm)).is_some_and(|at| at >= 2) {
        return false;
    }
    // "I want you to open ..." and then a pause
    if t.len() > 1 && matches!(last, "open" | "close" | "click" | "press" | "play" | "افتح" | "اقفل" | "سكر" | "اضغط" | "شغل") {
        return matches!(t[t.len() - 2].norm.as_str(), "to" | "please" | "and" | "you" | "can" | "then" | "uh" | "ابغاك" | "و" | "ممكن");
    }
    let submits = last == "وابحث" || (last == "search" && t.len() >= 2 && t[t.len() - 2].norm == "and");
    if submits && t.iter().any(|w| matches!(w.norm.as_str(), "type" | "write" | "اكتب")) {
        return false;
    }
    if matches!(
        last,
        "for" | "and" | "the" | "a" | "to" | "with" | "from" | "about" | "called" | "عن"
            | "و" | "في" | "علي" | "اسمه" | "من"
    ) {
        // "turn it on" / "zoom in" style endings are complete, so "on" and "in" are not listed
        return true;
    }
    let is_click = t
        .iter()
        .any(|w| matches!(w.norm.as_str(), "press" | "click" | "اضغط"));
    if matches!(last, "search" | "type" | "write" | "ابحث" | "اكتب" | "دور") {
        return t.len() == 1 || !is_click;
    }
    t.len() == 1
        && matches!(
            last,
            "open" | "close" | "click" | "press" | "افتح" | "اقفل" | "سكر" | "اضغط"
        )
}

/// A short command that is whole as it stands and does no harm if something was still to come: volume, pause, scrolling,
/// a key, "open Discord". Closing, searching and typing are not among them, their last words change what is meant.
pub fn is_clear_command(text: &str) -> bool {
    const OPEN_ENDED: &[&str] = &[
        "and", "then", "after", "the", "a", "new", "tab", "video", "file", "folder", "page", "window", "link", "app", "program", "game", "website", "called", "named", "it", "this", "that",
        "my", "to", "in", "on", "و", "ثم", "بعدين", "تبويب", "فيديو", "الفيديو", "ملف", "الملف", "مجلد", "المجلد", "صفحه", "الصفحه", "رابط", "الرابط", "لعبه", "اللعبه", "برنامج", "البرنامج",
        "تطبيق", "موقع", "الموقع", "في", "علي", "هذا", "هذي", "لي",
    ];
    let t = words(text);
    if t.is_empty() || t.len() > 7 || is_dangling(text) || is_leading_fragment(text) || is_question(text) || crate::plan::joined(text) {
        return false;
    }
    if matches!(t[0].norm.as_str(), "open" | "افتح") {
        return (2..=4).contains(&t.len()) && !t[1..].iter().any(|w| OPEN_ENDED.contains(&w.norm.as_str()) || VERBS.contains(&w.norm.as_str()));
    }
    use crate::system::Request;
    if let Some(r) = crate::system::parse(text) {
        return matches!(r, Request::Volume(_) | Request::Mute(_) | Request::Brightness(_) | Request::Play(_) | Request::VideoVolume(_) | Request::VideoUnmute);
    }
    let harmless = |k: &str| !matches!(k.to_lowercase().as_str(), "w" | "f4" | "delete" | "del" | "ctrl" | "alt" | "shift" | "win" | "enter");
    fast_command(text, "Google Chrome").is_some_and(|p| match p.actions.as_slice() {
        [Action::Scroll { .. }] => true,
        [Action::KeyPress { key }] => harmless(key),
        [Action::Hotkey { keys }] => keys.last().is_some_and(|k| harmless(k)),
        _ => false,
    })
}

#[derive(Debug, PartialEq)]
pub enum VoiceDecision {
    Run(String),
    /// Wait for the rest of the sentence.
    Hold(String),
}

/// "Video with the title I survived": the "open" in front was not heard.
pub fn adds_open(goal: &str) -> Option<String> {
    let t = words(goal);
    let at = usize::from(t.first().is_some_and(|w| w.norm == "the"));
    let named = t.get(at).is_some_and(|w| w.norm == "video")
        && t.iter().skip(at + 1).take(3).any(|w| matches!(w.norm.as_str(), "title" | "titled" | "called" | "named" | "name"));
    named.then(|| format!("open the {}", t[at..].iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ")))
}

/// Joins sentences that voice detection split in two.
/// `pending` is an unfinished fragment, `previous` the last command that was started; both must
/// already be limited to `VOICE_JOIN_WINDOW` by the caller.
pub fn join_voice(pending: Option<&str>, previous: Option<&str>, text: &str) -> VoiceDecision {
    let join = |a: &str| {
        format!(
            "{} {}",
            a.trim().trim_end_matches(['.', ',', '،', '…', '!', '?', '؟']),
            text.trim()
        )
    };
    let full = match (pending, previous) {
        (Some(p), _) => join(p),
        // "In video app" after "open NVIDIA app" is that name once more, heard wrong
        (None, Some(p)) if is_leading_fragment(text) && !words(p).iter().skip(1).any(|w| w.orig.len() > 3 && crate::sound::score(text, &w.orig) >= 0.8) => join(p),
        _ => text.trim().to_string(),
    };
    if is_dangling(&full) || is_leading_fragment(&full) {
        VoiceDecision::Hold(full)
    } else {
        VoiceDecision::Run(full)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_words_are_not_commands() {
        for (s, want) in [
            ("Okay, scroll down.", "scroll down."),
            ("Yes, open the first link with the Amazon on it.", "open the first link with the Amazon on it."),
            ("Okay, now open a new tab.", "open a new tab."),
            ("Again, go back.", "go back."),
            ("again 2 times", "again 2 times"),
            ("طيب الحين افتح يوتيوب", "افتح يوتيوب"),
            ("Okay.", "Okay."),
            ("yes please", "yes please"),
            ("open YouTube", "open YouTube"),
        ] {
            assert_eq!(strip_opening(s), want);
        }
    }

    #[test]
    fn only_whole_harmless_commands_end_the_silence_early() {
        for s in ["volume up", "mute", "scroll down", "pause the video", "open Discord", "open YouTube", "go back", "افتح يوتيوب", "انزل تحت", "ارفع الصوت"] {
            assert!(is_clear_command(s), "{s}");
        }
        for s in [
            "close YouTube", "close the tab", "open", "open the", "open the video", "open YouTube and", "open YouTube and search for cats", "search for cats", "type hello", "I want you to open",
            "press control", "press enter", "delete", "what is this", "", "سكر يوتيوب", "اكتب مرحبا", "افتح الفيديو", "uninstall Discord",
        ] {
            assert!(!is_clear_command(s), "{s}");
        }
    }

    #[test]
    fn half_sentences_wait_and_whole_ones_do_not() {
        let holds = |s: &str| matches!(join_voice(None, None, s), VoiceDecision::Hold(_));
        for s in ["What video are you talking about?", "video are you talking about?", "who is this from", "open YouTube", "is it open", "press play", "Show me the game you are talking about", "open the video I asked for", "click the thing I told you about"] {
            assert!(!holds(s), "{s}");
        }
        for s in ["Uh, I want you to open", "can you please close", "search for", "The", "I raise the quality to uh", "In this YouTube tab search for the song", "I want you to find videos talking about", "you can search for", "I am looking for"] {
            assert!(holds(s), "{s}");
        }
        assert_eq!(join_voice(None, Some("open YouTube"), "in a new tab"), VoiceDecision::Run("open YouTube in a new tab".into()));
        assert_ne!(join_voice(None, Some("Open NVIDIA app"), "in video app."), VoiceDecision::Run("Open NVIDIA app in video app.".into()));
        assert_eq!(adds_open("Video with the title I survived").as_deref(), Some("open the Video with the title I survived"));
        assert_eq!(adds_open("video volume up"), None);
        assert_eq!(crate::plan::described_video("open the video with the title I survived 100 days"), Some(("I survived 100 days".into(), true)));
    }

    #[test]
    fn all_windows_of_one_kind() {
        for g in ["Close all the windows folders", "Close all the file explorator windows", "close all of the folders", "close every file explorer window"] {
            let r = close_request(g).unwrap();
            assert!(r.folder && r.many && r.all && r.names.is_empty(), "{g}: {r:?}");
        }
        let r = close_request("close all the notepad windows").unwrap();
        assert!(r.all && r.names == ["notepad"]);
        for g in ["close all the windows", "close all the videos", "close all the tabs", "close the windows"] {
            assert_eq!(close_request(g), None, "{g}");
        }
        assert!(!close_request("close this window").unwrap().many);
    }

    #[test]
    fn again_means_the_last_command() {
        for (s, n) in [
            ("Again.", 1),
            ("repeat the last command one time.", 1),
            ("Repeat the last command.", 1),
            ("again please", 1),
            ("one more time", 1),
            ("do it again 3 times", 3),
            ("Now I told you again that mean do the last command one more time.", 1),
            ("مرة ثانية", 1),
            ("كرر آخر أمر", 1),
            ("أعد الأمر الأخير مرتين", 2),
            ("سو نفس الشي", 1),
        ] {
            assert_eq!(parse_repeat(s), Some(n), "{s}");
        }
        for s in ["go back", "play again", "do it", "open the last one", "scroll down 3 times", "افتح الفيديو مرة ثانية", "سويها", "3 times", "what was the last command?"] {
            assert_eq!(parse_repeat(s), None, "{s}");
        }
    }

    #[test]
    fn a_thought_that_is_the_command() {
        for s in ["search for Minecraft", "Go to the search bar and type Minecraft", "click on the search bar and type 'minecraft'", "open a new browser tab"] {
            assert_eq!(plain_command(s).as_deref(), Some(s));
        }
        for s in ["click on the plus icon to add a new profile", "click on the search box", "The screen shows YouTube"] {
            assert_eq!(plain_command(s), None, "{s}");
        }
    }

    const YT: &str = "Funny cats - YouTube - Google Chrome";

    fn q(goal: &str) -> Option<String> {
        parse_search(goal).map(|s| s.query)
    }

    #[test]
    fn search_queries_from_real_phrases() {
        for (goal, want) in [
            ("and the YouTube tab search for grant", "grant"),
            ("Search for grant.", "grant"),
            ("and the search bar search for Minecraft.", "Minecraft"),
            ("Open YouTube and search for Minecraft", "Minecraft"),
            ("search YouTube for lo-fi music", "lo-fi music"),
            ("في شريط البحث حق يوت ويب ابحث عن ماين كرافت", "ماين كرافت"),
            ("ابحث في اليوتيوب عن أغاني هادئة", "أغاني هادئة"),
            ("type Minecraft in the search bar", "Minecraft"),
            ("ابحث عن ماينكرافت في اليوتيوب", "ماينكرافت"),
        ] {
            assert_eq!(q(goal).as_deref(), Some(want), "{goal}");
        }
        assert_eq!(q("press the search button"), None);
        assert_eq!(q("the youtube tab search for"), None);
        assert_eq!(q("type hello in notepad"), None);
        let s = parse_search("search for minecraft and open the second video").unwrap();
        assert!(s.followup && s.query == "minecraft");
    }

    #[test]
    fn misheard_commands_from_the_log() {
        for (heard, meant) in [
            ("both the video.", "pause the video"),
            ("I told you both the video.", "pause the video"),
            ("Open your tube in a new tab.", "Open YouTube in a new tab"),
            ("Open your YouTube and a new tab.", "Open YouTube in a new tab"),
            ("Open YouTube and in your tab", "Open YouTube in a new tab"),
            ("No, I said open YouTube.", "open YouTube"),
            ("and this youtube tab search for high tail", "and this youtube tab search for Hytale"),
            ("go back and choose continue as a ghost", "go back and choose continue as a guest"),
            ("Go Buck!", "go back"),
            ("beat again.", "again"),
            ("Google Chrome tap.", "Google Chrome tab"),
            ("Brus E.", "press e"),
            // Right as they are
            ("Open the video.", "Open the video."),
            ("download both the video and the song", "download both the video and the song"),
            ("I told you that before", "I told you that before"),
            ("search for ghost stories", "search for ghost stories"),
            ("افتح الفيديو الثاني", "افتح الفيديو الثاني"),
        ] {
            assert_eq!(fix_heard(heard), meant);
        }
    }

    #[test]
    fn desktop_commands_leave_game_mode() {
        for g in ["Open YouTube in a new tab", "افتح كروم", "search for cats in the browser", "close this tab"] {
            assert!(leaves_game(g), "{g}");
        }
        for g in ["open the inventory", "go to the tree", "press e", "play the game", "اكسر الشجر"] {
            assert!(!leaves_game(g), "{g}");
        }
    }

    #[test]
    fn fast_commands() {
        let first = |g: &str, t: &str| fast_command(g, t).map(|p| p.actions[0].summary());
        for g in [
            "Open a new YouTube tab.",
            "open YouTube in a new tab",
            "افتح تبويب يوت يوب جديد",
            "ابغاك تفتح تبويب يوتيوب جديد",
        ] {
            assert_eq!(first(g, "").as_deref(), Some("open_url(https://www.youtube.com)"), "{g}");
        }
        assert!(first("close the new youtube tab", "").is_none());
        assert_eq!(first("افتح تبويب جديد", YT).as_deref(), Some("hotkey(ctrl+t)"));
        assert_eq!(first("open a new tab", "Notepad").as_deref(), Some("open_url(https://www.google.com)"));
        assert_eq!(first("Open a new Google Chrome tab", YT).as_deref(), Some("hotkey(ctrl+t)"));
        assert_eq!(first("انزل تحت شوي في الصفحة", "").as_deref(), Some("scroll(-3)"));
        assert_eq!(first("نزل تحت", "").as_deref(), Some("scroll(-5)"));
        assert_eq!(first("نزل الصفحة شوي", "").as_deref(), Some("scroll(-3)"));
        assert_eq!((scroll_request("نزل"), scroll_request("نزل اللعبه"), scroll_request("نزل تحت الفيديو")), (None, None, None));
        assert_eq!(first("scroll up", "").as_deref(), Some("scroll(5)"));
        assert!(first("scroll down until you see comments", "").is_none());
        assert_eq!(first("اقفل التبويب", YT).as_deref(), Some("hotkey(ctrl+w)"));
        assert_eq!(first("Close the YouTube tab", YT).as_deref(), Some("hotkey(ctrl+w)"));
        assert!(first("Close the YouTube tab", "Docs - Google Chrome").is_none());
        assert!(first("close the YouTube tab and leave the others tab open", YT).is_none());
        assert!(first("اقفل التبويب", "Notepad").is_none());
        // On YouTube already: reuse the tab, otherwise open results in a new one
        assert_eq!(first("search for grant", YT).as_deref(), Some("hotkey(ctrl+l)"));
        assert!(first("search youtube for grant", "Desktop")
            .unwrap()
            .ends_with("search_query=grant)"));
        // Not YouTube, or more work to do: leave it to the model
        assert!(first("search for grant", "Docs - Google Chrome").is_none());
        assert!(first("search google for grant", YT).is_none());
        assert!(first("search youtube for x and open the second video", YT).is_none());
        assert!(first("open the youtube settings", YT).is_none());
        assert_eq!(first("افتح الإعدادات", "").as_deref(), Some("open_app(settings)"));
        assert!(!is_youtube_browser_title("YouTube.rs - Visual Studio Code"));
    }

    #[test]
    fn title_check() {
        assert!(title_shows_query("grant - YouTube - Google Chrome", "Grant"));
        assert!(title_shows_query("(3) أغاني هادئة - YouTube", "اغاني هادئه"));
        assert!(!title_shows_query("YouTube - Google Chrome", "grant"));
    }

    #[test]
    fn split_voice_from_log_is_joined() {
        use VoiceDecision::*;
        let hold = |t: &str| match join_voice(None, None, t) {
            Hold(s) => s,
            Run(s) => panic!("should wait: {s}"),
        };
        for (a, b, want) in [
            ("the youtube tab search for", "Grant.", "the youtube tab search for Grant."),
            ("and the search bar search", "for Minecraft.", "and the search bar search for Minecraft."),
            ("in the YouTube app.", "Search for grant.", "in the YouTube app Search for grant."),
            ("close", "the YouTube tab", "close the YouTube tab"),
            ("ابحث عن", "ماينكرافت", "ابحث عن ماينكرافت"),
        ] {
            let p = hold(a);
            assert_eq!(join_voice(Some(&p), None, b), Run(want.into()));
        }
        assert_eq!(
            join_voice(None, Some("Open the video with the car"), "on it."),
            Run("Open the video with the car on it.".into())
        );
        for ok in ["Open YouTube", "scroll down", "press search", "افتح يوتيوب", "How old are you?"] {
            assert_eq!(join_voice(None, Some("x"), ok), Run(ok.into()));
        }
    }

    #[test]
    fn speech_during_a_long_task() {
        for n in ["Uh...", "umm", "you", "Now in this...", "thank you", "one profile."] {
            assert!(!looks_like_command(n), "{n}");
        }
        assert!(looks_like_command("open youtube") && looks_like_command("طيب افتح المفكرة"));
        assert!(stops_long_task("خلاص وقف اللعب") && stops_long_task("stop playing now"));
        assert!(!stops_long_task("open youtube"));
        assert!(is_filler_speech("Uh...") && !is_filler_speech("open"));
    }

    #[test]
    fn lines_by_number_or_words() {
        use LineQuery::*;
        assert_eq!(parse_line("select the line with bananas"), Some((Containing("bananas".into()), true)));
        assert_eq!(parse_line("حدد السطر اللي فيه كلمة موز"), Some((Containing("موز".into()), true)));
        assert_eq!(parse_line("حدد بخط على السطر اللي فيه موز"), Some((Containing("موز".into()), false)));
        assert_eq!(parse_line("وين السطر الثالث؟"), Some((Number(3), false)));
        assert_eq!(parse_line("select line 12"), Some((Number(12), true)));
        assert_eq!(parse_line("highlight the second line"), Some((Number(2), true)));
        for g in ["draw a line under the title", "open the line app", "حط خط على العنوان", "select all"] {
            assert_eq!(parse_line(g), None, "{g}");
        }
    }

    #[test]
    fn keys_held_together() {
        let c = |g: &str| match parse_combo(g) {
            Some(a) => a.summary(),
            None => "-".into(),
        };
        assert_eq!(c("hold w and shift for 3 seconds"), "together(w+shift 3000ms)");
        assert_eq!(c("اضغط w و شفت مع بعض 5 ثواني"), "together(w+shift 5000ms)");
        assert_eq!(c("امش واقفز"), "together(w+space 1000ms)");
        assert_eq!(c("walk left and jump"), "together(w+a+space 1000ms)");
        assert_eq!(c("اركض 3 ثواني"), "together(w+shift 3000ms)");
        assert_eq!(c("اضغط كليك يسار مطول"), "together(mouse_left 2000ms)");
        assert_eq!(c("hold left click for 4 seconds"), "together(mouse_left 4000ms)");
        assert_eq!(c("press e"), "together(e 300ms)");
        for g in [
            "press ctrl+c",
            "press enter",
            "press left",
            "click the left button on the page",
            "امش الى الشجرة",
            "run chrome",
            "go back",
            "يمين",
            "اضغط زر الحفظ",
            "3 seconds",
        ] {
            assert_eq!(c(g), "-", "{g}");
        }
    }

    #[test]
    fn start_buttons_of_games() {
        assert!(["Start", "Restart", "Play again", "ابدأ", "إعادة"].iter().all(|l| starts_game(l)));
        assert!(!["Start menu", "ابدأ القائمة", "Play video about cats", ""].iter().any(|l| starts_game(l)));
    }

    #[test]
    fn one_scroll_is_enough() {
        for g in ["Scroll down the terminal output", "scroll up in this window", "انزل تحت شوي"] {
            assert!(is_single_scroll(g), "{g}");
        }
        for g in ["scroll down to the bottom", "keep scrolling down", "scroll down until you find the shoes", "scroll down and open the last video", "download the file", "انزل تحت وافتح الرابط"] {
            assert!(!is_single_scroll(g), "{g}");
        }
    }

    #[test]
    fn pointing_and_confirming() {
        use crate::mark::Shape;
        let w = |g: &str| parse_where(g);
        assert_eq!(w("where is the save button?"), Some(("save button".into(), None)));
        assert_eq!(w("وين ملف التقرير؟"), Some(("ملف التقرير".into(), None)));
        assert_eq!(w("حط دائرة على زر البحث"), Some(("زر البحث".into(), Some(Shape::Circle))));
        assert_eq!(w("draw an arrow at the blue circle").map(|x| x.1), Some(Some(Shape::Arrow)));
        assert_eq!(w("أشر لي على الإعدادات بسهم"), Some(("الإعدادات".into(), Some(Shape::Arrow))));
        assert_eq!(w("where is the red circle?"), Some(("red circle".into(), None)));
        assert_eq!(w("وين المربع الأخضر"), Some(("المربع الأخضر".into(), None)));
        assert_eq!(w("draw a box around the red circle"), Some(("red circle".into(), Some(Shape::Square))));
        for g in ["draw a circle", "open the file", "where are you", "put it in the folder", "حدد الكل", "حدد الكلام من واحد الى ثلاثة"] {
            assert_eq!(w(g), None, "{g}");
        }
        assert!(bare_answer("لا") && bare_answer("Yes.") && !bare_answer("no, open it") && !bare_answer(""));
        for y in ["yes", "إيه", "نعم هذا هو", "Yes, that's it.", "صح"] {
            assert_eq!(yes_or_no(y), Some(true), "{y}");
        }
        for n in ["no", "لا", "مو هذا", "No, the next one", "No, it's not the second one.", "لا اللي بعده"] {
            assert_eq!(yes_or_no(n), Some(false), "{n}");
        }
        for o in ["open youtube", "no open the other file", "اي ملف افتح"] {
            assert_eq!(yes_or_no(o), None, "{o}");
        }
    }

    #[test]
    fn selecting_text_by_its_words() {
        let sel = |g: &str| parse_select_text(g).map(|s| (s.from, s.to.unwrap_or_default(), s.then));
        assert_eq!(sel("select from apples to oranges"), Some(("apples".into(), "oranges".into(), None)));
        assert_eq!(sel("حدد على الكلام من قال أحمد إلى كبيرة"), Some(("قال أحمد".into(), "كبيرة".into(), None)));
        assert_eq!(sel("انسخ من كلمة واحد الى ثلاثة"), Some(("واحد".into(), "ثلاثة".into(), Some("c"))));
        assert_eq!(sel("select the word bananas"), Some(("bananas".into(), String::new(), None)));
        for g in ["select the red button", "انسخ الملف", "حدد الكل", "select all", "copy it"] {
            assert_eq!(sel(g), None, "{g}");
        }
    }

    #[test]
    fn spoken_shortcuts_and_typing() {
        let run = |g: &str, t: &str| fast_command(g, t).map(|p| p.actions[0].summary());
        assert_eq!(run("save it", "a - Notepad").as_deref(), Some("hotkey(ctrl+s)"));
        assert_eq!(run("قص", "a - Notepad").as_deref(), Some("hotkey(ctrl+x)"));
        assert_eq!(run("refresh the page", YT).as_deref(), Some("key(f5)"));
        assert_eq!(run("ارجع", YT).as_deref(), Some("hotkey(alt+left)"));
        assert_eq!(run("go back and continue as a ghost", YT), None);
        assert_eq!(text_to_type("type hello world").as_deref(), Some("hello world"));
        assert_eq!(text_to_type("type Ahmed in the Name box"), None);
        let g = "Now, in this YouTube tab, go to the search bar and type \"minecraft and search\".";
        assert!(!is_dangling(g));
        assert_eq!(q(g).as_deref(), Some("minecraft"));
    }

    #[test]
    fn planning_and_repetition() {
        assert!(!needs_plan("and the YouTube tab search for grant"));
        assert!(!needs_plan("open youtube and search for minecraft"));
        assert!(needs_plan("open youtube then search for minecraft"));
        assert!(needs_plan("افتح يوتيوب وابحث عن قطط وافتح اول فيديو"));
        assert!(wants_repetition("اضغط ثلاث مرات"));
        assert_eq!(scroll_direction("scroll down a little"), Some(-1));
        assert_eq!(scroll_direction("اطلع فوق شوي"), Some(1));
        assert_eq!(scroll_direction("open youtube"), None);
        assert!(!wants_repetition("open a new youtube tab"));
    }

    #[test]
    fn questions_are_answered_and_not_clicked() {
        for q in ["what is on my screen?", "وش اللي على الشاشة؟", "how many tabs are open", "هل فيه رسالة جديدة"] {
            assert!(is_question(q), "{q}");
        }
        for c in ["open youtube", "هل تقدر تفتح يوتيوب", "وش رايك تفتح يوتيوب", "click the green square"] {
            assert!(!is_question(c), "{c}");
        }
        assert!(is_question(&reported_commands("The user asked what is on the screen.")[0]));
    }

    #[test]
    fn one_click_and_typing_commands() {
        assert!(is_single_click("click the green square"));
        assert!(is_single_click("اضغط على زر الإرسال"));
        assert!(!is_single_click("click the box and type hello"));
        assert!(!is_single_click("click it three times"));
        assert!(!is_single_click("اضغط على الخانة واكتب مرحبا"));
        let (text, field) = parse_type_into("type Ahmed in the Name box").unwrap();
        assert_eq!((text.as_str(), field.join(" ").as_str()), ("Ahmed", "name"));
        let (text, field) = parse_type_into("اكتب أحمد علي في خانة الاسم").unwrap();
        assert_eq!((text.as_str(), field.join(" ").as_str()), ("أحمد علي", "الاسم"));
        assert_eq!(parse_type_into("write I live in Riyadh"), None);
        assert_eq!(parse_type_into("type hello"), None);
    }

    #[test]
    fn searches_inside_folders_and_files() {
        let at = |g: &str| find_in_place(g).map(|(q, p)| (q, p));
        let want = |q: &str, p| Some((q.to_string(), p));
        assert_eq!(at("ابحث عن notes في المجلد"), want("notes", Place::Folder));
        assert_eq!(at("ابحث في المجلد عن التقرير"), want("التقرير", Place::Folder));
        assert_eq!(at("find report in this folder"), want("report", Place::Folder));
        assert_eq!(at("ابحث عن كلمة bananas في الملف"), want("bananas", Place::File));
        assert_eq!(at("search the file for bananas"), want("bananas", Place::File));
        assert_eq!(at("ابحث في شريط ويندوز عن الرسام"), want("الرسام", Place::Windows));
        assert_eq!(at("ابحث عن الرسام في شريط المهام"), want("الرسام", Place::Windows));
        assert_eq!(at("search for minecraft in the desktop search bar"), want("minecraft", Place::Windows));
        assert_eq!(at("search for grant on youtube"), None);
        assert_eq!(at("ابحث عن قطط في قوقل"), None);
    }

    #[test]
    fn named_keys_are_pressed_directly() {
        let key = |g: &str| press_key(g).map(|a| a.summary());
        assert_eq!(key("اضغط escape").as_deref(), Some("key(esc)"));
        assert_eq!(key("press the enter key").as_deref(), Some("key(enter)"));
        assert_eq!(key("press ctrl+s").as_deref(), Some("hotkey(ctrl+s)"));
        assert_eq!(key("press alt+f4"), None);
        assert_eq!(key("اضغط على زر الإرسال"), None);
        assert_eq!(key("press the Save button"), None);
        assert!(close_request("اقفل المجلد").unwrap().folder);
        assert!(!close_request("اقفل الملف").unwrap().folder);
    }

    #[test]
    fn programs_are_recognised_in_both_languages() {
        let is = |goal: &str, title: &str, exe: &str| {
            names_window(&close_request(goal).unwrap().names, title, exe)
        };
        // Real failure: the window is called "الحاسبة"
        assert!(is("close the calculator", "الحاسبة", "applicationframehost"));
        assert!(is("اقفل الحاسبة", "Calculator", "applicationframehost"));
        assert!(is("close chrome", "علامة تبويب جديدة", "chrome"));
        assert!(is("close the browser", "YouTube", "msedge"));
        assert!(!is("close the calculator", "Advisor Opus — Claude", "claude"));
        // The user's own: it had to ask "do you mean taskmgr?"
        assert!(is("Close the Task Manager.", "إدارة المهام", "taskmgr"));
        assert!(is("اقفل مدير المهام", "Task Manager", "taskmgr"));
        assert!(is("Use your mouse to close Task Manager", "Task Manager", "taskmgr"));
        assert!(!is("close the device manager", "Task Manager", "taskmgr"));
        for g in ["Close the folders.", "close them", "اقفل الملفات", "سكرهم"] {
            let r = close_request(g).unwrap();
            assert!(r.many && r.names.is_empty(), "{g}");
        }
        assert!(!close_request("close it").unwrap().many);
        assert_eq!(close_request("close the popup"), None);
        for g in ["shut down the computer", "shut down the pc in one hour", "اقفل الجهاز بعد ساعة"] {
            assert_eq!(close_request(g), None, "{g}");
        }
    }

    #[test]
    fn searches_from_the_log_need_no_model() {
        let run = |g: &str| {
            fast_command(g, "علامة تبويب جديدة - Google Chrome")
                .map(|p| p.actions.iter().map(|a| a.summary()).collect::<Vec<_>>().join(" "))
        };
        assert_eq!(
            run("open a new tab for minecraft in the browser").unwrap(),
            "open_url(https://www.google.com/search?q=minecraft)"
        );
        assert_eq!(
            run("افتح تبويب جديد عن القطط في يوتيوب").unwrap().split("search_query=").count(),
            2
        );
        assert_eq!(
            run("search for minecraft in the desktop search bar").unwrap(),
            "key(win) wait(700ms) type(\"minecraft\")"
        );
        assert_eq!(run("open a new tab for youtube").unwrap(), "open_url(https://www.youtube.com)");
        assert_eq!(run("open a new tab").unwrap(), "hotkey(ctrl+t)");
    }

    #[test]
    fn close_commands_from_the_log() {
        let c = |g: &str| close_request(g).map(|r| (r.names.join(" "), r.file, r.window));
        assert_eq!(c("Now close the file."), Some(("".into(), true, false)));
        assert_eq!(c("Close the file, it didn't close it."), Some(("".into(), true, false)));
        assert_eq!(c("close the folder v"), Some(("v".into(), true, false)));
        assert_eq!(c("close Steam"), Some(("steam".into(), false, false)));
        assert_eq!(c("طيب اقفل الملف"), Some(("".into(), true, false)));
        assert_eq!(c("سكر النافذة"), Some(("".into(), false, true)));
        assert_eq!(c("اقفله"), Some(("".into(), false, false)));
        for g in ["close this tab", "open the file", "close it and open steam", "close all windows", "how do I close it"] {
            assert_eq!(c(g), None, "{g}");
        }
    }

    #[test]
    fn numbers_on_the_screen_are_answered() {
        for (g, n) in [
            ("Two.", 2), ("number three", 3), ("The second one.", 2), ("Number to", 2), ("for", 4), ("one", 1), ("the first one", 1),
            ("click number 5", 5), ("رقم ٣", 3), ("الثاني", 2), ("اختار رقم 4", 4), ("واحد", 1),
        ] {
            assert_eq!(pick_number(g), Some(n), "{g}");
        }
        for g in ["go back", "open two tabs", "no", "yes", "one or two", "for me please", "none"] {
            assert_eq!(pick_number(g), None, "{g}");
        }
    }

    #[test]
    fn wrong_clicks_are_noticed() {
        for g in ["No, go back, not that button.", "No, go back, not that button. You need to learn.", "wrong button", "لا مو هذا", "ارجع مو هذا الزر"] {
            assert!(wrong_click(g), "{g}");
        }
        for g in ["go back", "no, you should press the red one", "not that one, click staff", "open the wrong turn movie"] {
            assert!(!wrong_click(g), "{g}");
        }
        assert_eq!(fix_heard("No go back."), "go back");
        assert_eq!(fix_heard("Use uh I mean choose student."), "choose student");
        assert_eq!(fix_heard("do you know what I mean by that"), "do you know what I mean by that");
    }

    #[test]
    fn commands_are_read_from_voice_model_reports() {
        let first = |t: &str| reported_commands(t).into_iter().next().unwrap_or_default();
        assert_eq!(
            first("The user said 'Now close the file.' The file explorer window is open, so I will click the close button."),
            "Now close the file."
        );
        assert_eq!(
            first("User said 'Close the file, it didn't close it.'"),
            "Close the file, it didn't close it."
        );
        assert_eq!(first("The user asked to open the folder 'V'"), "open the folder 'v'");
        assert_eq!(
            reported_commands("The user said 'the file v' — they want to open the file named 'v' on the desktop."),
            ["the file v", "open the file named 'v' on the desktop"]
        );
        assert!(reported_commands("I see the browser").is_empty());
    }
}
