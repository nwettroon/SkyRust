//! The page in front: YouTube's own buttons by name, its link, and what "press it" is about.

use crate::intent::words;
use windows::core::VARIANT;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Accessibility::*;

pub struct Button {
    /// What the user calls it.
    said: &'static [&'static str],
    /// How the page names it, in English and Arabic.
    names: &'static [&'static str],
    pub ar: &'static str,
    pub en: &'static str,
}

const BUTTONS: &[Button] = &[
    Button {
        said: &[
            "dislike", "dis like", "thumbs down", "ديسلايك", "الديسلايك", "ديس لايك", "الديس لايك", "دسلايك", "الدسلايك", "عدم الاعجاب", "عدم اعجاب",
            "لم يعجبني", "ما عجبني",
        ],
        names: &["dislike this video", "عدم الإعجاب بهذا الفيديو", "لم يعجبني هذا الفيديو", "dislike"],
        ar: "ديسلايك",
        en: "Dislike",
    },
    Button {
        said: &["like", "thumbs up", "لايك", "اللايك", "الايك", "اعجاب", "الاعجاب", "اعجبني"],
        names: &["like this video", "إبداء الإعجاب بهذا الفيديو", "أعجبني هذا الفيديو"],
        ar: "لايك",
        en: "Like",
    },
    Button {
        said: &["share", "شير", "الشير", "مشاركه", "المشاركه", "شارك"],
        names: &["share", "مشاركة"],
        ar: "مشاركة",
        en: "Share",
    },
    Button {
        said: &["subscribe", "اشترك", "اشتراك", "الاشتراك"],
        names: &["subscribe", "يمكنك الاشتراك في قناة", "اشتراك"],
        ar: "اشتراك",
        en: "Subscribe",
    },
];

const PRESS: &[&str] = &["press", "click", "hit", "push", "tap", "smash", "اضغط", "تضغط", "دوس", "اكبس", "حط", "سوي", "سو"];

fn norm(text: &str) -> Vec<String> {
    words(text).into_iter().map(|w| w.norm).collect()
}

/// "Press the dislike button", "share the video", "اضغط زر المشاركة" and nothing else.
pub fn button(goal: &str) -> Option<&'static Button> {
    const FILL: &[&str] = &[
        "the", "a", "this", "that", "button", "icon", "on", "it", "to", "please", "now", "video", "song", "channel", "for", "me", "زر", "الزر", "علي",
        "في", "هذا", "الفيديو", "المقطع", "الاغنيه", "القناه", "لي", "الحين", "له", "ايقونه",
    ];
    let left: Vec<String> = norm(goal).into_iter().filter(|w| !FILL.contains(&w.as_str()) && !PRESS.contains(&w.as_str())).collect();
    let left = left.join(" ");
    BUTTONS.iter().find(|b| b.said.contains(&left.as_str()))
}

/// A button is meant, not a video that happens to have the word in its title.
pub fn names_button(goal: &str) -> bool {
    norm(goal).iter().any(|w| matches!(w.as_str(), "button" | "icon" | "زر" | "الزر" | "ايقونه" | "الايقونه")) || button(goal).is_some()
}

/// "Copy the video link", "انسخ الرابط".
pub fn copies_link(goal: &str) -> bool {
    const LINK: &[&str] = &["link", "url", "address", "رابط", "الرابط", "رابطه", "اللينك", "لينك"];
    const FILL: &[&str] = &[
        "the", "a", "this", "that", "it", "its", "it's", "video", "video's", "page", "site", "website", "song", "tab", "youtube", "of", "for", "me", "please",
        "now", "in", "الفيديو", "هذا", "هذي", "الصفحه", "الموقع", "المقطع", "الاغنيه", "اليوتيوب", "لي", "حق", "الحين", "في",
    ];
    let t = norm(goal);
    let copy = |w: &str| matches!(w, "copy" | "انسخ" | "تنسخ" | "انسخي" | "نسخ" | "انسخه");
    t.iter().any(|w| copy(w)) && t.iter().any(|w| LINK.contains(&w.as_str())) && t.iter().all(|w| copy(w) || LINK.contains(&w.as_str()) || FILL.contains(&w.as_str()))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum It {
    Press,
    /// Also said about the results of a search, so only for something named a moment ago.
    Open,
    Copy,
    /// "Put a mark on it".
    Mark,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    pub name: String,
    pub new_tab: bool,
}

/// "Search for X on YouTube and start the song".
fn searched_song(goal: &str) -> Option<Song> {
    const TAIL: &[&str] = &[
        "and", "then", "start", "play", "open", "run", "the", "it", "song", "video", "music", "please", "now", "و", "ثم", "وشغل", "شغل", "وافتح", "افتح",
        "وشغلها", "وشغله", "وافتحها", "وافتحه", "شغلها", "شغله", "الاغنيه", "الفيديو", "المقطع", "بعدين", "وبعدين", "لي",
    ];
    let s = crate::intent::parse_search(goal).filter(|s| s.followup)?;
    let t = norm(goal);
    let last = norm(&s.query).pop()?;
    let from = t.iter().rposition(|w| *w == last)? + 1;
    let from = from + t[from..].iter().position(|w| matches!(w.as_str(), "and" | "then" | "ثم" | "و" | "بعدين" | "وبعدين") || TAIL.contains(&w.as_str()) && w.starts_with('و'))?;
    let tail = &t[from..];
    let song = tail.iter().any(|w| matches!(w.as_str(), "song" | "music" | "الاغنيه"));
    let plays = tail.iter().any(|w| !matches!(w.as_str(), "and" | "then" | "the" | "it" | "و" | "ثم"));
    (plays && (s.youtube || song) && tail.iter().all(|w| TAIL.contains(&w.as_str()))).then_some(Song { name: s.query, new_tab: s.new_tab })
}

/// "Lost" is easily heard as "Ross": the name used a moment ago is meant.
pub fn nearly(name: &str, before: &str) -> bool {
    let (a, b) = (norm(name).join(" "), norm(before).join(" "));
    a != b && a.chars().count() >= 6 && crate::target::distance(&a, &b) * 5 <= a.chars().count().max(b.chars().count())
}

/// "Open the song Lost on You", "play X on YouTube": the name to look for and play.
pub fn song(goal: &str) -> Option<Song> {
    if let Some(s) = searched_song(goal) {
        return Some(s);
    }
    const LEAD: &[&str] = &["please", "can", "could", "you", "i", "want", "to", "ok", "okay", "now", "just", "طيب", "ابغاك", "ممكن", "الحين", "تقدر", "ابغي", "ابي"];
    const VERB: &[&str] = &["open", "play", "start", "شغل", "تشغل", "افتح", "تفتح", "حط", "سمعني", "شغلي"];
    const SONG: &[&str] = &["song", "songs", "music", "track", "اغنيه", "الاغنيه", "انشوده", "الانشوده"];
    const SMALL: &[&str] = &["the", "a", "me", "up", "لي", "called", "named", "اسمها", "اسمه"];
    let all = words(goal);
    let mut t = &all[..];
    while t.first().is_some_and(|w| LEAD.contains(&w.norm.as_str())) {
        t = &t[1..];
    }
    let verb = t.first().filter(|w| VERB.contains(&w.norm.as_str()))?.norm.clone();
    t = &t[1..];
    let mut called = false;
    while t.first().is_some_and(|w| SMALL.contains(&w.norm.as_str()) || SONG.contains(&w.norm.as_str())) {
        called |= SONG.contains(&t[0].norm.as_str());
        t = &t[1..];
    }
    let (mut on_youtube, mut new_tab) = (false, false);
    while let Some((cut, tube, tab)) = crate::intent::place_at_end(t) {
        on_youtube |= tube;
        new_tab |= tab;
        t = &t[..t.len() - cut];
    }
    let first = t.first()?.norm.as_str();
    let vague = matches!(first, "on" | "in" | "from" | "and" | "again" | "that" | "this" | "it" | "number" | "for" | "at" | "first" | "second" | "next" | "last" | "في" | "من" | "علي" | "هذي" | "الاولي" | "الثانيه" | "اللي" | "مره");
    let other = t.iter().any(|w| {
        matches!(
            w.norm.as_str(),
            "video" | "videos" | "game" | "tab" | "page" | "spotify" | "folder" | "file" | "فيديو" | "الفيديو" | "مقطع" | "المقطع" | "لعبه" | "اللعبه" | "سبوتيفاي" | "ملف"
        )
    });
    let plays = on_youtube && matches!(verb.as_str(), "play" | "شغل" | "تشغل");
    let name = t.iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ");
    (!vague && !other && (called || plays) && t.len() <= 12).then_some(Song { name, new_tab })
}

/// Whether a title holds every word of the name.
pub fn title_has(title: &str, name: &str) -> bool {
    let (title, name) = (norm(title), norm(name));
    !name.is_empty() && name.iter().all(|w| title.contains(w))
}

/// "Press it", "اضغطه", "click on that button": the thing itself was said before.
pub fn refers(goal: &str) -> Option<It> {
    const FILL: &[&str] = &[
        "please", "now", "yes", "ok", "okay", "and", "just", "then", "so", "on", "the", "can", "you", "i", "said", "mean", "want", "to", "button", "طيب",
        "الحين", "ايه", "ايوه", "نعم", "لو", "سمحت", "الزر", "زر", "يلا", "خلاص", "ابغاك", "قلت", "لك",
    ];
    let left: Vec<String> = norm(goal).into_iter().filter(|w| !FILL.contains(&w.as_str())).collect();
    let left: Vec<&str> = left.iter().map(String::as_str).collect();
    let button = norm(goal).iter().any(|w| matches!(w.as_str(), "button" | "الزر"));
    Some(match left[..] {
        ["اضغطه" | "اضغطها" | "تضغطه" | "دوسه" | "اكبسه"] | ["اضغط" | "دوس", "عليه" | "عليها" | "هذا"] => It::Press,
        [v, "it" | "that" | "this" | "that one"] if PRESS.contains(&v) => It::Press,
        [v] if PRESS.contains(&v) && button => It::Press,
        ["open" | "play" | "choose" | "select", "it" | "that"] | ["افتحه" | "افتحها" | "اختاره" | "شغله" | "شغلها"] => It::Open,
        // "Put a mark on it" was heard as "But I mark on it"
        ["mark" | "highlight" | "circle" | "point", "it" | "that"]
        | ["point", "at" | "me", "it" | "that"]
        | ["point", "at", "that" | "this", "one"]
        | ["show", "me", "where", "it", "is"]
        | ["put" | "but" | "draw", "mark" | "circle", "it" | "that"]
        | ["put" | "but" | "draw", "a", "mark" | "circle" | "square", "it" | "that"]
        | ["حدده" | "حددها" | "اشر", ..]
        | ["حدد", "عليه" | "عليها"]
        | ["حدد" | "حط", "لي" | "علامه" | "دائره", "عليه" | "عليها"] => It::Mark,
        ["copy", "it" | "that"] | ["انسخه" | "انسخها"] => It::Copy,
        _ => return None,
    })
}

/// "Which one?", "يعني اي واحد؟", "حدد لي عليه": what was just talked about is to be shown on the screen. True when nothing
/// else is named, so that it only makes sense together with what was said before.
pub fn asks_which(goal: &str) -> bool {
    const ASK: &[&str] = &[
        "which", "where", "mark", "highlight", "circle", "point", "show", "اي", "ايهم", "ايهو", "ايهي", "اين", "وين", "وينه", "وينها", "وينهم", "فين", "حدد", "حدده", "حددها", "حددهم", "علم", "اشر", "وريني", "ورني", "توريني", "تحدد", "تحدده",
        "تحددها", "دلني", "تاشر",
    ];
    const SMALL: &[&str] = &[
        "one", "ones", "of", "them", "do", "did", "you", "mean", "meant", "is", "are", "was", "it", "its", "that", "this", "those", "these", "talking", "about", "exactly", "me", "to", "on", "at", "out", "for", "the", "a", "an", "screen", "please", "ok", "okay",
        "so", "and", "then", "can", "could", "with", "around", "put", "draw", "i", "what", "see", "saw", "well", "uh", "um", "يعني", "طيب", "واحد", "وحده", "واحده", "منهم", "فيهم", "تقصد", "تقصده", "تقصدها", "قصدك", "هو", "هي", "هم", "بالضبط", "لي",
        "لنا", "عليه", "عليها", "عليهم", "علي", "الشاشه", "في", "ب", "دائره", "بدائره", "مربع", "بمربع", "علامه", "سهم", "بسهم", "مكانه", "مكانها", "ممكن", "ابغاك", "ابيك", "تقدر", "هذا", "هذي", "ذا", "اللي", "الي", "قلت", "قلته", "تقول", "شفت", "شفته", "لقيت", "لقيته",
        "و", "ايش", "وش", "بس", "الحين",
    ];
    let t = norm(goal);
    let means = t.len() <= 5 && t.iter().any(|w| matches!(w.as_str(), "تقصد" | "تقصده" | "تقصدها" | "قصدك")) || t.join(" ") == "what do you mean";
    t.len() <= 14 && (means || t.iter().any(|w| ASK.contains(&w.as_str()))) && t.iter().all(|w| ASK.contains(&w.as_str()) || SMALL.contains(&w.as_str()))
}

/// What a question like "do you see the share button?" is about.
pub fn subject(question: &str) -> Option<String> {
    let t = words(question);
    let at = |list: &[&str]| t.iter().position(|w| list.contains(&w.norm.as_str()));
    let from = at(&["زر", "الزر"]).or_else(|| at(&["see", "find", "ترى", "تري", "تشوف", "شايف", "تلقي"]).map(|p| p + 1))?;
    // "The video that said Lost on You": its name comes after that
    let named = t.iter().position(|w| matches!(w.norm.as_str(), "said" | "says" | "called" | "named" | "titled" | "written" | "اسمه" | "اسمها" | "مكتوب"));
    if let Some(p) = named.filter(|p| *p > from) {
        let skip = t[p + 1..].iter().take_while(|w| matches!(w.norm.as_str(), "on" | "it" | "عليه" | "فيه")).count();
        let mut name = &t[p + 1 + skip..];
        if let Some(e) = (1..name.len()).find(|i| matches!(name[*i].norm.as_str(), "on" | "in" | "في" | "علي") && name.get(i + 1).is_some_and(|w| matches!(w.norm.as_str(), "the" | "my" | "الشاشه" | "اليسار" | "اليمين"))) {
            name = &name[..e];
        }
        return (!name.is_empty() && name.len() <= 8).then(|| name.iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" "));
    }
    let rest: Vec<&str> = t[from..]
        .iter()
        .take_while(|w| !matches!(w.norm.as_str(), "in" | "on" | "here" | "or" | "and" | "now" | "في" | "هنا" | "علي" | "الحين" | "او"))
        .filter(|w| !matches!(w.norm.as_str(), "the" | "a" | "an" | "any" | "my" | "زر" | "الزر"))
        .map(|w| w.orig.as_str())
        .collect();
    (!rest.is_empty() && rest.len() <= 5).then(|| rest.join(" "))
}

/// "The user is asking if I see the banana button": the question in it. It was taken for an order to click.
pub fn asked(thought: &str) -> Option<String> {
    let low = thought.to_lowercase();
    let lead = ["asking if ", "asked if ", "asks if ", "asking whether ", "asked whether ", "asks whether ", "wants to know ", "asking where ", "asked where ", "asking how ", "asked how ", "asking who ", "asked who "];
    let Some((at, l)) = lead.iter().filter_map(|l| low.find(l).map(|p| (p, *l))).min() else {
        // The question itself, word for word: "Do you see the banana button?"
        let first = low.split_inclusive(['?', '؟', '\n']).next()?.trim();
        let looks = ["do you see ", "can you see ", "is there ", "are there "].iter().any(|s| first.starts_with(s));
        let whole = low.contains("i want") || low.contains("open it") || low.contains("click it");
        return ((looks || crate::intent::is_question(first)) && first.ends_with(['?', '؟']) && !whole)
            .then(|| first.trim_end_matches(['?', '؟']).to_string());
    };
    let keep = ["where ", "how ", "who "].into_iter().find(|w| l.ends_with(w)).unwrap_or("");
    let rest = &low[at + l.len()..];
    let end = [". ", ", but", ", so", ", and i", ";", "\n"].iter().filter_map(|e| rest.find(e)).min().unwrap_or(rest.len());
    let rest = rest[..end].trim().trim_end_matches(['.', '?', '!']);
    let rest = rest.strip_prefix("if ").or_else(|| rest.strip_prefix("whether ")).unwrap_or(rest);
    let q = if let Some(r) = rest.strip_prefix("i can see ").or_else(|| rest.strip_prefix("i see ")) {
        format!("do you see {r}")
    } else if let Some(r) = rest.strip_prefix("there is ") {
        format!("is there {r}")
    } else {
        format!("{keep}{rest}")
    };
    (!rest.is_empty()).then_some(q)
}

pub enum Pressed {
    Done,
    /// It was on already; pressing again would take it back.
    Already,
    NotThere,
}

/// Presses a button of the page itself, even when it is scrolled out of sight: no mouse, so
/// nothing next to it can be hit. Blocking.
pub fn press(window: isize, b: &Button) -> Pressed {
    let find = || unsafe {
        let uia = crate::uia::connect()?;
        let cond = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_ButtonControlTypeId.0)).ok()?;
        let cache = uia.CreateCacheRequest().ok()?;
        cache.AddProperty(UIA_NamePropertyId).ok()?;
        let all = uia.ElementFromHandle(HWND(window as *mut _)).ok()?.FindAllBuildCache(TreeScope_Descendants, &cond, &cache).ok()?;
        let list: Vec<(String, IUIAutomationElement)> = (0..all.Length().ok()?)
            .filter_map(|i| all.GetElement(i).ok())
            .map(|e| (norm(&e.CachedName().unwrap_or_default().to_string()).join(" "), e))
            .collect();
        b.names.iter().find_map(|n| {
            let n = norm(n).join(" ");
            list.iter().find(|(name, _)| *name == n || name.starts_with(&format!("{n} "))).map(|(_, e)| e.clone())
        })
    };
    let Some(e) = find() else { return Pressed::NotThere };
    unsafe {
        if let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) {
            if p.CurrentToggleState().is_ok_and(|s| s == ToggleState_On) {
                return Pressed::Already;
            }
            if p.Toggle().is_ok() {
                return Pressed::Done;
            }
        }
        if e.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()).is_ok() {
            return Pressed::Done;
        }
        let old = e.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId);
        if old.and_then(|p| p.DoDefaultAction()).is_ok() {
            return Pressed::Done;
        }
    }
    Pressed::NotThere
}

/// What became of the wish for another quality.
pub enum QualitySet {
    Done(String),
    /// The qualities this video has.
    There(Vec<String>),
    NoPlayer,
}

/// Sets the quality of the YouTube video through its own menu, without the mouse. Blocking.
pub fn set_quality(window: isize, want: crate::context::Quality) -> QualitySet {
    use crate::context::Quality;
    let list = || unsafe {
        let uia = crate::uia::connect()?;
        let kind = |k: UIA_CONTROLTYPE_ID| uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(k.0));
        let menu = uia.CreateOrCondition(&kind(UIA_MenuItemControlTypeId).ok()?, &kind(UIA_RadioButtonControlTypeId).ok()?).ok()?;
        let cond = uia.CreateOrCondition(&menu, &kind(UIA_ButtonControlTypeId).ok()?).ok()?;
        let cache = uia.CreateCacheRequest().ok()?;
        cache.AddProperty(UIA_NamePropertyId).ok()?;
        cache.AddProperty(UIA_ClassNamePropertyId).ok()?;
        let all = uia.ElementFromHandle(HWND(window as *mut _)).ok()?.FindAllBuildCache(TreeScope_Descendants, &cond, &cache).ok()?;
        Some(
            (0..all.Length().ok()?)
                .filter_map(|i| all.GetElement(i).ok())
                .map(|e| {
                    let name: String = e.CachedName().unwrap_or_default().to_string().chars().filter(|c| !matches!(*c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}')).collect();
                    (name.trim().to_string(), e.CachedClassName().unwrap_or_default().to_string(), e)
                })
                .collect::<Vec<_>>(),
        )
    };
    let push = |e: &IUIAutomationElement| unsafe {
        // The gear is no button to Windows but something that unfolds
        if e.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId).and_then(|p| p.Expand()).is_ok() {
            return true;
        }
        let old = || e.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId).and_then(|p| p.DoDefaultAction());
        e.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()).or_else(|_| old()).is_ok()
    };
    // "1080p Premium HD" costs money and is never meant
    let height = |n: &str| n.split_once('p').and_then(|(h, _)| h.parse::<u32>().ok()).filter(|h| (100..=4320).contains(h) && !n.contains("Premium"));
    let (mut opened, mut chose) = (false, false);
    for i in 0..25 {
        let Some(all) = list() else { return QualitySet::NoPlayer };
        let sizes: Vec<(u32, &(String, String, IUIAutomationElement))> = all.iter().filter_map(|x| Some((height(&x.0)?, x))).collect();
        if !sizes.is_empty() {
            let one = match want {
                Quality::Height(h) => sizes.iter().find(|s| s.0 == h),
                Quality::Best => sizes.iter().max_by_key(|s| s.0),
                Quality::Worst => sizes.iter().min_by_key(|s| s.0),
                Quality::Ask => None,
            };
            if let Some((_, (name, _, e))) = one {
                if push(e) {
                    return QualitySet::Done(name.split_whitespace().next().unwrap_or(name).to_string());
                }
            }
            return QualitySet::There(sizes.iter().map(|s| format!("{}p", s.0)).collect());
        }
        let entry = all.iter().find(|(n, c, _)| c.contains("ytp-menuitem") && (n.starts_with("Quality") || n.starts_with("الجودة")));
        if let Some((_, _, e)) = entry.filter(|_| !chose) {
            chose = push(e);
        } else if !opened && entry.is_none() {
            match all.iter().find(|(_, c, _)| c.contains("ytp-settings-button")) {
                Some((_, _, e)) => opened = push(e),
                // The browser needs a moment until it tells what is on the page
                None if i < 15 => {}
                None => return QualitySet::NoPlayer,
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    QualitySet::NoPlayer
}

/// The address of the page in a browser window. Blocking.
pub fn link(window: isize) -> Option<String> {
    let url = unsafe {
        let uia = crate::uia::connect()?;
        let cond = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DocumentControlTypeId.0)).ok()?;
        let doc = uia.ElementFromHandle(HWND(window as *mut _)).ok()?.FindFirst(TreeScope_Descendants, &cond).ok()?;
        doc.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).ok()?.CurrentValue().ok()?.to_string()
    };
    url.starts_with("http").then(|| tidy(&url))
}

/// The link of a video without where it was found and how far it has played.
fn tidy(url: &str) -> String {
    let id = url.split_once("youtube.com/watch?").and_then(|(_, q)| q.split('&').find_map(|p| p.strip_prefix("v=")));
    id.map_or(url.to_string(), |id| format!("https://www.youtube.com/watch?v={id}"))
}

pub fn set_clipboard(text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    fill_clipboard(CF_UNICODETEXT, &text.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>())
}

/// The file itself, the way the file explorer puts it there.
pub fn set_clipboard_file(path: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    const CF_HDROP: u32 = 15;
    // DROPFILES: the names begin after 20 bytes, no point, and they are in UTF-16
    let mut data: Vec<u16> = vec![20, 0, 0, 0, 0, 0, 0, 0, 1, 0];
    data.extend(path.as_os_str().encode_wide());
    data.extend([0, 0]);
    fill_clipboard(CF_HDROP, &data)
}

/// Another number each time anything is copied.
pub fn clipboard_number() -> u32 {
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

fn fill_clipboard(format: u32, wide: &[u16]) -> bool {
    unsafe {
        // Another program may be using it for a moment
        if !(0..10).any(|i| {
            std::thread::sleep(std::time::Duration::from_millis(if i == 0 { 0 } else { 30 }));
            OpenClipboard(None).is_ok()
        }) {
            return false;
        }
        let put = || {
            EmptyClipboard().ok()?;
            let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).ok()?;
            let p = GlobalLock(mem) as *mut u16;
            if p.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
            let _ = GlobalUnlock(mem);
            SetClipboardData(format, HANDLE(mem.0)).ok()
        };
        let ok = put().is_some();
        let _ = CloseClipboard();
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asked_which_one_it_is() {
        for s in ["which one?", "Which one do you mean?", "what do you mean", "show me which one it is", "point it out for me", "mark it on the screen", "put a circle around it", "where is it", "يعني اي واحد؟", "اي واحد تقصد", "ايش تقصد؟", "حدد لي عليه", "حدده لي", "وريني وين هو", "طيب ممكن تحدد لي عليه بدائرة"] {
            assert!(asks_which(s), "{s}");
        }
        for s in ["which video is the best", "where is the share button", "show me the desktop", "circle the red car", "what is this", "اي فيديو احسن", "وين زر المشاركة", "حدد كل النص", "yes that one"] {
            assert!(!asks_which(s), "{s}");
        }
    }

    /// Changes the clipboard of the PC, so it only runs when asked for.
    #[test]
    #[ignore]
    fn a_file_on_the_clipboard() {
        assert!(set_clipboard_file(std::path::Path::new(&std::env::var("SKYRUST_CLIP_TEST").unwrap())));
    }

    #[test]
    fn buttons_are_known_by_what_people_call_them() {
        for (g, n) in [
            ("press the dislike button", "Dislike"), ("the dislike button.", "Dislike"), ("click Dislike button", "Dislike"), ("dislike the video", "Dislike"),
            ("اضغط زر الديسلايك", "Dislike"), ("اضغط على زر عدم الإعجاب", "Dislike"), ("حط ديس لايك", "Dislike"), ("like this video", "Like"),
            ("اضغط لايك", "Like"), ("share the video.", "Share"), ("اضغط زر المشاركة", "Share"), ("click الزر المشاركة", "Share"),
            ("subscribe to the channel", "Subscribe"), ("click the share button", "Share"),
        ] {
            assert_eq!(button(g).map(|b| b.en), Some(n), "{g}");
        }
        for g in ["do you like this song?", "I like it", "do you see the share button", "click the student button", "open the video", "press enter"] {
            assert!(button(g).is_none(), "{g}");
        }
    }

    #[test]
    fn it_is_what_was_named_before() {
        for g in ["Press it.", "click on it", "yes, press it please", "اضغطه", "اضغط عليه", "طيب اضغطه الحين", "press that button", "click the button"] {
            assert_eq!(refers(g), Some(It::Press), "{g}");
        }
        assert_eq!(refers("open it"), Some(It::Open));
        assert_eq!(refers("انسخه"), Some(It::Copy));
        for g in ["press enter", "press w", "press the red button", "it", "close it", "click staff", "yes"] {
            assert_eq!(refers(g), None, "{g}");
        }
        assert_eq!(subject("Do you see the dislike button?").as_deref(), Some("dislike button"));
        assert_eq!(subject("هل ترى زر المشاركة؟").as_deref(), Some("المشاركة"));
        assert_eq!(subject("هل تشوف زر الديسلايك في الشاشة").as_deref(), Some("الديسلايك"));
        assert_eq!(subject("what time is it"), None);
    }

    #[test]
    fn songs_by_name() {
        for (g, n) in [
            ("Open the song Lost on You", "Lost on You"), ("Open the song Lost on You on YouTube.", "Lost on You"), ("play Lost on You on youtube", "Lost on You"),
            ("can you play the song called Hello", "Hello"), ("شغل أغنية يا طيب القلب", "يا طيب القلب"), ("افتح أغنية Lost on You في اليوتيوب", "Lost on You"),
            ("play the song Lost on You on the left", "Lost on You"),
        ] {
            assert_eq!(song(g).map(|s| s.name).as_deref(), Some(n), "{g}");
        }
        for (g, n, tab) in [
            ("Okay, I want you to search for Ross On You on a new tab on YouTube and start the song.", "Ross On You", true),
            ("search youtube for lost on you and play it", "lost on you", false),
            ("search for lost on you and play the song", "lost on you", false),
            ("ابحث عن Lost on You في اليوتيوب وشغلها", "Lost on You", false),
            ("ابحث عن Lost on You في تبويب جديد في اليوتيوب وشغل الاغنيه", "Lost on You", true),
        ] {
            assert_eq!(song(g), Some(Song { name: n.into(), new_tab: tab }), "{g}");
        }
        for g in ["search youtube for cats and open the second video", "search google for cats and open the first link", "search youtube for cats"] {
            assert_eq!(song(g), None, "{g}");
        }
        let s = crate::intent::parse_search("search for cats on youtube in a new tab").unwrap();
        assert!(s.query == "cats" && s.new_tab);
        assert!(nearly("Ross On You", "lost on you") && !nearly("Hello", "lost on you") && !nearly("Lost on You", "lost on you"));
        for g in ["open the song", "play the video", "play some music", "play the game on youtube", "open youtube", "play the song again", "start the video", "open the first song", "play music from spotify", "play it on youtube"] {
            assert_eq!(song(g).filter(|s| s.name != "some music"), None, "{g}");
        }
        for g in ["But I mark on it.", "put a mark on it", "mark it", "حدد لي عليه", "حدده"] {
            assert_eq!(refers(g), Some(It::Mark), "{g}");
        }
        assert_eq!(refers("play it"), Some(It::Open));
        assert_eq!(subject("Do you see the video that said lost on you?").as_deref(), Some("lost on you"));
        assert_eq!(subject("do you see the song called Lost on You on the left side").as_deref(), Some("Lost on You"));
        assert!(title_has("LP - Lost On You (Official Video) 4 minutes", "lost on you") && !title_has("Goodbye To A Lover Again", "lost on you"));
    }

    #[test]
    fn a_reported_question_stays_a_question() {
        assert_eq!(asked("The user is asking if I see the banana button on the screen").as_deref(), Some("do you see the banana button on the screen"));
        assert_eq!(asked("The user asked whether there is a file here, but none exists").as_deref(), Some("is there a file here"));
        assert_eq!(asked("The user wants to know what time it is.").as_deref(), Some("what time it is"));
        assert_eq!(asked("The user asked where the save button is. I look.").as_deref(), Some("where the save button is"));
        assert_eq!(asked("The user wants to scroll down"), None);
        assert_eq!(asked("Do you see the banana button?").as_deref(), Some("do you see the banana button"));
        assert_eq!(asked("Do you see the last video? I want you to open it."), None);
        assert_eq!(asked("Can you open YouTube?"), None);
    }

    #[test]
    fn links_are_copied() {
        for g in ["copy the video link", "Copy the link.", "copy the link of this video", "انسخ الرابط", "انسخ رابط الفيديو", "copy it's link"] {
            assert!(copies_link(g), "{g}");
        }
        for g in ["copy this text", "copy the first link in the page and open it", "انسخ النص", "open the link"] {
            assert!(!copies_link(g), "{g}");
        }
        assert_eq!(tidy("https://www.youtube.com/watch?pp=x&v=abc-1&t=20s"), "https://www.youtube.com/watch?v=abc-1");
        assert_eq!(tidy("https://a.com/x?y=1"), "https://a.com/x?y=1");
    }
}
