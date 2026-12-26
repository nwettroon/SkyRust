//! Browser tabs by name: "go back to the YouTube tab", "close the unused tabs".

use crate::intent::words;
use crate::uia::{ItemKind, UiItem};
use std::time::Duration;
use windows::core::VARIANT;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Accessibility::{
    IUIAutomationElement, IUIAutomationInvokePattern, IUIAutomationSelectionItemPattern, TreeScope_Descendants,
    UIA_ButtonControlTypeId, UIA_ControlTypePropertyId, UIA_InvokePatternId, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

#[derive(Debug, Clone, PartialEq)]
pub enum TabCommand {
    /// Words of its title; none for "the other one", which is about the tab named just before.
    /// `maybe`: "open the X tab", which may also mean something else.
    Go { name: Vec<String>, maybe: bool },
    /// Tabs without a page in them: the only ones that are surely unused.
    CloseEmpty,
    Close { name: Vec<String>, all: bool },
    /// "Close the first YouTube tab": counted from 1, among all tabs without a name.
    CloseNth { n: usize, name: Vec<String> },
    /// "Close the last three tabs". They were looked for under the name "last three".
    CloseLast(usize),
    /// "Close all the tabs and leave YouTube".
    KeepOnly { name: Vec<String> },
}

/// 1 = one tab, 2 = several.
fn tab_word(w: &str) -> u8 {
    let bare = ["لل", "ال", "بال", "ل", "ب"].iter().find_map(|p| w.strip_prefix(p)).unwrap_or(w);
    match (w, bare) {
        ("tab" | "tap" | "page", _) | (_, "تبويب" | "تبويبه" | "تاب" | "صفحه") => 1,
        ("tabs" | "taps", _) | (_, "تبويبات" | "تابات") => 2,
        _ => 0,
    }
}

pub fn parse(goal: &str) -> Option<TabCommand> {
    const GO: &[&str] = &[
        "go", "switch", "return", "back", "move", "change", "show", "take", "bring", "ارجع", "رجع", "رجعني", "روح", "ودني", "وديني", "انتقل", "بدل", "حول",
    ];
    const OPEN: &[&str] = &["open", "click", "press", "select", "choose", "افتح", "اضغط", "اختار", "اختر"];
    const CLOSE: &[&str] = &["close", "shut", "remove", "اقفل", "قفل", "سكر", "اغلق"];
    const EMPTY: &[&str] = &[
        "unused", "empty", "blank", "useless", "new", "الفاضيه", "فاضيه", "الفارغه", "فارغه", "المستخدمه", "مستخدمه", "استخدمها", "الجديده",
    ];
    const FILLER: &[&str] = &[
        "the", "to", "please", "now", "me", "my", "i", "want", "you", "can", "could", "in", "on", "of", "that", "is", "are", "all", "browser", "ok",
        "okay", "and", "with", "for", "old", "open", "علي", "الي", "في", "من", "لي", "حق", "حقت", "اللي", "فيها", "فيه", "كل", "جميع", "الحين", "طيب",
        "ابغاك", "ابيك", "الغير", "غير", "ما", "مو", "زر", "uh", "um", "we", "browsers", "tab's", "right", "currently",
    ];
    const KEEP: &[&str] = &["leave", "keep", "except", "but", "الا", "خل", "خلي", "ماعدا", "عدا", "اترك"];
    let t: Vec<String> = words(goal).into_iter().map(|w| w.norm).collect();
    let has = |list: &[&str]| t.iter().any(|w| list.contains(&w.as_str()));
    let tab = t.iter().map(|w| tab_word(w)).max().unwrap_or(0);
    // "Go to the other one", "لا الثانية"
    const OTHER: &[&str] = &["other", "second", "الثاني", "الثانيه", "للثانيه", "للثاني", "ثانيه", "الاخري"];
    let other = has(OTHER);
    let small = |w: &String| OTHER.contains(&w.as_str()) || GO.contains(&w.as_str()) || tab_word(w) == 1 || matches!(w.as_str(), "no" | "to" | "the" | "one" | "i" | "mean" | "want" | "لا" | "علي" | "الي" | "ابغي" | "ابي" | "اقصد");
    if other && t.len() <= 8 && t.iter().all(small) {
        return Some(TabCommand::Go { name: Vec::new(), maybe: true });
    }
    // "رجعني لليوتيوب": back to a site means its tab, when there is one
    if tab == 0 && t.len() <= 5 && has(&["back", "return", "ارجع", "رجع", "رجعني"]) {
        let site = known_as(t.last()?);
        let rest = |w: &String| GO.contains(&w.as_str()) || matches!(w.as_str(), "to" | "the" | "الي" | "علي");
        if ["youtube", "google", "colab", "gmail", "whatsapp", "gemini"].contains(&site.as_str()) && t[..t.len() - 1].iter().all(rest) {
            return Some(TabCommand::Go { name: vec![site], maybe: true });
        }
    }
    // "Why did you why did you close the tab" was looked for as a name
    if has(&["why", "did", "ليش"]) {
        return None;
    }
    let nth = |w: &str| match w {
        "first" | "1st" | "الاول" | "الاولي" | "اول" => Some(1),
        "second" | "2nd" | "الثاني" | "الثانيه" | "ثاني" => Some(2),
        "third" | "3rd" | "الثالث" | "الثالثه" | "ثالث" => Some(3),
        "fourth" | "4th" | "الرابع" | "الرابعه" => Some(4),
        _ => None,
    };
    if let Some(n) = t.iter().find_map(|w| nth(w)).filter(|_| tab == 1 && t.len() <= 12 && has(CLOSE) && !has(&["not", "don't", "then", "last", "video", "but"])) {
        let name: Vec<String> = t
            .iter()
            .filter(|w| tab_word(w) == 0 && nth(w).is_none() && ![CLOSE, FILLER].iter().any(|l| l.contains(&w.as_str())))
            .filter(|w| !matches!(w.as_str(), "no" | "just" | "said" | "meant" | "mean" | "told" | "one" | "only" | "from" | "بس"))
            .map(|w| known_as(w))
            .collect();
        return (name.len() <= 4).then_some(TabCommand::CloseNth { n, name });
    }
    if tab > 0 && t.len() <= 16 && has(CLOSE) && !has(&["first", "not", "don't", "then"]) {
        const SMALL: &[&str] = &["last", "latest", "newest", "clo", "no", "yes", "meant", "mean", "said", "told", "just", "opened", "them", "have", "there", "new", "الاخير", "الاخيره", "اخر"];
        let mut rest: Vec<&String> = t.iter().filter(|w| tab_word(w) == 0 && ![CLOSE, FILLER, SMALL].iter().any(|l| l.contains(&w.as_str()))).collect();
        rest.dedup();
        let last = has(&["last", "latest", "newest", "الاخير", "الاخيره", "اخر"]);
        match rest.as_slice() {
            [] if tab == 1 && last => return Some(TabCommand::CloseLast(1)),
            [n] if tab == 2 => {
                if let Some(n) = crate::intent::pick_number(n).filter(|n| *n > 1) {
                    return Some(TabCommand::CloseLast(n));
                }
            }
            _ => {}
        }
    }
    // On a page there are pages too: "go to page 2", "scroll the page"
    let page = !t.iter().any(|w| tab_word(w) > 0 && w != "page" && !w.ends_with("صفحه"));
    // "Go to the X tab and search": every step comes here on its own
    if tab == 0 || t.len() > 12 || has(&["then", "ثم", "بعدين", "search", "ابحث", "a", "an", "another", "don't", "not", "لا"]) {
        return None;
    }
    let name: Vec<String> = t
        .iter()
        .filter(|w| tab_word(w) == 0 && !OTHER.contains(&w.as_str()))
        .filter(|w| ![GO, OPEN, CLOSE, FILLER].iter().any(|l| l.contains(&w.as_str())))
        .map(|w| known_as(w))
        .collect();
    let verb = t.iter().find(|w| [GO, OPEN, CLOSE].iter().any(|l| l.contains(&w.as_str())))?.as_str();
    if CLOSE.contains(&verb) {
        if page || other {
            return None;
        }
        if tab == 2 && !name.is_empty() && name.iter().all(|w| EMPTY.contains(&w.as_str())) {
            return Some(TabCommand::CloseEmpty);
        }
        if let Some(k) = t.iter().position(|w| KEEP.contains(&w.as_str())).filter(|_| tab == 2) {
            let keep: Vec<String> = t[k + 1..]
                .iter()
                .filter(|w| tab_word(w) == 0 && !FILLER.contains(&w.as_str()) && !matches!(w.as_str(), "one" | "only" | "just" | "بس"))
                .map(|w| known_as(w))
                .collect();
            return (!keep.is_empty() && keep.len() <= 4).then_some(TabCommand::KeepOnly { name: keep });
        }
        let which = |w: &String| ["this", "current", "other", "others", "every", "هذا", "هذي", "الحالي", "الثانيه", "باقي"].contains(&w.as_str());
        return (!name.is_empty() && !name.iter().any(which) && !has(EMPTY)).then_some(TabCommand::Close { name, all: tab == 2 });
    }
    let by_place = [
        "next", "previous", "last", "first", "third", "this", "new", "التالي", "السابق", "التاليه", "السابقه", "الاول", "الاولي", "الاخير", "الاخيره", "هذا",
        "هذي", "جديد", "الجديد", "جديده", "الجديده", "up", "down", "top", "bottom", "فوق", "تحت",
    ];
    if t.iter().any(|w| matches!(w.as_str(), "and" | "و")) || name.is_empty() || name.len() > 6 || name.iter().any(|w| by_place.contains(&w.as_str())) {
        return None;
    }
    Some(TabCommand::Go { name, maybe: page || OPEN.contains(&verb) })
}

/// How the title writes it.
fn known_as(w: &str) -> String {
    let bare = ["لل", "ال"].iter().find_map(|p| w.strip_prefix(p)).filter(|r| r.chars().count() > 2).unwrap_or(w);
    match bare {
        "يوتيوب" | "ليوتيوب" => "youtube",
        "جوجل" | "قوقل" => "google",
        "كولاب" | "كولب" => "colab",
        "جيميل" => "gmail",
        "واتساب" | "واتس" => "whatsapp",
        "شات" => "chat",
        "جيميني" => "gemini",
        _ => w,
    }
    .to_string()
}

/// Whether the title of a tab has all these words; long ones may have one wrong letter ("collab").
pub fn fits(title: &str, name: &[String]) -> bool {
    let title: Vec<String> = words(&title.replace(['-', '|', '(', ')', '/', '_'], " ")).into_iter().map(|w| w.norm).collect();
    name.iter().all(|n| {
        title.iter().any(|t| {
            let bare = |s: &str| s.strip_prefix("ال").filter(|r| r.chars().count() > 2).unwrap_or(s).to_string();
            let (a, b) = (bare(t), bare(n));
            a == b || (b.chars().count() >= 5 && a.chars().count() >= 4 && crate::target::distance(&a, &b) <= 1)
        })
    })
}

/// The title alone. Chrome turns it into `"Title" - Memory usage - 80 MB`, which changes all the time.
pub fn title(name: &str) -> String {
    let t: String = name.chars().filter(|c| !matches!(*c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')).collect();
    let mut t = t.trim();
    for mark in [" - Memory usage", " - استخدام الذاكرة"] {
        t = t.find(mark).map_or(t, |i| &t[..i]);
    }
    let inner = t.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(t);
    inner.trim().to_string()
}

/// An open tab with no page in it. "New Tab tutorial" is a page.
pub fn is_empty(name: &str) -> bool {
    matches!(title(name).to_lowercase().as_str(), "new tab" | "علامة تبويب جديدة" | "about:blank")
}

pub struct Tab {
    pub item: UiItem,
    pub current: bool,
    element: IUIAutomationElement,
}

/// The tabs of a browser window, not those inside a page. Blocking.
pub fn list(handle: isize) -> Vec<Tab> {
    let read = || unsafe {
        let hwnd = HWND(handle as *mut _);
        let uia = crate::uia::connect()?;
        let cond = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_TabItemControlTypeId.0)).ok()?;
        let all = uia.ElementFromHandle(hwnd).ok()?.FindAll(TreeScope_Descendants, &cond).ok()?;
        let mut win = RECT::default();
        GetWindowRect(hwnd, &mut win).ok()?;
        let strip = 60 * windows::Win32::UI::HiDpi::GetDpiForSystem() as i32 / 96;
        let mut out = Vec::new();
        for i in 0..all.Length().ok()? {
            let Ok(element) = all.GetElement(i) else { continue };
            let Ok(r) = element.CurrentBoundingRectangle() else { continue };
            if r.right <= r.left || r.top - win.top > strip {
                continue;
            }
            let name = title(&element.CurrentName().unwrap_or_default().to_string());
            let item = UiItem { name, url: String::new(), kind: ItemKind::Control, rect: [r.left, r.top, r.right, r.bottom] };
            out.push(Tab { item, current: selected(&element), element });
        }
        Some(out)
    };
    read().unwrap_or_default()
}

unsafe fn selected(e: &IUIAutomationElement) -> bool {
    e.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
        .and_then(|p| p.CurrentIsSelected())
        .is_ok_and(|b| b.as_bool())
}

/// Brings a tab to the front without the mouse. Blocking.
pub fn select(tab: &Tab) -> bool {
    unsafe {
        if let Ok(p) = tab.element.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) {
            let _ = p.Select();
        }
        (0..12).any(|_| {
            std::thread::sleep(Duration::from_millis(40));
            selected(&tab.element)
        })
    }
}

/// Closes the tabs that `which` picks, by their own X. At least one tab stays, or the browser would
/// be gone. Returns how many were closed. Blocking.
pub fn close(handle: isize, which: impl Fn(&Tab) -> bool, mut press_close: impl FnMut()) -> usize {
    let mut closed = 0;
    for _ in 0..60 {
        let tabs = list(handle);
        let Some(tab) = tabs.iter().find(|t| which(t)).filter(|_| tabs.len() > 1) else { break };
        let pressed = unsafe {
            (|| {
                let uia = crate::uia::connect()?;
                let cond = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_ButtonControlTypeId.0)).ok()?;
                let x = tab.element.FindFirst(TreeScope_Descendants, &cond).ok()?;
                x.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).ok()?.Invoke().ok()
            })()
        };
        let gone = || {
            (0..15).any(|_| {
                std::thread::sleep(Duration::from_millis(60));
                let now = list(handle).len();
                now > 0 && now < tabs.len()
            })
        };
        let mut ok = pressed.is_some() && gone();
        if !ok && select(tab) && crate::uia::focus_window(handle) {
            // Narrow tabs hide their X; this one is in front now
            press_close();
            ok = gone();
        }
        if !ok {
            break;
        }
        closed += 1;
    }
    closed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(name: &[&str], maybe: bool) -> Option<TabCommand> {
        Some(TabCommand::Go { name: name.iter().map(|s| s.to_string()).collect(), maybe })
    }

    #[test]
    fn tabs_are_named() {
        assert_eq!(parse("Go back to the YouTube tab."), go(&["youtube"], false));
        assert_eq!(parse("Go to the Google Collab tab."), go(&["google", "collab"], false));
        assert_eq!(parse("ارجع لتبويب اليوتيوب"), go(&["youtube"], false));
        assert_eq!(parse("open the youtube tab"), go(&["youtube"], true));
        assert_eq!(parse("go to the youtube page"), go(&["youtube"], true));
        assert_eq!(parse("روح لصفحة اليوتيوب"), go(&["youtube"], true));
        assert_eq!(parse("go to the other YouTube tab"), go(&["youtube"], false));
        for g in ["go to the second page", "Go to the other tab.", "no, the other one", "روح للصفحة الثانية", "لا الثانية"] {
            assert_eq!(parse(g), go(&[], true), "{g}");
        }
        for g in ["go back one page", "go to the previous page", "scroll down the page", "go to page 2", "open the second video", "close the page"] {
            assert!(!matches!(parse(g), Some(TabCommand::Close { .. } | TabCommand::CloseEmpty | TabCommand::Go { maybe: false, .. })), "{g}");
        }
        assert_eq!(parse("go to the previous page"), None);
        for g in ["رجعني لليوتيوب", "go back to youtube", "ارجع على اليوتيوب"] {
            assert_eq!(parse(g), go(&["youtube"], true), "{g}");
        }
        for g in ["Close the unused tabs.", "close all empty tabs", "سكر التبويبات الفاضية", "اقفل كل التبويبات الغير مستخدمة"] {
            assert_eq!(parse(g), Some(TabCommand::CloseEmpty), "{g}");
        }
        assert_eq!(parse("close the YouTube tab"), Some(TabCommand::Close { name: vec!["youtube".into()], all: false }));
        for g in [
            "Clo close the last three taps",
            "No, I meant close the last three tabs",
            "Close the last three tabs",
            "close all the three tabs",
            "All the three tabs you have three tabs open right now close them",
        ] {
            assert_eq!(parse(g), Some(TabCommand::CloseLast(3)), "{g}");
        }
        assert_eq!(parse("close the last tab"), Some(TabCommand::CloseLast(1)));
        assert_eq!(parse("Close the first YouTube tab"), Some(TabCommand::CloseNth { n: 1, name: vec!["youtube".into()] }));
        assert_eq!(parse("close the second tab"), Some(TabCommand::CloseNth { n: 2, name: vec![] }));
        assert_eq!(parse("Why did you why did you close the tap"), None);
        assert_ne!(parse("close the first three tabs"), Some(TabCommand::CloseLast(3)));
        assert_eq!(parse("Go to the YouTube tab that open right now"), Some(TabCommand::Go { name: vec!["youtube".into()], maybe: false }));
        for g in [
            "open a new tab", "Open a new YouTube tab.", "go to the next tab", "close this tab", "go back", "close the other tabs", "close all tabs",
            "go to YouTube", "open youtube in a new tab", "close the new tab", "go to the last tab",
        ] {
            assert_eq!(parse(g), None, "{g}");
        }
    }

    #[test]
    fn titles_are_matched() {
        let n = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
        assert!(fits("(29) Lost on You - YouTube", &n("youtube")));
        assert!(fits("Google Colab", &n("google collab")));
        assert!(fits("Arab Open University - KSA", &n("university")));
        assert!(!fits("Google Colab", &n("youtube")));
        assert!(is_empty("New Tab") && is_empty("علامة تبويب جديدة") && is_empty("New Tab - Memory usage - 60 MB"));
        assert!(is_empty("\"علامة تبويب جديدة\" - استخدام الذاكرة - 80.2 ميغابايت"));
        assert_eq!(title("\"Me at the zoo - YouTube\" - استخدام الذاكرة - 217 ميغابايت"), "Me at the zoo - YouTube");
        assert_eq!(title("\"SIS\" page"), "\"SIS\" page");
        assert!(!is_empty("New Tab tutorial - YouTube") && !is_empty("Google Colab"));
    }
}
