//! Turns a long command into separate steps without a model call:
//! "open notepad, type hello then save it", "scroll down every 5 seconds for 2 minutes",
//! "play the game until I say stop".

use crate::intent::{is_plain_search, is_question, words, Word};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Step {
    pub text: String,
    /// Played in game mode until stopped (or until `total` is over).
    pub game: bool,
    pub times: Option<u32>,
    pub every: Option<Duration>,
    pub total: Option<Duration>,
    /// "until I say stop"
    pub endless: bool,
    /// Do it once, then only wait: "play the video for 5 minutes".
    pub hold: bool,
    /// Nothing to do but wait.
    pub wait: Option<Duration>,
}

impl Step {
    pub fn repeats(&self) -> bool {
        !self.hold && (self.endless || self.times.is_some() || self.every.is_some() || self.total.is_some())
    }
}

/// Whether the plan needs more than one plain run of the agent.
pub fn is_long(plan: &[Step]) -> bool {
    plan.len() > 1
        || plan.first().is_some_and(|s| s.game || s.hold || s.wait.is_some() || s.repeats())
}

const MAX_STEPS: usize = 30;
const BREAK: &str = "¶";

/// Verbs that can begin a new step, each with the form the rest of the program understands.
fn step_verb(w: &str) -> Option<&str> {
    const EN: &[&str] = &[
        "open", "close", "search", "type", "write", "click", "press", "scroll", "play", "pause", "go",
        "minimize", "maximize", "launch", "select", "choose", "draw", "erase", "copy", "paste", "save", "delete", "wait",
        "find", "watch", "refresh", "drag", "download", "send", "keep", "repeat", "stop", "return", "cut", "undo",
    ];
    const AR: &[&str] = &[
        "افتح", "اقفل", "سكر", "اغلق", "ابحث", "دور", "اكتب", "اضغط", "انزل", "اطلع", "شغل", "وقف",
        "روح", "انسخ", "الصق", "احفظ", "احفظه", "احذف", "امسح", "ارجع", "انتظر", "استني", "اختار", "اختر", "ارسم",
        "حدد", "ادخل", "العب", "حمل", "ارسل", "استمر", "اسحب", "انقل", "حدث", "كرر", "اقفله", "سكره",
        "افتحه", "شغله", "العبها", "قص", "قصه", "انسخه", "الصقه", "تراجع",
    ];
    const FORMS: &[(&str, &str)] = &[
        ("تفتح", "افتح"), ("يفتح", "افتح"), ("تبحث", "ابحث"), ("يبحث", "ابحث"), ("تكتب", "اكتب"),
        ("يكتب", "اكتب"), ("تضغط", "اضغط"), ("يضغط", "اضغط"), ("تشغل", "شغل"), ("يشغل", "شغل"),
        ("تقفل", "اقفل"), ("يقفل", "اقفل"), ("تسكر", "سكر"), ("يسكر", "سكر"), ("تنزل", "انزل"),
        ("ينزل", "انزل"), ("تلعب", "العب"), ("يلعب", "العب"), ("تنتظر", "انتظر"), ("ينتظر", "انتظر"),
        ("تستمر", "استمر"), ("يستمر", "استمر"), ("تحفظ", "احفظ"), ("يحفظ", "احفظ"), ("ترجع", "ارجع"),
        ("يرجع", "ارجع"), ("تختار", "اختار"), ("تروح", "روح"), ("يروح", "روح"),
    ];
    if EN.contains(&w) || AR.contains(&w) {
        return Some(w);
    }
    FORMS.iter().find(|f| f.0 == w).map(|f| f.1)
}

pub fn number(w: &str) -> Option<f32> {
    let latin: String = w
        .chars()
        .map(|c| match c {
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            c => c,
        })
        .collect();
    if let Ok(n) = latin.parse::<f32>() {
        return (n > 0.0 && n < 100_000.0).then_some(n);
    }
    Some(match w {
        "a" | "an" | "one" | "واحد" | "واحده" => 1.0,
        "two" | "اثنين" | "ثنتين" => 2.0,
        "three" | "ثلاث" | "ثلاثه" => 3.0,
        "four" | "اربع" | "اربعه" => 4.0,
        "five" | "خمس" | "خمسه" => 5.0,
        "six" | "ست" | "سته" => 6.0,
        "seven" | "سبع" | "سبعه" => 7.0,
        "eight" | "ثمان" | "ثمانيه" => 8.0,
        "nine" | "تسع" | "تسعه" => 9.0,
        "ten" | "عشر" | "عشره" => 10.0,
        "fifteen" | "خمسطعش" => 15.0,
        "twenty" | "عشرين" => 20.0,
        "thirty" | "ثلاثين" => 30.0,
        "forty" | "اربعين" => 40.0,
        "fifty" | "خمسين" => 50.0,
        "sixty" | "ستين" => 60.0,
        "seventy" | "سبعين" => 70.0,
        "eighty" | "ثمانين" => 80.0,
        "ninety" | "تسعين" => 90.0,
        "half" | "نص" | "نصف" => 0.5,
        _ => return None,
    })
}

/// Seconds in a unit; the Arabic dual already contains its number.
fn unit(w: &str) -> Option<(f32, bool)> {
    Some(match w {
        "second" | "seconds" | "sec" | "secs" | "ثانيه" | "ثواني" | "ثوان" => (1.0, false),
        "minute" | "minutes" | "min" | "mins" | "دقيقه" | "دقايق" | "دقائق" => (60.0, false),
        "hour" | "hours" | "ساعه" | "ساعات" => (3600.0, false),
        "ثانيتين" => (2.0, true),
        "دقيقتين" => (120.0, true),
        "ساعتين" => (7200.0, true),
        _ => return None,
    })
}

/// Reads "5 minutes", "minute", "half an hour", "دقيقتين" at `at`. Returns it and the words used.
pub(crate) fn duration_at(t: &[Word], at: usize) -> Option<(Duration, usize)> {
    let w = |i: usize| t.get(at + i).map(|w| w.norm.as_str()).unwrap_or("");
    let secs = |s: f32| Duration::from_millis((s * 1000.0) as u64);
    if let Some((s, _)) = unit(w(0)) {
        return Some((secs(s), 1));
    }
    let n = number(w(0))?;
    if let Some((s, false)) = unit(w(1)) {
        return Some((secs(n * s), 2));
    }
    if w(0) == "half" && matches!(w(1), "a" | "an") {
        return unit(w(2)).map(|(s, _)| (secs(n * s), 3));
    }
    None
}

/// Finds `lead` + duration, removes it and returns the duration.
fn take_duration(t: &mut Vec<Word>, leads: &[&str], only_at_edges: bool) -> Option<Duration> {
    for i in 0..t.len() {
        if !leads.contains(&t[i].norm.as_str()) {
            continue;
        }
        if let Some((d, n)) = duration_at(t, i + 1) {
            // "search for 10 minute abs" is not a duration
            if only_at_edges && i != 0 && i + 1 + n != t.len() {
                continue;
            }
            t.drain(i..i + 1 + n);
            return Some(d);
        }
    }
    None
}

fn take_times(t: &mut Vec<Word>) -> Option<u32> {
    if let Some(p) = t.iter().position(|w| matches!(w.norm.as_str(), "twice" | "مرتين")) {
        t.remove(p);
        return Some(2);
    }
    let p = t.iter().position(|w| matches!(w.norm.as_str(), "times" | "مرات" | "مره"))?;
    let n = number(&t.get(p.checked_sub(1)?)?.norm)?;
    if n < 2.0 {
        return None;
    }
    t.drain(p - 1..=p);
    Some((n as u32).min(1000))
}

/// "until I say stop", "لين أقول لك وقف", "بدون توقف": removed from the text.
fn take_endless(t: &mut Vec<Word>) -> bool {
    const PHRASES: &[&[&str]] = &[
        &["without", "stopping"], &["don't", "stop"], &["dont", "stop"], &["do", "not", "stop"],
        &["never", "stop"], &["nonstop"], &["non-stop"], &["non", "stop"], &["forever"],
        &["بدون", "توقف"], &["بدون", "ما", "توقف"], &["ولا", "توقف"], &["وما", "توقف"],
        &["لا", "توقف"], &["باستمرار"], &["بلا", "توقف"],
    ];
    let mut found = false;
    for p in PHRASES {
        while let Some(i) = (0..t.len()).find(|i| {
            t.len() >= i + p.len() && p.iter().zip(&t[*i..]).all(|(a, b)| *a == b.norm)
        }) {
            t.drain(i..i + p.len());
            found = true;
        }
    }
    // "until / لين ... stop": the user decides when it ends
    if let Some(i) = t.iter().position(|w| matches!(w.norm.as_str(), "until" | "till" | "لين" | "حتي" | "لحد")) {
        let user_stops = t[i..].iter().take(8).any(|w| {
            matches!(w.norm.as_str(), "stop" | "وقف" | "توقف" | "اوقفك" | "اوقف" | "خلاص" | "قف" | "بس")
        });
        if user_stops {
            t.truncate(i);
            found = true;
        }
    }
    found
}

fn base_form(w: &str) -> String {
    match w {
        "typing" => "type".into(),
        "writing" => "write".into(),
        "closing" => "close".into(),
        _ => w.strip_suffix("ing").unwrap_or(w).to_string(),
    }
}

/// "keep scrolling", "استمر انزل": returns true and leaves the plain command.
fn take_keep(t: &mut Vec<Word>) -> bool {
    let Some(p) = t.iter().position(|w| {
        matches!(w.norm.as_str(), "keep" | "استمر" | "تستمر" | "يستمر" | "كرر" | "repeat" | "واصل")
    }) else {
        return false;
    };
    if p > 2 {
        return false;
    }
    match t.get(p + 1).map(|w| w.norm.clone()) {
        Some(next) if t[p].norm == "keep" => {
            if !next.ends_with("ing") {
                return false; // "keep the changes"
            }
            t[p + 1].orig = base_form(&next);
            t[p + 1].norm = base_form(&next);
        }
        Some(_) => {}
        None => return false,
    }
    t.drain(..=p);
    while t.first().is_some_and(|w| matches!(w.norm.as_str(), "في" | "انك" | "انه" | "علي")) {
        t.remove(0);
    }
    true
}

fn is_game_word(w: &str) -> bool {
    matches!(
        w,
        "game" | "games" | "chess" | "snake" | "tetris" | "solitaire" | "2048" | "minesweeper"
            | "لعبه" | "اللعبه" | "العاب" | "شطرنج" | "سوليتير"
    )
}

/// "Play the game", "العب": something to keep playing, not a video or a song.
pub fn is_game_goal(goal: &str, game_was_mentioned: bool) -> bool {
    let t = words(goal);
    let has = |list: &[&str]| t.iter().any(|w| list.contains(&w.norm.as_str()));
    if has(&[
        "video", "song", "music", "youtube", "clip", "movie", "فيديو", "الفيديو", "فديو", "الفديو",
        "اغنيه", "الاغنيه", "مقطع", "المقطع", "يوتيوب", "اليوتيوب",
    ]) {
        return false;
    }
    let Some(first) = t.iter().find(|w| {
        !matches!(
            w.norm.as_str(),
            "please" | "ok" | "okay" | "now" | "can" | "you" | "i" | "want" | "to" | "just" | "طيب"
                | "ابغاك" | "ابيك" | "ممكن" | "الحين" | "يلا" | "keep" | "استمر"
        )
    }) else {
        return false;
    };
    match first.norm.as_str() {
        "العب" | "تلعب" | "يلعب" | "العبها" | "كملها" => true,
        "play" | "playing" => {
            game_was_mentioned || t.iter().any(|w| is_game_word(&w.norm)) || t.len() == 1
        }
        _ => false,
    }
}

/// A long command as the separate jobs it is made of: "search for Amazon and open the page, then play a song on YouTube,
/// then copy a file". Each is understood by itself: all at once the model has room for six steps only, and a copy at the
/// end was taken for the whole command. Empty when it is one job.
pub fn jobs(goal: &str) -> Vec<String> {
    let steps = plan(goal);
    let copies = |s: &str| crate::files::parse(s).is_some_and(|c| c.sure);
    let pastes = |s: &str| words(s).iter().any(|w| matches!(w.norm.as_str(), "paste" | "put" | "الصق" | "الصقه" | "الصقها" | "حطه" | "حطها"));
    let copy_and_more = steps.iter().any(|s| copies(&s.text)) && steps.iter().any(|s| !copies(&s.text) && !pastes(&s.text) && !only_goes(&s.text));
    if steps.iter().any(|s| s.game || s.hold || s.repeats()) || steps.len() < 4 && !copy_and_more {
        return Vec::new();
    }
    // First where the user said "then"
    let mut parts: Vec<Vec<&str>> = vec![Vec::new()];
    let mut quoted = false;
    let all: Vec<&str> = goal.split_whitespace().collect();
    let mut i = 0;
    while i < all.len() {
        let bare = all[i].trim_matches(|c: char| matches!(c, ',' | '.' | '،' | ';')).to_lowercase();
        let next = all.get(i + 1).map(|w| w.trim_matches(|c: char| matches!(c, ',' | '.' | '،')).to_lowercase()).unwrap_or_default();
        if !quoted && matches!(bare.as_str(), "then" | "afterwards" | "ثم" | "بعدين" | "وبعدين" | "بعدها" | "وبعدها") {
            parts.push(Vec::new());
            i += 1;
            continue;
        }
        if !quoted && bare == "after" && matches!(next.as_str(), "that" | "this") {
            parts.push(Vec::new());
            i += 2;
            continue;
        }
        quoted ^= all[i].matches('"').count() % 2 == 1;
        parts.last_mut().unwrap().push(all[i]);
        i += 1;
    }
    let mut out: Vec<String> = Vec::new();
    for part in parts {
        let mut part = part.join(" ");
        loop {
            let short = part.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '،' | ';'));
            let short = short.strip_suffix(" and").unwrap_or(short).to_string();
            if short == part {
                break;
            }
            part = short;
        }
        if part.is_empty() || part.eq_ignore_ascii_case("and") {
            continue;
        }
        let steps: Vec<String> = plan(&part).into_iter().map(|s| s.text).collect();
        let mixed = steps.len() > 1 && steps.iter().any(|s| copies(s)) && steps.iter().any(|s| !copies(s) && !pastes(s) && !only_goes(s));
        if steps.len() < 5 && !mixed {
            out.push(part);
            continue;
        }
        // No "then" in it: a new job begins where something else is opened or copied
        let mut group: Vec<String> = Vec::new();
        for s in steps {
            let alone = group.last().is_some_and(|l| pastes(l) || copies(l) && !pastes(&s));
            let begins = opens_other(&s) && !group.iter().all(|g| words(g).iter().any(|w| w.norm == "tab") || only_goes(g));
            if !group.is_empty() && (alone || begins || copies(&s) && !group.iter().all(|g| only_goes(g))) {
                out.push(std::mem::take(&mut group).join(" and "));
            }
            group.push(s);
        }
        out.push(group.join(" and "));
    }
    if out.len() > 1 { out } else { Vec::new() }
}

/// Only the way to a folder: "open the file explorer", "go to the downloads folder".
fn only_goes(s: &str) -> bool {
    let t = words(s);
    let first = t.first().is_some_and(|w| matches!(w.norm.as_str(), "open" | "go" | "افتح" | "روح"));
    first && t.iter().any(|w| matches!(w.norm.as_str(), "explorer" | "downloads" | "download" | "documents" | "التنزيلات" | "المستندات" | "folder"))
}

/// Opens something that has nothing to do with what is on the screen; "open the page", "open the first one" do.
fn opens_other(s: &str) -> bool {
    let t = words(s);
    t.first().is_some_and(|w| matches!(w.norm.as_str(), "open" | "launch" | "close" | "افتح" | "سكر" | "اقفل"))
        && !t.iter().any(|w| matches!(w.norm.as_str(), "it" | "page" | "result" | "first" | "second" | "one" | "link" | "video" | "الصفحه" | "النتيجه" | "اول" | "الرابط"))
}

fn join(t: &[Word]) -> String {
    t.iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ")
}

/// Splits at "then", at commas and at "and" when a new instruction follows.
fn split(goal: &str) -> Vec<Vec<Word>> {
    // Quoted text stays in one piece
    let mut quoted: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut open: Option<(char, String)> = None;
    for c in goal.chars() {
        match (&mut open, c) {
            (Some((end, s)), c) if c == *end => {
                text.push_str(&format!(" §{} ", quoted.len()));
                quoted.push(std::mem::take(s));
                open = None;
            }
            (Some((_, s)), c) => s.push(c),
            (None, '"') => open = Some(('"', String::new())),
            (None, '“') => open = Some(('”', String::new())),
            (None, '«') => open = Some(('»', String::new())),
            (None, '\n' | '،' | ';' | '؛') => text.push_str(" ¶ "),
            (None, c) => text.push(c),
        }
    }
    if let Some((_, rest)) = open {
        text.push_str(&rest);
    }
    let spaced: String = text
        .split(' ')
        .map(|w| match w.strip_suffix([',', '.']) {
            Some(s) if !s.is_empty() => format!("{s} {BREAK}"),
            _ => w.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ");
    let t = words(&spaced);
    let mut out: Vec<Vec<Word>> = vec![Vec::new()];
    let mut i = 0;
    while i < t.len() {
        let w = t[i].norm.as_str();
        let next = t.get(i + 1).map(|w| w.norm.as_str()).unwrap_or("");
        let strong = matches!(w, "then" | "ثم" | "بعدين" | "وبعدين" | "وبعدها" | "بعدها" | "afterwards");
        let after = (w == "after" && next == "that") || (w == "وبعد" && matches!(next, "كذا" | "ذلك" | "كذه"));
        let glued = w.strip_prefix('و').filter(|r| step_verb(r).is_some());
        // "قهوة وسكر" is something to search for
        let in_search = out.last().is_some_and(|s| {
            s.first().is_some_and(|f| matches!(f.norm.as_str(), "search" | "ابحث" | "تبحث" | "دور"))
        });
        let unclear = |v: &str| in_search && matches!(v, "سكر" | "دور" | "حدث" | "حمل" | "find" | "write");
        if strong || after {
            out.push(Vec::new());
            i += if after { 2 } else { 1 };
            continue;
        }
        if w == BREAK || w == "and" || w == "و" {
            let joined = next.strip_prefix('و').filter(|r| step_verb(r).is_some()).is_some();
            if (step_verb(next).is_some() && !unclear(next)) || (w == BREAK && joined) {
                out.push(Vec::new());
            } else if w != BREAK {
                out.last_mut().unwrap().push(t[i].clone());
            }
            i += 1;
            continue;
        }
        if let Some(rest) = glued.filter(|r| !unclear(r) && w != "وقف") {
            out.push(vec![Word {
                orig: t[i].orig.chars().skip(1).collect(),
                norm: rest.to_string(),
            }]);
            i += 1;
            continue;
        }
        out.last_mut().unwrap().push(t[i].clone());
        i += 1;
    }
    for s in &mut out {
        // "ابغاك تفتح ..." -> "افتح ..."
        let polite = s
            .iter()
            .position(|w| {
                !matches!(
                    w.norm.as_str(),
                    "ابغاك" | "ابيك" | "ابغي" | "ابي" | "طيب" | "ممكن" | "please" | "now" | "ok"
                        | "okay" | "first" | "اول" | "الحين" | "and" | "و"
                )
            })
            .unwrap_or(0);
        if s.get(polite).is_some_and(|w| step_verb(&w.norm).is_some()) {
            s.drain(..polite);
            if let Some(v) = step_verb(&s[0].norm).filter(|v| *v != s[0].norm) {
                let v = v.to_string();
                s[0] = Word { orig: v.clone(), norm: v };
            }
        }
        for w in s.iter_mut() {
            if let Some(q) = w.orig.strip_prefix('§').and_then(|n| n.parse::<usize>().ok()) {
                w.orig = quoted[q].clone();
                w.norm = quoted[q].to_lowercase();
            }
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

fn wait_step(t: &[Word]) -> Option<Duration> {
    let first = t.first()?.norm.as_str();
    if !matches!(first, "wait" | "انتظر" | "استني") {
        return None;
    }
    let at = (1..t.len()).find(|i| duration_at(t, *i).is_some())?;
    let (d, n) = duration_at(t, at)?;
    (at <= 2 && at + n == t.len()).then_some(d)
}

fn one_step(mut t: Vec<Word>, game_was_mentioned: bool) -> Step {
    if let Some(d) = wait_step(&t) {
        return Step { text: join(&t), wait: Some(d), ..Default::default() };
    }
    let original = join(&t);
    let is_search = t.iter().any(|w| matches!(w.norm.as_str(), "search" | "ابحث" | "تبحث"));
    let every = take_duration(&mut t, &["every", "كل"], false);
    let total = if is_search && every.is_none() {
        None
    } else {
        take_duration(&mut t, &["for", "لمده", "مده", "during"], true)
    };
    let endless = take_endless(&mut t);
    let times = take_times(&mut t);
    let keep = take_keep(&mut t);
    let text = join(&t);
    if text.is_empty() {
        return Step { text: original, ..Default::default() };
    }
    let game = is_game_goal(&text, game_was_mentioned);
    let first = t[0].norm.as_str();
    let scrolls = matches!(first, "scroll" | "انزل" | "اطلع" | "مرر");
    let plays = matches!(first, "play" | "watch" | "شغل");
    let looping = keep || endless || every.is_some() || scrolls;
    if total.is_some() && !game && !looping && !plays {
        // "set a timer for 5 minutes": the time belongs to the command itself
        return Step { text: original, times, ..Default::default() };
    }
    Step {
        text,
        game,
        times,
        every,
        total,
        endless: (endless || (keep && times.is_none() && total.is_none())) && total.is_none(),
        hold: total.is_some() && plays && !game && !looping,
        wait: None,
    }
}

/// Takes out steps that only say where or lead up to the next one: "in this YouTube tab, go to the
/// search bar and search for X" is one search. Returns whether anything was taken out.
fn drop_lead_ins(steps: &mut Vec<Vec<Word>>) -> bool {
    let before = steps.len();
    let has = |s: &[Word], list: &[&str]| s.iter().any(|w| list.contains(&w.norm.as_str()));
    const OPENING: &[&str] = &["ok", "okay", "yes", "yeah", "now", "so", "well", "please", "طيب", "الحين", "ايوه", "نعم", "اوكي", "خلاص", "يلا"];
    let mut i = 0;
    while i + 1 < steps.len() {
        let s = &steps[i];
        let skip = s.iter().take_while(|w| OPENING.contains(&w.norm.as_str())).count();
        let s = &s[skip..];
        let next = steps[i + 1].first().map(|w| w.norm.as_str()).unwrap_or("");
        let place = s.first().is_some_and(|w| matches!(w.norm.as_str(), "in" | "on" | "at" | "from" | "في" | "من" | "علي"))
            && !s.iter().any(|w| step_verb(&w.norm).is_some())
            && has(s, &["tab", "tap", "page", "browser", "chrome", "window", "screen", "youtube", "google", "تبويب", "التبويب", "الصفحه", "المتصفح", "كروم", "يوتيوب", "اليوتيوب", "الشاشه"]);
        let to_box = s.first().is_some_and(|w| matches!(w.norm.as_str(), "go" | "click" | "press" | "open" | "روح" | "اضغط"))
            && s.len() <= 9
            && has(s, &["search", "البحث", "بحث"])
            && has(s, &["bar", "box", "field", "شريط", "لشريط", "مربع", "خانه", "خانة", "لخانه"])
            && matches!(next, "search" | "type" | "write" | "ابحث" | "اكتب");
        if !(s.is_empty() || place || to_box) {
            i += 1;
            continue;
        }
        let youtube = has(s, &["youtube", "يوتيوب", "اليوتيوب"]);
        let word = |w: &str| Word { orig: w.into(), norm: w.into() };
        // What they said about the place still matters to the search
        if to_box && matches!(next, "type" | "write" | "اكتب") && !has(&steps[i + 1], &["bar", "box", "field", "شريط"]) {
            let end = if next == "اكتب" { vec![word("في"), word("شريط"), word("البحث")] } else { vec![word("in"), word("the"), word("search"), word("bar")] };
            steps[i + 1].extend(end);
        }
        if youtube {
            let search = steps[i + 1..].iter_mut().find(|s| s.iter().any(|w| matches!(w.norm.as_str(), "search" | "ابحث" | "البحث")));
            if let Some(s) = search.filter(|s| !s.iter().any(|w| matches!(w.norm.as_str(), "youtube" | "يوتيوب"))) {
                let arabic = s.iter().any(|w| matches!(w.norm.as_str(), "ابحث" | "البحث"));
                s.extend(if arabic { [word("في"), word("يوتيوب")] } else { [word("on"), word("youtube")] });
            }
        }
        steps.remove(i);
    }
    steps.len() < before
}

/// The steps of a command, in order. A plain command comes back as one untouched step.
pub fn plan(goal: &str) -> Vec<Step> {
    let plain = |s: &str| vec![Step { text: s.trim().to_string(), ..Default::default() }];
    if is_question(goal) || is_plain_search(goal) {
        return plain(goal);
    }
    let mut parts: Vec<Vec<Word>> = Vec::new();
    let mut pieces = split(goal);
    let shortened = drop_lead_ins(&mut pieces);
    for p in pieces {
        // "open youtube" + "search for cats" is one direct search
        if let Some(prev) = parts.last_mut() {
            if is_plain_search(&format!("{} and {}", join(prev), join(&p))) {
                prev.push(Word { orig: "and".into(), norm: "and".into() });
                prev.extend(p);
                continue;
            }
        }
        parts.push(p);
    }
    let game = words(goal).iter().any(|w| is_game_word(&w.norm));
    let mut steps: Vec<Step> = parts.into_iter().map(|p| one_step(p, game)).collect();
    steps.truncate(MAX_STEPS);
    match steps.as_mut_slice() {
        [] => plain(goal),
        // Keep the user's exact words when nothing was taken out of them
        [one] if !shortened && !one.repeats() && !one.hold && one.wait.is_none() => {
            one.text = goal.trim().to_string();
            steps
        }
        _ => steps,
    }
}

fn refuses(w: &str) -> bool {
    matches!(w, "not" | "don't" | "dont" | "without" | "never" | "except" | "لا" | "ولا" | "بدون" | "مو" | "مب")
}

/// The things a request asks for, one piece each, without what it asks not to do.
pub fn parts(goal: &str) -> Vec<String> {
    const MORE: &[&str] = &[
        "make", "put", "turn", "mute", "unmute", "raise", "lower", "show", "take", "bring", "read", "start", "skip", "reopen", "switch",
        "كبر", "كبره", "كبرها", "صغر", "صغره", "صغرها", "خله", "خليه", "خليها", "علي", "وطي", "اكتم", "اكتمه", "ارفع", "خفض", "وقفه", "وقفها", "نزل", "كمل", "رجع",
        "الصقه", "الصقها", "انسخها", "افتحها", "شغلها", "وريني",
    ];
    let verb = |w: &str| step_verb(w).is_some() || MORE.contains(&w);
    let spaced = goal.replace([',', '،', ';', '؛'], " ¶ ").replace(". ", " ¶ ");
    let t = words(&spaced);
    let mut out: Vec<Vec<Word>> = vec![Vec::new()];
    for (i, w) in t.iter().enumerate() {
        let n = w.norm.as_str();
        let next = t.get(i + 1).map_or("", |w| w.norm.as_str());
        if matches!(n, BREAK | "then" | "ثم" | "بعدين" | "وبعدين" | "وبعدها" | "بعدها" | "but" | "بس" | "لكن") {
            out.push(Vec::new());
        } else if matches!(n, "and" | "و") {
            if verb(next) || next == "then" || refuses(next) {
                out.push(Vec::new());
            } else {
                out.last_mut().unwrap().push(w.clone());
            }
        } else if let Some(rest) = n.strip_prefix('و').filter(|r| verb(r) && n != "وقف") {
            out.push(vec![Word { orig: w.orig.chars().skip(1).collect(), norm: rest.to_string() }]);
        } else {
            out.last_mut().unwrap().push(w.clone());
        }
    }
    out.retain(|p| {
        let start = p.iter().take(3).any(|w| verb(&w.norm));
        start && !p.iter().take(2).any(|w| refuses(&w.norm))
    });
    out.iter().map(|p| join(p)).collect()
}

/// Something is ruled out, or there are three things to do and more: the fixed patterns took such a sentence
/// for the words of a search, so the model has to understand it. What repeats or lasts stays with the patterns.
pub fn is_complex(goal: &str) -> bool {
    let t = words(goal);
    let first = t.first().map_or("", |w| w.norm.as_str());
    if is_question(goal) || t.len() < 4 || matches!(first, "type" | "write" | "اكتب" | "learn" | "تعلم" | "remember" | "تذكر") || goal.contains(['"', '«', '“']) {
        return false;
    }
    if plan(goal).iter().any(|s| s.game || s.hold || s.repeats()) {
        return false;
    }
    let rules_out = t.iter().skip(1).any(|w| refuses(&w.norm)) && !(is_plain_search(goal) && !t.iter().any(|w| matches!(w.norm.as_str(), "but" | "بس" | "لكن" | "don't" | "dont" | "ولا")));
    rules_out || parts(goal).len() > 2
}

/// Two things in one sentence, though it was not taken apart.
pub fn joined(goal: &str) -> bool {
    words(goal).iter().skip(1).any(|w| matches!(w.norm.as_str(), "and" | "then" | "و" | "ثم" | "بعدين" | "وبعدين"))
}

/// "Open / play X" and nothing else: finished once something has opened.
pub fn opens_one_thing(goal: &str) -> bool {
    let steps = split(goal);
    let [one] = steps.as_slice() else { return false };
    one.iter()
        .find(|w| !matches!(w.norm.as_str(), "please" | "now" | "can" | "you" | "i" | "want" | "to" | "الحين"))
        .is_some_and(|w| {
            matches!(w.norm.as_str(), "open" | "play" | "watch" | "افتح" | "شغل" | "ادخل" | "افتحه" | "شغله")
        })
        && !crate::intent::wants_repetition(goal)
}

pub fn names_video(goal: &str) -> bool {
    words(goal).iter().any(|w| {
        matches!(
            w.norm.as_str(),
            "video" | "فيديو" | "الفيديو" | "فديو" | "الفديو" | "مقطع" | "المقطع" | "clip"
        )
    })
}

/// "Open the video with the sword on it" -> "the sword on it" (what its picture shows).
/// The second value is true when the words are about its title instead.
pub fn described_video(goal: &str) -> Option<(String, bool)> {
    if !names_video(goal) || !opens_one_thing(goal) {
        return None;
    }
    let t = words(goal);
    let at = t.iter().position(|w| {
        matches!(
            w.norm.as_str(),
            "video" | "فيديو" | "الفيديو" | "فديو" | "الفديو" | "مقطع" | "المقطع" | "clip"
        )
    })?;
    let rest = &t[at + 1..];
    let by_title = rest.iter().take(3).any(|w| {
        matches!(
            w.norm.as_str(),
            "called" | "named" | "titled" | "title" | "name" | "about" | "اسمه" | "بعنوان" | "عنوانه" | "عن" | "باسم"
        )
    });
    const LEAD: &[&str] = &[
        "with", "that", "has", "which", "where", "there", "is", "a", "an", "the", "of", "called", "named",
        "titled", "title", "name", "about", "اللي", "الذي", "فيه", "عليه", "به", "اسمه", "بعنوان", "عنوانه", "عن", "باسم",
        "صورته", "صوره", "شكله",
    ];
    let start = rest.iter().position(|w| !LEAD.contains(&w.norm.as_str()))?;
    let mut d = &rest[start..];
    while d.last().is_some_and(|w| {
        matches!(w.norm.as_str(), "it" | "on" | "in" | "please" | "now" | "عليه" | "فيه" | "الحين" | "صورته")
    }) {
        d = &d[..d.len() - 1];
    }
    // "Recommend the video for me" says nothing about a picture
    while d.last().is_some_and(|w| matches!(w.norm.as_str(), "me" | "us" | "for" | "to" | "لي" | "لنا")) {
        d = &d[..d.len() - 1];
    }
    // Only a position ("the video on the left", "الفيديو الثاني"): not a picture description
    let place = |w: &str| {
        matches!(
            w,
            "first" | "second" | "third" | "last" | "left" | "right" | "top" | "bottom" | "الاول"
                | "الثاني" | "الثالث" | "الرابع" | "الخامس" | "الاخير" | "يمين" | "يسار" | "اليمين"
                | "اليسار" | "فوق" | "تحت"
        )
    };
    if d.is_empty() || d.len() > 12 || d.iter().any(|w| place(&w.norm)) {
        return None;
    }
    Some((join(d), by_title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_for_me_is_not_described() {
        for s in ["Open YouTube for me and recommend the video for me", "open the video for me"] {
            assert_eq!(described_video(s), None, "{s}");
        }
        assert_eq!(described_video("open the video with the red car for me").map(|d| d.0).as_deref(), Some("red car"));
    }

    #[test]
    fn a_long_command_is_several_jobs() {
        let long = "Open a new tab, search for Amazon, and open the page. Then open another new tab, open YouTube, and play the song 'Unethical'. Then open the file explorer and open Downloads. Then copy the 'Legacy Launcher' icon and paste it on the desktop.";
        let j = jobs(long);
        assert_eq!(j.len(), 4, "{j:?}");
        assert!(j[0].contains("Amazon") && j[0].ends_with("the page") && j[1].contains("Unethical") && j[3].starts_with("copy"), "{j:?}");
        // The same without a single "then"
        let j = jobs("open a new tab, search for Amazon, open the page, open YouTube, play the song Unethical, open the file explorer, open the downloads folder, copy the legacy launcher icon and paste it on the desktop");
        assert_eq!(j.len(), 3, "{j:?}");
        assert!(j[0].contains("Amazon") && j[1].contains("Unethical") && j[2].contains("copy") && j[2].contains("paste"), "{j:?}");
        let j = jobs("copy the legacy launcher icon to the desktop and open YouTube");
        assert_eq!(j.len(), 2, "{j:?}");
        let ar = "ابحث في قوقل عن بيتزا وافتح الصفحة، وبعدها انسخ ملف خريطة الكنز لسطح المكتب، وبعدها افتح النسخة، وبعدها افتح المفكرة واكتب مرحبا";
        assert_eq!(jobs(ar).len(), 4, "{:?}", jobs(ar));
        for one in [
            "open notepad then type hello",
            "copy the minecraft icon and paste it on the desktop",
            "go to the downloads folder and copy the minecraft icon and paste it on the desktop",
            "open notepad and type \"first this, then that, then open it, then close it\"",
            "scroll down every 5 seconds for 2 minutes",
        ] {
            assert!(jobs(one).is_empty(), "{one}: {:?}", jobs(one));
        }
    }

    #[test]
    fn sentences_the_model_has_to_understand() {
        for g in [
            "search for cats but not on youtube",
            "search youtube for cats, don't open any video",
            "open youtube, search for lost on you, play the first video and make it full screen",
            "صغر الصفحة لكن لا تقفلها",
            "وقف الفيديو وصغر الصفحة وافتح الآلة الحاسبة",
        ] {
            assert!(is_complex(g), "{g}");
        }
        for g in ["search youtube for cats", "open notepad and write hello", "write I do not like this", "scroll down and don't stop", "scroll down every 5 seconds for 2 minutes", "افتح الرسام"] {
            assert!(!is_complex(g), "{g}");
        }
        assert_eq!(parts("open youtube, search for lost on you, play the first video and make it full screen").len(), 4);
        assert_eq!(parts("pause the video but don't close it"), ["pause the video"]);
        assert_eq!(parts("ابحث عن قهوة وسكر").len(), 2);
    }

    fn texts(goal: &str) -> Vec<String> {
        plan(goal).into_iter().map(|s| s.text).collect()
    }
    fn secs(n: u64) -> Option<Duration> {
        Some(Duration::from_secs(n))
    }

    #[test]
    fn words_around_a_command_are_no_steps() {
        for (s, want) in [
            ("Yes, open the first link with the Amazon on it.", "open the first link with the Amazon on it"),
            ("in this YouTube tab, go to the search bar and search for Minecraft.", "search for Minecraft on youtube"),
            ("go to the search bar and search for Minecraft", "search for Minecraft"),
            ("Go to the search bar and type Minecraft", "type Minecraft in the search bar"),
            ("in the Google Chrome tab, search for cats", "search for cats"),
        ] {
            assert_eq!(texts(s), [want], "{s}");
        }
        assert_eq!(texts("open the settings and click the first one").len(), 2);
        assert_eq!(texts("scroll down, now, go back").len(), 2);
    }

    #[test]
    fn long_commands_become_steps() {
        assert_eq!(
            texts("open notepad, type hello world then press enter and type bye"),
            ["open notepad", "type hello world", "press enter", "type bye"]
        );
        assert_eq!(
            texts("افتح المفكرة واكتب مرحبا وبعدين اضغط enter ثم اقفل الملف"),
            ["افتح المفكرة", "اكتب مرحبا", "اضغط enter", "اقفل الملف"]
        );
        assert_eq!(
            texts("ابغاك تفتح مجلد الصور وتفتح ملف التقرير"),
            ["افتح مجلد الصور", "افتح ملف التقرير"]
        );
        assert_eq!(
            texts("افتح يوتيوب وابحث عن قطط وافتح اول فيديو"),
            ["افتح يوتيوب and ابحث عن قطط", "افتح اول فيديو"]
        );
        assert_eq!(
            texts("open notepad and type \"open the door, then run\""),
            ["open notepad", "type open the door, then run"]
        );
    }

    #[test]
    fn editing_steps() {
        assert_eq!(texts("حدد الكل وانسخه وبعدين اضغط end والصقه"), ["حدد الكل", "انسخه", "اضغط end", "الصقه"]);
        assert_eq!(texts("select all, cut it and paste it"), ["select all", "cut it", "paste it"]);
    }

    #[test]
    fn plain_commands_stay_whole() {
        for g in [
            "Open the video with the sword on it.",
            "open youtube and search for minecraft",
            "Go to the search bar in the YouTube and search for Minecraft.",
            "search for cats and dogs",
            "ابحث في يوتيوب عن قهوة وسكر",
            "وقف الفيديو",
            "وش مكتوب على الشاشة؟",
            "set a timer for 5 minutes",
            "search for 10 minute abs",
            "keep the changes",
            "اضغط على زر الإرسال",
        ] {
            let p = plan(g);
            assert!(!is_long(&p), "{g}: {p:?}");
            assert_eq!(p[0].text, g);
        }
    }

    #[test]
    fn repeated_and_timed_commands() {
        let p = &plan("scroll down every 5 seconds for 2 minutes")[0];
        assert_eq!((p.text.as_str(), p.every, p.total), ("scroll down", secs(5), secs(120)));
        let p = &plan("انزل تحت كل ٣ ثواني لمدة دقيقتين")[0];
        assert_eq!((p.text.as_str(), p.every, p.total), ("انزل تحت", secs(3), secs(120)));
        let p = &plan("keep scrolling down until I say stop")[0];
        assert_eq!((p.text.as_str(), p.endless), ("scroll down", true));
        let p = &plan("اضغط على الزر الأحمر 5 مرات")[0];
        assert_eq!((p.text.as_str(), p.times), ("اضغط على الزر الأحمر", Some(5)));
        let p = &plan("شغل الفيديو لمدة 5 دقايق")[0];
        assert!(p.hold && p.total == secs(300) && !p.repeats());
        let p = plan("open notepad then wait 3 seconds then close notepad");
        assert_eq!((p.len(), p[1].wait), (3, secs(3)));
        assert!(plan("استمر انزل تحت لين اقول لك وقف")[0].endless);
    }

    #[test]
    fn games_are_played_and_videos_are_not() {
        for g in ["العب اللعبة", "play the game", "ابغاك تلعب اللعبة لين اقول لك وقف", "play chess", "keep playing the game"] {
            assert!(plan(g)[0].game, "{g}");
        }
        assert_eq!(plan("العب لمدة 10 دقايق")[0].total, secs(600));
        let p = plan("open the game and play it");
        assert!(p.len() == 2 && p[1].game);
        for g in ["play the first video", "play some music", "شغل الفيديو", "open the game"] {
            assert!(!plan(g)[0].game, "{g}");
        }
    }

    #[test]
    fn videos_by_picture_or_title() {
        assert_eq!(described_video("Open the video with the sword on it."), Some(("sword".into(), false)));
        assert_eq!(described_video("افتح الفيديو اللي عليه سيف"), Some(("سيف".into(), false)));
        assert_eq!(described_video("افتح الفيديو اللي اسمه الثقوب السوداء"), Some(("الثقوب السوداء".into(), true)));
        assert_eq!(described_video("open the first video"), None);
        assert_eq!(described_video("open the video on the left"), None);
        assert_eq!(described_video("pause the video"), None);
        assert!(opens_one_thing("open the video with the sword"));
        assert!(!opens_one_thing("open youtube and click the menu"));
    }
}
