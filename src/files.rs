//! "Copy the Minecraft icon and paste it on the desktop": done with the files themselves. Clicking through folders
//! for it, the model took whatever was there when nothing had that name.

use crate::intent::words;
use std::path::{Path, PathBuf};
use windows::core::GUID;
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Programs, FOLDERID_PublicDesktop,
    FOLDERID_Videos, SHGetKnownFolderPath,
    KF_FLAG_DEFAULT,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    Desktop,
    Downloads,
    Documents,
}

impl Place {
    pub fn en(self) -> &'static str {
        match self {
            Place::Desktop => "the desktop",
            Place::Downloads => "the downloads folder",
            Place::Documents => "the documents folder",
        }
    }

    pub fn ar(self) -> &'static str {
        match self {
            Place::Desktop => "سطح المكتب",
            Place::Downloads => "التنزيلات",
            Place::Documents => "المستندات",
        }
    }

    pub fn folder(self) -> Option<PathBuf> {
        known(match self {
            Place::Desktop => &FOLDERID_Desktop,
            Place::Downloads => &FOLDERID_Downloads,
            Place::Documents => &FOLDERID_Documents,
        })
    }
}

pub fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let text = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        text.map(PathBuf::from)
    }
}

/// "Open the file explorer and open the downloads folder": a folder Windows knows, in both languages, with nothing
/// else to do. It was looked for among the icons on the screen and not found there.
pub fn folder_to_open(goal: &str) -> Option<(&'static str, &'static str, PathBuf)> {
    let t: Vec<String> = words(goal).into_iter().map(|w| w.norm).collect();
    let mut found: Option<(&'static str, &'static str, &GUID, bool)> = None;
    let (mut opens, mut folder) = (false, false);
    for w in &t {
        let w = w.as_str();
        match w {
            "open" | "go" | "show" | "افتح" | "وافتح" | "روح" => opens = true,
            "folder" | "folders" | "directory" | "مجلد" | "ملف" | "المجلدات" => folder = true,
            "the" | "my" | "to" | "file" | "files" | "explorer" | "and" | "then" | "up" | "please" | "in" | "windows" | "me" | "متصفح" | "مستكشف" | "الملفات" | "و" | "ثم" | "علي" | "الي" | "حق" => {}
            _ => {
                let one = match w {
                    "downloads" | "download" | "التنزيلات" | "التحميلات" => ("التنزيلات", "the downloads folder", &FOLDERID_Downloads, true),
                    "documents" | "المستندات" => ("المستندات", "the documents folder", &FOLDERID_Documents, true),
                    // "Open the pictures" may be about a page
                    "pictures" | "photos" | "الصور" => ("الصور", "the pictures folder", &FOLDERID_Pictures, false),
                    "music" | "الموسيقي" => ("الموسيقى", "the music folder", &FOLDERID_Music, false),
                    "videos" | "الفيديوهات" => ("الفيديوهات", "the videos folder", &FOLDERID_Videos, false),
                    _ => return None,
                };
                if found.replace(one).is_some() {
                    return None;
                }
            }
        }
    }
    let (ar, en, id, _) = found.filter(|f| opens && (f.3 || folder))?;
    Some((ar, en, known(id)?))
}

/// A file or program to copy.
#[derive(Debug, Clone, PartialEq)]
pub struct Copy {
    pub name: String,
    pub from: Option<Place>,
    /// `None`: only copied, the user says later where it goes.
    pub to: Option<Place>,
    /// Said to be a file. Without that, "copy hello" may be about anything.
    pub sure: bool,
}

fn place(w: &str) -> Option<Place> {
    match w {
        "desktop" | "المكتب" => Some(Place::Desktop),
        "downloads" | "download" | "التنزيلات" | "التحميلات" => Some(Place::Downloads),
        "documents" | "المستندات" => Some(Place::Documents),
        _ => None,
    }
}

fn pastes(w: &str) -> bool {
    matches!(w, "paste" | "put" | "الصق" | "الصقه" | "الصقها" | "حطه" | "حطها") || w.strip_prefix('و').is_some_and(|r| r.starts_with("الصق") || r.starts_with("حط"))
}

/// What to copy, from where, and where to. "In the downloads folder" used to be taken for the place to put it.
pub fn parse(goal: &str) -> Option<Copy> {
    const COPY: &[&str] = &["copy", "انسخ", "انسخي", "تنسخ", "ينسخ", "نسخ"];
    const END: &[&str] = &["and", "to", "on", "in", "into", "inside", "from", "then", "الي", "في", "علي", "من", "ثم", "بعدين"];
    const FILE: &[&str] = &[
        "icon", "app", "application", "file", "folder", "program", "shortcut", "ايقونه", "الايقونه", "ايقونة", "ايقونت", "تطبيق", "التطبيق", "ملف", "الملف", "برنامج", "البرنامج",
        "اختصار", "مجلد", "المجلد",
    ];
    const FILLER: &[&str] = &[
        "the", "a", "an", "my", "this", "that", "game", "of", "for", "me", "please", "called", "named", "uh", "um", "uhh", "umm", "لعبه", "اللعبه", "حق", "حقت", "لي", "اسمه",
    ];
    // A name in quotes may hold any word, "to" as well
    let quoted = goal.split('"').nth(1).map(str::trim).filter(|q| !q.is_empty());
    let plain = quoted.map(|q| goal.replacen(&format!("\"{q}\""), "quotedname", 1));
    let t = words(plain.as_deref().unwrap_or(goal));
    let first = t.first()?.norm.as_str();
    if matches!(first, "how" | "why" | "what" | "did" | "when" | "كيف" | "ليش" | "وش" | "متي") {
        return None;
    }
    let start = t.iter().position(|w| COPY.contains(&w.norm.as_str()))?;
    // "Open the file explorer, go to the downloads folder and copy ...": the way there is not needed
    let earlier = t[..start].iter().rev().find_map(|w| place(&w.norm));
    if start > 5 && earlier.is_none() && !t[..start].iter().any(|w| w.norm == "explorer") {
        return None;
    }
    // Other work before or after it: a command of ten steps was once called done when only the file had been copied
    let other = |w: &str| {
        matches!(
            w,
            "tab" | "browser" | "search" | "youtube" | "play" | "type" | "write" | "close" | "click" | "google" | "song" | "video" | "ابحث" | "شغل" | "اكتب" | "سكر" | "اضغط" | "تبويب" | "يوتيوب" | "اليوتيوب"
        )
    };
    if quoted.is_none() && t[..start].iter().any(|w| other(&w.norm)) || t[start + 1..].iter().any(|w| matches!(w.norm.as_str(), "open" | "search" | "play" | "افتح" | "وافتح" | "ابحث" | "شغل" | "وشغل")) {
        return None;
    }
    let stop = t[start + 1..].iter().position(|w| END.contains(&w.norm.as_str()) || pastes(&w.norm)).map_or(t.len(), |p| p + start + 1);
    let (mut from, mut to) = (earlier, None);
    let mut way = "";
    let mut pasting = false;
    for w in &t[stop..] {
        let w = w.norm.as_str();
        pasting |= pastes(w);
        if matches!(w, "from" | "in" | "inside" | "to" | "into" | "on" | "من" | "في" | "الي" | "علي") {
            way = w;
        }
        let Some(p) = place(w) else { continue };
        let source = way == "from" || way == "من" || !pasting && p != Place::Desktop && matches!(way, "in" | "inside" | "on" | "في" | "علي");
        *(if source { &mut from } else { &mut to }) = Some(p);
    }
    let said: Vec<&str> = t[start + 1..stop].iter().map(|w| w.norm.as_str()).collect();
    let sure = from.is_some() || to.is_some() || said.iter().any(|w| FILE.contains(w));
    if let (Some(q), true) = (quoted, said.contains(&"quotedname")) {
        return Some(Copy { name: q.to_string(), from, to, sure });
    }
    let name: Vec<&str> = t[start + 1..stop].iter().filter(|w| !FILLER.contains(&w.norm.as_str()) && !FILE.contains(&w.norm.as_str())).map(|w| w.orig.as_str()).collect();
    // "Copy it", "copy the link": not a file by name
    let vague = |n: &str| {
        matches!(
            n.to_lowercase().as_str(),
            "it" | "them" | "link" | "url" | "address" | "text" | "all" | "everything" | "line" | "name" | "path" | "don't" | "dont" | "not" | "open" | "الرابط" | "النص" | "الكل" | "هذا" | "هذي" | "السطر"
        )
    };
    (!name.is_empty() && name.len() <= 6 && !name.iter().any(|n| vague(n))).then(|| Copy { name: name.join(" "), from, to, sure })
}

/// The folder whose window has this title: "Downloads - File Explorer".
pub fn shown_in(title: &str) -> Option<Place> {
    let explorer = title.ends_with("File Explorer") || title.ends_with("مستكشف الملفات") || title.split_whitespace().count() == 1;
    words(title).first().and_then(|w| place(&w.norm)).filter(|_| explorer)
}

/// "Paste it on the desktop", said some time after the copying.
pub fn parse_paste(goal: &str) -> Option<Place> {
    let t = words(goal);
    let filler = |w: &str| {
        matches!(
            w,
            "it" | "that" | "this" | "the" | "file" | "folder" | "icon" | "on" | "in" | "into" | "to" | "my" | "now" | "and" | "ok" | "okay" | "please" | "uh" | "um" | "في" | "علي" | "سطح" | "الحين" | "طيب" | "مجلد"
        )
    };
    let only = t.iter().all(|w| pastes(&w.norm) || filler(&w.norm) || place(&w.norm).is_some());
    (only && t.iter().any(|w| pastes(&w.norm))).then(|| t.iter().rev().find_map(|w| place(&w.norm))).flatten()
}

/// The file copied last, and the number the clipboard had then: with another one the user has copied something else.
static COPIED: std::sync::Mutex<Option<(u32, PathBuf)>> = std::sync::Mutex::new(None);

/// Puts the file itself on the clipboard, as Ctrl+C in the file explorer does.
pub fn to_clipboard(path: &Path) -> bool {
    let dry = cfg!(debug_assertions) && std::env::var_os("SKYRUST_DRY_RUN").is_some();
    if !dry && !crate::page::set_clipboard_file(path) {
        return false;
    }
    *COPIED.lock().unwrap() = Some((crate::page::clipboard_number(), path.to_path_buf()));
    true
}

pub fn copied() -> Option<PathBuf> {
    COPIED.lock().unwrap().clone().filter(|c| c.0 == crate::page::clipboard_number() && c.1.exists()).map(|c| c.1)
}
#[derive(Debug, Clone)]
pub struct Found {
    pub name: String,
    pub path: PathBuf,
}

fn read(dir: &Path, deep: u8, only_links: bool, out: &mut Vec<Found>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let is_dir = path.is_dir();
        if is_dir && deep > 0 {
            read(&path, deep - 1, only_links, out);
        }
        let link = path.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk") || x.eq_ignore_ascii_case("url"));
        let name = if is_dir { path.file_name() } else { path.file_stem() };
        let Some(name) = name.map(|n| n.to_string_lossy().to_string()) else { continue };
        if (only_links && !link) || name.starts_with('.') || name.eq_ignore_ascii_case("desktop") && !is_dir {
            continue;
        }
        out.push(Found { name, path });
    }
}

/// Everything that can be named: files on the desktop, in downloads and documents, and the programs of the Start menu.
pub fn all() -> Vec<Found> {
    let mut out = Vec::new();
    for id in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop, &FOLDERID_Downloads, &FOLDERID_Documents] {
        if let Some(d) = known(id) {
            read(&d, 0, false, &mut out);
        }
    }
    for id in [&FOLDERID_Programs, &FOLDERID_CommonPrograms] {
        if let Some(d) = known(id) {
            read(&d, 3, true, &mut out);
        }
    }
    out
}

/// "It is in the downloads folder", "في مجلد اسمه الألعاب": the folder of this PC that is meant.
pub fn place_said(text: &str) -> Option<(String, PathBuf)> {
    let t: Vec<String> = words(text).into_iter().map(|w| w.norm).collect();
    if t.is_empty() || t.len() > 18 {
        return None;
    }
    let mut dirs: Vec<Found> = Vec::new();
    for id in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop, &FOLDERID_Downloads, &FOLDERID_Documents] {
        if let Some(d) = known(id) {
            read(&d, 1, false, &mut dirs);
        }
    }
    for drive in 'C'..='Z' {
        let root = PathBuf::from(format!("{drive}:\\"));
        if root.is_dir() {
            read(&root, 0, false, &mut dirs);
        }
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(d) = std::env::var_os(var) {
            read(Path::new(&d), 0, false, &mut dirs);
        }
    }
    let named: Vec<(String, PathBuf)> = dirs.into_iter().filter(|d| d.path.is_dir()).map(|d| (d.name, d.path)).collect();
    // The most exact name wins; one of the folders of Windows only counts when no other is named
    folder_named(&t, &named).or_else(|| {
        t.iter().find_map(|w| {
            if matches!(w.as_str(), "desktop" | "المكتب") {
                return Some(("Desktop".to_string(), Place::Desktop.folder()?));
            }
            let w = w.strip_prefix("بال").map_or(w.clone(), |r| format!("ال{r}"));
            folder_to_open(&format!("open the {w} folder")).filter(|_| w != "folder").map(|f| (w.clone(), f.2))
        })
    })
}

fn folder_named(t: &[String], all: &[(String, PathBuf)]) -> Option<(String, PathBuf)> {
    // "A folder called X", or its whole name of at least two words
    let after = t.iter().position(|w| matches!(w.as_str(), "called" | "named" | "name" | "اسمه" | "اسمها")).map(|i| i + 1);
    let beside = |i: usize, n: usize| {
        let folder = |w: Option<&String>| w.is_some_and(|w| matches!(w.as_str(), "folder" | "مجلد" | "المجلد" | "directory"));
        folder(t.get(i + n)) || i > 0 && folder(t.get(i - 1)) || after == Some(i) || after.is_some_and(|a| a + 1 == i && t[a] == "is")
    };
    let mut best: Option<(usize, &(String, PathBuf))> = None;
    for f in all {
        let name: Vec<String> = words(&f.0.replace(['-', '_', '.', '(', ')'], " ")).into_iter().map(|w| w.norm).collect();
        let n = name.len();
        if n == 0 || n > t.len() {
            continue;
        }
        let there = (0..=t.len() - n).any(|i| t[i..i + n] == name[..] && beside(i, n));
        if there && best.is_none_or(|b| n > b.0) {
            best = Some((n, f));
        }
    }
    best.map(|b| b.1.clone())
}

/// What starts the program of that name in a folder and those in it.
pub fn in_folder(dir: &Path, name: &str) -> Vec<Found> {
    let mut l = Vec::new();
    read(dir, 2, false, &mut l);
    l.retain(|f| f.path.extension().is_some_and(|x| ["lnk", "url", "exe"].iter().any(|e| x.eq_ignore_ascii_case(e))) && !removes(&f.name));
    let exact = fitting(&l, name);
    if !exact.is_empty() {
        return exact;
    }
    let names: Vec<String> = l.iter().map(|f| f.name.clone()).collect();
    let close = crate::sound::best(name, &names).map(|b| b.1).filter(|n| crate::sound::score(name, n) >= 0.7);
    l.into_iter().filter(|f| Some(&f.name) == close.as_ref()).collect()
}

/// "Uninstall Hytale Launcher" is never what somebody wants opened.
fn removes(name: &str) -> bool {
    let low = name.to_lowercase();
    ["uninstall", "unins0", "remove ", "إلغاء تثبيت", "الغاء تثبيت", "إزالة"].iter().any(|b| low.contains(b))
}

/// What starts a program: the shortcuts and programs on the desktop and in the Start menu of this PC.
pub fn starters() -> Vec<Found> {
    let mut l = all();
    l.retain(|f| f.path.extension().is_some_and(|x| ["lnk", "url", "exe"].iter().any(|e| x.eq_ignore_ascii_case(e))) && !removes(&f.name));
    l
}

/// The folders that lie on the desktop of this PC.
pub fn desktop_folders() -> Vec<String> {
    let mut l = Vec::new();
    if let Some(d) = Place::Desktop.folder() {
        read(&d, 0, false, &mut l);
    }
    l.into_iter().filter(|f| f.path.is_dir()).map(|f| f.name).collect()
}

/// Those whose name has every word of `name`; an exact name wins alone.
pub fn fitting(all: &[Found], name: &str) -> Vec<Found> {
    let norm = |s: &str| words(&s.replace(['-', '_', '.', '(', ')'], " ")).into_iter().map(|w| w.norm).collect::<Vec<_>>();
    let want = norm(name);
    if want.is_empty() {
        return Vec::new();
    }
    let exact: Vec<Found> = all.iter().filter(|f| norm(&f.name) == want).cloned().collect();
    let list: Vec<Found> = if exact.is_empty() { all.iter().filter(|f| { let have = norm(&f.name); want.iter().all(|w| have.contains(w)) }).cloned().collect() } else { exact };
    // "Legacy launcher" is written LegacyLauncher
    let joined = want.concat();
    let list = if list.is_empty() && joined.chars().count() >= 4 { all.iter().filter(|f| norm(&f.name).concat().contains(&joined)).cloned().collect() } else { list };
    // The same program twice: once in the Start menu, once elsewhere
    let mut seen: Vec<String> = Vec::new();
    list.into_iter().filter(|f| { let n = f.name.to_lowercase(); let new = !seen.contains(&n); seen.push(n); new }).collect()
}

/// A copy beside whatever is already there; nothing is ever replaced.
pub fn copy_to(from: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    let stem = from.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let ext = from.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut to = dir.join(from.file_name().unwrap_or_default());
    for n in 2..100 {
        if !to.exists() {
            break;
        }
        to = dir.join(format!("{stem} ({n}){ext}"));
    }
    if !crate::only::may_leave() {
        return Err(std::io::Error::other("only one program is allowed"));
    }
    if to.exists() || to.starts_with(from) {
        return Err(std::io::Error::other("no free name"));
    }
    if cfg!(debug_assertions) && std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        return Ok(to);
    }
    put(from, &to)?;
    Ok(to)
}

fn put(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_dir() {
        return std::fs::copy(from, to).map(|_| ());
    }
    std::fs::create_dir(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        put(&e.path(), &to.join(e.file_name()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn told_where_it_is() {
        let t = |s: &str| words(s).into_iter().map(|w| w.norm).collect::<Vec<_>>();
        let all: Vec<(String, PathBuf)> = ["tools", "my tools", "games", "is"].iter().map(|n| (n.to_string(), PathBuf::from(n))).collect();
        let of = |s: &str| folder_named(&t(s), &all).map(|f| f.0);
        assert_eq!(of("it is in the folder my tools").as_deref(), Some("my tools"));
        assert_eq!(of("the app is in a folder called games").as_deref(), Some("games"));
        assert_eq!(of("في مجلد اسمه games").as_deref(), Some("games"));
        assert_eq!((of("I play games"), of("it is here")), (None, None));
        let downloads = known(&FOLDERID_Downloads);
        for s in ["it is in the downloads folder", "التطبيق في مجلد التحميلات", "موجود بالتنزيلات"] {
            assert_eq!(place_said(s).map(|p| p.1), downloads, "{s}");
        }
        assert!(place_said("why did you stop").is_none());

        let dir = std::env::temp_dir().join(format!("skyrust_in_folder_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        for f in ["inner/AnyDesk.exe", "Uninstall AnyDesk.exe", "notes.txt"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let l = in_folder(&dir, "any desk");
        assert_eq!(l.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["AnyDesk"]);
        assert!(in_folder(&dir, "Photoshop").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_that_uninstalls() {
        assert!(removes("Uninstall Hytale Launcher") && removes("unins000") && removes("إلغاء تثبيت ستيم") && !removes("Hytale Launcher"));
        assert!(starters().iter().all(|f| !f.name.to_lowercase().contains("uninstall")));
    }

    #[test]
    fn copies_are_understood() {
        let p = |g: &str| parse(g).and_then(|c| c.to.map(|to| (c.name.to_lowercase(), to)));
        let c = |g: &str| parse(g).map(|c| (c.name.to_lowercase(), c.from, c.to));
        let (desk, down) = (Some(Place::Desktop), Some(Place::Downloads));
        // Said by the user on one day: every one of them opened the file or put it into the wrong place
        for (g, from, to) in [
            ("Copy the Minecraft icon", None, None),
            ("Copy the Minecraft UH Icon", None, None),
            ("Copy the Minecraft icon in the uh downloads folder", down, None),
            ("copy the minecraft icon from the downloads folder to the desktop", down, desk),
            ("copy the minecraft file in downloads and paste it in the desktop", down, desk),
            ("Open file X uploader and go to the downloads folder and copy the Minecraft icon and paste it to the desktop", down, desk),
            ("انسخ ملف minecraft من التنزيلات", down, None),
        ] {
            assert_eq!(c(g), Some(("minecraft".into(), from, to)), "{g}");
        }
        assert_eq!((shown_in("Downloads - File Explorer"), shown_in("Downloads"), shown_in("Download Discord - Google Chrome")), (down, down, None));
        assert!(!parse("copy hello").unwrap().sure && parse("copy the file \"how to win\"").unwrap().name == "how to win");
        for g in ["No I said copy don't open it", "how do I copy the file to the desktop", "copy the first line", "copy the file name"] {
            assert_eq!(parse(g), None, "{g}");
        }
        assert_eq!((parse_paste("paste it on the desktop"), parse_paste("الصقه في سطح المكتب")), (desk, desk));
        assert_eq!((parse_paste("paste it"), parse_paste("paste the link in the desktop chat")), (None, None));
        assert_eq!(p("Copy the Minecraft icon and paste it on the desktop"), Some(("minecraft".into(), Place::Desktop)));
        assert_eq!(p("can you copy the Legacy Launcher to my desktop"), Some(("legacy launcher".into(), Place::Desktop)));
        assert_eq!(p("copy \"Tom and Jerry\" to the desktop"), Some(("tom and jerry".into(), Place::Desktop)));
        assert_eq!(p("انسخ ايقونة تطبيق ماينكرافت والصقها في سطح المكتب"), Some(("ماينكرافت".into(), Place::Desktop)));
        for g in ["copy this", "copy the link and paste it in the comment", "copy it to the desktop", "open the desktop"] {
            assert_eq!(p(g), None, "{g}");
        }
    }

    #[test]
    fn nothing_is_replaced() {
        let dir = std::env::temp_dir().join(format!("skyrust_copy_{}", std::process::id()));
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("Game Launcher.exe"), "new").unwrap();
        std::fs::write(b.join("Game Launcher.exe"), "old").unwrap();
        let mut all = Vec::new();
        read(&a, 0, false, &mut all);
        let one = fitting(&all, "launcher");
        assert_eq!(one.len(), 1);
        assert!(fitting(&all, "minecraft").is_empty());
        assert_eq!(fitting(&all, "gamelauncher").len(), 1);
        let made = copy_to(&one[0].path, &b).unwrap();
        assert!(made.ends_with("Game Launcher (2).exe"));
        assert_eq!(std::fs::read_to_string(b.join("Game Launcher.exe")).unwrap(), "old");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
