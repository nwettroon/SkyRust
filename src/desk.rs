//! "Sort my desktop", "put the Steam icon next to Discord": the icons are moved through Windows itself, which knows
//! every one of them by name. Only their places change, never the files, and the places before are kept for going back.

use crate::intent::words;
use std::path::Path;
use std::sync::Mutex;
use windows::core::{Interface, VARIANT};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IFolderView2, IShellBrowser, IShellItem, IShellView, IShellWindows, SID_STopLevelBrowser, ShellWindows, FWF_AUTOARRANGE, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, SWC_DESKTOP,
    SWFO_NEEDDISPATCH,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum By {
    Type,
    Name,
    Date,
    Size,
    /// As they lie now, only closer together or on the other side.
    Keep,
}

/// Which part of the desktop: -1 left or top, 1 right or bottom, 0 the middle. `None`: that direction stays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub x: Option<i8>,
    pub y: Option<i8>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Side {
    Next,
    Left,
    Right,
    Above,
    Below,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    /// `right`: the columns begin at the right side.
    Arrange { by: By, right: bool },
    Put { name: String, to: Spot },
    Near { name: String, by: String, side: Side },
    Swap(String, String),
    Undo,
}

const ICON: &[&str] = &["icon", "icons", "shortcut", "shortcuts", "ايقونه", "ايقونات", "ايقونة", "ايقونت", "اختصار", "اختصارات"];
const DESKTOP: &[&str] = &["desktop", "المكتب", "الديسكتوب", "ديسكتوب"];
const SMALL: &[&str] = &[
    "the", "a", "an", "my", "of", "please", "it", "is", "and", "to", "at", "in", "on", "by", "all", "every", "now", "can", "could", "you", "i", "want", "me", "for", "side", "corner", "screen", "part", "app",
    "program", "called", "uh", "um", "so", "that", "from", "side", "كل", "جميع", "في", "علي", "الي", "ال", "لي", "حق", "حقت", "حقي", "من", "عند", "سطح", "بسطح", "لو", "سمحت", "الحين", "ابغاك", "ابي", "ممكن", "زاويه", "الزاويه", "جهه",
    "الجهه", "برنامج", "تطبيق", "الشاشه", "و", "تكون", "يكون", "طيب",
];

fn is(w: &str, list: &[&str]) -> bool {
    list.contains(&w) || w.strip_prefix("ال").or_else(|| w.strip_prefix("لل")).is_some_and(|b| list.contains(&b))
}

pub fn across(w: &str) -> Option<i8> {
    let bare = w.trim_start_matches(['ع', 'ل', 'ب']);
    if matches!(w, "left") || matches!(bare, "يسار" | "اليسار" | "شمال" | "ايسر" | "الايسر") {
        Some(-1)
    } else if matches!(w, "right") || matches!(bare, "يمين" | "اليمين" | "ايمن" | "الايمن") {
        Some(1)
    } else {
        None
    }
}

pub fn along(w: &str) -> Option<i8> {
    match w {
        "top" | "up" | "upper" | "above" | "فوق" | "لفوق" | "اعلي" | "الاعلي" | "العلويه" => Some(-1),
        "bottom" | "down" | "lower" | "below" | "under" | "beneath" | "تحت" | "لتحت" | "اسفل" | "الاسفل" | "السفليه" => Some(1),
        _ => None,
    }
}

pub fn middle(w: &str) -> bool {
    matches!(w, "middle" | "center" | "centre" | "وسط" | "الوسط" | "بالوسط" | "نص" | "النص" | "بالنص" | "منتصف")
}

fn next_to(w: &str) -> bool {
    matches!(w, "next" | "beside" | "near" | "close" | "جنب" | "بجنب" | "جمب" | "بجانب" | "قريب" | "قرب" | "يم")
}

/// The part of the desktop that these words name, if they name nothing else.
fn spot(t: &[String]) -> Option<Spot> {
    let mut s = Spot { x: None, y: None };
    let mut mid = false;
    for w in t {
        if let Some(x) = across(w) {
            s.x = Some(x);
        } else if let Some(y) = along(w) {
            s.y = Some(y);
        } else if middle(w) {
            mid = true;
        } else if !is(w, SMALL) && !is(w, DESKTOP) && !is(w, ICON) {
            return None;
        }
    }
    if mid {
        if s.x.is_none() {
            s.x = Some(0);
        }
        if s.y.is_none() {
            s.y = Some(0);
        }
    }
    (s.x.is_some() || s.y.is_some()).then_some(s)
}

/// "NAME to the top right", "NAME next to OTHER".
fn moving(t: &[(String, String)]) -> Option<Order> {
    let name_of = |t: &[(String, String)]| {
        let kept: Vec<&str> = t.iter().filter(|w| !is(&w.1, SMALL) && !is(&w.1, DESKTOP) && !is(&w.1, ICON)).map(|w| w.0.as_str()).collect();
        // "All the icons"
        if kept.is_empty() && t.iter().any(|w| matches!(w.1.as_str(), "icons" | "ايقونات" | "الايقونات" | "all" | "كل")) {
            return "*".to_string();
        }
        kept.join(" ")
    };
    // The place begins with the first word that names one, after the name
    let marks = |w: &str| next_to(w) || across(w).is_some() || along(w).is_some() || middle(w);
    for at in 1..t.len() {
        if !marks(&t[at].1) {
            continue;
        }
        let name = name_of(&t[..at]);
        if name.is_empty() {
            continue;
        }
        let rest: Vec<String> = t[at..].iter().map(|w| w.1.clone()).collect();
        if let Some(to) = spot(&rest).filter(|_| !next_to(&rest[0])) {
            return Some(Order::Put { name, to });
        }
        let by = name_of(&t[at + 1..]);
        if by.is_empty() || by == "*" || name == "*" {
            continue;
        }
        let side = match (across(&rest[0]), along(&rest[0])) {
            (Some(-1), _) => Side::Left,
            (Some(_), _) => Side::Right,
            (_, Some(-1)) => Side::Above,
            (_, Some(_)) => Side::Below,
            _ => Side::Next,
        };
        return Some(Order::Near { name, by, side });
    }
    None
}

/// The words with those in quotes kept together: "move the icon "Set to work" to the left".
fn tokens(goal: &str) -> Vec<(String, String)> {
    goal.split('"')
        .enumerate()
        .flat_map(|(i, part)| match i % 2 {
            // Marked, so that nothing in it is taken for a place
            1 => vec![(part.trim().to_string(), format!("\"{}", part.trim().to_lowercase()))],
            _ => words(part).into_iter().map(|w| (w.orig, w.norm)).collect(),
        })
        .filter(|w| !w.0.is_empty())
        .collect()
}

/// What an order about the icons says, from the user's own words. Without a word for them it is not certain that they are meant.
pub fn parse(goal: &str) -> Option<Order> {
    let t = tokens(goal);
    let has = |l: &[&str]| t.iter().any(|w| is(&w.1, l));
    let (icons, desktop) = (has(ICON), has(DESKTOP));
    if !(icons || desktop) || t.len() > 18 || crate::plan::joined(goal) && !has(&["swap", "switch", "بدل", "between", "بين"]) {
        return None;
    }
    let old = has(&["before", "were", "was", "old", "كان", "كانت", "كانو", "كانوا", "قبل", "قديم", "القديم", "السابق"]);
    let laid = has(&["arrangement", "order", "positions", "places", "ترتيب", "اماكن", "اماكنها", "مكانها", "مكانهم"]);
    let as_it_was = has(&["were", "was", "كان", "كانت", "كانو", "كانوا"]) && has(&["how", "as", "like", "way", "where", "مثل", "زي", "كما"]);
    if as_it_was && moving(&t).is_none() {
        return Some(Order::Undo);
    }
    if has(&["undo", "restore", "back", "رجع", "رجعها", "رجعهم", "ارجع", "تراجع"]) && (icons || laid || old) && moving(&t).is_none() {
        return Some(Order::Undo);
    }
    if has(&["arrange", "rearrange", "organize", "organise", "sort", "tidy", "order", "رتب", "رتبه", "رتبها", "ترتب", "يرتب", "نظم", "تنظم", "نضم", "صفف", "ترتيب"]) && !has(&["window", "windows", "نوافذ", "tabs"]) {
        let by = by(goal);
        let right = t.iter().any(|w| across(&w.1) == Some(1));
        return Some(Order::Arrange { by, right });
    }
    if let Some(at) = t.iter().position(|w| is(&w.1, &["swap", "switch", "بدل"])) {
        let names: Vec<&(String, String)> = t[at + 1..].iter().filter(|w| !is(&w.1, ICON) && !matches!(w.1.as_str(), "the" | "places" | "of" | "place" | "مكان" | "اماكن" | "بين" | "between")).collect();
        let cut = names.iter().position(|w| matches!(w.1.as_str(), "and" | "with" | "و" | "مع" | "ب"));
        let join = |l: &[&(String, String)]| l.iter().filter(|w| !is(&w.1, SMALL)).map(|w| w.0.as_str()).collect::<Vec<_>>().join(" ");
        if let Some(c) = cut {
            let (a, b) = (join(&names[..c]), join(&names[c + 1..]));
            return (!a.is_empty() && !b.is_empty() && icons).then_some(Order::Swap(a, b));
        }
        if let [a, b] = names[..] {
            // "بدل ستيم وديسكورد"
            return b.0.strip_prefix('و').filter(|_| icons).map(|b| Order::Swap(a.0.clone(), b.to_string()));
        }
        return None;
    }
    let verb = t.iter().position(|w| {
        is(&w.1, &["move", "put", "drag", "place", "shift", "bring", "انقل", "تنقل", "حرك", "تحرك", "حط", "تحط", "خل", "خلي", "ود", "ودي", "جيب", "اسحب"])
    })?;
    moving(&t[verb + 1..])
}

fn by(text: &str) -> By {
    let t = words(text);
    let has = |l: &[&str]| t.iter().any(|w| l.iter().any(|x| w.norm == *x || w.norm.trim_start_matches(['ب', 'ل', 'ا']) == *x));
    if has(&["name", "names", "alphabetically", "alphabetical", "alphabet", "اسم", "سم", "سماء", "ابجدي", "بجدي", "حروف", "حرف"]) {
        By::Name
    } else if has(&["date", "newest", "oldest", "recent", "time", "تاريخ", "حدث", "جديد", "وقت"]) {
        By::Date
    } else if has(&["size", "biggest", "largest", "حجم", "كبر"]) {
        By::Size
    } else {
        By::Type
    }
}

/// Whether the user said where to. "Move the icon" got a place that the model made up.
pub fn says_where(goal: &str) -> bool {
    words(goal).iter().any(|w| {
        let w = w.norm.as_str();
        next_to(w) || across(w).is_some() || along(w).is_some() || middle(w) || matches!(w, "by" | "with" | "corner" | "between" | "edge" | "عند" | "مع" | "ركن" | "الركن" | "زاويه" | "الزاويه" | "طرف" | "الطرف")
    })
}

/// The step of the model: "type", "Steam to the top right", "Steam next to Discord".
pub fn from_step(what: &str, text: &str) -> Option<Order> {
    match what {
        "restore_icons" => Some(Order::Undo),
        "arrange_icons" => Some(Order::Arrange { by: by(text), right: words(text).iter().any(|w| across(&w.norm) == Some(1)) }),
        _ => moving(&tokens(text)),
    }
}

impl Order {
    /// The same order with one name put right, in words that are read as exactly this again.
    pub fn say(&self) -> String {
        let place = |s: &Spot| match (s.x, s.y) {
            (Some(0), Some(0)) => "middle".to_string(),
            (x, y) => {
                let y = y.map_or("", |y| if y < 0 { "top " } else if y > 0 { "bottom " } else { "middle " });
                let x = x.map_or("", |x| if x < 0 { "left" } else if x > 0 { "right" } else { "middle" });
                format!("{y}{x}").trim().to_string()
            }
        };
        match self {
            Order::Arrange { .. } => "arrange the desktop icons".into(),
            Order::Undo => "put the desktop icons back as they were".into(),
            Order::Put { name, to } => format!("move the icon \"{name}\" to the {}", place(to)),
            Order::Near { name, by, side } => {
                let side = match side {
                    Side::Next => "next to",
                    Side::Left => "left of",
                    Side::Right => "right of",
                    Side::Above => "above",
                    Side::Below => "below",
                };
                format!("move the icon \"{name}\" {side} \"{by}\"")
            }
            Order::Swap(a, b) => format!("swap the icons \"{a}\" and \"{b}\""),
        }
    }

    pub fn with(&self, wrong: &str, right: &str) -> Order {
        let fix = |n: &String| if n == wrong { right.to_string() } else { n.clone() };
        match self {
            Order::Put { name, to } => Order::Put { name: fix(name), to: *to },
            Order::Near { name, by, side } => Order::Near { name: fix(name), by: fix(by), side: *side },
            Order::Swap(a, b) => Order::Swap(fix(a), fix(b)),
            o => o.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    /// "This PC", the recycle bin: no file of their own.
    System,
    Folder,
    Program,
    Document,
    Picture,
    Video,
    Sound,
    Packed,
    Other,
}

fn group(path: &str, folder: bool) -> Group {
    if path.starts_with("::") {
        return Group::System;
    }
    if folder {
        return Group::Folder;
    }
    match Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref().unwrap_or("") {
        "lnk" | "url" | "exe" | "appref-ms" | "bat" | "cmd" => Group::Program,
        "txt" | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "md" | "rtf" | "odt" | "csv" | "html" | "htm" => Group::Document,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "psd" | "heic" | "tif" | "tiff" => Group::Picture,
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "m4v" => Group::Video,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" => Group::Sound,
        "zip" | "rar" | "7z" | "gz" | "tar" | "iso" => Group::Packed,
        _ => Group::Other,
    }
}

/// "The folders", "الصور": all icons of one kind.
fn groups_named(said: &str) -> Option<Vec<Group>> {
    let t = words(said);
    let [w] = t.as_slice() else { return None };
    let bare = w.norm.strip_prefix("ال").unwrap_or(&w.norm);
    Some(match bare {
        "folders" | "مجلدات" | "فولدرات" => vec![Group::Folder],
        "programs" | "apps" | "applications" | "shortcuts" | "games" | "برامج" | "تطبيقات" | "العاب" => vec![Group::Program],
        "files" | "documents" | "ملفات" | "مستندات" => vec![Group::Document, Group::Picture, Group::Video, Group::Sound, Group::Packed, Group::Other],
        "pictures" | "images" | "photos" | "صور" => vec![Group::Picture],
        "videos" | "فيديوهات" | "مقاطع" => vec![Group::Video],
        _ => return None,
    })
}

#[derive(Debug, Clone)]
struct Icon {
    name: String,
    path: String,
    group: Group,
    changed: std::time::SystemTime,
    size: u64,
    at: (i32, i32),
}

/// The cells that icons can lie in.
#[derive(Debug, Clone, Copy)]
struct Grid {
    from: (i32, i32),
    step: (i32, i32),
    cols: i32,
    rows: i32,
}

impl Grid {
    /// `area`: the part of the view without the taskbar. The first cell is where Windows puts icons now.
    fn new(area: [i32; 4], step: (i32, i32), icons: &[Icon]) -> Grid {
        let begin = |lo: i32, step: i32, all: &mut dyn Iterator<Item = i32>| {
            let mut seen: Vec<(i32, i32)> = Vec::new();
            for off in all.map(|p| (p - lo).rem_euclid(step)) {
                match seen.iter_mut().find(|s| s.0 == off) {
                    Some(s) => s.1 += 1,
                    None => seen.push((off, 1)),
                }
            }
            lo + seen.iter().max_by_key(|s| (s.1, -s.0)).map_or(0, |s| s.0)
        };
        let from = (begin(area[0], step.0, &mut icons.iter().map(|i| i.at.0)), begin(area[1], step.1, &mut icons.iter().map(|i| i.at.1)));
        // The picture stands inside its cell: a little less than a whole one is enough at the end
        let fit = |from: i32, to: i32, step: i32| ((to - from + step / 5) / step).max(1);
        Grid { from, step, cols: fit(from.0, area[2], step.0), rows: fit(from.1, area[3], step.1) }
    }

    fn cell(&self, at: (i32, i32)) -> (i32, i32) {
        let near = |p: i32, from: i32, step: i32| (p - from + step / 2).div_euclid(step);
        (near(at.0, self.from.0, self.step.0), near(at.1, self.from.1, self.step.1))
    }

    fn point(&self, c: (i32, i32)) -> (i32, i32) {
        (self.from.0 + c.0 * self.step.0, self.from.1 + c.1 * self.step.1)
    }

    fn holds(&self, c: (i32, i32)) -> bool {
        (0..self.cols).contains(&c.0) && (0..self.rows).contains(&c.1)
    }

    fn free_near(&self, want: (i32, i32), taken: &[(i32, i32)]) -> Option<(i32, i32)> {
        let all = (0..self.cols).flat_map(|c| (0..self.rows).map(move |r| (c, r)));
        // Along the edge before into the middle
        all.filter(|c| !taken.contains(c)).min_by_key(|c| ((c.0 - want.0).abs() * 3 + (c.1 - want.1).abs(), c.1))
    }
}

/// The new cell of every icon. A kind gets its own column when there is room. `None`: they do not fit.
fn laid_out(icons: &[Icon], by: By, right: bool, grid: &Grid) -> Option<Vec<(usize, (i32, i32))>> {
    let mut order: Vec<usize> = (0..icons.len()).collect();
    let low = |i: &usize| icons[*i].name.to_lowercase();
    order.sort_by(|a, b| {
        let (x, y) = (&icons[*a], &icons[*b]);
        let system = |i: &Icon| i.group != Group::System;
        match by {
            By::Type => x.group.cmp(&y.group).then_with(|| low(a).cmp(&low(b))),
            By::Name => system(x).cmp(&system(y)).then_with(|| low(a).cmp(&low(b))),
            By::Date => system(x).cmp(&system(y)).then_with(|| y.changed.cmp(&x.changed)),
            By::Size => system(x).cmp(&system(y)).then_with(|| y.size.cmp(&x.size)).then_with(|| low(a).cmp(&low(b))),
            By::Keep => grid.cell(x.at).cmp(&grid.cell(y.at)),
        }
    });
    let place = |apart: bool| {
        let (mut out, mut c, mut r) = (Vec::new(), 0, 0);
        let mut last = None;
        for i in &order {
            let g = icons[*i].group;
            // The few of Windows itself share the first column
            if r > 0 && (r >= grid.rows || apart && last.is_some_and(|l| l != g && l != Group::System)) {
                (c, r) = (c + 1, 0);
            }
            last = Some(g);
            out.push((*i, (if right { grid.cols - 1 - c } else { c }, r)));
            r += 1;
        }
        (c < grid.cols).then_some(out)
    };
    if by == By::Type { place(true).or_else(|| place(false)) } else { place(false) }
}

enum Which {
    Some(Vec<usize>),
    /// It sounds like this one, but that is not sure.
    Maybe(String),
    Several(Vec<String>),
    None,
}

fn plain(name: &str) -> Vec<String> {
    let name = name.strip_suffix(" - Shortcut").unwrap_or(name);
    words(&name.replace(['-', '_', '.', '(', ')', '[', ']'], " ")).into_iter().map(|w| w.norm).collect()
}

fn which(icons: &[Icon], said: &str) -> Which {
    if said == "*" {
        return Which::Some((0..icons.len()).collect());
    }
    if let Some(g) = groups_named(said) {
        let l: Vec<usize> = (0..icons.len()).filter(|i| g.contains(&icons[*i].group)).collect();
        return if l.is_empty() { Which::None } else { Which::Some(l) };
    }
    let want = plain(said);
    let same: Vec<usize> = (0..icons.len()).filter(|i| plain(&icons[*i].name) == want).collect();
    if let [one, ..] = same[..] {
        return Which::Some(vec![one]);
    }
    let holds: Vec<usize> = (0..icons.len()).filter(|i| !want.is_empty() && want.iter().all(|w| plain(&icons[*i].name).contains(w))).collect();
    match holds[..] {
        [one] => return Which::Some(vec![one]),
        [_, _, ..] => return Which::Several(holds.iter().map(|i| icons[*i].name.clone()).collect()),
        [] => {}
    }
    let names: Vec<String> = icons.iter().map(|i| i.name.clone()).collect();
    match crate::sound::best(said, &names) {
        Some((true, n)) => icons.iter().position(|i| i.name == n).map_or(Which::None, |i| Which::Some(vec![i])),
        Some((false, n)) => Which::Maybe(n),
        None => Which::None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// How many lie somewhere else now, their number, and whether "auto arrange" had to be switched off.
    Moved { moved: usize, of: usize, auto_off: bool, names: Vec<String> },
    /// It was that way already.
    Same,
    Missing { said: String, there: Vec<String> },
    Maybe { said: String, name: String },
    Several(Vec<String>),
    Full,
    NothingToUndo,
    /// Windows did not do it.
    Refused,
    /// No desktop could be reached.
    NoDesktop,
}

/// The places before the last changes: path and point of every icon, and whether Windows arranged them itself.
static BEFORE: Mutex<Vec<(bool, Vec<(String, (i32, i32))>)>> = Mutex::new(Vec::new());

/// The desktop, or a folder shown the same way.
struct Desk {
    view: IFolderView2,
    area: [i32; 4],
    /// Windows in Arabic counts from the right.
    mirrored: bool,
}

struct Pidl(*mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) }
    }
}

impl Desk {
    /// The real one. The part on the main monitor counts, without the taskbar.
    unsafe fn open() -> windows::core::Result<Desk> {
        use windows::Win32::Graphics::Gdi::MapWindowPoints;
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
        let shell: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        let mut h = 0;
        let found = shell.FindWindowSW(&VARIANT::from(0i32), &VARIANT::default(), SWC_DESKTOP, &mut h, SWFO_NEEDDISPATCH)?;
        let browser: IShellBrowser = found.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
        let view: IShellView = browser.QueryActiveShellView()?;
        let window = view.GetWindow()?;
        let list = FindWindowExW(window, None, windows::core::w!("SysListView32"), None).unwrap_or(window);
        let mut r = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))?;
        let mut two = [POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom }];
        MapWindowPoints(None, list, &mut two);
        Ok(Desk::of(view.cast()?, list, [two[0].x.min(two[1].x), two[0].y, two[0].x.max(two[1].x), two[1].y]))
    }

    unsafe fn of(view: IFolderView2, list: HWND, area: [i32; 4]) -> Desk {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, GWL_EXSTYLE, WS_EX_LAYOUTRTL};
        Desk { view, area, mirrored: GetWindowLongW(list, GWL_EXSTYLE) as u32 & WS_EX_LAYOUTRTL.0 != 0 }
    }

    unsafe fn icons(&self) -> Vec<Icon> {
        let n = self.view.ItemCount(windows::Win32::UI::Shell::SVGIO_ALLVIEW).unwrap_or(0);
        let text = |item: &IShellItem, how| {
            let p = item.GetDisplayName(how).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        };
        (0..n)
            .filter_map(|i| {
                let pidl = Pidl(self.view.Item(i).ok()?);
                let at = self.view.GetItemPosition(pidl.0).ok()?;
                let item: IShellItem = self.view.GetItem(i).ok()?;
                let path = text(&item, SIGDN_DESKTOPABSOLUTEPARSING)?;
                let meta = std::fs::metadata(&path).ok();
                Some(Icon {
                    name: text(&item, SIGDN_NORMALDISPLAY)?,
                    group: group(&path, meta.as_ref().is_some_and(|m| m.is_dir())),
                    changed: meta.as_ref().and_then(|m| m.modified().ok()).unwrap_or(std::time::UNIX_EPOCH),
                    size: meta.as_ref().filter(|m| m.is_file()).map_or(0, |m| m.len()),
                    path,
                    at: (at.x, at.y),
                })
            })
            .collect()
    }

    /// Puts these icons at these points, all in one go.
    unsafe fn put(&self, list: &[(String, (i32, i32))]) -> windows::core::Result<()> {
        const SVSI_POSITIONITEM: u32 = 0x80;
        let n = self.view.ItemCount(windows::Win32::UI::Shell::SVGIO_ALLVIEW)?;
        let (mut ids, mut to): (Vec<Pidl>, Vec<POINT>) = (Vec::new(), Vec::new());
        for i in 0..n {
            let item: IShellItem = self.view.GetItem(i)?;
            let p = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?;
            let path = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            if let Some((_, at)) = list.iter().find(|l| l.0 == path) {
                ids.push(Pidl(self.view.Item(i)?));
                to.push(POINT { x: at.0, y: at.1 });
            }
        }
        if ids.is_empty() {
            return Ok(());
        }
        let raw: Vec<*const ITEMIDLIST> = ids.iter().map(|p| p.0 as *const _).collect();
        self.view.SelectAndPositionItems(raw.len() as u32, raw.as_ptr(), Some(to.as_ptr()), SVSI_POSITIONITEM)
    }

    unsafe fn run(&self, order: &Order) -> Outcome {
        let icons = self.icons();
        if icons.is_empty() {
            return Outcome::NoDesktop;
        }
        let auto = FWF_AUTOARRANGE.0 as u32;
        let was_auto = self.view.GetCurrentFolderFlags().unwrap_or(0) & auto != 0;
        let mut step = POINT::default();
        if self.view.GetSpacing(&mut step).is_err() || step.x < 8 || step.y < 8 {
            return Outcome::Refused;
        }
        if *order == Order::Undo {
            let Some((auto_before, places)) = BEFORE.lock().unwrap().pop() else { return Outcome::NothingToUndo };
            let there: Vec<_> = places.into_iter().filter(|p| icons.iter().any(|i| i.path == p.0)).collect();
            if self.put(&there).is_err() {
                return Outcome::Refused;
            }
            if auto_before {
                let _ = self.view.SetCurrentFolderFlags(auto, auto);
            }
            return self.changed(&icons, &there, false);
        }
        let grid = Grid::new(self.area, (step.x, step.y), &icons);
        let want = match self.wanted(order, &icons, &grid) {
            Ok(w) => w,
            Err(o) => return o,
        };
        let list: Vec<(String, (i32, i32))> = want.iter().filter(|(i, c)| grid.cell(icons[*i].at) != *c).map(|(i, c)| (icons[*i].path.clone(), grid.point(*c))).collect();
        if list.is_empty() {
            return Outcome::Same;
        }
        // Windows would pull every icon back to its row
        if was_auto && self.view.SetCurrentFolderFlags(auto, 0).is_err() {
            return Outcome::Refused;
        }
        let before = icons.iter().map(|i| (i.path.clone(), i.at)).collect();
        if self.put(&list).is_err() {
            return Outcome::Refused;
        }
        let mut done = self.changed(&icons, &list, was_auto);
        if let Outcome::Moved { names, .. } = &mut done {
            let mut kept = BEFORE.lock().unwrap();
            kept.push((was_auto, before));
            if kept.len() > 20 {
                kept.remove(0);
            }
            if matches!(order, Order::Arrange { .. }) {
                names.clear();
            }
        }
        done
    }

    /// Looks where the icons really are now.
    unsafe fn changed(&self, before: &[Icon], list: &[(String, (i32, i32))], auto_off: bool) -> Outcome {
        let now = self.icons();
        let moved: Vec<String> = now.iter().filter(|n| list.iter().any(|l| l.0 == n.path) && before.iter().any(|b| b.path == n.path && b.at != n.at)).map(|n| n.name.clone()).collect();
        if moved.is_empty() {
            return if before.iter().zip(list).all(|(b, l)| b.at == l.1) { Outcome::Same } else { Outcome::Refused };
        }
        Outcome::Moved { moved: moved.len(), of: now.len(), auto_off, names: moved }
    }

    fn wanted(&self, order: &Order, icons: &[Icon], grid: &Grid) -> Result<Vec<(usize, (i32, i32))>, Outcome> {
        let find = |said: &String| match which(icons, said) {
            Which::Some(l) => Ok(l),
            Which::Maybe(name) => Err(Outcome::Maybe { said: said.clone(), name }),
            Which::Several(l) => Err(Outcome::Several(l)),
            Which::None => Err(Outcome::Missing { said: said.clone(), there: icons.iter().map(|i| i.name.clone()).collect() }),
        };
        let cells: Vec<(i32, i32)> = icons.iter().map(|i| grid.cell(i.at)).collect();
        let flip: i8 = if self.mirrored { -1 } else { 1 };
        match order {
            Order::Undo => Ok(Vec::new()),
            Order::Arrange { by, right } => laid_out(icons, *by, *right != self.mirrored, grid).ok_or(Outcome::Full),
            Order::Put { name, to } => {
                let which = find(name)?;
                if which.len() == icons.len() && to.y.is_none() && to.x.is_some_and(|x| x != 0) {
                    return laid_out(icons, By::Keep, to.x == Some(flip), grid).ok_or(Outcome::Full);
                }
                let mut taken: Vec<(i32, i32)> = (0..icons.len()).filter(|i| !which.contains(i)).map(|i| cells[i]).collect();
                let mut out = Vec::new();
                for i in which {
                    let part = |p: Option<i8>, n: i32, now: i32| p.map_or(now, |p| (i32::from(p) + 1) * (n - 1) / 2);
                    let aim = (part(to.x.map(|x| x * flip), grid.cols, cells[i].0), part(to.y, grid.rows, cells[i].1));
                    let c = grid.free_near(aim, &taken).ok_or(Outcome::Full)?;
                    taken.push(c);
                    out.push((i, c));
                }
                Ok(out)
            }
            Order::Near { name, by, side } => {
                let (which, by) = (find(name)?, find(by)?[0]);
                let at = cells[by];
                let (l, r, u, d) = ((-i32::from(flip), 0), (i32::from(flip), 0), (0, -1), (0, 1));
                let ways = match side {
                    Side::Next => vec![r, l, d, u],
                    Side::Left => vec![l],
                    Side::Right => vec![r],
                    Side::Above => vec![u],
                    Side::Below => vec![d],
                };
                let mut out: Vec<(usize, (i32, i32))> = Vec::new();
                let mut taken = cells.clone();
                for i in which.into_iter().filter(|i| *i != by) {
                    let spots: Vec<(i32, i32)> = ways.iter().map(|w| (at.0 + w.0, at.1 + w.1)).filter(|c| grid.holds(*c)).collect();
                    if out.is_empty() && spots.contains(&cells[i]) {
                        out.push((i, cells[i]));
                        continue;
                    }
                    if let Some(c) = spots.iter().find(|c| !taken.contains(c)) {
                        (taken[i], _) = (*c, out.push((i, *c)));
                    } else if let Some(c) = spots.first().filter(|_| out.is_empty()) {
                        // Somebody lies there: the two change places
                        if let Some(o) = cells.iter().position(|x| x == c) {
                            out.push((o, cells[i]));
                            (taken[o], taken[i]) = (cells[i], *c);
                        }
                        out.push((i, *c));
                    } else {
                        let c = grid.free_near(at, &taken).ok_or(Outcome::Full)?;
                        taken[i] = c;
                        out.push((i, c));
                    }
                }
                if out.is_empty() { Err(Outcome::Same) } else { Ok(out) }
            }
            Order::Swap(a, b) => {
                let (a, b) = (find(a)?[0], find(b)?[0]);
                Ok(vec![(a, cells[b]), (b, cells[a])])
            }
        }
    }
}

/// Carries the order out on the desktop. Blocking.
pub fn run(order: &Order) -> Outcome {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("SKYRUST_FAKE_DESK") {
        return fake::run(Path::new(&dir), order);
    }
    if std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        return Outcome::Same;
    }
    let order = order.clone();
    // Its own thread: this kind of connection belongs to the thread that made it
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let out = match Desk::open() {
            Ok(d) => d.run(&order),
            Err(e) => {
                tracing::warn!("desktop: {e}");
                Outcome::NoDesktop
            }
        };
        CoUninitialize();
        out
    })
    .join()
    .unwrap_or(Outcome::Refused)
}

/// A desktop to try things on: the icon view of Windows on a hidden desktop of its own, showing any folder. The real
/// desktop is never touched. Only in builds for testing.
#[cfg(debug_assertions)]
pub mod fake {
    use super::*;
    use std::sync::mpsc::{channel, Sender};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop, DESKTOP_CONTROL_FLAGS};
    use windows::Win32::UI::Shell::{ExplorerBrowser, IExplorerBrowser, SHParseDisplayName, EBO_NOBORDER, EBO_NOPERSISTVIEWSTATE, FOLDERSETTINGS, FVM_ICON, FWF_DESKTOP, FWF_NOSCROLL, FWF_SNAPTOGRID};
    use windows::Win32::UI::WindowsAndMessaging::*;

    pub const SIZE: (i32, i32) = (1600, 900);
    type Job = (Order, Sender<(Outcome, Vec<(String, (i32, i32))>)>);
    static WORKER: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();

    unsafe fn pump(ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    unsafe fn build(dir: &Path) -> windows::core::Result<(HWND, IExplorerBrowser, Desk)> {
        let own = CreateDesktopW(w!("SkyRustTry"), PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), 0x1000_0000, None)?;
        SetThreadDesktop(own)?;
        let _ = windows::Win32::System::Ole::OleInitialize(None);
        let win = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("fake desktop"), WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN, 0, 0, SIZE.0, SIZE.1, None, None, None, None)?;
        let b: IExplorerBrowser = CoCreateInstance(&ExplorerBrowser, None, CLSCTX_ALL)?;
        let set = FOLDERSETTINGS { ViewMode: FVM_ICON.0 as u32, fFlags: (FWF_DESKTOP.0 | FWF_SNAPTOGRID.0 | FWF_NOSCROLL.0) as u32 };
        b.Initialize(win, &RECT { left: 0, top: 0, right: SIZE.0, bottom: SIZE.1 }, Some(&set))?;
        b.SetOptions(EBO_NOPERSISTVIEWSTATE | EBO_NOBORDER)?;
        let mut id = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(dir.as_os_str()), None, &mut id, 0, None)?;
        b.BrowseToIDList(id, 0)?;
        CoTaskMemFree(Some(id as *const _));
        let count = std::fs::read_dir(dir).map_or(0, |d| d.count()) as i32;
        let started = Instant::now();
        let view: IFolderView2 = loop {
            pump(100);
            if let Ok(v) = b.GetCurrentView::<IFolderView2>() {
                if v.ItemCount(windows::Win32::UI::Shell::SVGIO_ALLVIEW).unwrap_or(0) >= count || started.elapsed() > Duration::from_secs(10) {
                    break v;
                }
            }
        };
        let _ = view.SetViewModeAndIconSize(FVM_ICON, 48);
        let _ = view.SetCurrentFolderFlags((FWF_AUTOARRANGE.0 | FWF_SNAPTOGRID.0) as u32, FWF_SNAPTOGRID.0 as u32);
        pump(300);
        let list = view.cast::<IShellView>()?.GetWindow()?;
        Ok((win, b, Desk::of(view, list, [0, 0, SIZE.0, SIZE.1 - 48])))
    }

    /// A picture of it, next to the folder.
    unsafe fn photo(win: HWND, to: &Path) {
        use windows::Win32::Graphics::Gdi::*;
        use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
        let dc = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        if let Ok(bmp) = CreateDIBSection(dc, &crate::orb::bitmap_info(SIZE.0, SIZE.1), DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(dc, bmp);
            let _ = PrintWindow(win, dc, PRINT_WINDOW_FLAGS(2));
            let _ = GdiFlush();
            let px = std::slice::from_raw_parts(bits as *const u8, (SIZE.0 * SIZE.1 * 4) as usize);
            let rgb: Vec<u8> = px.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
            if let Some(i) = image::RgbImage::from_raw(SIZE.0 as u32, SIZE.1 as u32, rgb) {
                let _ = i.save(to);
            }
            SelectObject(dc, old);
            let _ = DeleteObject(bmp);
        }
        let _ = DeleteDC(dc);
    }

    fn worker(dir: &Path) -> Sender<Job> {
        let (send, jobs) = channel::<Job>();
        let dir = dir.to_path_buf();
        std::thread::spawn(move || unsafe {
            let Ok((win, _browser, desk)) = build(&dir).map_err(|e| eprintln!("fake desktop: {e}")) else { return };
            let shot = |n: usize| dir.with_file_name(format!("desk_{n}.png"));
            photo(win, &shot(0));
            let mut n = 0;
            loop {
                pump(30);
                match jobs.try_recv() {
                    Ok((order, back)) => {
                        let out = desk.run(&order);
                        pump(250);
                        n += 1;
                        photo(win, &shot(n));
                        let _ = back.send((out, desk.icons().into_iter().map(|i| (i.name, i.at)).collect()));
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                    Err(_) => {}
                }
            }
        });
        send
    }

    /// The outcome and where every icon lies then.
    pub fn look(dir: &Path, order: &Order) -> (Outcome, Vec<(String, (i32, i32))>) {
        let (send, back) = channel();
        let _ = WORKER.get_or_init(|| Mutex::new(worker(dir))).lock().unwrap().send((order.clone(), send));
        back.recv_timeout(Duration::from_secs(20)).unwrap_or((Outcome::NoDesktop, Vec::new()))
    }

    pub fn run(dir: &Path, order: &Order) -> Outcome {
        look(dir, order).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(name: &str, x: Option<i8>, y: Option<i8>) -> Option<Order> {
        Some(Order::Put { name: name.into(), to: Spot { x, y } })
    }

    fn near(name: &str, by: &str, side: Side) -> Option<Order> {
        Some(Order::Near { name: name.into(), by: by.into(), side })
    }

    #[test]
    fn orders_about_the_icons() {
        let all = |by, right| Some(Order::Arrange { by, right });
        for (said, want) in [
            ("arrange my desktop", all(By::Type, false)),
            ("please sort the desktop icons by name", all(By::Name, false)),
            ("organize the icons on the right side", all(By::Type, true)),
            ("رتب سطح المكتب", all(By::Type, false)),
            ("رتب الايقونات حسب الاسم", all(By::Name, false)),
            ("نضم سطح المكتب بالتاريخ", all(By::Date, false)),
            ("move the Chrome icon to the top right corner of the desktop", put("Chrome", Some(1), Some(-1))),
            ("move the recycle bin icon to the bottom left", put("recycle bin", Some(-1), Some(1))),
            ("put the folders on the right side of the desktop", put("folders", Some(1), None)),
            ("move all the icons to the right", put("*", Some(1), None)),
            ("حط ايقونة كروم فوق يمين", put("كروم", Some(1), Some(-1))),
            ("حرك كل الايقونات لليسار", put("*", Some(-1), None)),
            ("حط ايقونة ستيم بالنص", put("ستيم", Some(0), Some(0))),
            ("put the steam icon next to the discord icon", near("steam", "discord", Side::Next)),
            ("move the steam icon to the left of discord", near("steam", "discord", Side::Left)),
            ("انقل ايقونة ستيم جنب ايقونة ديسكورد", near("ستيم", "ديسكورد", Side::Next)),
            ("حط ايقونة ستيم تحت ديسكورد", near("ستيم", "ديسكورد", Side::Below)),
            ("swap the icons steam and discord", Some(Order::Swap("steam".into(), "discord".into()))),
            ("put the desktop icons back", Some(Order::Undo)),
            ("رجع الايقونات مثل ما كانت", Some(Order::Undo)),
            ("make the desktop icons like they were", Some(Order::Undo)),
        ] {
            assert_eq!(parse(said), want, "{said}");
        }
        for said in [
            "go to the desktop", "show me the desktop", "رجعني لسطح المكتب", "go back to the desktop", "click the plus icon", "open the steam icon on the desktop", "arrange the windows on my desktop", "copy the steam icon to the desktop",
            "scroll down", "رتب لي جدول", "put the video in the middle", "delete the steam icon",
        ] {
            assert_eq!(parse(said), None, "{said}");
        }
    }

    #[test]
    fn said_again_it_is_the_same_order() {
        for o in [put("Set to work", Some(1), Some(-1)), put("a", Some(0), Some(0)), put("a", None, Some(1)), near("Left 4 Dead", "Up", Side::Above), near("a", "b", Side::Next), Some(Order::Swap("x and y".into(), "z".into())), Some(Order::Undo)] {
            let o = o.unwrap();
            assert_eq!(parse(&o.say()), Some(o.clone()), "{}", o.say());
        }
        assert_eq!(from_step("move_icon", "Steam to the top right"), put("Steam", Some(1), Some(-1)));
        assert_eq!(from_step("move_icon", "Steam next to Discord"), near("Steam", "Discord", Side::Next));
        assert_eq!(from_step("arrange_icons", "date"), Some(Order::Arrange { by: By::Date, right: false }));
    }

    #[test]
    fn every_kind_in_its_column() {
        let icon = |name: &str, group, c: i32, r: i32| Icon { name: name.into(), path: name.into(), group, changed: std::time::UNIX_EPOCH, size: 0, at: (21 + c * 76, 2 + r * 100) };
        let l = [icon("b", Group::Folder, 3, 1), icon("z", Group::Program, 0, 0), icon("a", Group::Folder, 1, 2), icon("Bin", Group::System, 5, 0)];
        let g = Grid::new([0, 0, 760, 410], (76, 100), &l);
        assert_eq!((g.from, g.cols, g.rows), ((21, 2), 9, 4));
        assert_eq!(laid_out(&l, By::Type, false, &g).unwrap(), [(3, (0, 0)), (2, (0, 1)), (0, (0, 2)), (1, (1, 0))]);
        assert_eq!(laid_out(&l, By::Name, true, &g).unwrap(), [(3, (8, 0)), (2, (8, 1)), (0, (8, 2)), (1, (8, 3))]);
        let small = Grid { cols: 1, rows: 3, ..g };
        assert!(laid_out(&l, By::Type, false, &small).is_none());
        assert_eq!(g.free_near((8, 0), &[(8, 0)]), Some((8, 1)));
    }

    /// Everything on a hidden desktop with a folder of made-up icons: `SKYRUST_TRY_DIR` is where it and the pictures go.
    #[test]
    #[ignore]
    fn on_a_fake_desktop() {
        let base = std::path::PathBuf::from(std::env::var_os("SKYRUST_TRY_DIR").expect("SKYRUST_TRY_DIR"));
        let dir = base.join("Desktop");
        for said in std::fs::read_to_string(base.join("orders.txt")).unwrap().lines().filter(|l| !l.is_empty()) {
            let order = parse(said).unwrap_or_else(|| panic!("not understood: {said}"));
            let started = std::time::Instant::now();
            let (out, places) = fake::look(&dir, &order);
            println!("## {said}\n   {order:?}\n   {out:?} ({}ms)", started.elapsed().as_millis());
            let mut p = places.clone();
            p.sort_by_key(|p| p.1);
            println!("   {}", p.iter().map(|p| format!("{}@{},{}", p.0, p.1 .0, p.1 .1)).collect::<Vec<_>>().join(" | "));
        }
    }
}