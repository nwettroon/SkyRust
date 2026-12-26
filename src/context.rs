//! Sentences that only make sense with what was said or shown before, and the quality of a video.

use crate::intent::{pick_number, words};

fn norm(text: &str) -> Vec<String> {
    words(text).into_iter().map(|w| w.norm).collect()
}

/// "Just search in the internet and tell me": what to search for was said before. The word "wait" was searched for.
pub fn searches_that(goal: &str) -> bool {
    const SMALL: &[&str] = &[
        "ok", "okay", "wait", "no", "yes", "just", "please", "now", "then", "so", "well", "i", "said", "told", "want", "you", "to", "can", "could", "go", "and", "uh", "um", "in", "on",
        "the", "for", "it", "that", "this", "about", "tell", "me", "internet", "online", "web", "net", "google", "answer", "what", "is", "find", "out",
    ];
    let t = norm(goal);
    t.iter().any(|w| matches!(w.as_str(), "search" | "google")) && t.len() > 1 && t.iter().all(|w| w == "search" || SMALL.contains(&w.as_str()))
        && t.iter().any(|w| matches!(w.as_str(), "internet" | "online" | "web" | "net" | "it" | "that" | "tell" | "this"))
}

/// "Are you sure?" about an answer: it is looked up instead of being said once more.
pub fn doubts(goal: &str) -> bool {
    let line = norm(goal).join(" ");
    line.split(' ').count() <= 12 && (line.contains("are you sure") || line.starts_with("you sure") || line.contains("متاكد"))
}

/// "I said all of them" after closing only one.
pub fn says_all(goal: &str) -> bool {
    const SMALL: &[&str] = &["i", "said", "told", "you", "mean", "meant", "no", "all", "of", "them", "every", "one", "close", "the", "please", "it", "كلهم", "كلها", "قلت", "لك", "لا", "اقفل", "سكر", "جميع"];
    let t = norm(goal);
    t.len() <= 9 && t.iter().any(|w| matches!(w.as_str(), "all" | "every" | "كلهم" | "كلها")) && t.iter().all(|w| SMALL.contains(&w.as_str()))
}

/// "Open three new File Explorer tabs", also as it is misheard ("Filexolar").
pub fn folder_tabs(goal: &str) -> Option<usize> {
    let t = norm(goal);
    let tab = t.iter().any(|w| matches!(w.as_str(), "tab" | "tabs" | "tap" | "taps"));
    let explorer = t.iter().any(|w| w.starts_with("explor") || w.starts_with("filex"));
    let opens = t.iter().any(|w| matches!(w.as_str(), "open" | "new" | "add"));
    let closes = t.iter().any(|w| matches!(w.as_str(), "close" | "did" | "internet" | "go"));
    (tab && explorer && opens && !closes && t.len() <= 12).then(|| t.iter().find_map(|w| pick_number(w)).unwrap_or(1).min(9))
}

/// "Scroll up two times": the model writes the step once and loses the number.
pub fn times_said(goal: &str) -> Option<u32> {
    let t = norm(goal);
    if t.iter().any(|w| w == "twice") {
        return Some(2);
    }
    let at = t.iter().position(|w| matches!(w.as_str(), "times" | "time" | "مرات"))?;
    pick_number(t.get(at.checked_sub(1)?)?).map(|n| n as u32)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Quality {
    Height(u32),
    Best,
    Worst,
    /// None was said, or one that does not exist.
    Ask,
}

const HEIGHTS: [u32; 8] = [144, 240, 360, 480, 720, 1080, 1440, 2160];

/// "four eighty", "four hundred eighty", "fourteen forty", "480p" as a number.
fn number_in(t: &[String]) -> Option<u32> {
    let mut parts: Vec<u32> = Vec::new();
    let mut scale = 0;
    for w in t {
        let digits: String = w.chars().take_while(char::is_ascii_digit).collect();
        let v = match w.as_str() {
            "zero" => 0,
            "one" => 1,
            "two" => 2,
            "three" => 3,
            "four" => 4,
            "five" => 5,
            "six" => 6,
            "seven" => 7,
            "eight" => 8,
            "nine" => 9,
            "ten" => 10,
            "eleven" => 11,
            "twelve" => 12,
            "thirteen" => 13,
            "fourteen" => 14,
            "sixteen" => 16,
            "eighteen" => 18,
            "twenty" => 20,
            "thirty" => 30,
            "forty" => 40,
            "fifty" => 50,
            "sixty" => 60,
            "seventy" => 70,
            "eighty" => 80,
            "ninety" => 90,
            "hundred" | "thousand" => {
                scale = if w == "hundred" { 100 } else { 1000 };
                match parts.last_mut() {
                    Some(l) => *l *= scale,
                    None => parts.push(scale),
                }
                continue;
            }
            _ => match digits.parse() {
                Ok(v) => v,
                Err(_) => continue,
            },
        };
        match parts.last_mut() {
            Some(l) if scale > v => *l += v,
            _ => parts.push(v),
        }
        scale = 0;
    }
    let all: String = parts.iter().map(u32::to_string).collect();
    all.parse().ok()
}

/// What quality the video is to have. `asked`: which one was just asked, so a bare number is the answer.
pub fn quality(goal: &str, asked: bool) -> Option<Quality> {
    let t = norm(goal);
    let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.as_str()));
    let named = has(&["quality", "resolution", "الجوده", "جوده"]);
    let number = number_in(&t);
    if t.len() > 20 || has(&["search", "type", "write", "picture", "screenshot", "microphone"]) || !named && !(asked && number.is_some() && t.len() <= 8) {
        return None;
    }
    // "Open video 2" a minute after the quality is about something else
    let changes = has(&["change", "make", "set", "put", "raise", "lower"]) && has(&["it", "to"]);
    // "Why is the video quality to 480" was "raise the video quality to 480"
    let sets = t.windows(2).any(|w| w[0] == "to" && number_in(&w[1..]).is_some());
    if crate::intent::is_question(goal) && !sets {
        return None;
    }
    if let Some(n) = number {
        // Eighty and eighteen sound the same
        let twin = match n % 100 {
            18 => n + 62,
            14 => n + 26,
            16 => n + 44,
            _ => n,
        };
        let height = [n, twin].into_iter().find(|n| HEIGHTS.contains(n)).map(Quality::Height);
        return height.or((named || changes).then_some(Quality::Ask));
    }
    if has(&["highest", "best", "maximum", "max", "اعلي", "احسن"]) {
        return Some(Quality::Best);
    }
    if has(&["lowest", "worst", "minimum", "اقل", "ادني"]) {
        return Some(Quality::Worst);
    }
    (t.len() <= 3 || has(&["go", "open", "change", "raise", "lower", "increase", "decrease", "set", "put", "choose", "select", "setting", "settings", "make", "show", "غير", "ارفع", "نزل", "افتح"])).then_some(Quality::Ask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_for_what_was_asked_before() {
        for g in ["Okay wait, wait, just search in uh in the internet and tell me", "search it online", "google it", "just search that"] {
            assert!(searches_that(g), "{g}");
        }
        for g in ["search for cats", "search google for the price of gold", "wait", "Wait, I told you to search about who is the president of Yemen right now", "search", "open google"] {
            assert!(!searches_that(g), "{g}");
        }
        assert!(doubts("Are you sure there is no update? Are you sure") && !doubts("I am sure you can open it"));
        assert!(says_all("I said all of them") && !says_all("close all the tabs") && !says_all("that is all"));
    }

    #[test]
    fn numbers_belong_to_the_command() {
        assert_eq!(folder_tabs("Open three new Filexolar tabs"), Some(3));
        assert_eq!(folder_tabs("open a new file explorer tab"), Some(1));
        assert_eq!((folder_tabs("open three new tabs"), folder_tabs("close the file explorer tabs")), (None, None));
        assert_eq!((times_said("Scroll scroll up two times The second video"), times_said("scroll up and open the second video")), (Some(2), None));
    }

    #[test]
    fn the_quality_as_it_was_heard() {
        use Quality::*;
        for (g, asked, want) in [
            ("Go to the quality setting of the video", false, Some(Ask)),
            ("I raise the quality to uh Four hundred eighteen", false, Some(Height(480))),
            ("Why is the video quality to four hundred eighty B", false, Some(Height(480))),
            ("Yes, change it to fourteen eighty B", true, Some(Ask)),
            ("change it to fourteen forty", true, Some(Height(1440))),
            ("Shows four eight zero B", true, Some(Height(480))),
            ("change the quality to 1080p", false, Some(Height(1080))),
            ("set the quality to ten eighty", false, Some(Height(1080))),
            ("seven twenty", true, Some(Height(720))),
            ("open video 2", true, None),
            ("scroll down 3 times", true, None),
            ("one thousand eighty", true, Some(Height(1080))),
            ("Could you change the quality", false, Some(Ask)),
            ("Go to the quality settings of this video and choose the quality uh Zero", false, Some(Ask)),
            ("put it on the best quality", false, Some(Best)),
            ("what is the quality of this video", false, None),
            ("scroll down two times", false, None),
            ("open the second video", false, None),
        ] {
            assert_eq!(quality(g, asked), want, "{g}");
        }
    }
}
