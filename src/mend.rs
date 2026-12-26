//! What went wrong in real sessions, as rules about the words alone: which button may be clicked, which song was
//! meant, and what is a correction, a hint or a complaint and no new command.

use crate::intent::words;

fn norm(text: &str) -> Vec<String> {
    words(text).into_iter().map(|w| w.norm.trim_matches(['(', ')', '[', ']']).to_string()).filter(|w| !w.is_empty()).collect()
}

fn has(t: &[String], list: &[&str]) -> bool {
    t.iter().any(|w| list.contains(&w.as_str()))
}

/// Words that say nothing about which thing is meant.
const GENERAL: &[&str] = &[
    "the", "a", "an", "on", "of", "in", "at", "to", "go", "and", "it", "this", "that", "button", "icon", "link", "app", "program", "page", "tab", "file", "folder",
    "name", "title", "word", "thing", "one", "new", "open", "click", "press", "select", "choose", "please", "screen", "window", "my", "with", "for", "is", "option",
    "زر", "الزر", "علي", "في", "من", "هذا", "هذي", "الصفحه", "صفحه", "ملف", "الملف", "مجلد", "المجلد", "افتح", "اضغط", "كلمه", "اسم", "ايقونه",
];
const CLOSES: &[&str] = &["close", "x", "×", "✕", "✖", "dismiss", "cancel", "hide", "clear", "not now", "no thanks", "اغلاق", "رفض", "تجاهل", "الغاء", "اخفاء", "ليس الان"];

/// Whether the button found is the one asked for. `None`: the words do not tell, it may be the same in another language.
pub fn click_fits(want: &str, name: &str) -> Option<bool> {
    let (w, n) = (norm(want), norm(name));
    // "Press the X on the notification" pressed the notification itself
    if has(&w, &["x", "close", "dismiss", "اغلاق"]) {
        let line = format!(" {} ", n.join(" "));
        return Some(CLOSES.iter().any(|c| line.contains(&format!(" {c} "))));
    }
    let telling = |t: &[String]| t.iter().filter(|x| !GENERAL.contains(&x.as_str())).cloned().collect::<Vec<_>>();
    let (tw, tn) = (telling(&w), telling(&n));
    let same = |a: &String, b: &String| a == b || a.chars().count() >= 5 && crate::target::distance(a, b) <= 1;
    tw.iter().any(|a| tn.iter().any(|b| same(a, b))).then_some(true)
}

/// "Click the song", "press on the song name": the video that was searched for, whatever else carries its name.
pub fn means_song(text: &str) -> bool {
    const SONG: &[&str] = &["song", "title", "music", "track", "الاغنيه", "اغنيه", "العنوان", "عنوان"];
    const SMALL: &[&str] = &[
        "click", "press", "open", "play", "on", "the", "of", "that", "this", "video", "name", "i", "searched", "said", "asked", "for", "right", "correct", "real", "main",
        "result", "it", "itself", "in", "middle", "a", "please", "اضغط", "افتح", "شغل", "علي", "اسم", "الفيديو", "فيديو", "اللي", "بحثت", "عنها", "عنه", "الصح",
    ];
    let t = norm(text);
    has(&t, SONG) && t.iter().all(|w| SONG.contains(&w.as_str()) || SMALL.contains(&w.as_str()))
}

/// "The song Lost on You" -> "Lost on You"; `None` when nothing but such words is said.
pub fn video_named(text: &str) -> Option<String> {
    const EDGE: &[&str] = &[
        "click", "press", "open", "play", "on", "the", "video", "song", "called", "named", "titled", "with", "title", "name", "of", "link", "اضغط", "افتح", "شغل", "علي",
        "الفيديو", "فيديو", "الاغنيه", "اغنيه", "اسمها", "اسمه",
    ];
    let t = words(text);
    let from = t.iter().position(|w| !EDGE.contains(&w.norm.as_str()))?;
    let to = t.iter().rposition(|w| !["video", "song", "link", "please"].contains(&w.norm.as_str()))?;
    (to >= from).then(|| t[from..=to].iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" "))
}

/// How much of the name a title holds, 0..1. One wrong letter in a longer word is forgiven.
pub fn title_share(title: &str, name: &str) -> f32 {
    let title = norm(title);
    let want: Vec<String> = norm(name).into_iter().filter(|w| !["the", "a", "song", "by", "official", "video", "music", "uh", "um", "اغنيه", "الاغنيه"].contains(&w.as_str())).collect();
    if want.is_empty() {
        return 0.0;
    }
    let there = |w: &&String| title.iter().any(|t| t == *w || w.chars().count() >= 4 && crate::target::distance(t, w) <= 1);
    want.iter().filter(there).count() as f32 / want.len() as f32
}

/// Links to a video that only say what happens there.
pub fn is_title(name: &str) -> bool {
    let t = norm(name);
    let general = ["مشاهده", "watch", "play", "all", "تشغيل", "الالبوم", "album", "الكل", "mix", "ميكس", "now", "الان"];
    !t.is_empty() && !t.iter().all(|w| general.contains(&w.as_str()) || w.chars().all(|c| !c.is_alphabetic()))
}

/// What a page of results was asked for: "(31) lost on you - YouTube" -> "lost on you".
pub fn searched_title(title: &str) -> Option<String> {
    let t = crate::tabs::title(title);
    let t = t.split_once(" - YouTube")?.0.trim();
    let t = match t.strip_prefix('(').and_then(|r| r.split_once(") ")) {
        Some((n, rest)) if n.chars().all(|c| c.is_ascii_digit() || c == '+') => rest,
        _ => t,
    };
    (!t.is_empty() && !t.eq_ignore_ascii_case("youtube")).then(|| t.to_string())
}

/// Whether the desktop icon `label` behind the windows may be opened: only when its name is what the user wants opened,
/// not a word that also stands in the sentence. "Open this word" in a game opened Microsoft Word.
pub fn may_uncover(said: &str, label: &str, in_game: bool) -> bool {
    let t = norm(said);
    if has(&t, &["desktop", "icon", "المكتب", "ايقونه", "الايقونه"]) {
        return true;
    }
    if in_game {
        return has(&t, &["app", "program", "file", "folder", "برنامج", "البرنامج", "تطبيق", "ملف", "مجلد"]);
    }
    if !has(&t, &["open", "launch", "start", "run", "play", "select", "file", "folder", "افتح", "تفتح", "شغل", "تشغل", "ملف", "الملف", "مجلد", "المجلد"]) {
        return false;
    }
    // "Sara.docx" is said as "Sara"
    let name: Vec<String> = norm(label).iter().flat_map(|w| w.split(['.', '_', '-']).map(String::from).collect::<Vec<_>>()).filter(|w| !w.is_empty()).collect();
    let Some(at) = t.iter().position(|w| name.contains(w)) else { return true };
    // "This one", "a new one" is something in front of the user, and "the word premium" goes on after it
    let pointed = at > 0 && ["this", "that", "a", "an", "new", "هذا", "هذي"].contains(&t[at - 1].as_str());
    let end = t[at..].iter().position(|w| !name.contains(w)).map(|p| at + p);
    let ends = ["app", "program", "file", "folder", "and", "then", "please", "now", "for", "on", "in", "from", "to", "again", "و", "ثم", "الحين", "لي", "في", "من"];
    let goes_on = end.is_some_and(|e| !ends.contains(&t[e].as_str()) && !t[e].starts_with('و'));
    // A longer name of which the user said other parts further on is still that name
    !pointed && !goes_on
}

/// "Do not do anything outside the game" -> true, "you can leave the game now" -> false.
pub fn game_only(goal: &str) -> Option<bool> {
    let t = norm(goal);
    if !has(&t, &["game", "اللعبه"]) {
        return None;
    }
    let outside = has(&t, &["out", "outside", "leave", "برا", "خارج", "تطلع"]);
    let not = has(&t, &["not", "don't", "dont", "never", "لا"]);
    if not && outside || has(&t, &["only", "بس"]) && has(&t, &["inside", "in", "داخل", "في"]) && has(&t, &["commands", "stay", "work", "everything", "اوامري", "خلك"]) {
        return Some(true);
    }
    let allowed = t.windows(2).any(|p| p[0] == "you" && p[1] == "can") || has(&t, &["تقدر"]);
    (allowed && outside).then_some(false)
}

/// The folders every Windows has, by the names they are asked for.
pub fn folders() -> Vec<String> {
    ["Downloads", "Documents", "Pictures", "Music", "Videos"].map(String::from).to_vec()
}

/// Which of these names was probably said: the one that sounds alike, or the end of which was heard. To be asked about.
pub fn nearest(heard: &str, names: &[String]) -> Option<String> {
    let bare = norm(heard).into_iter().filter(|w| !GENERAL.contains(&w.as_str())).collect::<Vec<_>>().join("");
    if bare.chars().count() < 4 {
        return None;
    }
    let ends = names.iter().find(|n| n.to_lowercase().ends_with(&bare));
    ends.cloned().or_else(|| crate::sound::best(&bare, names).map(|b| b.1).filter(|n| crate::sound::score(&bare, n) >= 0.7))
}

/// "What did you learn?", "tell me what is saved".
pub fn asks_learned(goal: &str) -> bool {
    let t = norm(goal);
    let asks = has(&t, &["what", "which", "list", "وش", "ايش", "شنو"]);
    let known = has(&t, &["learn", "learned", "learnt", "saved", "memory", "remember", "تعلمت", "محفوظ", "المحفوظ", "ذاكرتك", "متعلم"]);
    asks && known && t.len() <= 9 && !has(&t, &["should", "file", "word", "page", "when", "if", "said", "told"]) && !(has(&t, &["i"]))
}

/// "Put numbers on it so I can tell you what to choose".
pub fn numbers_on(goal: &str) -> bool {
    let t = norm(goal);
    // The verb in front is often heard as something else: what follows is clear enough
    let at = t.windows(2).take(5).position(|p| ["numbers", "ارقام", "الارقام"].contains(&p[0].as_str()) && ["on", "over", "علي"].contains(&p[1].as_str()));
    at.is_some_and(|at| !has(&t[..at], &["type", "write", "phone", "what", "which", "are", "see", "اكتب", "وش"]))
}

/// "Try again": not the very same once more, but another way.
pub fn tries_again(goal: &str) -> bool {
    let t = norm(goal);
    let small = ["try", "it", "again", "one", "more", "time", "please", "once", "that", "another", "way", "just", "جرب", "جربها", "حاول", "مره", "ثانيه", "طريقه", "بعد"];
    has(&t, &["try", "جرب", "جربها", "حاول"]) && t.len() > 1 && t.len() <= 6 && t.iter().all(|w| small.contains(&w.as_str()))
}

/// "No, it's not Ross, it's Lost on You" -> (Ross, Lost on You); "no, I mean dogs" -> (nothing, dogs).
pub fn renamed(goal: &str) -> Option<(Option<String>, String)> {
    let all = words(goal);
    let n: Vec<&str> = all.iter().map(|w| w.norm.as_str()).collect();
    let orig = |r: std::ops::Range<usize>| all[r].iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ");
    let start = n.iter().position(|w| !["no", "nope", "uh", "um", "لا"].contains(w))?;
    let is = |i: usize| -> usize {
        match (n.get(i), n.get(i + 1)) {
            (Some(&("it" | "that" | "name" | "its")), Some(&"is")) => 2,
            (Some(&("it's" | "its" | "that's" | "it’s" | "but" | "اسمها" | "اسمه" | "قصدي" | "اقصد")), _) => 1,
            _ => 0,
        }
    };
    let good = |i: usize| {
        let len = all.len().saturating_sub(i);
        (1..=8).contains(&len) && !["in", "on", "at", "a", "not", "there", "the", "wrong", "okay", "ok", "fine", "under", "right", "left"].contains(&n[i])
    };
    // "... not X, it's Y"
    let not = start + is(start);
    if ["not", "مو"].contains(n.get(not)?) {
        let from = not + 1;
        let second = (from + 1..all.len()).find(|i| is(*i) > 0)?;
        let to = second + is(second);
        return (second - from <= 6 && good(to)).then(|| (Some(orig(from..second)), orig(to..all.len())));
    }
    if start == 0 {
        return None;
    }
    let mean = matches!((n.get(start), n.get(start + 1)), (Some(&"i"), Some(&("mean" | "meant" | "said"))));
    let to = start + if mean { 2 } else { is(start) };
    (to > start && good(to)).then(|| (None, orig(to..all.len())))
}

/// "Stay on it", "keep the mouse there", after a scroll.
pub fn stays_there(goal: &str) -> bool {
    let t = norm(goal);
    t.len() <= 9
        && has(&t, &["stay", "keep", "leave", "خلك", "خل", "خليك"])
        && has(&t, &["it", "there", "list", "mouse", "عليها", "عليه", "هناك", "القائمه", "الماوس"])
        && !has(&t, &["open", "tab", "youtube", "page", "playing", "going", "game", "close"])
}

/// A key of the keyboard behind something that was taken for a button on the screen: "inventory button (E)".
pub fn key_in(click: &str, said: &str) -> Option<String> {
    let (c, s) = (norm(click), norm(said));
    if has(&s, &["folder", "file", "ملف", "مجلد", "link", "video"]) {
        return None;
    }
    let letter = |w: &&String| w.chars().count() == 1 && w.chars().all(|c| c.is_ascii_alphabetic()) && *w != "a" && *w != "i";
    let key = c.iter().find(letter)?;
    let named = has(&c, &["key", "keyboard", "letter"]) || has(&s, &["key", "keyboard", "letter", "حرف", "الكيبورد"]) || click.contains(&format!("({})", key.to_uppercase()));
    // Not said by the user: it comes from a skill, and there it was a key. The X closes things
    let taught = c.len() == 1 && !s.contains(key);
    (named || taught && key != "x").then(|| key.clone())
}

/// "You did not search for Amazon", "no, you did open it": nothing to do, only something to say.
pub fn complains(goal: &str) -> bool {
    let t = norm(goal);
    let t = &t[t.iter().take_while(|w| ["no", "but", "uh", "um", "okay", "ok", "hey", "لا"].contains(&w.as_str())).count()..];
    let [first, second, rest @ ..] = t else { return false };
    if first != "you" {
        return false;
    }
    let wants = |r: &[String]| has(r, &["open", "close", "press", "click", "go", "search", "play", "should", "need", "must"]);
    match second.as_str() {
        "did" | "didn't" | "didnt" => true,
        "opened" | "closed" | "clicked" | "pressed" | "stopped" | "deleted" => !wants(rest),
        _ => false,
    }
}

/// Said to someone who is playing: which keys help now, and how far to turn (on the 0..1000 grid).
#[derive(Debug, Clone, PartialEq)]
pub struct Hint {
    pub keys: Vec<&'static str>,
    pub turn: i32,
}

pub fn hint(text: &str) -> Option<Hint> {
    let t = norm(text);
    if t.len() > 26 || has(&t, &["open", "close", "search", "youtube", "tab", "page", "scroll", "click", "video", "browser", "chrome", "افتح", "سكر"]) {
        return None;
    }
    let jump = has(&t, &["jump", "jumping", "نط", "انقز", "اقفز"]);
    let h = |keys: &[&'static str], turn| Some(Hint { keys: keys.to_vec(), turn });
    if has(&t, &["around", "behind", "وراك", "لف"]) {
        return h(&[], 1000);
    }
    match (has(&t, &["left", "يسار", "اليسار"]), has(&t, &["right", "يمين", "اليمين"])) {
        (true, false) => return h(if jump { &["w", "a", "space"] } else { &["w", "a"] }, 300),
        (false, true) => return h(if jump { &["w", "d", "space"] } else { &["w", "d"] }, 700),
        _ => {}
    }
    if has(&t, &["back", "backward", "backwards", "ورا"]) {
        return h(&["s"], 500);
    }
    if jump { h(&["w", "space"], 500) } else { None }
}

/// The assistant offered to do something and waits for a yes.
pub fn offers(reply: &str) -> bool {
    let low = reply.to_lowercase();
    low.trim_end().ends_with(['?', '؟'])
        && ["want me to", "should i", "would you like", "shall i", "do you want", "تبغاني", "تبيني", "تبغى اسوي", "تبغى أسوي", "اسويها لك", "أسويها لك"].iter().any(|o| low.contains(o))
}

/// "Uh", "um": said while thinking, and typed into the search.
pub fn without_fillers(text: &str) -> String {
    let filler = |w: &str| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        matches!(w.as_str(), "uh" | "um" | "uhm" | "umm" | "uhh" | "erm" | "hmm" | "ااه" | "اممم")
    };
    let kept: Vec<&str> = text.split_whitespace().filter(|w| !filler(w)).collect();
    if kept.is_empty() || kept.len() == text.split_whitespace().count() {
        return text.to_string();
    }
    kept.join(" ")
}

/// "Continue playing", "try to play now": nothing new, the game goes on with what it was played for.
pub fn only_plays_on(goal: &str) -> bool {
    let words = crate::intent::words(goal);
    let on = |w: &str| matches!(w, "continue" | "continually" | "play" | "playing" | "keep" | "resume" | "go" | "كمل" | "كملها" | "استمر" | "العب" | "اللعب" | "لعب");
    let small = |w: &str| {
        matches!(
            w,
            "the" | "game" | "it" | "now" | "on" | "okay" | "ok" | "please" | "try" | "to" | "can" | "you" | "yes" | "again" | "اللعبه" | "الحين" | "طيب" | "يلا" | "حاول" | "في"
        )
    };
    words.iter().any(|w| on(&w.norm)) && words.iter().all(|w| on(&w.norm) || small(&w.norm))
}

/// After something did not work: "it is a website", "open it in the browser" and "اسمه الفواتير" are about that,
/// "open YouTube and search for horses" is not. `None`: not plain from the words alone.
pub fn speaks_of_it(said: &str) -> Option<bool> {
    let w: Vec<String> = words(said).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| w.iter().any(|x| l.contains(&x.as_str()));
    // "What time is it", "turn it up"
    if crate::intent::is_question(said) || has(&["what", "how", "why", "turn", "وش", "كيف", "ليش"]) {
        return None;
    }
    let it = has(&["it", "its", "it's", "instead", "called", "named", "اسمه", "اسمها", "هو", "هي", "بداله", "بدالها", "بدله", "بدلها", "تلقاه", "تلقاها", "افتحه", "افتحها"])
        || w.len() <= 6 && w.first().is_some_and(|f| ["هذا", "هذي", "هذه"].contains(&f.as_str()));
    match (it, crate::plan::joined(said)) {
        (true, false) => Some(true),
        (false, true) if crate::intent::looks_like_command(said) => Some(false),
        _ => None,
    }
}

/// "Click on Talk instead": a command that needs nothing of the one before it, without the "instead".
pub fn whole_command(said: &str) -> Option<String> {
    const INSTEAD: &[&str] = &["instead", "بداله", "بدالها", "بدله", "بدلها"];
    let w = words(said);
    let leans = w.iter().any(|w| matches!(w.norm.as_str(), "it" | "its" | "it's" | "them" | "one" | "that" | "there" | "هو" | "هي" | "افتحه" | "افتحها" | "تلقاه" | "تلقاها" | "اسمه" | "اسمها" | "اللي"));
    let kept: Vec<&str> = w.iter().filter(|w| !INSTEAD.contains(&w.norm.as_str())).map(|w| w.orig.as_str()).collect();
    (!leans && kept.len() >= 2 && crate::intent::looks_like_command(said)).then(|| kept.join(" "))
}

/// The job ends with a search, and what was searched for stands in the title of the page.
pub fn search_shows(job: &str, title: &str) -> bool {
    let w = norm(job);
    let Some(at) = w.iter().rposition(|w| matches!(w.as_str(), "search" | "ابحث" | "وابحث")) else { return false };
    let Some(about) = w[at..].iter().position(|w| matches!(w.as_str(), "for" | "عن")) else { return false };
    let query = &w[at + about + 1..];
    let title = norm(&title.replace(['-', '|'], " "));
    !query.is_empty() && !has(query, &["and", "then", "و", "ثم", "بعدين"]) && query.iter().all(|q| title.contains(q))
}

/// Without this one step, not without the whole command.
pub fn skips(said: &str) -> bool {
    words(said).iter().any(|w| matches!(w.norm.as_str(), "skip" | "leave" | "خلها" | "خليها" | "اتركها" | "اترك" | "تجاوز" | "تجاوزها"))
}

/// The bare name of a site: "https://www.canva.com/" is www.canva.com.
pub fn host(address: &str) -> Option<String> {
    let a = address.trim().to_lowercase();
    let a = a.strip_prefix("https://").or_else(|| a.strip_prefix("http://")).unwrap_or(&a);
    let host = a.split(['/', '?', '#']).next()?.trim_end_matches('.');
    let ends_well = host.rsplit_once('.').is_some_and(|(name, end)| !name.is_empty() && end.len() >= 2 && end.chars().all(|c| c.is_ascii_alphabetic()));
    (ends_well && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).then(|| host.to_string())
}

#[cfg(test)]
mod stuck_tests {
    use super::*;

    #[test]
    fn an_answer_is_told_from_a_new_command() {
        for s in ["it is a website, not a program", "open it in the browser", "search for it on Google", "it is called bills 2025", "هذا موقع مو برنامج", "اسمه الفواتير الجديدة", "click the arrow instead"] {
            assert_eq!(speaks_of_it(s), Some(true), "{s}");
        }
        for s in ["Open YouTube and search for horses", "Click on View history, and after that open YouTube and search for coffee recipes"] {
            assert_eq!(speaks_of_it(s), Some(false), "{s}");
        }
        for s in ["what time is it", "turn it up", "close the browser", "click the green button"] {
            assert_eq!(speaks_of_it(s), None, "{s}");
        }
        assert!(search_shows("open a new tab, go to YouTube and search for camels", "(3) camels - YouTube - Google Chrome"));
        assert!(search_shows("search Google for cheap flights", "cheap flights - Google Search - Google Chrome"));
        assert!(!search_shows("search YouTube for cats and open the first video", "cats - YouTube") && !search_shows("search YouTube for cats", "YouTube"));
        assert!(skips("skip it") && skips("خلها") && !skips("cancel"));
        assert_eq!(whole_command("click on Talk instead").as_deref(), Some("click on Talk"));
        assert_eq!(whole_command("اضغط الزر الاخضر بداله").as_deref(), Some("اضغط الزر الاخضر"));
        for s in ["open the one in downloads", "open it in the browser", "its name is money 2025"] {
            assert_eq!(whole_command(s), None, "{s}");
        }
    }

    #[test]
    fn addresses() {
        assert_eq!(host("https://www.canva.com/").as_deref(), Some("www.canva.com"));
        assert_eq!(host("wikipedia.org").as_deref(), Some("wikipedia.org"));
        assert_eq!((host(""), host("wikipedia"), host("a b.com"), host("x.1")), (None, None, None, None));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playing_on_is_nothing_new() {
        for s in ["Continue", "Continue playing", "Okay try to play now", "can you play now", "كمل اللعب"] {
            assert!(only_plays_on(s), "{s}");
        }
        for s in ["Continue playing and build a house", "play Minecraft", "okay", "gather wood"] {
            assert!(!only_plays_on(s), "{s}");
        }
    }

    #[test]
    fn only_a_button_that_fits() {
        assert_eq!(click_fits("the loads folder", "Add New Tab"), None);
        assert_eq!(click_fits("click the X button on the notification", "See Challenges"), Some(false));
        assert_eq!(click_fits("the X button", "إغلاق"), Some(true));
        assert_eq!(click_fits("join the game", "Enter the game"), Some(true));
        assert_eq!(click_fits("click the song name", "تشغيل الألبوم"), None);
        assert_eq!(click_fits("the donate button", "Donate"), Some(true));
    }

    #[test]
    fn the_song_that_was_searched_for() {
        for g in ["click the song", "click on the song name", "press the song title", "اضغط على اسم الاغنية", "the title of the video"] {
            assert!(means_song(g), "{g}");
        }
        for g in ["click the first song", "click the video", "click the album", "play the song Hello"] {
            assert!(!means_song(g), "{g}");
        }
        assert_eq!(video_named("click the song Lost on You").as_deref(), Some("Lost on You"));
        assert_eq!(video_named("click the video"), None);
        assert!(title_share("LP - Lost On You (Official Video)", "the song lost on you") == 1.0);
        assert!(title_share("The Pedestrian 24 minutes", "lost on you") < 0.5);
        assert!(!is_title("مشاهدة") && !is_title("تشغيل الألبوم") && !is_title("4:28") && is_title("LP - Lost On You"));
        assert_eq!(searched_title("(31) lost on you - YouTube - Google Chrome").as_deref(), Some("lost on you"));
        assert_eq!(searched_title("YouTube - Google Chrome"), None);
    }

    #[test]
    fn word_is_not_always_word() {
        for g in ["Okay, open this word", "Click the word premium in the screen", "Create a new word", "open the word premium"] {
            assert!(!may_uncover(g, "Word", false), "{g}");
        }
        assert!(may_uncover("open Word", "Word", false) && may_uncover("open Word and write a letter", "Word", false) && may_uncover("open the file budgit", "budget.xlsx", false));
        assert!(may_uncover("افتح ستيم", "Steam", false) && may_uncover("open the letter for Sara please", "letter for Sara.docx", false));
        assert!(may_uncover("click the Steam icon on the desktop", "Steam", true) && !may_uncover("start uh the word", "Word", true));
        assert!(!may_uncover("open Word", "Word", true) && may_uncover("open the program Word", "Word", true));
    }

    #[test]
    fn staying_in_the_game() {
        assert_eq!(game_only("Okay, all my commands now is in the game so do not do anything out the game. Okay"), Some(true));
        assert_eq!(game_only("you can leave the game now"), Some(false));
        for g in ["exit the game", "play the game", "open the game", "don't stop"] {
            assert_eq!(game_only(g), None, "{g}");
        }
    }

    #[test]
    fn asked_about_what_it_knows() {
        for g in ["What did you learn", "Okay, tell me what is saved", "what do you remember", "وش تعلمت"] {
            assert!(asks_learned(g), "{g}");
        }
        for g in ["learn how to open the inventory", "what should I learn", "what is on the screen", "learn this"] {
            assert!(!asks_learned(g), "{g}");
        }
        assert_eq!((nearest("loads folder", &folders()).as_deref(), nearest("the red folder", &folders())), (Some("Downloads"), None));
        assert_eq!(nearest("documens", &folders()).as_deref(), Some("Documents"));
        assert!(numbers_on("But numbers on it so I can tell you what to choose") && numbers_on("put numbers on the chats") && !numbers_on("type the numbers"));
        assert!(!numbers_on("what are the numbers on it") && !numbers_on("write the numbers on the page"));
    }

    #[test]
    fn corrections() {
        assert!(tries_again("Try again") && tries_again("try it one more time") && !tries_again("try to open the inventory now") && !tries_again("again"));
        let y = |g: &str| renamed(g);
        assert_eq!(y("No, it's not Ross, it's Lost on You"), Some((Some("Ross".into()), "Lost on You".into())));
        assert_eq!(y("no, I mean dogs"), Some((None, "dogs".into())));
        assert_eq!(y("It's not cats it is dogs"), Some((Some("cats".into()), "dogs".into())));
        for g in ["It's not a button in the screen you need to press the button on the keyboard", "No, you can see it if you stay and look carefully. It's in the middle", "no", "no it's in the left", "open YouTube", "not now"] {
            assert_eq!(y(g), None, "{g}");
        }
        assert!(stays_there("stay on it") && stays_there("keep the mouse there") && !stays_there("keep playing it"));
    }

    #[test]
    fn keys_and_hints() {
        assert_eq!(key_in("the inventory button (E)", "try to open the inventory now").as_deref(), Some("e"));
        assert_eq!(key_in("E", "try to open the inventory").as_deref(), Some("e"));
        assert_eq!((key_in("the folder V", "open the folder V"), key_in("the X button", "close it"), key_in("Play", "click play")), (None, None, None));
        assert_eq!(hint("try to jump When you are stuck at the same time just jump and move"), Some(Hint { keys: vec!["w", "space"], turn: 500 }));
        assert_eq!(hint("go left").unwrap().turn, 300);
        assert_eq!((hint("Do you hear me"), hint("go back to the YouTube tab")), (None, None));
    }

    #[test]
    fn complaints_and_offers() {
        for g in ["You did it not search for Amazon you just opened a new tab and uh did nothing", "No you did open it", "you closed the wrong tab"] {
            assert!(complains(g), "{g}");
        }
        for g in ["you need to press the button", "you opened the wrong one close it", "did you hear me", "open YouTube"] {
            assert!(!complains(g), "{g}");
        }
        assert!(offers("I can look that up. Do you want me to search for it?") && !offers("What did you mean?"));
        assert_eq!(without_fillers("search for uh lost on you"), "search for lost on you");
        assert_eq!((without_fillers("open YouTube, please").as_str(), without_fillers("uh").as_str()), ("open YouTube, please", "uh"));
    }
}
