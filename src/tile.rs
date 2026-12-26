//! "Split the screen between Chrome and Discord", "put this window on the left", "make it a bit smaller": the open windows
//! are placed through Windows itself. Which ones there are is read at that moment, and the places before are kept.

use crate::desk::{across, along, middle};
use crate::intent::words;
use std::sync::Mutex;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindow, GetWindowLongW, GetWindowPlacement, GetWindowRect, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, IsZoomed, SetWindowPlacement, SetWindowPos, ShowWindow, GWL_EXSTYLE,
    GWL_STYLE, GW_OWNER, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWNA, SW_SHOWNORMAL,
    WINDOWPLACEMENT, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_THICKFRAME,
};

/// Where one or more windows go. An empty name is the window in front.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Place {
    pub names: Vec<String>,
    /// -1 left or top, 1 right or bottom, 0 the middle.
    pub x: Option<i8>,
    pub y: Option<i8>,
    /// How much of the screen, when it was said.
    pub part: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    Put(Vec<Place>),
    /// Beside each other, or one above the other. Without names: the ones in front.
    Share { names: Vec<String>, count: usize, stacked: bool },
    /// All open windows, so that every one is seen.
    Tile,
    /// Wider and higher by this much.
    Grow { name: String, w: f32, h: f32 },
    /// This much of the screen, on the side where it is.
    Part { name: String, part: f32 },
    Exact { name: String, w: i32, h: i32 },
    Big(String),
    Small(String),
    Front(String),
    /// Everything else goes down to the taskbar.
    Only(Vec<String>),
    Undo,
}

const WINDOW: &[&str] = &["window", "windows", "نافذه", "نوافذ", "نوافد", "نافذت", "نافذتي", "ويندوز"];
const SCREEN: &[&str] = &["screen", "display", "monitor", "شاشه"];
const SMALL: &[&str] = &[
    "the", "a", "an", "my", "of", "please", "it", "is", "are", "to", "at", "in", "on", "by", "all", "every", "now", "can", "could", "you", "i", "want", "me", "for", "side", "corner", "part", "app", "apps", "size", "be", "take", "takes", "fill",
    "program", "called", "uh", "um", "so", "that", "this", "these", "those", "them", "from", "with", "open", "current", "just", "will", "would", "like", "ok", "okay", "into", "full", "whole", "each", "other", "edge", "half", "only",
    "side-by-side", "page", "صفحه", "as", "up", "over", "one", "كل", "جميع", "في", "علي", "الي", "ال", "لي", "حق", "حقت", "حقي", "من", "عند", "لو", "سمحت", "الحين", "ابغاك", "ابغي", "ابيك", "ابي", "ممكن", "زاويه", "جهه", "ناحيه", "برنامج", "تطبيق", "برامج", "تطبيقات", "تكون",
    "يكون", "تصير", "يصير", "طيب", "هذا", "هذي", "هذه", "هذول", "ذي", "ذا", "حجم", "حجمها", "حجمه", "تاخذ", "ياخذ", "ل", "ب", "بعض", "بعضهم", "جنب", "مفتوحه", "المفتوحه", "اللي", "قدامي", "بس", "يا", "عشان", "انك", "تقدر",
];
const VERBS: &[&str] = &[
    "move", "put", "snap", "drag", "place", "dock", "stick", "make", "resize", "set", "keep", "shift", "send", "shrink", "enlarge", "grow", "expand", "get", "let", "have", "arrange", "position", "bring", "جيب", "جيبي", "هات", "قدم", "طلع", "maximize", "maximise", "minimize", "minimise", "hide",
    "انقل", "انقلي", "تنقل", "حرك", "تحرك", "حط", "حطي", "تحط", "خل", "خلي", "خلها", "خليها", "خله", "خليه", "تخلي", "تخليها", "تخليه", "زد", "زيد", "زود", "increase", "decrease", "reduce", "widen", "wider", "narrower", "taller", "bigger", "smaller", "اعرض", "اضيق", "اطول", "اقصر", "اكبر", "اصغر", "ود", "ودي", "تودي", "اسحب", "صغر", "صغرها", "تصغر", "كبر", "كبرها", "تكبر", "وسع", "غير", "تغير", "عدل", "ضيق", "سو", "سوي", "تسوي", "نزل", "تنزل", "اخف", "اخفي", "تخفي",
];

fn is(w: &str, list: &[&str]) -> bool {
    list.contains(&w) || ["ال", "لل", "بال", "وال", "و", "ب", "ل"].iter().any(|p| w.strip_prefix(p).is_some_and(|b| b.chars().count() > 2 && list.contains(&b)))
}

type Token = (String, String);

fn tokens(text: &str) -> Vec<Token> {
    let apart = text.replace([',', '،', ';', '؛'], " and ").replace(['%', '٪'], " percent ").replace("side by side", "side-by-side").replace("Side by side", "side-by-side");
    words(&apart).into_iter().map(|w| (w.orig, w.norm)).collect()
}

/// The place that a word names, also with "and" grown onto it: "واليمين".
fn side(w: &str) -> (Option<i8>, Option<i8>) {
    let bare = w.strip_prefix('و').filter(|b| b.chars().count() > 2).unwrap_or(w);
    let up_down = |w: &str| if matches!(w, "up" | "down" | "under") { None } else { along(w) };
    (across(w).or_else(|| across(bare)), up_down(w).or_else(|| up_down(bare)))
}

/// "Half", "two thirds", "70 percent": how much, and how many words it took.
fn part(t: &[Token]) -> Option<(f32, usize)> {
    let w = t.first()?.1.as_str();
    let next = t.get(1).map_or("", |n| n.1.as_str());
    let bare = w.trim_start_matches('و').trim_start_matches(['ب', 'ل']).trim_start_matches("ال").trim_start_matches('ل');
    let of_three = |w: &str| matches!(w, "third" | "thirds" | "ثلث" | "اثلاث");
    let of_four = |w: &str| matches!(w, "quarter" | "quarters" | "fourth" | "ربع" | "ارباع");
    if let Some(n) = crate::plan::number(w).filter(|_| w != "half" && w != "نص" && w != "نصف") {
        return match next {
            "percent" | "بالميه" | "بالمئه" | "بالمائه" | "ميه" => Some((n / 100.0, 2)),
            _ if of_three(next) => Some((n / 3.0, 2)),
            _ if of_four(next) => Some((n / 4.0, 2)),
            _ => None,
        }
        .filter(|p| (0.05..=1.0).contains(&p.0));
    }
    match bare {
        "half" | "نصف" => Some((0.5, 1)),
        // "في النص" is the middle, "نص الشاشة" and "للنص" are the half
        "نص" if w.starts_with("لل") || is(next, SCREEN) || side(next).0.is_some() || side(next).1.is_some() => Some((0.5, 1)),
        "ثلثين" => Some((2.0 / 3.0, 1)),
        b if of_three(b) => Some((1.0 / 3.0, 1)),
        b if of_four(b) => Some((0.25, 1)),
        _ => None,
    }
}

fn joins(w: &str) -> bool {
    matches!(w, "and" | "with" | "then" | "و" | "مع" | "ثم" | "&")
}

fn filler(w: &str) -> bool {
    is(w, SMALL) || is(w, WINDOW) || is(w, SCREEN) || VERBS.contains(&w)
}

/// "Chrome on the left and Notepad on the right", also with the places first.
fn places(t: &[Token]) -> Vec<Place> {
    let placed = |i: usize| {
        let s = side(&t[i].1);
        part(&t[i..]).is_some() || s.0.is_some() || s.1.is_some() || middle(&t[i].1)
    };
    let Some(first) = (0..t.len()).find(|i| placed(*i) || !filler(&t[*i].1) && !joins(&t[*i].1)) else { return Vec::new() };
    let place_first = placed(first) && t[first..].iter().enumerate().any(|(i, w)| !placed(first + i) && !filler(&w.1) && !joins(&w.1));
    let mut all: Vec<Place> = Vec::new();
    let mut now = Place::default();
    let mut name: Vec<&str> = Vec::new();
    let end = |now: &mut Place, name: &mut Vec<&str>| {
        if !name.is_empty() {
            now.names.push(name.join(" "));
            name.clear();
        }
    };
    let set = |p: &Place| p.x.is_some() || p.y.is_some() || p.part.is_some();
    let mut i = first;
    while i < t.len() {
        let (orig, w) = (&t[i].0, t[i].1.as_str());
        if placed(i) {
            if place_first && (!name.is_empty() || !now.names.is_empty()) {
                end(&mut now, &mut name);
                all.push(std::mem::take(&mut now));
            }
            end(&mut now, &mut name);
            if let Some((p, n)) = part(&t[i..]) {
                now.part = Some(p);
                i += n;
                continue;
            }
            let s = side(w);
            now.x = s.0.or(now.x);
            now.y = s.1.or(now.y);
            if s == (None, None) {
                now.x = now.x.or(Some(0));
                now.y = now.y.or(Some(0));
            }
        } else if joins(w) {
            end(&mut now, &mut name);
        } else if !filler(w) {
            if !place_first && set(&now) {
                all.push(std::mem::take(&mut now));
            } else if !name.is_empty() && w.starts_with('و') && w.chars().count() > 3 {
                end(&mut now, &mut name);
            }
            name.push(orig);
        }
        i += 1;
    }
    end(&mut now, &mut name);
    all.push(now);
    for p in all.iter_mut().filter(|p| p.names.is_empty()) {
        p.names.push(String::new());
    }
    all
}

/// The names in a list: "Chrome, Discord and the calculator".
fn names(t: &[Token], but: &[&str]) -> Vec<String> {
    let mut out: Vec<Vec<&str>> = vec![Vec::new()];
    for (orig, w) in t {
        if joins(w) {
            out.push(Vec::new());
        } else if !filler(w) && !but.contains(&w.as_str()) && crate::plan::number(w).is_none() {
            if w.starts_with('و') && w.chars().count() > 3 && out.last().is_some_and(|l| !l.is_empty()) {
                out.push(Vec::new());
            }
            out.last_mut().unwrap().push(orig);
        }
    }
    out.into_iter().filter(|n| !n.is_empty()).map(|n| n.join(" ")).collect()
}

/// What the user's own words order. The second value is false when no window was spoken of: then it only counts if the
/// names are those of open programs, see [`all_open`].
pub fn parse(goal: &str) -> Option<(Order, bool)> {
    if goal == ASKED_WORDS {
        return ASKED.lock().unwrap().clone().map(|o| (o, true));
    }
    let t = tokens(goal);
    let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.1.as_str()));
    // A question, another thing to do as well, or something else than windows
    const ELSE: &[&str] = &[
        "icon", "icons", "shortcut", "tab", "tabs", "video", "volume", "sound", "file", "folder", "text", "font", "close", "play", "search", "write", "type", "click", "launch", "don't", "dont", "not", "ايقونه", "الايقونه", "ايقونات", "الايقونات",
        "تبويب", "التبويب", "الفيديو", "فيديو", "الصوت", "ملف", "الملف", "الخط", "سكر", "اقفل", "شغل", "افتح", "وافتح", "وسكر", "وشغل", "اكتب", "واكتب", "ابحث", "اضغط", "لا",
    ];
    const ASKS: &[&str] = &["what", "which", "why", "where", "how", "who", "is", "are", "do", "does", "did", "وش", "ايش", "ليش", "وين", "كيف", "اي", "هل", "كم"];
    if t.len() > 24 || has(ELSE) || t.first().is_none_or(|w| ASKS.contains(&w.1.as_str())) || t.iter().skip(1).any(|w| w.1 == "open") && !has(&["windows", "النوافذ"]) || t[0].1 == "open" {
        return None;
    }
    // "ما تحرك النافذة", but "مثل ما كانت"
    if t.iter().enumerate().any(|(i, w)| w.1 == "ما" && !(i > 0 && matches!(t[i - 1].1.as_str(), "مثل" | "زي" | "كل"))) {
        return None;
    }
    let window = t.iter().any(|w| is(&w.1, WINDOW));
    let order = read(&t, false)?;
    let sure = window || matches!(order, Order::Share { .. }) && t.iter().any(|w| is(&w.1, SCREEN)) || matches!(order, Order::Only(_));
    Some((order, sure))
}

/// The step of the model: "Chrome left, Notepad right", "split Chrome and Discord", "undo".
pub fn from_step(text: &str) -> Option<Order> {
    read(&tokens(text), true)
}

fn read(t: &[Token], told: bool) -> Option<Order> {
    let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.1.as_str()));
    let window = told || t.iter().any(|w| is(&w.1, WINDOW));
    let screen = t.iter().any(|w| is(&w.1, SCREEN));
    let many = has(&["windows", "النوافذ", "نوافذ", "نوافذي", "all", "everything", "كل", "جميع"]);
    let at = |l: &[&str]| t.iter().position(|w| l.contains(&w.1.as_str()));

    let except = at(&["except", "but", "besides", "الا", "غير", "ماعدا", "عدا"]);
    let hides = has(&["minimize", "minimise", "hide", "صغر", "نزل", "اخف", "اخفي", "تصغر", "تنزل"]);
    if let Some(e) = except.filter(|_| hides && (many || window)) {
        let l = names(&t[e + 1..], &[]);
        return Some(Order::Only(if l.is_empty() { vec![String::new()] } else { l }));
    }
    if told && t.first().is_some_and(|w| w.1 == "only") {
        return Some(Order::Only(names(t, &[])));
    }

    const FRONT: &[&str] = &["front", "forward", "foreground", "قدام", "للامام", "الامام", "للواجهه", "المقدمه", "للمقدمه"];
    if has(FRONT) && (told || t.iter().take(8).any(|w| VERBS.contains(&w.1.as_str()))) {
        if let [one] = names(t, FRONT).as_slice() {
            return Some(Order::Front(one.clone()));
        }
    }

    let mut spots = places(t);
    let sided = !spots.is_empty() && spots.iter().all(|p| p.x.is_some() || p.y.is_some());

    let back = has(&["undo", "restore", "back", "رجع", "رجعها", "رجعهم", "ارجع", "تراجع", "ترجع"]);
    let as_before = has(&["were", "was", "before", "undo", "restore", "كانت", "كانو", "كانوا", "كان", "قبل", "مكانها", "اماكنها"]);
    if back && window && (many || as_before || told) && !sided {
        return Some(Order::Undo);
    }

    let splits = has(&["split", "divide", "share", "قسم", "اقسم", "قسمي", "تقسم", "تقسيم", "قسمها", "side-by-side", "stack", "stacked"]) || has(&["جنب"]) && has(&["بعض", "بعضهم", "بعضهن"]);
    let between = at(&["between", "بين"]);
    let stacked = has(&["stacked", "stack", "horizontally"]) || has(&["top", "فوق"]) && has(&["bottom", "بعض", "تحت", "وتحت"]);
    if splits && (window || screen || between.is_some() || has(&["side-by-side", "بعض", "بعضهم", "stack", "stacked"])) {
        // "Split the screen, Chrome on the left and Discord on the right"
        if spots.len() > 1 && sided && spots.iter().all(|p| p.names.iter().all(|n| !n.is_empty())) {
            let no = |n: &String| ["split", "divide", "share", "قسم", "اقسم", "تقسم"].iter().any(|v| n.to_lowercase().starts_with(v));
            if !spots.iter().any(|p| p.names.iter().any(no)) {
                return Some(Order::Put(spots));
            }
            for n in spots.iter_mut().flat_map(|p| p.names.iter_mut()) {
                if let Some((v, rest)) = n.split_once(' ').filter(|(v, _)| no(&v.to_string())) {
                    let _ = v;
                    *n = rest.to_string();
                }
            }
            return Some(Order::Put(spots));
        }
        const NOT: &[&str] = &[
            "split", "divide", "share", "قسم", "اقسم", "قسمي", "تقسم", "تقسيم", "قسمها", "between", "بين", "stacked", "stack", "horizontally", "vertically", "top", "bottom", "فوق", "تحت", "وتحت", "بالطول", "بالعرض", "equally", "evenly", "parts", "halves", "quarters",
            "thirds", "اقسام", "قسمين", "نصين", "اجزاء", "two", "three", "four", "last", "اخر", "half", "in",
        ];
        let l = names(&t[between.map_or(0, |b| b + 1)..], NOT);
        let count = t.iter().filter(|w| !matches!(w.1.as_str(), "a" | "an" | "one" | "half" | "نص" | "نصف")).find_map(|w| crate::plan::number(&w.1)).filter(|n| (2.0..=9.0).contains(n)).map_or(2, |n| n as usize);
        return Some(Order::Share { count: count.max(l.len()), names: l, stacked });
    }

    let lays = has(&["arrange", "rearrange", "organize", "organise", "tile", "tidy", "sort", "رتب", "ترتب", "رتبها", "رتبلي", "نظم", "تنظم", "نضم", "وزع", "صفف", "ترتيب"]);
    if lays && window && !sided {
        const NOT: &[&str] = &["arrange", "rearrange", "organize", "organise", "tile", "tidy", "sort", "رتب", "ترتب", "رتبها", "رتبلي", "نظم", "تنظم", "نضم", "وزع", "صفف", "ترتيب", "grid", "شبكه", "neatly", "nicely", "حلو", "زين", "everything", "desktop", "المكتب", "سطح", "وراء"];
        let l = names(t, NOT);
        return Some(if l.len() > 1 { Order::Share { count: l.len(), names: l, stacked: false } } else { Order::Tile });
    }
    let does = |w: &Token| VERBS.contains(&w.1.as_str());
    if !told && !t.iter().take(8).any(does) {
        return None;
    }
    if sided {
        return Some(Order::Put(spots));
    }

    const SIZES: &[&str] = &[
        "bigger", "larger", "smaller", "wider", "narrower", "taller", "higher", "shorter", "bit", "little", "slightly", "اكبر", "اصغر", "اعرض", "اضيق", "اطول", "اقصر", "شوي", "شويه", "قليل", "percent", "pixels", "pixel", "x", "بكسل", "اكثر", "زياده", "بزياده", "كمان", "بعد", "lot", "way", "بالميه", "بالمئه", "بالمائه", "ميه", "width", "height", "العرض", "الطول", "عرضها", "طولها", "وسعها", "ضيقها", "لين", "لحد", "كثير", "واجد", "مره", "بكثير", "بزود", "more", "much", "انها", "everything", "screen",
    ];
    // Without "a third" and "70 percent"
    let mut bare: Vec<Token> = Vec::new();
    let mut i = 0;
    while i < t.len() {
        match part(&t[i..]) {
            Some((_, n)) => i += n,
            None => {
                bare.push(t[i].clone());
                i += 1;
            }
        }
    }
    let name = names(&bare, SIZES).into_iter().map(|n| n.split(' ').filter(|w| parse_size(w).is_none()).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>();
    let name = match name.as_slice() {
        [] => String::new(),
        // "The window in front"
        [one] if one == "front" => String::new(),
        [one] => one.clone(),
        _ => return None,
    };
    let sizes: Vec<i32> = t.iter().flat_map(|w| parse_size(&w.1).unwrap_or_else(|| crate::plan::number(&w.1).map(|n| vec![n as i32]).unwrap_or_default())).filter(|n| (150..=8000).contains(n)).collect();
    if let [w, h] = sizes[..] {
        return Some(Order::Exact { name, w, h });
    }
    let wide = has(&["wider", "widen", "اعرض", "وسع", "وسعها", "عرضها", "العرض", "width"]);
    let slim = has(&["narrower", "اضيق", "ضيق", "ضيقها"]);
    let tall = has(&["taller", "higher", "اطول", "طولها", "الطول", "height"]);
    let low = has(&["shorter", "lower", "اقصر"]);
    let big = has(&["bigger", "larger", "enlarge", "grow", "expand", "increase", "كبر", "كبرها", "تكبر", "اكبر", "زد", "زيد", "زود"]);
    let shrinks = has(&["smaller", "shrink", "decrease", "reduce", "اصغر"]);
    let less = has(&["صغر", "صغرها", "تصغر"]);
    let bit = has(&["bit", "little", "slightly", "شوي", "شويه", "قليل", "شويتين"]);
    let lot = has(&["lot", "much", "way", "كثير", "واجد", "مره", "بكثير", "بزود"]);

    let said = (0..t.len()).find_map(|i| part(&t[i..]).map(|p| (i, p.0)));
    let mut by = if bit { 0.1 } else if lot { 0.5 } else { 0.25 };
    let mut told_much = bit || lot;
    if let Some((i, p)) = said {
        // "30 percent wider" is on top of what it has; "to 30 percent" and "a third of the screen" is what it gets
        let percent = has(&["percent", "بالميه", "بالمئه", "بالمائه", "ميه"]);
        let to = i > 0 && matches!(t[i - 1].1.as_str(), "to" | "ل" | "الي" | "لين" | "لحد") || t[i].1.starts_with('ل') || screen;
        if percent && !to && (wide || slim || tall || low || big || shrinks || less) {
            (by, told_much) = (p, true);
        } else {
            // "Half the size" is half of what it is now
            let of_itself = has(&["size", "حجمها", "حجمه", "الحجم"]) && !screen;
            return Some(if of_itself { Order::Grow { name, w: p.sqrt(), h: p.sqrt() } } else { Order::Part { name, part: p } });
        }
    }
    let grow = |w: f32, h: f32| Some(Order::Grow { name: name.clone(), w, h });
    let (more, fewer) = (1.0 + by, (1.0 - by).max(0.1));
    if wide || slim || tall || low {
        // "Reduce the width"
        let down = shrinks || less;
        let along = |up: bool, dn: bool| if dn || up && down { fewer } else if up { more } else { 1.0 };
        return grow(along(wide, slim), along(tall, low));
    }
    let hides = has(&["minimize", "minimise", "hide", "صغر", "صغرها", "تصغر", "نزل", "تنزل", "اخف", "اخفي", "تخفي"]);
    // "All of them" is for the desktop key
    let small = shrinks || less && told_much;
    if many && (big || small || hides) || big && (small || hides) {
        return None;
    }
    if small {
        return grow(fewer, fewer);
    }
    if big && told_much {
        return grow(more, more);
    }
    if big || has(&["maximize", "maximise"]) {
        return Some(Order::Big(name));
    }
    hides.then_some(Order::Small(name))
}

/// "800x600"
fn parse_size(w: &str) -> Option<Vec<i32>> {
    let (a, b) = w.split_once(['x', '×', '*'])?;
    Some(vec![a.parse().ok()?, b.parse().ok()?])
}

const ASKED_WORDS: &str = "arrange the windows as I was asked";
/// What waits for the user's "yes".
static ASKED: Mutex<Option<Order>> = Mutex::new(None);

impl Order {
    fn names_mut(&mut self) -> Vec<&mut String> {
        match self {
            Order::Put(l) => l.iter_mut().flat_map(|p| p.names.iter_mut()).collect(),
            Order::Share { names, .. } | Order::Only(names) => names.iter_mut().collect(),
            Order::Grow { name, .. } | Order::Part { name, .. } | Order::Exact { name, .. } | Order::Big(name) | Order::Small(name) | Order::Front(name) => vec![name],
            Order::Tile | Order::Undo => Vec::new(),
        }
    }

    /// The same with another name, to be carried out after a "yes". Gives the words that do that.
    pub fn ask(&self, wrong: &str, right: &str) -> String {
        let mut o = self.clone();
        for n in o.names_mut().into_iter().filter(|n| *n == wrong) {
            *n = right.to_string();
        }
        *ASKED.lock().unwrap() = Some(o);
        ASKED_WORDS.to_string()
    }
}

#[derive(Debug, Clone)]
struct Open {
    handle: isize,
    title: String,
    exe: String,
    minimized: bool,
}

impl Open {
    /// What people call it: the program at the end of the title.
    fn label(&self) -> String {
        let last = self.title.rsplit([" - ", " — ", " – "].iter().find(|s| self.title.contains(**s)).copied().unwrap_or(" - ")).next().unwrap_or("").trim();
        let l = if last.is_empty() { &self.exe } else { last };
        l.chars().take(40).collect()
    }
}

fn open_now() -> Vec<Open> {
    crate::uia::open_windows()
        .into_iter()
        .filter(|w| unsafe {
            let h = HWND(w.0 as *mut _);
            // No boxes of a window, and nothing that floats above everything
            GetWindow(h, GW_OWNER).map_or(true, |o| o.is_invalid()) && GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0
        })
        .map(|(handle, title, exe, minimized)| Open { handle, title, exe, minimized })
        .collect()
}

enum Which {
    One(usize),
    Maybe(String),
    None,
}

/// The program that is meant. The one further in front wins, and none is taken twice.
fn which(all: &[Open], said: &str, taken: &[usize], titles: bool) -> Which {
    let free: Vec<usize> = (0..all.len()).filter(|i| !taken.contains(i)).collect();
    if said.trim().is_empty() {
        return free.first().map_or(Which::None, |i| Which::One(*i));
    }
    // "وديسكورد" is "and Discord", but "وورد" is Word
    let forms = [said.to_string(), said.strip_prefix('و').unwrap_or(said).to_string()];
    let want: Vec<Vec<String>> = forms.iter().map(|f| words(f).into_iter().map(|w| w.norm).filter(|w| !is(w, WINDOW)).collect()).collect();
    for w in want.iter().filter(|w| !w.is_empty()) {
        if let Some(i) = free.iter().find(|i| crate::intent::names_window(w, &all[**i].label(), &all[**i].exe)) {
            return Which::One(*i);
        }
    }
    if !titles {
        return Which::None;
    }
    for w in want.iter().filter(|w| !w.is_empty()) {
        if let Some(i) = free.iter().find(|i| crate::intent::names_window(w, &all[**i].title, &all[**i].exe)) {
            return Which::One(*i);
        }
    }
    let labels: Vec<String> = free.iter().map(|i| all[*i].label()).collect();
    for f in &forms {
        match crate::sound::best(f, &labels) {
            Some((true, n)) => return free.iter().find(|i| all[**i].label() == n).map_or(Which::None, |i| Which::One(*i)),
            Some((false, n)) => return Which::Maybe(n),
            None => {}
        }
    }
    Which::None
}

/// "Make it a bit taller" just after a window was arranged: that one.
pub fn lately(order: &Order) -> bool {
    order.clone().names_mut().iter().all(|n| n.is_empty()) && LAST.lock().unwrap().is_some_and(|l| l.elapsed() < Duration::from_secs(120))
}
static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// Whether every name in it is an open program, so that windows are meant though nobody said so.
pub fn all_open(order: &Order) -> bool {
    let mut o = order.clone();
    let names: Vec<String> = o.names_mut().into_iter().map(|n| n.clone()).collect();
    let all = open_now();
    !names.is_empty() && names.iter().all(|n| !n.is_empty() && matches!(which(&all, n, &[], false), Which::One(_)))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done { names: Vec<String>, missing: Vec<String>, overlap: Vec<String> },
    /// None of them is open. What is.
    Missing { said: String, there: Vec<String> },
    Maybe { said: String, name: String },
    TooFew,
    /// There is no more room, or it is that size already.
    Same(String),
    NothingToUndo,
    /// Windows did not do it: these programs run as administrator, hang, or cannot change their size.
    Refused(Vec<String>),
}

#[derive(Clone, Copy)]
struct Was {
    handle: isize,
    place: WINDOWPLACEMENT,
    rect: [i32; 4],
}

/// The windows before the last changes, with the task that changed them: its steps are taken back together.
static BEFORE: Mutex<Vec<(u64, Vec<Was>)>> = Mutex::new(Vec::new());

fn hwnd(h: isize) -> HWND {
    HWND(h as *mut _)
}

fn outer(h: isize) -> [i32; 4] {
    let mut r = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd(h), &mut r) };
    [r.left, r.top, r.right, r.bottom]
}

/// What is seen of it, without the invisible border.
fn seen(h: isize) -> [i32; 4] {
    let mut r = RECT::default();
    match unsafe { DwmGetWindowAttribute(hwnd(h), DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32) } {
        Ok(()) => [r.left, r.top, r.right, r.bottom],
        Err(_) => outer(h),
    }
}

/// The screen of this window without the taskbar.
fn work_area(h: isize) -> [i32; 4] {
    let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd(h), MONITOR_DEFAULTTONEAREST), &mut m);
    }
    [m.rcWork.left, m.rcWork.top, m.rcWork.right, m.rcWork.bottom]
}

fn remember(task: u64, handles: &[isize]) {
    *LAST.lock().unwrap() = Some(std::time::Instant::now());
    let mut b = BEFORE.lock().unwrap();
    if b.last().is_none_or(|l| l.0 != task) {
        b.push((task, Vec::new()));
    }
    if b.len() > 20 {
        b.remove(0);
    }
    let l = &mut b.last_mut().unwrap().1;
    for &handle in handles {
        if l.iter().any(|w| w.handle == handle) {
            continue;
        }
        let mut place = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if unsafe { GetWindowPlacement(hwnd(handle), &mut place) }.is_ok() {
            l.push(Was { handle, place, rect: outer(handle) });
        }
    }
}

fn style(h: isize) -> u32 {
    unsafe { GetWindowLongW(hwnd(h), GWL_STYLE) as u32 }
}

/// Puts what is seen of a window at `r`. A window of a fixed size only moves there.
fn lay(h: isize, r: [i32; 4]) {
    unsafe {
        if IsIconic(hwnd(h)).as_bool() || IsZoomed(hwnd(h)).as_bool() {
            let _ = ShowWindow(hwnd(h), SW_RESTORE);
            // It may come back maximized
            if IsZoomed(hwnd(h)).as_bool() {
                let _ = ShowWindow(hwnd(h), SW_RESTORE);
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let (o, s) = (outer(h), seen(h));
        let (left, top) = (r[0] - (s[0] - o[0]), r[1] - (s[1] - o[1]));
        let (w, he) = (r[2] - r[0] + (o[2] - o[0]) - (s[2] - s[0]), r[3] - r[1] + (o[3] - o[1]) - (s[3] - s[1]));
        let flags = if style(h) & WS_THICKFRAME.0 == 0 { SWP_NOSIZE } else { Default::default() };
        let _ = SetWindowPos(hwnd(h), HWND::default(), left, top, w, he, SWP_NOZORDER | SWP_NOACTIVATE | flags);
    }
}

fn near(a: [i32; 4], b: [i32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 12)
}

/// Waits until the window has come to rest, and gives where.
fn rests(h: isize, want: [i32; 4]) -> [i32; 4] {
    let mut last = seen(h);
    for _ in 0..8 {
        if near(last, want) {
            return last;
        }
        std::thread::sleep(Duration::from_millis(50));
        last = seen(h);
    }
    last
}

/// A program that would not get as narrow or low as it should: the others make room. `got` is the size it took.
fn make_room(want: &mut [[i32; 4]], got: &[[i32; 4]], area: [i32; 4]) -> bool {
    let first = want.to_vec();
    let mut changed = false;
    for i in 0..want.len() {
        for (lo, hi) in [(0, 2), (1, 3)] {
            let more = (got[i][hi] - got[i][lo]) - (first[i][hi] - first[i][lo]);
            if more <= 12 {
                continue;
            }
            changed = true;
            let (clo, chi) = (1 - lo, 1 - lo + 2);
            let beside = |a: [i32; 4], b: [i32; 4]| a[clo] < b[chi] && b[clo] < a[chi];
            // At the end of the screen it grows backwards
            let back = (first[i][hi] - area[hi]).abs() <= 2;
            let edge = if back { first[i][lo] - more } else { first[i][hi] + more };
            if back { want[i][lo] = edge } else { want[i][hi] = edge }
            for j in (0..want.len()).filter(|j| *j != i) {
                if !beside(first[i], first[j]) {
                    continue;
                }
                if back && first[j][hi] <= first[i][lo] + 2 {
                    want[j][hi] = want[j][hi].min(edge);
                } else if !back && first[j][lo] >= first[i][hi] - 2 {
                    want[j][lo] = want[j][lo].max(edge);
                }
            }
        }
    }
    changed
}

/// Lays all of them, brings them to the front and looks what became of it.
fn lay_all(all: &[Open], mut want: Vec<(usize, [i32; 4])>, area: [i32; 4], missing: Vec<String>) -> Outcome {
    let handle = |i: usize| all[i].handle;
    let mut refused: Vec<String> = Vec::new();
    want.retain(|(i, _)| {
        let hangs = unsafe { IsHungAppWindow(hwnd(handle(*i))) }.as_bool();
        if hangs {
            refused.push(all[*i].label());
        }
        !hangs
    });
    let before: Vec<[i32; 4]> = want.iter().map(|w| seen(handle(w.0))).collect();
    let mut rects: Vec<[i32; 4]> = want.iter().map(|w| w.1).collect();
    let mut got = Vec::new();
    for _ in 0..2 {
        for (w, r) in want.iter().zip(&rects) {
            lay(handle(w.0), *r);
        }
        got = want.iter().zip(&rects).map(|(w, r)| rests(handle(w.0), *r)).collect::<Vec<_>>();
        if !make_room(&mut rects, &got, area) || rects.iter().any(|r| r[2] - r[0] < 200 || r[3] - r[1] < 120) {
            break;
        }
    }
    // One that stayed too large for its place still belongs onto the screen
    for (w, g) in want.iter().zip(got.iter_mut()) {
        if g[2] > area[2] + 12 || g[3] > area[3] + 12 {
            let to = inside(area, ((g[0] + g[2]) / 2, (g[1] + g[3]) / 2), g[2] - g[0], g[3] - g[1]);
            lay(handle(w.0), to);
            *g = rests(handle(w.0), to);
        }
    }
    let mut names = Vec::new();
    let mut handles = Vec::new();
    for (n, (w, r)) in want.iter().zip(&rects).enumerate() {
        // It stayed where it was, and that is not where it should be
        if near(got[n], before[n]) && !near(got[n], *r) && !near(got[n], w.1) {
            refused.push(all[w.0].label());
        } else {
            names.push(all[w.0].label());
            handles.push((n, handle(w.0)));
        }
    }
    raise(&handles.iter().map(|h| h.1).collect::<Vec<_>>());
    if names.is_empty() {
        return Outcome::Refused(refused);
    }
    let covers = |a: [i32; 4], b: [i32; 4]| (a[2].min(b[2]) - a[0].max(b[0])).min(a[3].min(b[3]) - a[1].max(b[1])) > 24;
    // The one that is to blame, not those that it covers
    let too_large = |n: usize| {
        let (g, r) = (got[n], want[n].1);
        g[2] - g[0] > r[2] - r[0] + 12 || g[3] - g[1] > r[3] - r[1] + 12
    };
    let overlap = handles.iter().filter(|a| too_large(a.0)).filter(|a| handles.iter().any(|b| a.0 != b.0 && covers(got[a.0], got[b.0]))).map(|a| all[want[a.0].0].label()).collect();
    if !refused.is_empty() {
        return Outcome::Refused(refused);
    }
    Outcome::Done { names, missing, overlap }
}

/// To the front, the first one on top and with the keyboard.
fn raise(handles: &[isize]) {
    for h in handles.iter().rev() {
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            if GetWindowLongW(hwnd(*h), GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0 {
                let _ = SetWindowPos(hwnd(*h), HWND_TOPMOST, 0, 0, 0, 0, flags);
                let _ = SetWindowPos(hwnd(*h), HWND_NOTOPMOST, 0, 0, 0, 0, flags);
            }
        }
    }
    if let Some(h) = handles.first() {
        crate::uia::focus_window(*h);
    }
}

fn cut(area: [i32; 4], x: (f32, f32), y: (f32, f32)) -> [i32; 4] {
    let at = |lo: i32, hi: i32, f: f32| lo + ((hi - lo) as f32 * f).round() as i32;
    [at(area[0], area[2], x.0), at(area[1], area[3], y.0), at(area[0], area[2], x.1), at(area[1], area[3], y.1)]
}

/// Moved back onto the screen, and never larger than it.
fn inside(area: [i32; 4], mid: (i32, i32), w: i32, h: i32) -> [i32; 4] {
    let (w, h) = (w.min(area[2] - area[0]), h.min(area[3] - area[1]));
    let x = (mid.0 - w / 2).clamp(area[0], area[2] - w);
    let y = (mid.1 - h / 2).clamp(area[1], area[3] - h);
    [x, y, x + w, y + h]
}

/// The columns of a grid for so many windows, each with its number of rows. The first ones get more room.
fn grid(n: usize, wide: bool) -> Vec<usize> {
    let long = (1..=n).find(|c| c * c >= n).unwrap_or(1);
    let short = n.div_ceil(long);
    let cols = if wide { long.max(short) } else { long.min(short) }.max(1);
    (0..cols).map(|c| n / cols + usize::from(c >= cols - n % cols)).collect()
}

fn tiles(n: usize, area: [i32; 4]) -> Vec<[i32; 4]> {
    let cols = grid(n, area[2] - area[0] >= area[3] - area[1]);
    let wide = cols.len() as f32;
    cols.iter()
        .enumerate()
        .flat_map(|(c, rows)| (0..*rows).map(move |r| ((c as f32 / wide, (c + 1) as f32 / wide), (r as f32 / *rows as f32, (r + 1) as f32 / *rows as f32))))
        .map(|(x, y)| cut(area, x, y))
        .collect()
}

/// The parts of the screen for places that belong together. `size`: how large a window is now, if it is not maximized.
fn areas(spots: &[Place], area: [i32; 4], size: impl Fn(usize, usize) -> Option<(i32, i32)>) -> Vec<Vec<[i32; 4]>> {
    let xs: Vec<Option<i8>> = spots.iter().map(|p| p.x).collect();
    let thirds = [-1, 0, 1].iter().all(|s| xs.contains(&Some(*s)));
    let said = |s: i8| spots.iter().find(|p| p.x == Some(s) && p.y.is_none()).and_then(|p| p.part);
    let mut out = Vec::new();
    for (n, p) in spots.iter().enumerate() {
        // "Chrome on the left third and Notepad on the right": the rest is Notepad's
        let other = p.x.filter(|x| *x != 0 && p.y.is_none()).and_then(|x| said(-x)).map(|o| 1.0 - o).filter(|o| *o > 0.1);
        let part = p.part.or(other).or(thirds.then_some(1.0 / 3.0));
        let span = |s: Option<i8>, f: f32| match s {
            None => (0.0, 1.0),
            Some(-1) => (0.0, f),
            Some(0) => ((1.0 - f) / 2.0, (1.0 + f) / 2.0),
            Some(_) => (1.0 - f, 1.0),
        };
        let whole = match (p.x, p.y) {
            (Some(_), None) => cut(area, span(p.x, part.unwrap_or(0.5)), (0.0, 1.0)),
            (None, _) => cut(area, (0.0, 1.0), span(p.y, part.unwrap_or(0.5))),
            (Some(0), Some(0)) if thirds || part.is_some() => cut(area, span(Some(0), part.unwrap_or(0.5)), (0.0, 1.0)),
            (x, y) => {
                let (aw, ah) = (area[2] - area[0], area[3] - area[1]);
                // Into a corner or the middle a window goes as large as it is, when it is not too large for that
                let now = size(n, 0).filter(|s| p.part.is_none() && p.names.len() == 1 && (x == Some(0) && y == Some(0) && s.0 < aw && s.1 < ah || s.0 * 2 <= aw && s.1 * 5 <= ah * 3));
                match now {
                    Some((w, h)) => cut(area, span(x, w as f32 / aw as f32), span(y, h as f32 / ah as f32)),
                    None if (x, y) == (Some(0), Some(0)) => cut(area, span(x, 0.6), span(y, 0.7)),
                    None => cut(area, span(x, p.part.filter(|f| *f != 0.25).unwrap_or(0.5)), span(y, 0.5)),
                }
            }
        };
        let n = p.names.len() as f32;
        out.push(
            (0..p.names.len())
                .map(|i| {
                    let s = (i as f32 / n, (i + 1) as f32 / n);
                    // Several on one side: above each other, along the top beside each other
                    if whole[2] - whole[0] > whole[3] - whole[1] { cut(whole, s, (0.0, 1.0)) } else { cut(whole, (0.0, 1.0), s) }
                })
                .collect(),
        );
    }
    out
}

/// Carries it out. `task`: what is done for one command is taken back in one go. Blocking.
pub fn run(order: &Order, task: u64) -> Outcome {
    if cfg!(debug_assertions) && std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        return Outcome::TooFew;
    }
    if *order == Order::Undo {
        return undo();
    }
    let all = open_now();
    let up: Vec<usize> = (0..all.len()).filter(|i| !all[*i].minimized).collect();
    let Some(front) = up.first().or(if all.is_empty() { None } else { Some(&0) }).copied() else {
        return Outcome::TooFew;
    };
    let area = work_area(all[front].handle);

    // Which windows: the names in their order
    let mut o = order.clone();
    let names: Vec<String> = o.names_mut().into_iter().map(|n| n.clone()).collect();
    let mut found: Vec<Option<usize>> = Vec::new();
    let mut missing = Vec::new();
    let mut maybe = None;
    for n in &names {
        let taken: Vec<usize> = found.iter().flatten().copied().collect();
        match which(&all, n, &taken, true) {
            Which::One(i) => found.push(Some(i)),
            w => {
                if let Which::Maybe(m) = w {
                    maybe.get_or_insert((n.clone(), m));
                }
                found.push(None);
                missing.push(n.clone());
            }
        }
    }
    if let Some((said, name)) = maybe {
        return Outcome::Maybe { said, name };
    }
    let alone = !matches!(order, Order::Put(_));
    if let Some(said) = missing.first().filter(|_| alone || found.iter().all(Option::is_none)) {
        let mut there: Vec<String> = all.iter().map(Open::label).collect();
        there.dedup();
        return Outcome::Missing { said: said.clone(), there };
    }
    let one = found.first().copied().flatten().unwrap_or(front);
    let h = all[one].handle;
    let done = |names: Vec<String>| Outcome::Done { names, missing: Vec::new(), overlap: Vec::new() };
    let keep = |l: &[(usize, [i32; 4])]| remember(task, &l.iter().map(|w| all[w.0].handle).collect::<Vec<_>>());
    let now = |i: usize| {
        let h = all[i].handle;
        let hidden = all[i].minimized || unsafe { IsZoomed(hwnd(h)) }.as_bool();
        let r = seen(h);
        (!hidden).then_some((r[2] - r[0], r[3] - r[1]))
    };
    match order {
        Order::Put(spots) => {
            let start: Vec<usize> = spots.iter().scan(0, |a, p| { let s = *a; *a += p.names.len(); Some(s) }).collect();
            let rects = areas(spots, area, |n, i| found[start[n] + i].and_then(now)).concat();
            let want: Vec<(usize, [i32; 4])> = found.iter().zip(rects).filter_map(|(f, r)| f.map(|f| (f, r))).collect();
            keep(&want);
            lay_all(&all, want, area, missing)
        }
        Order::Share { count, stacked, .. } => {
            let mut l: Vec<usize> = found.iter().flatten().copied().collect();
            // Those further behind fill up what was not named
            for i in up.iter().copied().chain((0..all.len()).filter(|i| all[*i].minimized && !names.is_empty())) {
                if l.len() < *count && !l.contains(&i) {
                    l.push(i);
                }
            }
            if l.len() < 2 {
                return Outcome::TooFew;
            }
            let n = l.len() as f32;
            let rects = if l.len() > 3 {
                tiles(l.len(), area)
            } else {
                (0..l.len()).map(|i| (i as f32 / n, (i + 1) as f32 / n)).map(|s| if *stacked { cut(area, (0.0, 1.0), s) } else { cut(area, s, (0.0, 1.0)) }).collect()
            };
            let want: Vec<_> = l.into_iter().zip(rects).collect();
            keep(&want);
            lay_all(&all, want, area, Vec::new())
        }
        Order::Tile => {
            // More than nine would be too small to read
            let l: Vec<usize> = up.into_iter().filter(|i| work_area(all[*i].handle) == area).take(9).collect();
            if l.len() < 2 {
                return Outcome::TooFew;
            }
            let rects = tiles(l.len(), area);
            let want: Vec<_> = l.into_iter().zip(rects).collect();
            keep(&want);
            lay_all(&all, want, area, Vec::new())
        }
        Order::Grow { .. } | Order::Part { .. } | Order::Exact { .. } => {
            let r = if now(one).is_some() { seen(h) } else { area };
            let mid = ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2);
            let least = |v: f32, whole: i32| (v as i32).max(whole / 6);
            let to = match order {
                Order::Grow { w, h, .. } => inside(area, mid, least((r[2] - r[0]) as f32 * w, area[2] - area[0]), least((r[3] - r[1]) as f32 * h, area[3] - area[1])),
                Order::Part { part, .. } => cut(area, if mid.0 * 2 <= area[0] + area[2] { (0.0, *part) } else { (1.0 - part, 1.0) }, (0.0, 1.0)),
                Order::Exact { w, h, .. } => inside(area, mid, *w, *h),
                _ => unreachable!(),
            };
            if near(r, to) {
                return Outcome::Same(all[one].label());
            }
            let want = vec![(one, to)];
            keep(&want);
            lay_all(&all, want, area, Vec::new())
        }
        Order::Big(_) | Order::Small(_) => {
            let big = matches!(order, Order::Big(_));
            if unsafe { IsHungAppWindow(hwnd(h)) }.as_bool() || big && style(h) & WS_MAXIMIZEBOX.0 == 0 {
                return Outcome::Refused(vec![all[one].label()]);
            }
            remember(task, &[h]);
            let _ = unsafe { ShowWindow(hwnd(h), if big { SW_MAXIMIZE } else { SW_MINIMIZE }) };
            if big {
                raise(&[h]);
            }
            for _ in 0..8 {
                if unsafe { if big { IsZoomed(hwnd(h)) } else { IsIconic(hwnd(h)) } }.as_bool() {
                    return done(vec![all[one].label()]);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Outcome::Refused(vec![all[one].label()])
        }
        Order::Front(_) => {
            remember(task, &[h]);
            if all[one].minimized {
                let _ = unsafe { ShowWindow(hwnd(h), SW_RESTORE) };
            }
            raise(&[h]);
            if crate::uia::is_in_front(h) { done(vec![all[one].label()]) } else { Outcome::Refused(vec![all[one].label()]) }
        }
        Order::Only(_) => {
            let stay: Vec<usize> = found.iter().flatten().copied().collect();
            let away: Vec<usize> = up.into_iter().filter(|i| !stay.contains(i) && !unsafe { IsHungAppWindow(hwnd(all[*i].handle)) }.as_bool()).collect();
            remember(task, &away.iter().chain(&stay).map(|i| all[*i].handle).collect::<Vec<_>>());
            for i in &away {
                let _ = unsafe { ShowWindow(hwnd(all[*i].handle), SW_MINIMIZE) };
            }
            for i in stay.iter().filter(|i| all[**i].minimized) {
                let _ = unsafe { ShowWindow(hwnd(all[*i].handle), SW_RESTORE) };
            }
            raise(&stay.iter().map(|i| all[*i].handle).collect::<Vec<_>>());
            std::thread::sleep(Duration::from_millis(150));
            let left: Vec<String> = away.iter().filter(|i| !unsafe { IsIconic(hwnd(all[**i].handle)) }.as_bool()).map(|i| all[*i].label()).collect();
            if left.is_empty() { done(stay.iter().map(|i| all[*i].label()).collect()) } else { Outcome::Refused(left) }
        }
        Order::Undo => unreachable!(),
    }
}

fn undo() -> Outcome {
    let last = BEFORE.lock().unwrap().pop();
    let there: Vec<Was> = last.map(|l| l.1).unwrap_or_default().into_iter().filter(|w| unsafe { IsWindow(hwnd(w.handle)) }.as_bool()).collect();
    if there.is_empty() {
        return Outcome::NothingToUndo;
    }
    for w in &there {
        unsafe {
            if IsHungAppWindow(hwnd(w.handle)).as_bool() {
                continue;
            }
            let h = hwnd(w.handle);
            let was = w.place.showCmd;
            // SetWindowPlacement left a normal window hidden now and then, so only a maximized one gets it: that keeps
            // the size it has when it is made smaller again
            if was == SW_SHOWMAXIMIZED.0 as u32 {
                let _ = SetWindowPlacement(h, &w.place);
            } else {
                if IsIconic(h).as_bool() && was != SW_SHOWMINIMIZED.0 as u32 || IsZoomed(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                if was == SW_SHOWMINIMIZED.0 as u32 {
                    if !IsIconic(h).as_bool() {
                        let _ = ShowWindow(h, SW_MINIMIZE);
                    }
                } else {
                    let r = w.rect;
                    let _ = SetWindowPos(h, HWND::default(), r[0], r[1], r[2] - r[0], r[3] - r[1], SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
            if !IsWindowVisible(h).as_bool() {
                let _ = ShowWindow(h, SW_SHOWNA);
            }
        }
    }
    // Only what is really back
    std::thread::sleep(Duration::from_millis(120));
    let title = |h: isize| open_now().into_iter().find(|w| w.handle == h).map(|w| w.label());
    let off: Vec<String> = there
        .iter()
        .filter(|w| w.place.showCmd == SW_SHOWNORMAL.0 as u32 && !near(outer(w.handle), w.rect))
        .filter_map(|w| title(w.handle))
        .collect();
    if !off.is_empty() {
        return Outcome::Refused(off);
    }
    Outcome::Done { names: Vec::new(), missing: Vec::new(), overlap: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(names: &[&str], x: Option<i8>, y: Option<i8>, part: Option<f32>) -> Place {
        Place { names: names.iter().map(|s| s.to_string()).collect(), x, y, part }
    }
    fn share(names: &[&str], count: usize) -> Order {
        Order::Share { names: names.iter().map(|s| s.to_string()).collect(), count, stacked: false }
    }

    #[test]
    fn orders_about_windows() {
        let third = Some(1.0 / 3.0);
        for (said, want) in [
            ("split the screen between chrome and discord", share(&["chrome", "discord"], 2)),
            ("Split the screen between Google Chrome, Notepad and Discord", share(&["Google Chrome", "Notepad", "Discord"], 3)),
            ("split the screen", share(&[], 2)),
            ("stack painter and mailbox on top of each other", Order::Share { names: vec!["painter".into(), "mailbox".into()], count: 2, stacked: true }),
            ("split the screen into four", share(&[], 4)),
            ("put the two windows side by side", share(&[], 2)),
            ("قسم الشاشة بين كروم والديسكورد", share(&["كروم", "والديسكورد"], 2)),
            ("قسم الشاشة", share(&[], 2)),
            ("arrange my windows", Order::Tile),
            ("tile all windows", Order::Tile),
            ("رتب النوافذ", Order::Tile),
            ("put this window on the left half", Order::Put(vec![p(&[""], Some(-1), None, Some(0.5))])),
            ("put chrome on the left and notepad on the right", Order::Put(vec![p(&["chrome"], Some(-1), None, None), p(&["notepad"], Some(1), None, None)])),
            ("put chrome on the left third and notepad on the right", Order::Put(vec![p(&["chrome"], Some(-1), None, third), p(&["notepad"], Some(1), None, None)])),
            ("on the left put chrome and on the right notepad", Order::Put(vec![p(&["chrome"], Some(-1), None, None), p(&["notepad"], Some(1), None, None)])),
            ("move this window to the top right corner", Order::Put(vec![p(&[""], Some(1), Some(-1), None)])),
            ("حط المتصفح يسار والمفكرة يمين", Order::Put(vec![p(&["المتصفح"], Some(-1), None, None), p(&["والمفكرة"], Some(1), None, None)])),
            ("حط النافذة في نص الشاشة اليمين", Order::Put(vec![p(&[""], Some(1), None, Some(0.5))])),
            ("خل النافذة في النص", Order::Put(vec![p(&[""], Some(0), Some(0), None)])),
            ("put the calculator in the middle of the screen", Order::Put(vec![p(&["calculator"], Some(0), Some(0), None)])),
            ("make discord take a third of the screen", Order::Part { name: "discord".into(), part: 1.0 / 3.0 }),
            ("make this window 70% of the screen", Order::Part { name: String::new(), part: 0.7 }),
            ("صغر النافذة للنص", Order::Part { name: String::new(), part: 0.5 }),
            ("make this window half the size", Order::Grow { name: String::new(), w: 0.5f32.sqrt(), h: 0.5f32.sqrt() }),
            ("make the window smaller", Order::Grow { name: String::new(), w: 0.75, h: 0.75 }),
            ("صغر النافذة شوي", Order::Grow { name: String::new(), w: 0.9, h: 0.9 }),
            ("make the notepad window a bit bigger", Order::Grow { name: "notepad".into(), w: 1.1, h: 1.1 }),
            ("make this window wider", Order::Grow { name: String::new(), w: 1.25, h: 1.0 }),
            ("كبر نافذت المتصفح شويه بس", Order::Grow { name: "المتصفح".into(), w: 1.1, h: 1.1 }),
            ("خليها اطول شويه زياده", Order::Grow { name: String::new(), w: 1.0, h: 1.1 }),
            ("اعرض 30 بالميه", Order::Grow { name: String::new(), w: 1.3, h: 1.0 }),
            ("خليها نص الشاشة", Order::Part { name: String::new(), part: 0.5 }),
            ("خليها اعرض 30 بالميه", Order::Grow { name: String::new(), w: 1.3, h: 1.0 }),
            ("خلي النافذة اعرض ٣٠٪", Order::Grow { name: String::new(), w: 1.3, h: 1.0 }),
            ("make the browser window 40 percent taller", Order::Grow { name: "browser".into(), w: 1.0, h: 1.4 }),
            ("shrink the window by twenty percent", Order::Grow { name: String::new(), w: 0.8, h: 0.8 }),
            ("كبر النافذة 15 بالميه", Order::Grow { name: String::new(), w: 1.15, h: 1.15 }),
            ("صغر النافذة 50 بالميه", Order::Grow { name: String::new(), w: 0.5, h: 0.5 }),
            ("make the window a lot bigger", Order::Grow { name: String::new(), w: 1.5, h: 1.5 }),
            ("كبر النافذة ل 70 بالميه", Order::Part { name: String::new(), part: 0.7 }),
            ("خلي نافذة المتصفح نص الشاشة", Order::Part { name: "المتصفح".into(), part: 0.5 }),
            ("resize the window to 800 by 600", Order::Exact { name: String::new(), w: 800, h: 600 }),
            ("maximize notepad", Order::Big("notepad".into())),
            ("كبر نافذة المفكرة", Order::Big("المفكرة".into())),
            ("صغر النافذة", Order::Small(String::new())),
            ("minimize everything except chrome", Order::Only(vec!["chrome".into()])),
            ("صغر كل النوافذ الا كروم", Order::Only(vec!["كروم".into()])),
            ("bring notepad to the front", Order::Front("notepad".into())),
            ("جيب نافذة المفكرة قدام", Order::Front("المفكرة".into())),
            ("put the windows back how they were", Order::Undo),
            ("رجع النوافذ مثل ما كانت", Order::Undo),
        ] {
            assert_eq!(parse(said).map(|o| o.0), Some(want), "{said}");
        }
    }

    #[test]
    fn nothing_about_windows() {
        for s in [
            "open chrome and notepad", "what is on the left", "how do I split the screen", "sort the desktop icons", "close the window", "move the steam icon to the left", "minimize all windows", "show me the desktop", "turn the volume up",
            "play the video on the right", "سكر النافذة", "ما تحرك النافذة يمين", "وش اللي يمين", "open chrome and split the screen with notepad", "go back", "scroll down a bit", "tell me a joke", "click the left button", "رجعني للصفحة", "send a message to sara", "what is the biggest window",
        ] {
            assert_eq!(parse(s), None, "{s}");
        }
        // Without a word for windows it depends on what is open
        for s in ["put the ball on the left", "make the text bigger", "move the slider to the right"] {
            assert!(parse(s).is_none_or(|o| !o.1), "{s}");
        }
    }

    #[test]
    fn steps_of_the_model() {
        assert_eq!(from_step("Chrome left, Notepad right"), Some(Order::Put(vec![p(&["Chrome"], Some(-1), None, None), p(&["Notepad"], Some(1), None, None)])));
        assert_eq!(from_step("split Chrome and Discord"), Some(share(&["Chrome", "Discord"], 2)));
        assert_eq!(from_step("tile all"), Some(Order::Tile));
        assert_eq!(from_step("only Chrome"), Some(Order::Only(vec!["Chrome".into()])));
        assert_eq!(from_step("undo"), Some(Order::Undo));
        assert_eq!(from_step("Notepad third"), Some(Order::Part { name: "Notepad".into(), part: 1.0 / 3.0 }));
        assert_eq!(from_step("smaller"), Some(Order::Grow { name: String::new(), w: 0.75, h: 0.75 }));
    }

    #[test]
    fn parts_of_the_screen() {
        const A: [i32; 4] = [0, 0, 1200, 600];
        assert_eq!(tiles(3, A), [[0, 0, 600, 600], [600, 0, 1200, 300], [600, 300, 1200, 600]]);
        assert_eq!(tiles(4, A).len(), 4);
        for n in 1..10 {
            let all: i32 = tiles(n, A).iter().map(|r| (r[2] - r[0]) * (r[3] - r[1])).sum();
            assert_eq!((tiles(n, A).len(), all), (n, 1200 * 600));
        }
        let none = |_: usize, _: usize| None;
        let l = areas(&[p(&["a"], Some(-1), None, Some(1.0 / 3.0)), p(&["b"], Some(1), None, None)], A, none).concat();
        assert_eq!(l, [[0, 0, 400, 600], [400, 0, 1200, 600]]);
        let l = areas(&[p(&["a", "b"], Some(-1), None, None)], A, none).concat();
        assert_eq!(l, [[0, 0, 600, 300], [0, 300, 600, 600]]);
        let l = areas(&[p(&["a"], Some(-1), None, None), p(&["b"], Some(0), Some(0), None), p(&["c"], Some(1), None, None)], A, none).concat();
        assert_eq!(l, [[0, 0, 400, 600], [400, 0, 800, 600], [800, 0, 1200, 600]]);
        // As large as it is, into the corner
        assert_eq!(areas(&[p(&["a"], Some(1), Some(-1), None)], A, |_, _| Some((300, 200))).concat(), [[900, 0, 1200, 200]]);
        assert_eq!(areas(&[p(&["a"], Some(1), Some(-1), None)], A, none).concat(), [[600, 0, 1200, 300]]);
    }

    #[test]
    fn others_make_room() {
        const A: [i32; 4] = [0, 0, 1200, 600];
        let mut want = vec![[0, 0, 600, 600], [600, 0, 1200, 600]];
        assert!(make_room(&mut want, &[[0, 0, 600, 600], [600, 0, 1400, 600]], A));
        assert_eq!(want, [[0, 0, 400, 600], [400, 0, 1200, 600]]);
        let mut want = vec![[0, 0, 600, 600], [600, 0, 1200, 600]];
        assert!(make_room(&mut want, &[[0, 0, 700, 600], [600, 0, 1200, 600]], A));
        assert_eq!(want, [[0, 0, 700, 600], [700, 0, 1200, 600]]);
        assert!(!make_room(&mut want.clone(), &want, A));
    }
}
