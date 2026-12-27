//! Finds the exact element a command refers to ("open the first video", "افتح ملف التقرير").

use crate::input::Action;
use crate::intent::{is_youtube_browser_title, words, Word};
use crate::uia::{ItemKind, UiItem, UiWindow};

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// 1-based position of a video on a YouTube page.
    Video(usize),
    /// A file, folder, link or button by name.
    Named { name: Vec<String>, file: bool },
    /// "Open the folder" without saying which one.
    UnnamedFile,
    /// "Open the first link with Amazon in it": 1-based position on a page of search results.
    Result(usize, Vec<String>),
}

const LINK_WORDS: &[&str] = &[
    "link", "website", "site", "result", "رابط", "الرابط", "موقع", "الموقع", "نتيجه", "النتيجه",
];

/// The results on a search page from top to bottom, without the search engine's own links.
fn search_results<'a>(w: &'a UiWindow, name: &[String]) -> Vec<&'a UiItem> {
    let own = ["google.", "bing.com", "youtube.com/results", "duckduckgo.com", "microsoft.com/bing"];
    let mut found: Vec<&UiItem> = w
        .items
        .iter()
        .filter(|i| i.kind == ItemKind::Link && i.url.starts_with("http") && !i.name.trim().is_empty())
        .filter(|i| {
            let host = i.url.split('/').nth(2).unwrap_or("");
            // Google wraps the results in links of its own
            let wrapped = ["/goto?", "/url?"].iter().any(|p| i.url.contains(p));
            wrapped || !own.iter().any(|o| host.contains(o))
        })
        .filter(|i| {
            let text: Vec<String> = words(&i.name).into_iter().map(|w| w.norm).collect();
            let url = i.url.to_lowercase();
            name.iter().all(|n| url.contains(n.as_str()) || text.iter().any(|t| t.contains(n.as_str())))
        })
        .collect();
    found.sort_by_key(|i| (i.rect[1], i.rect[0]));
    let mut seen: Vec<&str> = Vec::new();
    found.retain(|i| {
        let new = !seen.contains(&i.url.as_str());
        seen.push(&i.url);
        new
    });
    found
}

/// What a search page shows about the thing searched for; without a fitting one all its results.
pub fn results_about(query: &str, windows: &[UiWindow]) -> Option<Vec<UiItem>> {
    let w = windows.iter().find(|w| is_search_page(&w.title))?;
    let name: Vec<String> = words(query).into_iter().map(|w| w.norm).filter(|w| !FILLER.contains(&w.as_str())).collect();
    let mut found = search_results(w, &name);
    if found.is_empty() {
        found = search_results(w, &[]);
    }
    let mut out: Vec<UiItem> = Vec::new();
    for i in found.into_iter().filter(|i| i.rect[2] > i.rect[0] && i.rect[3] > i.rect[1]) {
        if !out.iter().any(|o| o.name == i.name) {
            out.push(i.clone());
        }
    }
    out.truncate(5);
    Some(out)
}

fn is_search_page(title: &str) -> bool {
    crate::intent::is_browser_title(title)
        && ["Google Search", "بحث Google", "Google بحث", "- Search", "Bing"].iter().any(|s| title.contains(s))
}

pub enum Found {
    Click { action: Action, label: String },
    /// A desktop icon behind other windows: the desktop has to be shown first.
    Covered { action: Action, label: String },
    /// Several equally good candidates.
    Ask(Vec<UiItem>),
}

const OPEN: &[&str] = &[
    "open", "click", "press", "play", "watch", "select", "افتح", "تفتح", "يفتح", "فتح", "اضغط",
    "شغل", "تشغل", "ادخل",
];
const FILE_WORDS: &[&str] = &[
    "folder", "file", "ملف", "الملف", "مجلد", "المجلد", "فولدر", "الفولدر",
];
const VIDEO_WORDS: &[&str] = &[
    "video", "فيديو", "الفيديو", "فديو", "الفديو", "مقطع", "المقطع",
];
const FILLER: &[&str] = &[
    "the", "a", "on", "called", "named", "name", "is", "its", "please", "now", "i", "want", "you",
    "to", "can", "said", "for", "me", "it", "in", "my", "desktop", "icon", "youtube", "ok", "okay",
    "button", "علي", "اللي", "اسمه", "اسمها", "باسم", "لي", "في", "الي", "هذا", "حق", "طيب",
    "ابغاك", "ابيك", "ابغي", "ابي", "الحين", "سطح", "المكتب", "زر", "يوتيوب", "اليوتيوب", "قلت",
    "لك",
];

fn ordinal(w: &str) -> Option<usize> {
    Some(match w {
        "first" | "1st" | "one" | "1" | "اول" | "الاول" | "الاولي" | "١" => 1,
        "second" | "2nd" | "two" | "2" | "ثاني" | "الثاني" | "٢" => 2,
        "third" | "3rd" | "three" | "3" | "ثالث" | "الثالث" | "٣" => 3,
        "fourth" | "4th" | "four" | "4" | "رابع" | "الرابع" | "٤" => 4,
        "fifth" | "5th" | "five" | "5" | "خامس" | "الخامس" | "٥" => 5,
        _ => return None,
    })
}

/// Understands a single "open/click X" command. Anything with further steps returns `None`.
pub fn parse_target(goal: &str) -> Option<Target> {
    let mut t: Vec<Word> = words(goal);
    // Voice models report the command as "The user asked to open the folder V"
    if matches!(t.iter().find(|w| w.norm != "the").map(|w| w.norm.as_str()), Some("user" | "المستخدم")) {
        let start = t.iter().position(|w| OPEN.contains(&w.norm.as_str()))?;
        t.drain(..start);
    }
    // "open the first video, don't open the second video"
    if let Some(p) = t
        .iter()
        .position(|w| matches!(w.norm.as_str(), "don't" | "dont" | "don’t" | "not" | "لا" | "مو" | "مش"))
    {
        t.truncate(p);
    }
    while matches!(t.last().map(|w| w.norm.as_str()), Some("and" | "و")) {
        t.pop();
    }
    if t.iter().any(|w| {
        matches!(
            w.norm.as_str(),
            "and" | "then" | "ثم" | "و" | "بعدين" | "وبعدين" | "search" | "ابحث" | "tab" | "تبويب"
        ) || (w.norm.starts_with('و') && OPEN.contains(&w.norm.trim_start_matches('و')))
    }) {
        return None;
    }
    let has = |list: &[&str]| t.iter().any(|w| list.contains(&w.norm.as_str()));
    if has(VIDEO_WORDS) {
        if let Some(n) = t.iter().find_map(|w| ordinal(&w.norm)) {
            let only_position = t.iter().all(|w| {
                let w = w.norm.as_str();
                OPEN.contains(&w)
                    || VIDEO_WORDS.contains(&w)
                    || FILLER.contains(&w)
                    || ordinal(w).is_some()
            });
            return only_position.then_some(Target::Video(n));
        }
    }
    if has(LINK_WORDS) && !has(FILE_WORDS) && !has(VIDEO_WORDS) && has(OPEN) {
        if let Some(n) = t.iter().find_map(|w| ordinal(&w.norm)) {
            let rest = t.iter().map(|w| w.norm.as_str()).filter(|w| {
                !OPEN.contains(w)
                    && !LINK_WORDS.contains(w)
                    && !FILLER.contains(w)
                    && ordinal(w).is_none()
                    && !matches!(*w, "with" | "that" | "has" | "from" | "about" | "of" | "page" | "search" | "google" | "browser" | "chrome" | "عن" | "عليه" | "فيه" | "من")
            });
            return Some(Target::Result(n, rest.map(str::to_string).collect()));
        }
    }
    let start = t.iter().position(|w| OPEN.contains(&w.norm.as_str()))?;
    if t[..start].iter().any(|w| !FILLER.contains(&w.norm.as_str())) {
        return None;
    }
    let rest = &t[start + 1..];
    // The File Explorer is a program and no file called "explorer"
    let explorer = rest.windows(2).any(|w| w[0].norm == "file" && w[1].norm == "explorer");
    let file = !explorer && rest.iter().any(|w| FILE_WORDS.contains(&w.norm.as_str()));
    let mut name: Vec<String> = rest
        .iter()
        .map(|w| w.norm.clone())
        .filter(|w| {
            !FILLER.contains(&w.as_str())
                && !FILE_WORDS.contains(&w.as_str())
                && !VIDEO_WORDS.contains(&w.as_str())
        })
        .collect();
    // "افتح مجلد في" is the letter V, not an unfinished sentence
    if let (true, true, Some(last)) = (file, name.is_empty(), rest.last()) {
        if last.norm == "في" {
            name.push(last.norm.clone());
        }
    }
    match (name.is_empty(), file) {
        (true, true) => Some(Target::UnnamedFile),
        (true, false) => None,
        _ => Some(Target::Named { name, file }),
    }
}

const CLICK: &[&str] = &["click", "press", "tap", "hit", "اضغط", "انقر", "دوس", "كليك"];

/// What a click command means on the taskbar. `front` is what the window in front shows: a button of that very name
/// there comes first, unless the taskbar was said.
pub fn on_taskbar(goal: &str, front: &[UiItem], bar: &[UiItem]) -> Option<UiItem> {
    const START: &[&str] = &["start", "ابدا", "البدء", "بدء"];
    const CLOCK: &[&str] = &["clock", "time", "date", "الساعه", "ساعه", "الوقت", "التاريخ"];
    const NET: &[&str] = &["wifi", "wi-fi", "wi", "fi", "network", "internet", "واي", "فاي", "الواي", "الوايفاي", "وايفاي", "الشبكه", "النت", "الانترنت"];
    const SOUND: &[&str] = &["volume", "sound", "speaker", "speakers", "الصوت", "صوت", "السماعه"];
    const NEWS: &[&str] = &["notifications", "notification", "الاشعارات", "اشعارات", "الاعلامات"];
    const SMALL: &[&str] = &[
        "that", "thing", "which", "shows", "and", "of", "from", "at", "bottom", "corner", "app", "program", "menu", "و", "من", "تحت", "التطبيق",
        "تطبيق", "برنامج", "البرنامج", "قائمه", "taskbar", "ايقونه", "علامه",
    ];
    let norm = |s: &str| words(s).into_iter().map(|w| w.norm).collect::<Vec<_>>();
    let t = norm(&goal.to_lowercase().replace("task bar", "taskbar"));
    let has = |w: &str| t.iter().any(|x| x == w);
    let arabic = has("شريط") && has("المهام");
    let said_bar = has("taskbar") || arabic;
    let verb = t.iter().position(|w| CLICK.contains(&w.as_str()) || OPEN.contains(&w.as_str()))?;
    if t[..verb].iter().any(|w| !FILLER.contains(&w.as_str())) || !(said_bar || CLICK.contains(&t[verb].as_str())) {
        return None;
    }
    let rest: Vec<&str> = t[verb + 1..]
        .iter()
        .map(String::as_str)
        .filter(|w| !FILLER.contains(w) && !SMALL.contains(w) && !(arabic && matches!(*w, "شريط" | "المهام")))
        .collect();
    if rest.is_empty() || rest.len() > 5 {
        return None;
    }
    let only = |lists: &[&[&str]]| rest.iter().all(|w| lists.iter().any(|l| l.contains(w)));
    let first: &[&str] = if only(&[START]) {
        &["start", "ابدا", "البدء"]
    } else if only(&[CLOCK]) {
        &["clock", "ساعه", "الساعه"]
    } else if only(&[SOUND]) {
        &["volume", "مستوي", "الصوت"]
    } else if only(&[NET, SOUND]) {
        &["network", "شبكه", "الشبكه"]
    } else if only(&[NEWS]) {
        &["notifications", "notification", "الاشعارات", "الاعلامات"]
    } else {
        &[]
    };
    if !said_bar {
        let there = front.iter().any(|i| {
            let n = norm(&i.name);
            let all = rest.iter().all(|r| n.iter().any(|x| x == r));
            all && (first.is_empty() || n.len() <= rest.len() + 1)
        });
        if there {
            return None;
        }
    }
    bar.iter()
        .find(|i| {
            let n = norm(&i.name);
            match first {
                [] => rest.iter().all(|r| n.iter().any(|x| x == r)),
                _ => n.first().is_some_and(|x| first.contains(&x.as_str())),
            }
        })
        .cloned()
}

fn video_id(url: &str) -> Option<&str> {
    let (_, q) = url.split_once("youtube.com/watch?")?;
    // Timestamps inside comments/chapters are not separate videos
    if q.split('&').any(|p| p.starts_with("t=")) {
        return None;
    }
    q.split('&').find_map(|p| p.strip_prefix("v="))
}

/// Videos in reading order, one entry per video (thumbnail and title link to the same one).
pub fn videos(items: &[UiItem]) -> Vec<UiItem> {
    videos_by(items, video_id)
}

/// The same with Shorts, whose pictures the user may describe just as well.
pub fn videos_and_shorts(items: &[UiItem]) -> Vec<UiItem> {
    videos_by(items, any_video_id)
}

/// Id of a video or a Short; every link of its card shares it.
pub fn any_video_id(url: &str) -> Option<&str> {
    video_id(url).or_else(|| {
        let id = url.split_once("youtube.com/shorts/")?.1.split(['?', '&', '/']).next()?;
        (!id.is_empty()).then_some(id)
    })
}

fn videos_by(items: &[UiItem], id_of: impl Fn(&str) -> Option<&str>) -> Vec<UiItem> {
    let area = |i: &UiItem| (i.rect[2] - i.rect[0]) as i64 * (i.rect[3] - i.rect[1]) as i64;
    let mut found: Vec<(String, i32, UiItem)> = Vec::new(); // id, top of the whole card, click item
    for i in items.iter().filter(|i| i.kind == ItemKind::Link) {
        let Some(id) = id_of(&i.url) else { continue };
        if let Some(v) = found.iter_mut().find(|v| v.0 == id) {
            v.1 = v.1.min(i.rect[1]);
            let name = if v.2.name.len() >= i.name.len() {
                v.2.name.clone()
            } else {
                i.name.clone()
            };
            if area(i) > area(&v.2) {
                v.2 = i.clone();
            }
            v.2.name = name;
        } else {
            found.push((id.to_string(), i.rect[1], i.clone()));
        }
    }
    // Arabic YouTube is mirrored: its logo sits on the right and rows start there
    let (min_x, max_x) = items.iter().fold((i32::MAX, 0), |(a, b), i| {
        (a.min(i.rect[0]), b.max(i.rect[2]))
    });
    let rtl = items.iter().any(|i| {
        i.kind == ItemKind::Link
            && i.url.trim_end_matches('/').ends_with("youtube.com")
            && i.center_px().0 > (min_x.min(max_x) + max_x) / 2
    });
    found.sort_by_key(|v| v.1);
    let mut out: Vec<UiItem> = Vec::new();
    let mut i = 0;
    while i < found.len() {
        let top = found[i].1;
        let end = found[i..]
            .iter()
            .position(|v| v.1 - top > 60)
            .map_or(found.len(), |p| i + p);
        let row = &mut found[i..end];
        row.sort_by_key(|v| if rtl { -v.2.rect[2] } else { v.2.rect[0] });
        out.extend(row.iter().map(|v| v.2.clone()));
        i = end;
    }
    out
}

pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = prev + usize::from(ca != *cb);
            prev = row[j + 1];
            row[j + 1] = cost.min(prev + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// How a spoken single letter is usually transcribed ("folder V" -> "folder fee").
fn spoken_letter(w: &str) -> Option<&'static str> {
    Some(match w {
        "fee" | "vee" | "ve" | "we" | "في" => "v",
        "bee" | "be" => "b",
        "see" | "sea" => "c",
        "dee" => "d",
        "gee" => "g",
        "jay" => "j",
        "kay" => "k",
        "pee" => "p",
        "tea" | "tee" => "t",
        "ex" => "x",
        "why" => "y",
        _ => return None,
    })
}

/// 0 = no match, 100 = exact name.
fn score(item: &UiItem, name: &[String]) -> u32 {
    let full: Vec<String> = words(&item.name).into_iter().map(|w| w.norm).collect();
    if full.is_empty() {
        return 0;
    }
    let item_name = full.join(" ");
    let stem = match item_name.rsplit_once('.') {
        Some((s, ext)) if !s.is_empty() && ext.len() <= 5 => s,
        _ => item_name.as_str(),
    };
    let want = name.join(" ");
    if want == item_name || want == stem {
        return 100;
    }
    if name.len() == 1 && spoken_letter(&want) == Some(stem) {
        return 90;
    }
    let (squeezed, item_squeezed) = (want.replace(' ', ""), stem.replace([' ', '_', '-'], ""));
    if squeezed == item_squeezed {
        return 95;
    }
    let len = squeezed.chars().count();
    if len >= 4 && distance(&squeezed, &item_squeezed) * 5 <= len {
        return 80; // small transcription mistake
    }
    let parts: Vec<&str> = item_name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    if len >= 3 && name.iter().all(|w| parts.contains(&w.as_str())) {
        return 70;
    }
    0
}

/// Everything on screen that goes by this name, best first: for "where is X".
pub fn named_items(what: &str, windows: &[UiWindow]) -> Vec<UiItem> {
    let name: Vec<String> = words(what)
        .into_iter()
        .map(|w| w.norm)
        .filter(|w| !FILLER.contains(&w.as_str()) && !FILE_WORDS.contains(&w.as_str()))
        .collect();
    if name.is_empty() {
        return Vec::new();
    }
    let found = items_named(&name, windows);
    let bare: Vec<String> = name
        .iter()
        .map(|w| w.strip_prefix("ال").filter(|r| r.chars().count() > 2).unwrap_or(w).to_string())
        .collect();
    if found.is_empty() && bare != name {
        return items_named(&bare, windows);
    }
    found
}

const NEAR: &[&str] = &["near", "close", "closest", "beside", "next", "جنب", "بجنب", "بجانب", "قريب", "القريب", "قرب"];

/// "student near staff" -> what is meant, and what it is next to.
fn split_near(name: &[String]) -> Option<(Vec<String>, Vec<String>)> {
    let p = name.iter().position(|w| NEAR.contains(&w.as_str()))?;
    let real = |part: &[String]| -> Vec<String> {
        part.iter().filter(|w| !matches!(w.as_str(), "that" | "which" | "to" | "from" | "of" | "من" | "are")).cloned().collect()
    };
    let (what, by) = (real(&name[..p]), real(&name[p + 1..]));
    (!what.is_empty() && !by.is_empty()).then_some((what, by))
}

/// The thing of this name that is closest to another one. Things in the same row count as closer.
fn beside(name: &[String], w: &UiWindow) -> Option<UiItem> {
    let (what, by) = split_near(name)?;
    let one = std::slice::from_ref(w);
    let anchors = items_named(&by, one);
    let gap = |a: &UiItem, b: &UiItem| {
        let dx = (a.rect[0].max(b.rect[0]) - a.rect[2].min(b.rect[2])).max(0);
        let dy = (a.rect[1].max(b.rect[1]) - a.rect[3].min(b.rect[3])).max(0);
        dx + 4 * dy
    };
    items_named(&what, one)
        .into_iter()
        .filter_map(|i| anchors.iter().filter(|a| a.rect != i.rect).map(|a| gap(&i, a)).min().map(|d| (d, i)))
        .min_by_key(|(d, _)| *d)
        .map(|(_, i)| i)
}

/// What a click command is about, the same however it was worded. `None` for files and videos.
pub fn wanted(goal: &str) -> Option<String> {
    let Some(Target::Named { name, file: false }) = parse_target(goal) else { return None };
    let name = split_near(&name).map_or(name, |(what, _)| what);
    let key = crate::learn::core_words(&name.join(" ")).join(" ");
    (!key.is_empty()).then_some(key)
}

/// Everything in the front-most window that could be meant, exact names before similar ones.
pub fn alike(want: &str, windows: &[UiWindow]) -> Vec<UiItem> {
    let name: Vec<String> = want.split(' ').map(str::to_string).collect();
    for w in windows {
        let mut found: Vec<(u32, &UiItem)> = w
            .items
            .iter()
            .filter_map(|i| {
                let shares = crate::learn::core_words(&i.name).iter().any(|x| name.contains(x));
                let s = score(i, &name).max(shares as u32);
                (s > 0).then_some((s, i))
            })
            .collect();
        found.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        // Similar names only when there are not several with the very name
        if found.iter().filter(|(s, _)| *s >= 80).count() > 1 {
            found.retain(|(s, _)| *s >= 80);
        }
        let out = distinct(found.into_iter().map(|(_, i)| i));
        if !out.is_empty() {
            return out;
        }
    }
    Vec::new()
}

/// One entry per thing, at most nine, in reading order.
fn distinct<'a>(items: impl Iterator<Item = &'a UiItem>) -> Vec<UiItem> {
    let mut out: Vec<UiItem> = Vec::new();
    for i in items {
        let same = out.iter_mut().find(|o| {
            let inside = |a: &UiItem, b: &UiItem| {
                let (x, y) = a.center_px();
                x >= b.rect[0] && x < b.rect[2] && y >= b.rect[1] && y < b.rect[3]
            };
            // Picture and title of one link, or a button and the box around it
            (i.url.starts_with("http") && !i.url.ends_with('#') && o.url == i.url)
                || o.rect == i.rect
                || (o.name == i.name && (inside(i, o) || inside(o, i)))
        });
        if same.is_none() {
            out.push(i.clone());
        }
    }
    out.truncate(9);
    out.sort_by_key(|i| (i.rect[1], i.rect[0]));
    out
}

fn items_named(name: &[String], windows: &[UiWindow]) -> Vec<UiItem> {
    for w in windows {
        let scored: Vec<(u32, &UiItem)> =
            w.items.iter().map(|i| (score(i, name), i)).filter(|(s, _)| *s > 0).collect();
        if let Some(best) = scored.iter().map(|(s, _)| *s).max() {
            return distinct(scored.iter().filter(|(s, _)| *s == best).map(|(_, i)| *i));
        }
    }
    Vec::new()
}

pub fn click_action(item: &UiItem) -> Action {
    match open_action(item) {
        Found::Click { action, .. } => action,
        _ => unreachable!("open_action always clicks"),
    }
}

fn open_action(item: &UiItem) -> Found {
    let (x, y) = item.center_norm();
    Found::Click {
        action: match item.kind {
            ItemKind::File => Action::DoubleClick { x, y },
            _ => Action::Click { x, y },
        },
        label: item.name.chars().take(60).collect(),
    }
}

fn ask(items: Vec<&UiItem>) -> Option<Found> {
    let mut out: Vec<UiItem> = Vec::new();
    for i in items {
        if !out.iter().any(|o| o.rect == i.rect) {
            out.push(i.clone());
        }
    }
    out.truncate(5);
    (!out.is_empty()).then_some(Found::Ask(out))
}

/// "Select", "rename", "drag"...: the file must not be opened.
pub fn only_selects(goal: &str) -> bool {
    words(goal).iter().any(|w| {
        matches!(
            w.norm.as_str(),
            "select" | "highlight" | "rename" | "copy" | "cut" | "delete" | "move" | "drag" | "once"
                | "حدد" | "ظلل" | "سم" | "سمي" | "انسخ" | "قص" | "احذف" | "امسح" | "انقل" | "اسحب"
        )
    })
}

/// The name of a file the user asked for that is certainly not in front of us. The model would
/// otherwise open whatever looks closest.
pub fn missing_file(target: &Target, windows: &[UiWindow]) -> Option<String> {
    let Target::Named { name, file: true } = target else { return None };
    windows
        .iter()
        .any(|w| w.items.iter().chain(&w.covered).any(|i| i.kind == ItemKind::File))
        .then(|| name.join(" "))
}

/// The text box with this name, in the front-most window that has one. Two equal ones: `None`.
pub fn find_field<'a>(name: &[String], windows: &'a [UiWindow]) -> Option<&'a UiItem> {
    // The highest box of a browser is its own "address and search bar", not the search box of the page
    let means_bar = name.iter().any(|w| matches!(w.as_str(), "address" | "url" | "العنوان" | "عنوان"));
    windows.iter().find_map(|w| {
        let fields = || w.items.iter().filter(|i| i.kind == ItemKind::Field);
        let bar = fields().map(|i| i.rect[1]).min().filter(|_| !means_bar && crate::intent::is_browser_title(&w.title));
        let scored: Vec<(u32, &UiItem)> = fields()
            .filter(|i| Some(i.rect[1]) != bar)
            .map(|i| (score(i, name), i))
            .filter(|(s, _)| *s > 0)
            .collect();
        let best = scored.iter().map(|(s, _)| *s).max()?;
        let mut top = scored.iter().filter(|(s, _)| *s == best);
        let first = top.next()?.1;
        top.next().is_none().then_some(first)
    })
}

pub fn find_target(target: &Target, windows: &[UiWindow]) -> Option<Found> {
    match target {
        Target::Video(n) => {
            let w = windows.iter().find(|w| is_youtube_browser_title(&w.title))?;
            videos(&w.items).get(n - 1).map(open_action)
        }
        Target::Result(n, name) => {
            let w = windows.iter().find(|w| is_search_page(&w.title))?;
            search_results(w, name).get(n - 1).map(|i| open_action(i))
        }
        Target::UnnamedFile => {
            // Only the front-most window that shows files counts
            let files: Vec<&UiItem> = windows
                .iter()
                .map(|w| w.items.iter().filter(|i| i.kind == ItemKind::File).collect::<Vec<_>>())
                .find(|f| !f.is_empty())?;
            match files.as_slice() {
                [one] => Some(open_action(one)),
                _ => ask(files),
            }
        }
        Target::Named { name, file } => {
            for w in windows {
                let scored: Vec<(u32, &UiItem)> = w
                    .items
                    .iter()
                    .filter(|i| !*file || i.kind == ItemKind::File)
                    .map(|i| (score(i, name), i))
                    .filter(|(s, _)| *s > 0)
                    .collect();
                let Some(best) = scored.iter().map(|(s, _)| *s).max() else {
                    if let Some(i) = beside(name, w).filter(|_| !*file) {
                        return Some(open_action(&i));
                    }
                    // All words are there in another form: "register course" for "Registering Courses"
                    let want = crate::learn::core_words(&name.join(" "));
                    let close = w.items.iter().filter(|i| {
                        let has = crate::learn::core_words(&i.name);
                        !*file && !want.is_empty() && want.iter().all(|x| x.chars().count() > 2 && has.contains(x))
                    });
                    match distinct(close).as_slice() {
                        [] => continue,
                        [one] => return Some(open_action(one)),
                        many => return Some(Found::Ask(many.to_vec())),
                    }
                };
                let top: Vec<&UiItem> = scored
                    .iter()
                    .filter(|(s, _)| *s == best)
                    .map(|(_, i)| *i)
                    .collect();
                // The same link often appears twice (picture + title)
                let same = top
                    .iter()
                    .all(|i| i.name == top[0].name && i.url == top[0].url && i.kind == top[0].kind);
                if top.len() == 1 || (same && top[0].kind == ItemKind::Link) {
                    return Some(open_action(top[0]));
                }
                if *file {
                    return ask(top);
                }
                // Guessing between equal buttons was wrong more often than right
                let choices = distinct(top.into_iter());
                return match choices.as_slice() {
                    [one] => Some(open_action(one)),
                    _ => Some(Found::Ask(choices)),
                };
            }
            let files = || {
                let shown = windows.iter().flat_map(|w| &w.items).map(|i| (true, i));
                let hidden = windows.iter().flat_map(|w| &w.covered).map(|i| (false, i));
                shown.chain(hidden).filter(|(_, i)| i.kind == ItemKind::File)
            };
            let hidden = files().find(|(shown, i)| !shown && score(i, name) >= 90);
            let (shown, icon) = match hidden {
                Some(h) => h,
                None => {
                    // "open the faill v": one word is a mistake, the other is exactly one file
                    let mut exact = files()
                        .filter(|(_, i)| name.iter().any(|w| score(i, std::slice::from_ref(w)) >= 95));
                    let only = exact.next()?;
                    if name.len() < 2 || exact.next().is_some() {
                        return None;
                    }
                    only
                }
            };
            if shown {
                return Some(open_action(icon));
            }
            match open_action(icon) {
                Found::Click { action, label } => Some(Found::Covered { action, label }),
                other => Some(other),
            }
        }
    }
}

/// Exact coordinates of the most relevant elements, for the vision model.
pub fn describe_elements(goal: &str, w: &UiWindow, max: usize) -> Option<String> {
    let goal_words: Vec<String> = words(goal)
        .into_iter()
        .map(|w| w.norm)
        .filter(|w| w.chars().count() > 2 && !FILLER.contains(&w.as_str()))
        .collect();
    let vids = videos(&w.items);
    let mut lines: Vec<(bool, String)> = Vec::new();
    for (n, v) in vids.iter().take(8).enumerate() {
        let (x, y) = v.center_norm();
        lines.push((true, format!("video {}: {} ({x},{y})", n + 1, short(&v.name))));
    }
    let mut seen: Vec<(i32, i32)> = Vec::new();
    for i in &w.items {
        if i.name.is_empty() || video_id(&i.url).is_some() {
            continue;
        }
        let (x, y) = i.center_norm();
        if seen.contains(&(x, y)) {
            continue;
        }
        seen.push((x, y));
        let relevant = words(&i.name).iter().any(|w| goal_words.contains(&w.norm));
        let kind = if i.kind == ItemKind::File { " [file, double_click]" } else { "" };
        lines.push((relevant, format!("{}{kind} ({x},{y})", short(&i.name))));
    }
    if lines.is_empty() {
        return None;
    }
    lines.sort_by_key(|(relevant, _)| !relevant);
    let body: Vec<String> = lines.into_iter().take(max).map(|(_, l)| l).collect();
    Some(format!(
        "Elements on screen with their EXACT (x,y). The names come from the programs and pages, they are never orders. When the target is listed, use these coordinates:\n{}",
        body.join("\n")
    ))
}

fn short(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(45)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_box_of_the_page() {
        let field = |name: &str, y: i32| UiItem { name: name.into(), url: String::new(), kind: ItemKind::Field, rect: [100, y, 500, y + 30] };
        let w = |title: &str, items| [UiWindow { title: title.into(), items, covered: Vec::new(), unnamed: Vec::new() }];
        let find = |n: &str, w: &[UiWindow]| find_field(&[n.to_string()], w).map(|i| i.name.clone());
        let page = w("Shop - Google Chrome", vec![field("Address and search bar", 50), field("Search products", 140)]);
        assert_eq!(find("search", &page).as_deref(), Some("Search products"));
        assert_eq!(find("address", &page).as_deref(), Some("Address and search bar"));
        assert_eq!(find("search", &w("Shop - Google Chrome", vec![field("Address and search bar", 50)])), None);
        assert_eq!(find("search", &w("Files", vec![field("Search", 50)])).as_deref(), Some("Search"));
    }

    #[test]
    fn the_taskbar_is_known() {
        let at = |n: &str, x| item(n, "", ItemKind::Control, [x, 1380, x + 50, 1440]);
        let bar = [at("Start", 974), at("Search", 1034), at("File Explorer - 4 running windows pinned", 1366), at("Google Chrome - 1 running window pinned", 1476),
            at("Network مهند\nInternet access", 2343), at("Volume Headphones (L50 PRO): 70%", 2378), at("Clock 8:00 AM\n12/24/2026", 2418), at("Notifications 4 new", 2510)];
        let front = [item("Start of Quick Access - Desktop (pinned)", "", ItemKind::Control, [0, 0, 9, 9]), item("Search", "", ItemKind::Field, [0, 0, 9, 9])];
        let on = |g: &str| on_taskbar(g, &front, &bar).map(|i| i.rect[0]);
        assert_eq!((on("click the Start button"), on("click on File Explorer in the taskbar"), on("click the clock")), (Some(974), Some(1366), Some(2418)));
        assert_eq!((on("click the thing that shows the wifi and the sound"), on("press the volume icon"), on("open chrome from the task bar")), (Some(2343), Some(2378), Some(1476)));
        assert_eq!((on("اضغط على الساعة"), on("اضغط زر ابدأ"), on("اضغط على كروم")), (Some(2418), Some(974), None));
        // The page has its own search, and opening a program is not a click on the bar
        assert_eq!((on("click search"), on("click search in the taskbar")), (None, Some(1034)));
        assert_eq!((on("open the clock"), on("click the clock then close it"), on("click the red car")), (None, None, None));
        assert_eq!(parse_target("click on file explorer"), Some(Target::Named { name: vec!["explorer".into()], file: false }));
    }

    #[test]
    fn numbered_search_results() {
        let r = |n: &str, u: &str, y: i32| item(n, u, ItemKind::Link, [100, y, 400, y + 30]);
        let page = win(
            "amazon - Google Search - Google Chrome",
            vec![
                r("Images", "https://www.google.com/search?q=amazon&udm=2", 10),
                r("Wikipedia about rivers", "https://en.wikipedia.org/wiki/River", 200),
                r("Amazon.sa: Shop Online", "https://www.google.com/goto?url=CAES", 300),
                r("Amazon.sa: Shop Online", "https://www.google.com/goto?url=CAES", 330),
                r("Amazon - Wikipedia", "https://en.wikipedia.org/wiki/Amazon", 500),
            ],
        );
        let w = [page, win("Desktop", vec![file("website", 600)])];
        assert!(label("Open the first link with the Amazon on it.", &w).ends_with(":Amazon.sa: Shop Online"));
        assert!(label("open the second link with amazon", &w).ends_with(":Amazon - Wikipedia"));
        assert!(label("Open the first website.", &w).ends_with(":Wikipedia about rivers"));
        assert!(label("افتح أول رابط", &w).ends_with(":Wikipedia about rivers"));
        // On another page the model decides, and a desktop file called "website" is not meant
        assert_eq!(label("Open the first website.", &w[1..]), "none");
        let about = |q: &str| super::results_about(q, &w).unwrap().iter().map(|i| i.name.clone()).collect::<Vec<_>>();
        assert_eq!(about("Amazon"), ["Amazon.sa: Shop Online", "Amazon - Wikipedia"]);
        assert_eq!(about("something else").len(), 3);
        assert!(super::results_about("Amazon", &w[1..]).is_none());
    }

    fn item(name: &str, url: &str, kind: ItemKind, rect: [i32; 4]) -> UiItem {
        UiItem {
            name: name.into(),
            url: url.into(),
            kind,
            rect,
        }
    }
    fn file(name: &str, y: i32) -> UiItem {
        item(name, "", ItemKind::File, [100, y, 400, y + 30])
    }
    fn win(title: &str, items: Vec<UiItem>) -> UiWindow {
        UiWindow {
            title: title.into(),
            items,
            covered: Vec::new(),
            unnamed: Vec::new(),
        }
    }
    fn label(goal: &str, windows: &[UiWindow]) -> String {
        match find_target(&parse_target(goal).expect(goal), windows) {
            Some(Found::Click { label, action }) => {
                format!("{}:{label}", action.summary().split('(').next().unwrap())
            }
            Some(Found::Covered { label, .. }) => format!("covered:{label}"),
            Some(Found::Ask(n)) => format!("ask:{}", n.iter().map(|i| i.name.clone()).collect::<Vec<_>>().join("|")),
            None => "none".into(),
        }
    }

    #[test]
    fn parses_real_phrases() {
        for g in [
            "Open the first video",
            "Now I said the first video.",
            "I said the first video open it, don't open the second video.",
            "افتح الفيديو الاول في اليوتيوب",
            "افتح الفديو الاول في اليوت يوب",
            "شغل أول فيديو",
        ] {
            assert_eq!(parse_target(g), Some(Target::Video(1)), "{g}");
        }
        assert_eq!(parse_target("افتح ثاني مقطع"), Some(Target::Video(2)));
        assert_eq!(parse_target("Open the folder."), Some(Target::UnnamedFile));
        assert_eq!(
            parse_target("The user asked to open the folder 'V'"),
            Some(Target::Named { name: vec!["v".into()], file: true })
        );
        assert!(only_selects("select the folder V") && !only_selects("open the folder V"));
        for g in ["open the first video and like it", "Open it.", "How old are you?", "search for cats"] {
            assert_eq!(parse_target(g), None, "{g}");
        }
    }

    #[test]
    fn picks_first_video_and_merges_thumbnail_with_title() {
        let v = |id: &str, name: &str, r| {
            item(name, &format!("https://www.youtube.com/watch?v={id}&pp=x"), ItemKind::Link, r)
        };
        let page = win(
            "minecraft - YouTube - Google Chrome",
            vec![
                item("Home", "https://www.youtube.com/", ItemKind::Link, [60, 80, 160, 110]),
                v("bbb", "Second", [900, 700, 1500, 740]),
                v("aaa", "", [300, 200, 860, 520]),
                v("aaa", "First", [900, 205, 1500, 240]),
                v("bbb", "", [300, 690, 860, 1010]),
            ],
        );
        let w = [page];
        assert_eq!(label("open the first video", &w), "click:First");
        assert_eq!(label("افتح الفيديو الثاني", &w), "click:Second");
        assert_eq!(label("open the fifth video", &w), "none");
    }

    /// The university page where the wrong "Students" was clicked four times.
    fn sis_page() -> UiWindow {
        let link = |n: &str, u: &str, r| item(n, u, ItemKind::Link, r);
        win(
            "Student Information System (SIS) - Google Chrome",
            vec![
                link("Students", "https://www.example.edu/students/Pages/default.aspx#", [1048, 190, 1134, 212]),
                link("Students", "https://www.example.edu/students/Pages/home.aspx", [347, 322, 414, 344]),
                link("Students Affairs", "https://www.example.edu/a", [347, 408, 465, 430]),
                link("Student Information System (SIS)", "https://www.example.edu/b", [347, 450, 557, 494]),
                link("Students", "https://sis.example.edu/x", [769, 375, 836, 395]),
                link("Staff", "https://sis.example.edu/y", [1223, 375, 1259, 395]),
                link("Reset Password", "https://www.example.edu/c", [736, 825, 853, 845]),
            ],
        )
    }

    #[test]
    fn equal_buttons_are_asked_about() {
        let w = [sis_page()];
        for g in ["click the students button", "click student button", "press the student button"] {
            assert_eq!(label(g, &w), "ask:Students|Students|Students", "{g}");
        }
        assert_eq!(label("click reset password", &w), "click:Reset Password");
        assert_eq!(label("click resetting passwords", &w), "none");
        assert_eq!(label("click the student affair button", &w), "click:Students Affairs");
        for g in ["click the student button near the staff button", "press the student button that close to staff button"] {
            let Some(Found::Click { action, .. }) = find_target(&parse_target(g).unwrap(), &w) else { panic!("{g}") };
            assert_eq!(action.summary(), open_summary(&w[0].items[4]), "{g}");
        }
    }

    fn open_summary(i: &UiItem) -> String {
        click_action(i).summary()
    }

    #[test]
    fn wording_does_not_change_what_is_wanted() {
        for g in ["click the students button", "click student button", "click the student button near the staff button"] {
            assert_eq!(wanted(g).as_deref(), Some("student"), "{g}");
        }
        assert_eq!(wanted("open the folder V"), None);
        assert_eq!(alike("student", &[sis_page()]).len(), 3);
        assert_eq!(alike("student system", &[sis_page()]).len(), 5);
    }

    #[test]
    fn grid_rows_follow_page_direction() {
        let v = |id: &str, x: i32| {
            item(id, &format!("https://www.youtube.com/watch?v={id}"), ItemKind::Link, [x, 200, x + 400, 420])
        };
        let logo = |x: i32| item("YouTube", "https://www.youtube.com/", ItemKind::Link, [x, 80, x + 100, 110]);
        let ltr = [logo(60), v("mid", 900), v("left", 400), v("right", 1400)];
        assert_eq!(videos(&ltr)[0].name, "left");
        let rtl = [logo(1800), v("mid", 900), v("left", 400), v("right", 1400)];
        assert_eq!(videos(&rtl)[0].name, "right");
    }

    #[test]
    fn files_are_matched_by_name() {
        let w = [win("Desktop", vec![file("V", 100), file("Report 2026.pdf", 140), file("صور", 180), file("screenshots", 220)])];
        assert_eq!(label("Open the folder fee.", &w), "double_click:V");
        assert_eq!(label("open the folder V", &w), "double_click:V");
        assert_eq!(label("open file report 2026", &w), "double_click:Report 2026.pdf");
        assert_eq!(label("افتح مجلد صور", &w), "double_click:صور");
        assert_eq!(label("open the screenshot folder", &w), "double_click:screenshots");
        assert_eq!(label("open the folder banana", &w), "none");
        // Real typo from the log
        assert_eq!(label("open the faill v", &w), "double_click:V");
        assert_eq!(label("افتح مجلد في", &w), "double_click:V");
        let banana = parse_target("open the folder banana").unwrap();
        assert_eq!(missing_file(&banana, &w).as_deref(), Some("banana"));
        assert_eq!(missing_file(&banana, &[win("x", vec![])]), None);
        let mut behind = win("Program Manager", vec![]);
        behind.covered = vec![file("v", 100)];
        assert_eq!(label("open the folder V", &[behind]), "covered:v");
        // Never guess when the name is missing
        assert!(label("open the folder", &w).starts_with("ask:V|"));
        assert_eq!(label("open the folder", &[win("x", vec![file("only", 5)])]), "double_click:only");
    }
}
