//! Understanding "learn this": what the user teaches, and which lesson fits a command.

use crate::intent::{words, Word};

/// Words that carry no meaning of their own in a command.
const FILLER: &[&str] = &[
    "the", "a", "an", "to", "please", "me", "for", "my", "in", "on", "this", "that", "game", "now", "how", "can", "you", "i", "want", "and", "it",
    "لي", "في", "من", "علي", "هذا", "هذي", "كيف", "ابغاك", "ابيك", "ابغي", "ابي", "الحين", "طيب", "لو", "سمحت", "ممكن", "ال", "اللعبه", "و",
];

/// The core of a word, so "اكسر", "يكسر" and "تكسر", or "tree" and "trees", count as the same.
fn stem(w: &str) -> String {
    let mut s = w.strip_prefix("ال").filter(|r| r.chars().count() > 2).unwrap_or(w).to_string();
    if s.is_ascii() {
        for end in ["ing", "s"] {
            if let Some(r) = s.strip_suffix(end).filter(|r| r.len() > 2) {
                return r.to_string();
            }
        }
        return s;
    }
    if s.chars().count() > 3 && s.starts_with(['ا', 'ي', 'ت', 'ن']) {
        s = s.chars().skip(1).collect();
    }
    for end in ["ها", "ات", "ه", "ا"] {
        if let Some(r) = s.strip_suffix(end).filter(|r| r.chars().count() > 2) {
            return r.to_string();
        }
    }
    s
}

pub fn core_words(text: &str) -> Vec<String> {
    words(text)
        .into_iter()
        .filter(|w| !FILLER.contains(&w.norm.as_str()))
        .map(|w| stem(&w.norm))
        .collect()
}

/// How well a lesson fits: 2 = this is what it is about, 1 = related, 0 = something else.
pub fn fit(trigger: &str, goal: &str) -> u8 {
    let (t, g) = (core_words(trigger), core_words(goal));
    if t.is_empty() || g.is_empty() {
        return 0;
    }
    let shared = t.iter().filter(|w| g.contains(w)).count();
    if shared == t.len() && g.len() <= t.len() + 1 {
        2
    } else if shared > 0 {
        1
    } else {
        0
    }
}

fn text_of(t: &[Word]) -> String {
    t.iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Copy, PartialEq)]
enum Lead {
    None,
    /// "To break a tree, ...": a lesson only when keys to press follow.
    Purpose,
    /// "Learn ...", "when I say ...".
    Sure,
}

/// Leading words that announce a lesson, and how sure they are.
fn strip_lead(t: &[Word]) -> (usize, Lead) {
    let (mut i, mut learn, mut when, mut say, mut purpose) = (0, false, false, false, false);
    while let Some(w) = t.get(i).map(|w| w.norm.as_str()) {
        match w {
            "learn" | "teach" | "تعلم" | "اتعلم" | "اعلمك" | "علمك" | "بعلمك" => learn = true,
            "when" | "whenever" | "if" | "لما" | "اذا" | "لو" => when = true,
            "say" | "tell" | "ask" | "اقول" | "اقولك" | "قلت" | "اقلك" | "قلتلك" | "اطلب" | "طلبت" => say = true,
            "to" | "عشان" | "علشان" => purpose = true,
            "i" | "you" | "how" | "كيف" | "لك" | "منك" | "انك" | "ان" | "انه" => {}
            "this" | "هذا" | "هذي" if learn && !when => {}
            _ => break,
        }
        i += 1;
    }
    // "Learn this: if you are not sure, ask me" is a rule, nobody will ever say "not sure" as a command
    let lead = if when && !say {
        Lead::None
    } else if learn || (when && say) {
        Lead::Sure
    } else if purpose {
        Lead::Purpose
    } else {
        Lead::None
    };
    (i, lead)
}

fn must(w: &str) -> bool {
    matches!(w, "لازم" | "المفروض" | "سوي" | "سو" | "تسوي" | "then" | "do" | "should" | "must")
}

fn presses(w: &str) -> bool {
    matches!(w, "press" | "hold" | "click" | "اضغط" | "تضغط" | "امسك" | "تمسك" | "اكبس")
}

fn acts(w: &str) -> bool {
    presses(w) || matches!(w, "افتح" | "open" | "شغل" | "اكتب" | "type")
}

/// The instruction without "you should", "لازم".
fn instruction(t: &[Word]) -> &[Word] {
    let n = t
        .iter()
        .take_while(|w| must(&w.norm) || matches!(w.norm.as_str(), "you" | "have" | "need" | "to" | "just" | "انك" | "كذا"))
        .count();
    &t[n..]
}

/// "تعلم: عشان تكسر شجرة، اضغط كليك يسار مطول" → what it is for and how it is done.
/// `last` is the command before this one, which "لا، لازم تضغط shift" corrects.
pub fn parse_lesson(text: &str, last: &str) -> Option<(String, String)> {
    let all = words(text);
    let skip = all
        .iter()
        .take_while(|w| matches!(w.norm.as_str(), "no" | "not" | "like" | "that" | "لا" | "مو" | "كذا" | "غلط"))
        .count();
    let rest = &all[skip..];
    let corrects = match rest.first().map(|w| w.norm.as_str()) {
        Some("لازم" | "المفروض") => true,
        Some("you") => matches!(rest.get(1).map(|w| w.norm.as_str()), Some("should" | "have" | "need" | "must")),
        _ => false,
    };
    if corrects {
        // Only keys: "you should open the other one" is about this one time
        let how = instruction(rest);
        let keys = how.first().is_some_and(|w| presses(&w.norm));
        return (keys && !core_words(last).is_empty()).then(|| (last.trim().to_string(), text_of(how)));
    }
    let (lead, sure) = strip_lead(&all);
    if sure == Lead::None {
        return None;
    }
    let clear = |how: &[Word]| sure == Lead::Sure || how.first().is_some_and(|w| presses(&w.norm));
    // The first comma or colon that stands after some words of the trigger
    for (i, c) in text.char_indices().filter(|(_, c)| matches!(c, ',' | '،' | ':' | '=')) {
        let left = words(&text[..i]);
        let (n, _) = strip_lead(&left);
        if n >= left.len() {
            continue;
        }
        let right = words(&text[i + c.len_utf8()..]);
        let how = instruction(&right);
        if how.is_empty() || !clear(how) || core_words(&text_of(&left[n..])).is_empty() {
            return None;
        }
        // Keep the punctuation of longer instructions: it separates their steps
        let raw = text[i + c.len_utf8()..].trim();
        let how = if how.len() == right.len() { raw.to_string() } else { text_of(how) };
        return Some((text_of(&left[n..]), how));
    }
    let body = &all[lead..];
    let cut = (1..body.len()).find(|i| must(&body[*i].norm) || acts(&body[*i].norm))?;
    let how = instruction(&body[cut..]);
    let ok = !how.is_empty() && clear(how) && !core_words(&text_of(&body[..cut])).is_empty();
    ok.then(|| (text_of(&body[..cut]), text_of(how)))
}

/// "انس كيف تكسر الشجرة", "forget how to jump"
pub fn parse_forget(text: &str) -> Option<String> {
    let t = words(text);
    if !matches!(t.first()?.norm.as_str(), "forget" | "انس" | "انسي") {
        return None;
    }
    let what = text_of(&t[1..]);
    (!core_words(&what).is_empty()).then_some(what)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lessons_in_both_languages() {
        let l = |s: &str| parse_lesson(s, "اقفز بعيد");
        for (s, on, how) in [
            ("تعلم: عشان تكسر شجرة، اضغط كليك يسار مطول", "تكسر شجرة", "اضغط كليك يسار مطول"),
            ("لما اقولك اركض اضغط w و shift مع بعض", "اركض", "اضغط w و shift مع بعض"),
            ("اذا قلت لك وضع الدراسة، افتح كروم ثم نزل الصوت", "وضع الدراسة", "افتح كروم ثم نزل الصوت"),
            ("learn: to break a tree, hold left click for 3 seconds", "break a tree", "hold left click for 3 seconds"),
            ("when I say goodnight, mute the sound", "goodnight", "mute the sound"),
            ("To open the inventory, press e", "open the inventory", "press e"),
            ("لا، لازم تضغط w و space", "اقفز بعيد", "تضغط w و space"),
        ] {
            assert_eq!(l(s), Some((on.to_string(), how.to_string())), "{s}");
        }
        for s in [
            "افتح يوتيوب",
            "اكسر شجرة",
            "لما تخلص اقفل الملف",
            "open the file, then close it",
            "to be or not to be",
            "عشان اشوفه، افتح الملف",
            "لازم تفتح يوتيوب",
            "Okay learn this if you are not sure, ask me",
            "learn this if you are not sure, ask me",
            "تعلم هذا اذا ما كنت متاكد، اسالني",
            "لا",
        ] {
            assert_eq!(l(s), None, "{s}");
        }
        assert_eq!(parse_forget("انس كيف تكسر الشجرة").as_deref(), Some("كيف تكسر الشجرة"));
    }

    #[test]
    fn a_lesson_fits_other_forms_of_the_words() {
        assert_eq!(fit("تكسر شجرة", "اكسر الشجرة"), 2);
        assert_eq!(fit("break a tree", "break the trees please"), 2);
        assert_eq!(fit("تكسر شجرة", "روح عند الشجرة"), 1);
        assert_eq!(fit("تكسر شجرة", "افتح يوتيوب"), 0);
    }
}
