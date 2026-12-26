//! Scrolling one list of the page and not the page itself: "scroll down in the list of songs".

use crate::intent::{scroll_direction, words};
use windows::core::VARIANT;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Accessibility::{TreeScope_Descendants, UIA_ScrollVerticallyScrollablePropertyId};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

#[derive(Debug, Clone, PartialEq)]
pub struct Order {
    /// 1 = up, -1 = down
    pub dir: i32,
    pub times: u32,
    /// "list of songs"; empty for the page.
    pub place: String,
}

const SCROLLS: &[&str] = &["scroll", "scrolling", "سكرول", "مرر", "انزل", "نزل", "اطلع", "ارفع", "وانزل", "ونزل", "واطلع", "وارفع"];
const PLACES: &[&str] = &[
    "list", "menu", "sidebar", "panel", "playlist", "queue", "chat", "column", "box", "square", "القائمه", "قائمه", "القايمه", "قايمه",
    "الليست", "ليست", "الشات", "المربع", "العمود",
];
const LEFT: &[&str] = &["left", "يسار", "اليسار", "يساري"];
const RIGHT: &[&str] = &["right", "يمين", "اليمين", "يميني"];
/// Another job in the same sentence: the model takes it apart first.
const OTHER: &[&str] = &[
    "open", "click", "play", "type", "write", "search", "close", "copy", "press", "find", "until", "till", "download", "select", "افتح", "وافتح",
    "اضغط", "واضغط", "شغل", "وشغل", "اكتب", "ابحث", "قفل", "سكر", "انسخ", "لين", "حتي", "دور", "نزلي",
];
const FILLER: &[&str] = &[
    "can", "could", "you", "please", "uh", "um", "mm", "yeah", "yes", "ok", "okay", "now", "just", "go", "to", "and", "then", "scroll",
    "scrolling", "up", "down", "in", "on", "at", "inside", "into", "from", "this", "that", "these", "a", "bit", "little", "again", "more", "i", "want",
    "do", "it", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "time", "times", "twice", "once", "سكرول", "سوي", "وسوي",
    "مرر", "انزل", "وانزل", "نزل", "ونزل", "اطلع", "ارفع", "واطلع", "وارفع", "فوق", "لفوق", "تحت", "لتحت", "للاسفل", "للاعلي", "في", "علي", "روح", "الي", "شوي", "طيب",
    "ابغاك", "ممكن", "مره", "مرتين", "مرات", "ثلاث", "اربع", "خمس", "ثاني", "ثانيه", "بعد", "هذي", "هذا", "ثم", "بعدين",
];

fn side(t: &[crate::intent::Word]) -> Option<&'static str> {
    let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.norm.as_str()));
    match (has(LEFT), has(RIGHT)) {
        (true, false) => Some("left"),
        (false, true) => Some("right"),
        _ => None,
    }
}

/// How often: "two times" is known to the plan, the model writes it as "2".
pub fn times(goal: &str) -> u32 {
    crate::plan::plan(goal).iter().find_map(|s| s.times).unwrap_or(1).clamp(1, 10)
}

/// Only what names a part of the page; plain "scroll down" is known already.
pub fn parse(goal: &str) -> Option<Order> {
    let t = words(goal);
    let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.norm.as_str()));
    let named = has(PLACES);
    if !has(SCROLLS) && !(has(&["go", "move"]) && scroll_direction(goal).is_some()) || has(OTHER) || !(named || side(&t).is_some()) {
        return None;
    }
    // "Scroll down to the list" ends there, it is not what is scrolled
    if t.windows(2).any(|w| matches!(w[0].norm.as_str(), "down" | "up" | "scroll") && w[1].norm == "to") {
        return None;
    }
    // "Scroll" alone means on, further down
    let dir = scroll_direction(goal).or_else(|| has(&["واطلع", "ارفع", "وارفع"]).then_some(1)).or_else(|| (!has(&["up", "down"])).then_some(-1))?;
    let rest: Vec<&str> = t.iter().filter(|w| !FILLER.contains(&w.norm.as_str()) && w.norm.parse::<u32>().is_err()).map(|w| w.orig.as_str()).collect();
    let place = rest.join(" ");
    let place = place.trim_start_matches("the ").trim_end_matches(" the").to_string();
    let place = if named { place } else { format!("list on the {} side", side(&t)?) };
    Some(Order { dir, times: times(goal), place })
}

/// "No, in the left I mean", right after a scroll in the wrong place.
pub fn corrected(goal: &str, last: &Order) -> Option<Order> {
    const ONLY: &[&str] = &[
        "no", "not", "nope", "in", "on", "the", "i", "mean", "meant", "side", "one", "that", "this", "of", "screen", "page", "uh", "um", "لا", "مو",
        "قصدي", "اقصد", "انا", "في", "علي", "اللي", "الجهه", "جهه", "الشاشه", "الصفحه", "هذي",
    ];
    // Heard instead of "left"
    let t = words(&goal.to_lowercase().replace("in the lift", "in the left").replace("on the lift", "on the left"));
    let known = |w: &str| ONLY.contains(&w) || PLACES.contains(&w) || LEFT.contains(&w) || RIGHT.contains(&w);
    let says_no = t.iter().any(|w| matches!(w.norm.as_str(), "no" | "not" | "nope" | "mean" | "meant" | "لا" | "مو" | "قصدي" | "اقصد"));
    let named = t.iter().find(|w| PLACES.contains(&w.norm.as_str()));
    if !says_no || !t.iter().all(|w| known(&w.norm)) || (side(&t).is_none() && named.is_none()) {
        return None;
    }
    let what = if last.place.is_empty() { named.map_or("list", |w| w.orig.as_str()) } else { last.place.split(" on the ").next().unwrap_or("list") };
    let place = side(&t).map_or(what.to_string(), |s| format!("{what} on the {s} side"));
    Some(Order { dir: last.dir, times: last.times, place })
}

/// The parts of the window in front that scroll by themselves, in pixels, the largest first.
/// Programs tell them; Chrome tells only the page as a whole.
pub fn areas(window: isize) -> Vec<[i32; 4]> {
    let read = || unsafe {
        let hwnd = HWND(window as *mut _);
        let uia = crate::uia::connect()?;
        let can = uia.CreatePropertyCondition(UIA_ScrollVerticallyScrollablePropertyId, &VARIANT::from(true)).ok()?;
        let found = uia.ElementFromHandle(hwnd).ok()?.FindAll(TreeScope_Descendants, &can).ok()?;
        let mut w = RECT::default();
        GetWindowRect(hwnd, &mut w).ok()?;
        let mut out: Vec<[i32; 4]> = Vec::new();
        for i in 0..found.Length().ok()? {
            let Some(r) = found.GetElement(i).ok().and_then(|e| e.CurrentBoundingRectangle().ok()) else { continue };
            let r = [r.left.max(w.left), r.top.max(w.top), r.right.min(w.right), r.bottom.min(w.bottom)];
            if r[2] - r[0] >= 100 && r[3] - r[1] >= 80 && !out.contains(&r) {
                out.push(r);
            }
        }
        out.sort_by_key(|r| -((r[2] - r[0]) as i64 * (r[3] - r[1]) as i64));
        Some(out)
    };
    read().unwrap_or_default()
}

/// Nearly as wide as the screen: the page itself.
fn is_part(r: &[i32; 4], screen_width: i32) -> bool {
    (r[2] - r[0]) * 10 < screen_width * 7
}

/// The part that is meant, when the user said the side and only one is there.
pub fn only_one(areas: &[[i32; 4]], place: &str, screen_width: i32) -> Option<[i32; 4]> {
    let left = side(&words(place))? == "left";
    let fits = |r: &&[i32; 4]| is_part(r, screen_width) && ((r[0] + r[2]) / 2 < screen_width / 2) == left;
    let inner: Vec<&[i32; 4]> = areas.iter().filter(fits).collect();
    if let [one] = inner.as_slice() { Some(**one) } else { None }
}

/// The smallest part around a point the model gave, without the page itself.
pub fn around(areas: &[[i32; 4]], (x, y): (i32, i32), screen_width: i32) -> Option<[i32; 4]> {
    areas.iter().rev().find(|r| is_part(r, screen_width) && x >= r[0] && x < r[2] && y >= r[1] && y < r[3]).copied()
}

/// Turns of the wheel: a small list must not jump past what was not seen yet.
pub fn turns(height: i32) -> i32 {
    (height / 110).clamp(3, 8)
}

#[test]
fn a_named_list_is_scrolled_itself() {
    for (said, dir, times, place) in [
        ("Can you scroll down in this uh list of songs", -1, 1, "list of songs"),
        ("Yeah go to the list of the songs and uh scroll down", -1, 1, "list of the songs"),
        ("scroll up in the list on the left two times", 1, 2, "list the left"),
        ("scroll down on the left", -1, 1, "list on the left side"),
        ("سوي سكرول في القائمة", -1, 1, "القائمة"),
        ("انزل تحت في القائمة اللي على اليسار", -1, 1, "القائمة اللي اليسار"),
        ("روح القائمة وانزل تحت", -1, 1, "القائمة"),
    ] {
        assert_eq!(parse(said), Some(Order { dir, times, place: place.into() }), "{said}");
    }
    for said in ["scroll down", "scroll down two times", "scroll down to the list", "scroll down in the list and open the last video", "open the menu", "turn down the volume", "نزل الصفحة شوي", "go to the menu"] {
        assert_eq!(parse(said), None, "{said}");
    }
}

#[test]
fn a_wrong_scroll_is_corrected() {
    let last = |place: &str| Order { dir: -1, times: 1, place: place.into() };
    assert_eq!(corrected("No in the lift I mean", &last("list of songs")).unwrap().place, "list of songs on the left side");
    assert_eq!(corrected("لا، قصدي القائمة اللي على اليسار", &last("")).unwrap().place, "القائمة on the left side");
    assert_eq!(corrected("no, the list", &last("")).unwrap().place, "list");
    for said in ["no", "turn left", "no, open the left one", "I mean it"] {
        assert_eq!(corrected(said, &last("")), None, "{said}");
    }
    let (page, left, right) = ([0, 0, 2560, 1400], [40, 200, 440, 600], [2100, 200, 2500, 600]);
    assert_eq!(only_one(&[page, left], "list of songs", 2560), None);
    assert_eq!(only_one(&[page, left], "list on the left side", 2560), Some(left));
    assert_eq!(only_one(&[page, left, right], "list", 2560), None);
    assert_eq!(only_one(&[page, left, right], "list on the right side", 2560), Some(right));
    assert_eq!((around(&[page, left, right], (100, 300), 2560), around(&[page, left], (1000, 300), 2560)), (Some(left), None));
}