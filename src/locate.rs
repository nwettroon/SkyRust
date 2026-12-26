//! "Search for the folder V on my device": looked for among the files of this PC. It used to be a Google search.

use crate::files::Found;
use crate::intent::words;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Any,
    Folder,
    File,
    App,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Wanted {
    /// Empty when no name was said.
    pub name: String,
    pub kind: Kind,
}

const SEEKS: &[&str] = &["search", "find", "look", "locate", "ابحث", "دور", "ادور", "تدور", "تبحث", "لقي", "القي", "تلقي", "حصل", "وين", "where"];
const FOLDER: &[&str] = &["folder", "folders", "directory", "مجلد", "المجلد", "فولدر", "الفولدر"];
const FILE: &[&str] = &["file", "files", "document", "ملف", "الملف", "ملفات", "الملفات"];
const APP: &[&str] = &["app", "application", "program", "تطبيق", "التطبيق", "برنامج", "البرنامج"];
const DEVICE: &[&str] = &["device", "computer", "pc", "laptop", "جهازي", "الجهاز", "بجهازي", "بالجهاز", "الكمبيوتر", "كمبيوتري", "بالكمبيوتر", "اللابتوب", "ملفاتي"];
/// Somewhere else is meant, or more than this one thing.
const ELSEWHERE: &[&str] = &[
    "google", "youtube", "internet", "web", "online", "website", "site", "page", "browser", "chrome", "steam", "store", "video", "videos", "song", "open", "close", "click", "play", "type", "write", "copy",
    "delete", "then", "change", "remove", "download", "install", "قوقل", "جوجل", "بقوقل", "يوتيوب", "اليوتيوب", "باليوتيوب", "النت", "الانترنت", "الموقع", "الصفحه", "افتح", "وافتح", "سكر", "شغل", "احذف", "انسخ", "حمل", "ثم",
    "بعدين",
];
const SMALL: &[&str] = &[
    "the", "a", "an", "my", "this", "for", "me", "in", "on", "and", "at", "inside", "of", "is", "it", "to", "i", "want", "you", "can", "could", "please", "now", "uh", "um", "ok", "okay", "no", "called", "named",
    "name", "that", "whole", "all", "عن", "لي", "في", "علي", "من", "اسمه", "اسمها", "باسم", "ابيك", "ابغاك", "ابغي", "ابي", "الحين", "طيب", "ممكن", "كل", "هو", "هذا", "و",
];

pub fn parse(goal: &str) -> Option<Wanted> {
    let quoted = goal.split('"').nth(1).map(str::trim).filter(|q| !q.is_empty()).map(str::to_string);
    let t = words(goal);
    let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.norm.as_str()));
    let kind = if has(FOLDER) { Kind::Folder } else if has(APP) { Kind::App } else if has(FILE) { Kind::File } else { Kind::Any };
    let here = has(DEVICE);
    if !has(SEEKS) || has(ELSEWHERE) || !(here || matches!(kind, Kind::Folder | Kind::File | Kind::App)) || t.len() > 16 {
        return None;
    }
    // "Search the device manager", "how do I find my computer's name": only what begins with looking for something
    let at = t.iter().position(|w| SEEKS.contains(&w.norm.as_str()))?;
    if t[..at].iter().any(|w| !SMALL.contains(&w.norm.as_str())) {
        return None;
    }
    let called = t.iter().position(|w| matches!(w.norm.as_str(), "called" | "named" | "اسمه" | "اسمها" | "باسم"));
    let known = |w: &str| [SEEKS, FOLDER, FILE, APP, DEVICE, SMALL].iter().any(|l| l.contains(&w));
    let mut name: Vec<&str> = Vec::new();
    if let Some(c) = called {
        // Up to "on my device"
        let end = t.iter().rposition(|w| DEVICE.contains(&w.norm.as_str())).filter(|d| *d > c).unwrap_or(t.len());
        name = t[c + 1..end].iter().map(|w| w.orig.as_str()).collect();
        while name.len() > 1 && name.last().is_some_and(|w| ["in", "on", "my", "the", "and", "this", "في", "من", "علي"].contains(&w.to_lowercase().as_str())) {
            name.pop();
        }
    }
    if name.is_empty() {
        name = t.iter().filter(|w| !known(&w.norm)).map(|w| w.orig.as_str()).collect();
    }
    // "Where is my computer" has no name in it, and neither a folder nor a file
    if name.is_empty() && quoted.is_none() && kind == Kind::Any {
        return None;
    }
    Some(Wanted { name: quoted.unwrap_or_else(|| name.join(" ")), kind })
}

fn skipped(name: &str) -> bool {
    let low = name.to_lowercase();
    low.starts_with('.') || low.starts_with('$') || ["windows", "appdata", "programdata", "node_modules", "target", "__pycache__", "system volume information", "recovery", "windowsapps"].contains(&low.as_str())
}

/// The folders to look through: the user's own first, then the drives.
fn roots() -> Vec<PathBuf> {
    let mut l: Vec<PathBuf> = [crate::files::Place::Desktop, crate::files::Place::Downloads, crate::files::Place::Documents].iter().filter_map(|p| p.folder()).collect();
    l.extend(std::env::var_os("USERPROFILE").map(PathBuf::from));
    l.extend(('C'..='Z').map(|d| PathBuf::from(format!("{d}:\\"))).filter(|p| p.is_dir()));
    l
}

fn plain(s: &str) -> Vec<String> {
    words(&s.replace(['-', '_', '.', '(', ')', '[', ']'], " ")).into_iter().map(|w| w.norm).collect()
}

/// How well a name fits: 3 the same, 2 every word is there, 1 contained in it.
fn fits(name: &str, want: &[String]) -> u8 {
    let have = plain(name);
    // Called "V" is not "!v"
    if want.concat().chars().count() <= 2 {
        return if name.to_lowercase() == want.join(" ") { 3 } else { 0 };
    }
    if have == want {
        3
    } else if want.iter().all(|w| have.contains(w)) {
        2
    } else {
        let joined = want.concat();
        u8::from(joined.chars().count() >= 4 && have.concat().contains(&joined))
    }
}

/// Everything of that name, the best first. Level by level, so what lies near comes before the time is over. Blocking.
pub fn find_in(roots: &[PathBuf], wanted: &Wanted, limit: Duration) -> Vec<Found> {
    let started = Instant::now();
    let want = plain(&wanted.name);
    if want.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(u8, usize, Found)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut open: VecDeque<(PathBuf, usize)> = roots.iter().map(|r| (r.clone(), 0)).collect();
    while let Some((dir, deep)) = open.pop_front() {
        if started.elapsed() > limit {
            break;
        }
        if !seen.insert(dir.clone()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(kind) = e.file_type() else { continue };
            let file = e.file_name().to_string_lossy().to_string();
            if skipped(&file) {
                continue;
            }
            let path = e.path();
            // Links to folders lead in circles
            if kind.is_dir() && !kind.is_symlink() && deep < 7 {
                open.push_back((path.clone(), deep + 1));
            }
            let starts = path.extension().is_some_and(|x| ["exe", "lnk", "url"].iter().any(|k| x.eq_ignore_ascii_case(k)));
            let right = match wanted.kind {
                Kind::Any => true,
                Kind::Folder => kind.is_dir(),
                Kind::File => !kind.is_dir(),
                Kind::App => starts,
            };
            if !right {
                continue;
            }
            let stem = if kind.is_dir() { file.clone() } else { Path::new(&file).file_stem().map_or(file.clone(), |s| s.to_string_lossy().to_string()) };
            let fit = fits(&stem, &want).max(fits(&file, &want));
            if fit > 0 && !out.iter().any(|o| o.2.path == path) {
                out.push((fit, deep, Found { name: stem, path }));
            }
        }
    }
    // An exact name leaves no question about the others
    let best = out.iter().map(|o| o.0).max().unwrap_or(0);
    out.retain(|o| if best == 3 { o.0 == 3 } else { true });
    out.sort_by_key(|o| (3 - o.0, o.1));
    out.truncate(50);
    out.into_iter().map(|o| o.2).collect()
}

pub fn find(wanted: &Wanted) -> Vec<Found> {
    find_in(&roots(), wanted, Duration::from_secs(5))
}

/// Shows a thing in the file explorer: a folder is opened, a file is marked in its folder and never started.
pub fn show(path: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    if std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        return true;
    }
    let mut c = std::process::Command::new("explorer.exe");
    if path.is_dir() {
        c.arg(path);
    } else {
        c.raw_arg(format!("/select,\"{}\"", path.display()));
    }
    c.spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looked_for_on_this_pc() {
        for (said, name, kind) in [
            ("Search for the folder V and my device", "V", Kind::Folder),
            ("Search search for the for the folder V", "V", Kind::Folder),
            ("Search and my device for any disk", "any disk", Kind::Any),
            ("find me the only disk app on my device", "only disk", Kind::App),
            ("find the app that called any disk", "any disk", Kind::App),
            ("find the file called my report on my computer", "my report", Kind::File),
            ("find me the folder", "", Kind::Folder),
            ("ابحث في جهازي عن مجلد الصور القديمة", "الصور القديمة", Kind::Folder),
            ("دور لي ملف اسمه تقرير", "تقرير", Kind::File),
        ] {
            assert_eq!(parse(said), Some(Wanted { name: name.into(), kind }), "{said}");
        }
        for said in [
            "search google for my computer", "search for cats", "find a video about folders", "open the folder V", "look at this", "search for the folder V and open it", "how do I find a file", "find the word folder on this page",
            "where is my computer",
        ] {
            assert_eq!(parse(said), None, "{said}");
        }
    }

    #[test]
    fn found_by_its_name() {
        let dir = std::env::temp_dir().join(format!("skyrust_locate_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("one/V")).unwrap();
        std::fs::create_dir_all(dir.join("Videos")).unwrap();
        std::fs::write(dir.join("one/AnyDesk.exe"), "x").unwrap();
        std::fs::write(dir.join("one/v.txt"), "x").unwrap();
        let of = |n: &str, kind| find_in(std::slice::from_ref(&dir), &Wanted { name: n.into(), kind }, Duration::from_secs(5)).into_iter().map(|f| f.path.file_name().unwrap().to_string_lossy().to_string()).collect::<Vec<_>>();
        assert_eq!(of("v", Kind::Folder), ["V"]);
        assert_eq!(of("any desk", Kind::App), ["AnyDesk.exe"]);
        assert_eq!(of("v", Kind::File), ["v.txt"]);
        assert!(of("nothing", Kind::Any).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}