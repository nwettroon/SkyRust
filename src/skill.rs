//! Skills: what the user explains in any words, or what worked after some trying. The model writes down what it is
//! called, where it belongs, when to do it and how; `learn.rs` only knows fixed sentences.

use serde_json::{json, Value};

pub const LEARN: &str = "You keep the memory of an assistant that lives on a Windows PC and controls it. Work out what the user wants the assistant to learn now. Words like \"this\", \"it\", \"that way\" mean what was talked about or done just before. The user's words were written down by a machine that mishears, and may be English or Gulf Arabic. Answer with JSON: {\"kind\":\"...\",\"told\":true,\"name\":\"...\",\"where\":\"...\",\"when\":\"...\",\"how\":\"...\",\"question\":\"...\"}\n\
told: true only if the user said, now or before in the talk, how THIS is done. False when they only name what you should learn; then leave how empty and ask in question how it is done.\n\
kind skill = the user explains how something is done, or how it should have been done. kind fact = something to remember about the user or the computer. kind none = nothing is taught: a command to do something now, a question, or small talk.\n\
name: what is done, in a few words, like the user would ask for it.\n\
where: the program, game or site, only if the user names it or says \"this game\", \"this program\"; otherwise \"anywhere\".\n\
when: in which situation to do it.\n\
how: every step in the right order, as \"1. ... 2. ...\", with the exact keys, buttons and numbers the user said. For a fact: the whole fact in one sentence. Never add a step, a key or a number the user did not say. What is another one each time (the song asked for, the file, the person) is written as what it stands for, so that the skill fits every time: not \"click the song title\" but \"click the video whose title is the song that was asked for, in the middle of the results\".\n\
question: only when the steps are missing and the talk does not tell them either: one short question to the user. Otherwise empty.\n\
Example: in front \"Budget.xlsx - Excel\", the user says \"in this program, when I tell you to add up the numbers you click the empty cell under the numbers first, then alt and equals, then enter\" -> {\"kind\":\"skill\",\"told\":true,\"name\":\"add up the numbers\",\"where\":\"Excel\",\"when\":\"the user wants the sum of a column\",\"how\":\"1. Click the empty cell under the numbers. 2. Press Alt and =. 3. Press Enter.\",\"question\":\"\"}\n\
Example: \"learn how to print my homework\" -> {\"kind\":\"skill\",\"told\":false,\"name\":\"print the homework\",\"where\":\"\",\"when\":\"\",\"how\":\"\",\"question\":\"How do you print it? Tell me the steps.\"}";

pub const ALONE: &str = "You keep the memory of an assistant that lives on a Windows PC and controls it. It just finished a request after trying several things. Write down the way that worked, so that next time it does it at once. Answer with JSON: {\"kind\":\"...\",\"told\":true,\"name\":\"...\",\"where\":\"...\",\"when\":\"...\",\"how\":\"...\",\"question\":\"\"}\n\
kind skill = there is a clear way that worked. kind none = it is not clear what worked, or it is nothing that will be needed again.\n\
name: the request in a few general words. where: the program or site. when: the situation. how: only the steps that changed the screen, in order, as \"1. ... 2. ...\". Name buttons by what is written on them, never by coordinates. Never add a step that is not in the list.";

pub fn schema() -> Value {
    let text = json!({ "type": "string" });
    json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": ["skill", "fact", "none"] },
            "told": { "type": "boolean" },
            "name": text, "where": text, "when": text, "how": text, "question": text
        },
        "required": ["kind", "told", "name", "where", "when", "how", "question"]
    })
}

#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct Skill {
    pub kind: String,
    /// The user really said how; `None` in old answers.
    pub told: Option<bool>,
    pub name: String,
    #[serde(rename = "where")]
    pub place: String,
    pub when: String,
    pub how: String,
    pub question: String,
    /// `how` is what the user said, word for word.
    #[serde(skip)]
    pub verbatim: bool,
}

/// A word without its marks, for comparing only.
fn bare(w: &str) -> String {
    crate::intent::words(w).first().map(|w| w.norm.clone()).unwrap_or_default()
}

/// The sentence without "okay, learn this" in front of it; the rest stays as it was said.
fn without_opening(text: &str) -> String {
    const SMALL: &[&str] = &["okay", "ok", "so", "now", "please", "hey", "and", "just", "طيب", "تمام", "يلا", "الحين"];
    const LEARN: &[&str] = &["learn", "remember", "memorize", "save", "تعلم", "تذكر", "احفظ", "سجل"];
    const POINT: &[&str] = &["this", "that", "it", "skill", "lesson", "new", "ان", "انه", "هذا", "هذي", "هذه", "المهاره"];
    let all: Vec<&str> = text.split_whitespace().collect();
    let skip = |from: usize, list: &[&str]| from + all[from..].iter().take_while(|w| list.contains(&bare(w).as_str())).count();
    let start = skip(0, SMALL);
    let after = skip(start, LEARN);
    let from = if after > start { skip(after, POINT) } else { 0 };
    all[from..].join(" ").trim_start_matches([':', ',', '،', '-', ' ']).to_string()
}

/// What the user taught in their own words. `None`: they only pointed at something ("learn this", "that is the way").
pub fn own_words(begun: Option<&str>, said: &str) -> Option<String> {
    const EMPTY: &[&str] = &[
        "this", "that", "it", "is", "the", "a", "to", "how", "way", "do", "you", "i", "me", "my", "your", "like", "should", "have", "need", "from", "now", "on", "next", "time", "learn",
        "remember", "and", "so", "in", "memory", "information", "update", "save", "please", "okay", "again", "about", "what", "هذا", "هذي", "هذه", "الطريقه", "كذا", "تسويها", "في", "ذاكرتك",
        "حدث", "احفظ", "المعلومه", "تعلم", "لازم",
    ];
    let tells = |t: &str| crate::intent::words(t).iter().filter(|w| !EMPTY.contains(&w.norm.as_str())).count();
    let norm = |t: &str| crate::intent::words(t).into_iter().map(|w| w.norm).collect::<Vec<_>>().join(" ");
    let new = without_opening(said);
    let all = match begun.map(without_opening).filter(|b| tells(b) > 0) {
        // The answer only says again what was in the first sentence
        Some(b) if format!(" {} ", norm(&b)).contains(&format!(" {} ", norm(&new))) => b,
        Some(b) => format!("{}. {new}", b.trim_end_matches(['.', '…', ' '])),
        None => new,
    };
    (tells(&all) >= 2).then_some(all)
}

/// "Learn this: if you are not sure, ask me": a whole rule. There is nothing to work out or to ask back.
pub fn rule(said: &str) -> Option<String> {
    let rest = without_opening(said);
    if rest.split_whitespace().count() == said.split_whitespace().count() || crate::learn::parse_lesson(said, "").is_some() {
        return None;
    }
    let first = bare(rest.split_whitespace().next()?);
    let starts = ["if", "when", "whenever", "always", "never", "don't", "dont", "اذا", "لما", "دايم", "دايما", "دائما", "ابدا", "لا"];
    (starts.contains(&first.as_str()) && rest.split_whitespace().count() >= 4).then(|| own_words(None, said)).flatten()
}

/// Whether the user said where it belongs: by its name, or as "this game".
fn names_place(said: &str, place: &str) -> bool {
    let t: Vec<String> = crate::intent::words(said).into_iter().map(|w| w.norm).collect();
    let kind = |w: &str| ["game", "program", "app", "site", "website", "page", "لعبه", "اللعبه", "البرنامج", "التطبيق", "الموقع", "الصفحه"].contains(&w);
    let points = t.windows(2).any(|p| ["this", "هذا", "هذي", "هذه"].contains(&p[0].as_str()) && kind(&p[1]) || kind(&p[0]) && ["هذا", "هذي", "هذه"].contains(&p[1].as_str()));
    let named = crate::intent::words(place).iter().filter(|w| w.norm.chars().count() >= 3 && !kind(&w.norm)).any(|p| t.iter().any(|w| *w == p.norm || w.chars().count() >= 4 && crate::sound::score(w, &p.norm) >= 0.8));
    points || named
}

/// Kept as it was said: the model only finds out what it is about. A rule for everything ("if you are not sure, ask me")
/// gets no name, it is kept as a sentence that always counts.
pub fn as_said(mut s: Skill, begun: Option<&str>, said: &str) -> Skill {
    let whole = format!("{} {said}", begun.unwrap_or_default());
    if !names_place(&whole, &s.place) {
        s.place = "anywhere".into();
    }
    let Some(own) = own_words(begun, said) else { return s };
    let (name, heard) = (crate::learn::core_words(&s.name), crate::learn::core_words(&own));
    let there = name.iter().filter(|w| heard.contains(w)).count();
    if name.is_empty() || there * 3 < name.len() * 2 {
        s.kind = "fact".into();
    }
    s.how = own;
    s.when.clear();
    s.verbatim = true;
    s
}

/// Whether these steps come from the user: the model wrote its own when it was only told "learn this". Every key it
/// names and most of the other words have to be in what the user said, now or before.
pub fn said_by_user(how: &str, said: &str) -> bool {
    const KEYS: &[&str] = &["ctrl", "control", "alt", "shift", "enter", "escape", "esc", "tab", "delete", "backspace", "كنترول", "شفت", "انتر"];
    const SMALL: &[&str] = &[
        "the", "a", "an", "to", "of", "in", "on", "at", "it", "is", "and", "or", "then", "you", "user", "for", "with", "by", "press", "click", "key", "button", "first", "في", "علي", "ثم", "من", "الي",
        "اضغط", "زر", "اول",
    ];
    let same = |a: &str, b: &str| a == b || matches!((a, b), ("ctrl", "control") | ("control", "ctrl") | ("esc", "escape") | ("escape", "esc"));
    let heard: Vec<String> = crate::intent::words(said).into_iter().map(|w| w.norm).collect();
    let steps: Vec<String> = crate::intent::words(&how.replace(['+', '/'], " "))
        .into_iter()
        .map(|w| w.norm.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
        .filter(|w| !w.is_empty() && !SMALL.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()))
        .collect();
    let there = |w: &String| heard.iter().any(|h| same(h, w) || w.chars().count() >= 4 && h.chars().count() >= 4 && (h.starts_with(w.as_str()) || w.starts_with(h.as_str())));
    !steps.is_empty() && steps.iter().filter(|w| KEYS.contains(&w.as_str())).all(there) && steps.iter().filter(|w| there(w)).count() * 5 >= steps.len() * 3
}

/// Asks for the steps instead of keeping what the model made up.
pub fn ask_for_steps(s: &mut Skill) {
    let ar = crate::ollama::script_of(&s.name) == Some(crate::ollama::Language::Ar);
    s.how.clear();
    s.question = if ar { "كيف تسويها؟ قل لي الخطوات." } else { "How is it done? Tell me the steps." }.into();
}

pub fn read(raw: &str) -> Option<Skill> {
    let mut s: Skill = serde_json::from_str(raw.trim()).ok()?;
    for f in [&mut s.name, &mut s.place, &mut s.when, &mut s.how, &mut s.question] {
        *f = f.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    if s.kind == "skill" && s.told == Some(false) {
        // Whatever stands there was made up
        let asked = std::mem::take(&mut s.question);
        ask_for_steps(&mut s);
        if !asked.is_empty() {
            s.question = asked;
        }
    }
    // A question beside complete steps is only the model filling the form
    if s.how.chars().count() > 8 {
        s.question.clear();
    }
    let useful = match s.kind.as_str() {
        "skill" => !s.question.is_empty() || (!s.name.is_empty() && !s.how.is_empty()),
        "fact" => !s.how.is_empty(),
        _ => false,
    };
    useful.then_some(s)
}

/// Steps that name a place by its numbers, "at (18, 809)": right for one moment, and wrong as soon as a window moves.
pub fn by_position(how: &str) -> bool {
    let pair = |inside: &str| {
        let n: Vec<&str> = inside.split(',').map(str::trim).collect();
        n.len() == 2 && n.iter().all(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()))
    };
    how.to_lowercase().contains("coordinate") || how.split(['(', '[']).skip(1).any(|p| p.split([')', ']']).next().is_some_and(pair))
}

/// Whether it is worth asking the model if the user is teaching something. Too often costs a moment, never a wrong lesson.
pub fn sounds_like_teaching(text: &str) -> bool {
    let t: Vec<String> = crate::intent::words(text).into_iter().map(|w| w.norm).collect();
    let has = |list: &[&str]| t.iter().any(|w| list.contains(&w.as_str()));
    let line = format!(" {} ", t.join(" "));
    let said = |list: &[&str]| list.iter().any(|p| line.contains(&format!(" {p} ")));
    if has(&["learn", "teach", "skill", "remember", "memorize", "lesson", "تعلم", "اتعلم", "تتعلم", "اعلمك", "علمك", "بعلمك", "مهاره", "المهاره", "تذكر", "احفظها", "سجلها"]) {
        return true;
    }
    // "Update this information in your memory"
    if said(&["your memory", "ذاكرتك"]) && has(&["update", "save", "put", "keep", "store", "add", "write", "حدث", "احفظ", "حط", "سجل", "ضيف"]) {
        return true;
    }
    // Explanations: several parts, told as a rule and not as a command for now
    let rule = said(&[
        "you should", "you have to", "you need to", "you must", "supposed to", "when i say", "when i tell", "when i ask", "when you want", "if you want",
        "next time", "from now on", "the way to", "this is how", "that's how", "عشان", "علشان", "لما اقولك", "لما اقول", "لما تبي", "لما تبغي", "اذا قلت", "اذا تبي", "اذا تبغي",
        "المره الجايه", "من الحين", "كذا تسويها", "الطريقه", "المفروض", "لازم",
    ]);
    rule && t.len() >= 6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_in_numbers_is_no_lesson() {
        assert!(by_position("1. Locate the Google Chrome icon on the desktop at coordinates (18, 809). 2. Double-click it."));
        assert!(by_position("click [981,795]") && by_position("click at ( 5 , 7 )"));
        for good in ["1. Press Alt and =. 2. Press Enter.", "press ctrl+s (save)", "click the video (the first, in the middle)", "type 18, 809"] {
            assert!(!by_position(good), "{good}");
        }
    }

    #[test]
    fn explanations_are_noticed() {
        for g in [
            "when I tell you to place wood you first select it with its number then look at the ground and right click",
            "learn this",
            "you should press the number of the wood first",
            "عشان تحط خشب على الارض لازم اول تختار الخشب برقمه",
            "تعلم هذي",
            "Okay update this information in your memory",
        ] {
            assert!(sounds_like_teaching(g), "{g}");
        }
        for g in ["open youtube", "close the task manager", "how are you", "scroll down a bit", "افتح اليوتيوب", "why did you press that"] {
            assert!(!sounds_like_teaching(g), "{g}");
        }
    }

    #[test]
    fn it_is_kept_as_it_was_said() {
        let made = |name: &str, place: &str| Skill { kind: "skill".into(), name: name.into(), place: place.into(), when: "x".into(), how: "1. Wait for the user.".into(), ..Default::default() };
        // From the log: it became "wait for the user", and only in Discord
        let s = as_said(made("ask the user for clarification", "Discord"), Some("Okay learn this if you are not sure, ask me"), "Ask me");
        assert_eq!((s.kind.as_str(), s.place.as_str(), s.how.as_str(), s.when.as_str()), ("fact", "anywhere", "if you are not sure, ask me", ""));
        let s = as_said(made("open the inventory", "Minecraft"), None, "to open the inventory you need to press the E button");
        assert_eq!((s.kind.as_str(), s.place.as_str(), s.how.as_str()), ("skill", "anywhere", "to open the inventory you need to press the E button"));
        assert_eq!(as_said(made("open the inventory", "Minecraft"), None, "in Minecraft to open the inventory press E").place, "Minecraft");
        assert_eq!(as_said(made("open the inventory", "Minecraft"), None, "in this game, press E to open the inventory").place, "Minecraft");
        assert_eq!(as_said(made("تكتم الصوت", "Discord"), None, "عشان تكتم الصوت لازم تضغط حرف M").place, "anywhere");
        let s = as_said(made("print the homework", "Word"), Some("learn how to print my homework"), "press control P then enter");
        assert_eq!((s.place.as_str(), s.how.as_str()), ("anywhere", "how to print my homework. press control P then enter"));
        assert_eq!(rule("Okay learn this if you are not sure, ask me").as_deref(), Some("if you are not sure, ask me"));
        assert_eq!(rule("تعلم: اذا ما كنت متأكد اسألني").as_deref(), Some("اذا ما كنت متأكد اسألني"));
        for g in ["learn how to print my homework", "learn when I say goodnight, mute the sound", "if you see it, click it", "learn this"] {
            assert_eq!(rule(g), None, "{g}");
        }
        // Only pointed at: there are no words to keep
        for g in ["learn this", "Okay update this information in your memory", "that is the way to do it", "تعلم هذي"] {
            assert_eq!(own_words(None, g), None, "{g}");
        }
        assert_eq!(own_words(None, "تعلم ان المتصفح المفضل عندي هو فايرفوكس").as_deref(), Some("المتصفح المفضل عندي هو فايرفوكس"));
        assert_eq!(own_words(None, "from now on, always close the old tab first").as_deref(), Some("from now on, always close the old tab first"));
    }

    #[test]
    fn steps_nobody_said_are_not_kept() {
        // From the memory of a real user: "learn this" after "close YouTube tab only"
        let made_up = "1. Click the 'X' button on the YouTube tab to close it. 2. If needed, press Ctrl+T to open a new tab or use the browser's tab management to close only the YouTube tab.";
        assert!(!said_by_user(made_up, "close the YouTube tab only. Learn this"));
        assert!(!said_by_user("1. Press Enter.", "Learn this"));
        assert!(said_by_user("1. Press 3. 2. Look at the ground. 3. Right click.", "to place wood press 3 then look at the ground and right click. Learn that"));
        assert!(said_by_user("1. Press Ctrl+S. 2. Press Enter.", "you should press control S and then enter. Okay learn this"));
        assert!(said_by_user("1. اضغط حرف M.", "عشان تكتم الصوت اضغط حرف M. تعلم هذي"));
    }

    #[test]
    fn incomplete_answers_teach_nothing() {
        let of = |k: &str, n: &str, h: &str, q: &str| read(&json!({ "kind": k, "name": n, "where": "", "when": "", "how": h, "question": q }).to_string());
        assert!(of("none", "x", "y", "").is_none());
        assert!(of("skill", "", "press e now", "").is_none());
        assert_eq!(of("skill", "place wood", "", "Which key?").unwrap().question, "Which key?");
        let made_up = read(r#"{"kind":"skill","told":false,"name":"open my page","where":"","when":"","how":"1. Click the first link.","question":""}"#).unwrap();
        assert!(made_up.how.is_empty() && !made_up.question.is_empty());
        assert_eq!(of("skill", "place wood", "1. Press 3. 2. Right click.", "Which key?").unwrap().question, "");
    }
}
