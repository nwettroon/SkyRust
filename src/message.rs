//! Messages to other people. What is sent cannot be taken back: a message for one person once went to whoever was open.
//! So the words of the user decide whether it is a message at all, the model only takes it apart, everything it says is
//! compared with what was really said, and nothing is sent before the open chat shows the name.
//! No program is known here by name: it goes by what the window calls itself and its fields.

use crate::intent::{words, Word};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    pub person: String,
    /// Empty: the program that is in front.
    pub program: String,
    pub words: String,
}

const SEND: &[&str] = &["send", "ارسل", "ارسلي", "ارسلو", "رسل", "ابعث", "ابعثي"];
const TELL: &[&str] = &["tell", "message", "text", "dm", "قل", "قول", "قولي", "بلغ", "خبر"];
const CALL: &[&str] = &["كلم", "راسل"];
/// Before a command, or between two of them.
const LEAD: &[&str] = &["and", "then", "please", "to", "you", "just", "now", "و", "ثم", "بعدين", "وبعدين", "بعدها", "وبعدها", "ابغاك", "ابيك", "ممكن", "لو", "سمحت"];
/// Nobody in particular, or no person at all.
const NOBODY: &[&str] = &[
    "me", "us", "you", "it", "him", "her", "them", "this", "that", "these", "the", "a", "an", "what", "if", "to", "is", "on", "in", "box", "says", "myself", "all",
    "لي", "لنا", "له", "لها", "لهم", "لك", "لكم", "لما", "لو", "لين", "ليش", "ليه", "لا", "لان", "لازم",
];
/// Things that are sent but are no message in words.
const THINGS: &[&str] = &[
    "file", "files", "photo", "picture", "image", "email", "mail", "link", "screenshot", "video", "folder", "money", "ملف", "الملف", "صوره", "الصوره", "ايميل", "بريد", "رابط",
    "الرابط", "فيديو", "الفيديو", "فلوس",
];
const MESSAGE: &[&str] = &["message", "msg", "text", "رساله", "الرساله", "مسج"];

fn norms(text: &str) -> Vec<String> {
    words(text).into_iter().map(|w| w.norm).collect()
}

/// The words of a name on the screen: "@Nova" and "Nova," are Nova.
fn shown(label: &str) -> Vec<String> {
    norms(&label.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>())
}

fn is(list: &[&str], w: &str) -> bool {
    list.contains(&w)
}

/// "لاحمد" -> "احمد": who it is for, in Arabic one letter in front of the name.
fn for_whom(w: &str) -> Option<&str> {
    w.strip_prefix('ل').filter(|r| r.chars().count() >= 2 && !is(NOBODY, w))
}

/// "وارسل" is "and send".
fn verb(w: &str) -> &str {
    w.strip_prefix('و').filter(|r| is(SEND, r) || is(TELL, r) || is(CALL, r)).unwrap_or(w)
}

/// Where the command to send something begins.
fn begins(t: &[String]) -> Option<usize> {
    (0..t.len()).find(|&i| {
        let v = verb(&t[i]);
        let command = i == 0 || v != t[i] || is(LEAD, &t[i - 1]);
        command && (is(SEND, v) || is(TELL, v) || is(CALL, v))
    })
}

/// Whether somebody else shall get a message, from the words alone. The small model said yes to "tell me a joke".
pub fn asks(goal: &str) -> bool {
    let t = norms(goal);
    let Some(i) = begins(&t) else { return false };
    let teaches = t.iter().any(|w| matches!(w.as_str(), "learn" | "teach" | "تعلم" | "علمتك")) || goal.to_lowercase().contains("when i say") || t.windows(2).any(|p| matches!((p[0].as_str(), p[1].as_str()), ("لما" | "اذا", "اقول" | "قلت")));
    if teaches || matches!(t[0].as_str(), "did" | "do" | "does" | "have" | "has" | "why" | "who" | "when" | "what" | "how" | "هل" | "ليش" | "ليه" | "وش" | "ايش" | "متي" | "مين" | "كيف") || i > 0 && matches!(t[i - 1].as_str(), "don't" | "dont" | "not" | "never" | "لا") {
        return false;
    }
    let (v, rest) = (verb(&t[i]), &t[i + 1..]);
    let Some(next) = rest.first() else { return false };
    let named = |w: &String| !is(NOBODY, w) && !is(THINGS, w) && !is(MESSAGE, w);
    let to_somebody = rest.iter().any(|w| for_whom(w).is_some()) || rest.windows(2).any(|p| matches!(p[0].as_str(), "to" | "الي") && named(&p[1]));
    if is(SEND, v) {
        if rest.iter().any(|w| is(THINGS, w)) {
            return false;
        }
        return to_somebody || v == "send" && named(next) && rest.len() > 1;
    }
    if is(CALL, v) {
        return named(next) && rest.iter().any(|w| is(TELL, verb(w)));
    }
    if v == "بلغ" || v == "خبر" {
        return named(next) && rest.len() > 1;
    }
    if v == "text" && matches!(next.as_str(), "size" | "color" | "colour" | "font" | "field" | "document" | "bigger" | "smaller") {
        return false;
    }
    if v.is_ascii() {
        return named(next) && rest.len() > 1;
    }
    for_whom(next).is_some()
}

/// Something may be sent to somebody, although it is not clear to whom: nothing of that kind is sent without asking.
pub fn may_send(goal: &str) -> bool {
    let t = norms(goal);
    begins(&t).is_some_and(|i| t.len() > i + 2) && !t.iter().any(|w| matches!(w.as_str(), "joke" | "نكته"))
}

pub const TAKE_APART: &str = "The user talks to a PC assistant and wants it to send a chat message to somebody. Take the request apart. Answer with JSON.\n\
person: who gets it, exactly as the user said the name, without \"to\" or the Arabic letter that means \"to\". Empty if no name was said.\n\
program: the chat program, in English. Empty if none was said.\n\
words: only what the other person shall read, in the language of the user, as the user would write it to them (\"that I am late\" becomes \"I am late\"). Never add anything, never translate.";

pub fn form() -> Value {
    json!({
        "type": "object",
        "properties": { "person": { "type": "string" }, "program": { "type": "string" }, "words": { "type": "string" } },
        "required": ["person", "program", "words"]
    })
}

/// Arabic letters as the Latin ones that sound like them: a chat may write "Ahmed" where the user says أحمد.
fn latin(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'ا' | 'أ' | 'إ' | 'آ' | 'ى' | 'ع' | 'ء' | 'ئ' | 'ؤ' | 'ة' => "a",
            'ب' => "b",
            'ت' | 'ط' => "t",
            'ث' => "th",
            'ج' => "j",
            'ح' | 'ه' => "h",
            'خ' => "kh",
            'د' | 'ض' => "d",
            'ذ' | 'ز' | 'ظ' => "z",
            'ر' => "r",
            'س' | 'ص' => "s",
            'ش' => "sh",
            'غ' => "gh",
            'ف' => "f",
            'ق' | 'ك' => "k",
            'ل' => "l",
            'م' => "m",
            'ن' => "n",
            'و' => "o",
            'ي' => "i",
            _ => "",
        })
        .collect()
}

fn sounds_like(a: &str, b: &str) -> f32 {
    let plain = |s: &str| if crate::say::is_arabic(s) { latin(s) } else { s.to_string() };
    crate::sound::score(&plain(a), &plain(b))
}

/// The words of the request, also without the small letters that Arabic glues to them.
fn said_words(goal: &str) -> Vec<String> {
    let mut all = Vec::new();
    for w in norms(goal) {
        for p in ["ل", "و", "ب", "لل", "ان"] {
            if let Some(r) = w.strip_prefix(p).filter(|r| r.chars().count() >= 2) {
                all.push(if p == "لل" { format!("ال{r}") } else { r.to_string() });
            }
        }
        all.push(w);
    }
    all
}

fn joined(t: &[Word]) -> String {
    t.iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ").trim_matches(|c: char| c == ':' || c == ',' || c == '،' || c.is_whitespace()).to_string()
}

/// Taken apart by the words alone, for when the model says something that was not said.
fn split(goal: &str) -> Message {
    let t = words(goal);
    let n: Vec<String> = t.iter().map(|w| w.norm.clone()).collect();
    let Some(i) = begins(&n) else { return Message::default() };
    let mut person = None;
    for k in i + 1..t.len() {
        if let Some(r) = for_whom(&n[k]) {
            let _ = r;
            person = Some((t[k].orig.chars().skip(1).collect::<String>(), k + 1));
            break;
        }
        if matches!(n[k].as_str(), "to" | "الي") && t.get(k + 1).is_some_and(|w| !is(NOBODY, &w.norm)) {
            person = Some((t[k + 1].orig.clone(), k + 2));
            break;
        }
        if k == i + 1 && !is(NOBODY, &n[k]) && !is(MESSAGE, &n[k]) && (n[i].is_ascii() || is(CALL, verb(&n[i])) || matches!(verb(&n[i]), "بلغ" | "خبر")) {
            let my = n[k] == "my" && t.len() > k + 1;
            person = Some((t[k + usize::from(my)].orig.clone(), k + 1 + usize::from(my)));
            break;
        }
    }
    let Some((person, mut at)) = person else { return Message::default() };
    let mut program = String::new();
    loop {
        let w = n.get(at).map_or("", |w| w.as_str());
        if matches!(w, "on" | "in" | "في" | "علي" | "ع") && at + 1 < t.len() && program.is_empty() {
            program = t[at + 1].orig.clone();
            at += 2;
        } else if is(MESSAGE, w) || matches!(w, "a" | "the") && n.get(at + 1).is_some_and(|x| is(MESSAGE, x)) || matches!(w, "saying" | "say" | "says" | "that" | "tell" | "him" | "her" | "them" | "and" | "له" | "لها" | "لهم" | "ان" | "انه") || is(TELL, verb(w)) {
            at += 1;
        } else {
            break;
        }
    }
    Message { person: joined(&words(&person)), program, words: joined(&t[at.min(t.len())..]) }
}

/// What the model said, as far as the user really said it.
pub fn read(answer: &str, goal: &str) -> Message {
    let v: Value = serde_json::from_str(answer.trim()).unwrap_or_default();
    let text = |k: &str| v[k].as_str().unwrap_or("").trim().trim_matches('"').to_string();
    let (said, own) = (said_words(goal), split(goal));
    let known = |w: &String| said.contains(w);
    let name: Vec<Word> = words(&text("person")).into_iter().filter(|w| w.norm.chars().count() > 1).collect();
    let real_name = !name.is_empty() && name.iter().all(|w| known(&w.norm) && !is(NOBODY, &w.norm));
    let person = if real_name { joined(&name) } else { own.person.clone() };
    let program = text("program");
    let heard = |p: &str| !p.is_empty() && norms(goal).iter().any(|w| sounds_like(w.trim_start_matches("ال"), p) >= 0.7);
    let program = if heard(&program) { program } else { own.program.clone() };
    let w = norms(&text("words"));
    let share = w.iter().filter(|x| known(x)).count() as f32 / w.len().max(1) as f32;
    // The whole command is no message
    let repeats = begins(&w).is_some_and(|i| i == 0) && w.len() + 1 >= norms(goal).len();
    let told = !w.is_empty() && share >= 0.6 && !repeats;
    let words = if told { text("words") } else { own.words };
    // "Tell him to come fast" is "come fast" to him
    let words = ["to ", "that "].iter().find_map(|s| words.strip_prefix(s)).map_or(words.clone(), str::to_string);
    Message { person, program, words }
}

#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub enum Fit {
    No,
    /// It only sounds like the name, or is written in other letters.
    Near,
    Name,
}

/// Whether something on the screen is called like the person.
pub fn fits(person: &str, label: &str) -> Fit {
    let (p, l) = (shown(person), shown(label));
    // A line of a chat that mentions the name is not the person
    if p.is_empty() || l.is_empty() || l.len() > p.len() + 6 {
        return Fit::No;
    }
    if l.windows(p.len()).take(3).any(|w| w == p) {
        return Fit::Name;
    }
    let first = l[..p.len().min(l.len())].join(" ");
    if sounds_like(person, &first) >= 0.8 { Fit::Near } else { Fit::No }
}

/// The open chat is the one with this person: the window or the box to write in says so. "#name" is a room, no person.
pub fn is_open(person: &str, title: &str, fields: &[&str]) -> bool {
    let p = shown(person);
    let says = |text: &str| {
        let l = shown(text);
        !p.is_empty() && l.windows(p.len()).any(|w| w == p) && !text.to_lowercase().contains(&format!("#{}", person.to_lowercase()))
    };
    says(title) || fields.iter().any(|f| shown(f).len() <= p.len() + 6 && says(f))
}

/// "Send it", "yes": the answer to "shall I send it?".
pub fn says_yes(goal: &str) -> bool {
    let t = norms(goal);
    let core = |w: &String| matches!(w.as_str(), "send" | "yes" | "yeah" | "yep" | "sure" | "ok" | "okay" | "continue" | "done" | "ارسلها" | "ارسله" | "ارسل" | "ايه" | "اي" | "ايوه" | "نعم" | "تمام" | "كمل" | "صح");
    let small = |w: &String| matches!(w.as_str(), "it" | "now" | "please" | "the" | "message" | "الحين" | "طيب" | "الرساله" | "go" | "ahead" | "خلاص");
    t.iter().any(core) && t.iter().all(|w| core(w) || small(w))
}

pub fn says_no(goal: &str) -> bool {
    let t = norms(goal);
    t.len() <= 5 && t.iter().any(|w| matches!(w.as_str(), "no" | "nope" | "don't" | "dont" | "cancel" | "لا" | "الغ" | "الغي" | "الغها"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_messages_to_others_count() {
        for g in [
            "open Discord and send message to Nova tell him to come fast",
            "send Sara a message on WhatsApp saying I will call her later",
            "tell Khalid on Discord that the game starts at nine",
            "message my brother I arrived",
            "send hello to Lena",
            "I want you to send a message to Omar",
            "ارسل لأحمد في الديسكورد إني بتأخر",
            "قل لخالد في الديسكورد يدخل اللعبة",
            "ارسل رسالة لنورة وقول لها كل عام وأنت بخير",
            "افتح الواتساب وارسل لسارة أنا في الطريق",
            "كلم فهد في التلقرام قل له وينك",
        ] {
            assert!(asks(g), "{g}");
        }
        for g in [
            "tell me a joke", "tell me what is on the screen", "send it", "send this", "type good morning", "write hello in the search box", "open Discord", "send the file to Ahmed",
            "send me a reminder", "did you send a message to Nova", "I tell you to stop", "don't send a message to Nova", "what does the message say", "text size bigger",
            "قل لي نكتة", "ارسلها", "وش مكتوب في الرسالة", "اكتب موعد الدكتور في المفكرة", "ارسل الملف لأحمد", "لا ترسل لأحمد شي", "when I say hi, send hello to Sam",
        ] {
            assert!(!asks(g), "{g}");
        }
        assert!(may_send("send him a message that I am late") && !may_send("tell me a joke") && !may_send("send it"));
    }

    #[test]
    fn only_what_was_said_is_sent() {
        let m = |p: &str, g: &str, w: &str| Message { person: p.into(), program: g.into(), words: w.into() };
        let read = |p: &str, g: &str, w: &str, goal: &str| super::read(&json!({ "person": p, "program": g, "words": w }).to_string(), goal);
        let goal = "ارسل لأحمد في الديسكورد إني بتأخر";
        assert_eq!(read("أحمد", "Discord", "إني بتأخر", goal), m("أحمد", "Discord", "إني بتأخر"));
        // It answered with a name in other letters, translated the words, or made some up
        assert_eq!(read("Ahmed", "Discord", "I am late", goal), m("أحمد", "Discord", "إني بتأخر"));
        assert_eq!(read("أحمد", "Discord", "أنا وصلت البيت", goal).words, "إني بتأخر");
        let goal = "write to Ahmed good luck tomorrow";
        assert_eq!(read("Ahmed", "chat", "good luck tomorrow", goal), m("Ahmed", "", "good luck tomorrow"));
        let goal = "ارسل رسالة لنورة في الواتساب وقول لها كل عام وأنت بخير";
        assert_eq!(read("نورة", "WhatsApp", goal, goal), m("نورة", "WhatsApp", "كل عام وأنت بخير"));
        let goal = "tell Khalid on Discord that the game starts at nine";
        assert_eq!(super::read("nonsense", goal), m("Khalid", "Discord", "the game starts at nine"));
        assert_eq!(super::read("{}", "message my brother I arrived"), m("brother", "", "I arrived"));
        assert_eq!(super::read("{}", "send a message to Omar").words, "");
        assert_eq!(super::read("{}", "send a message to Nova tell him to come fast"), m("Nova", "", "come fast"));
    }

    #[test]
    fn the_right_chat_is_recognised() {
        assert_eq!((fits("Nova", "Nova"), fits("nova", "Nova, online"), fits("أحمد", "Ahmed"), fits("Nova", "Omar7")), (Fit::Name, Fit::Name, Fit::Near, Fit::No));
        assert_eq!(fits("Nova", "I talked to Nova yesterday about the new game we play"), Fit::No);
        assert!(is_open("Nova", "@Nova - Discord", &[]) && is_open("Nova", "Chat", &["Message @Nova"]));
        assert!(!is_open("Nova", "@omar7 - Discord", &["Message @omar7"]) && !is_open("Nova", "#nova | Friends - Discord", &["Message #nova"]) && !is_open("", "Chat", &[]));
    }

    #[test]
    fn yes_and_no_to_sending() {
        assert!(says_yes("send it") && says_yes("ارسلها") && says_yes("Yes, please.") && !says_yes("send it to Omar") && !says_yes("open YouTube"));
        assert!(says_no("لا ترسلها") && says_no("no") && !says_no("send it"));
    }
}
