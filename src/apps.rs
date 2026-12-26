//! The programs of this PC by name. Typing a name into the Start menu and pressing Enter opened
//! whatever came first: asked for a drawing program it could start Photoshop.

use crate::intent::words;
use std::os::windows::process::CommandExt;
use std::process::Command;

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub name: String,
    id: String,
}

/// Every name that can be opened.
pub fn names() -> Vec<String> {
    list().into_iter().filter(|a| useful(a)).map(|a| a.name.trim_matches(|c: char| !c.is_alphanumeric()).to_string()).collect()
}

fn useful(a: &App) -> bool {
    let low = a.name.to_lowercase();
    !["uninstall", "readme", "help", "إلغاء تثبيت", "الغاء تثبيت"].iter().any(|b| low.contains(b))
}

/// Asking Windows takes a second, and programs are rarely installed in between.
fn list() -> Vec<App> {
    static KNOWN: std::sync::Mutex<Option<(std::time::Instant, Vec<App>)>> = std::sync::Mutex::new(None);
    let mut known = KNOWN.lock().unwrap();
    if let Some((at, l)) = known.as_ref() {
        if at.elapsed().as_secs() < 300 && !l.is_empty() {
            return l.clone();
        }
    }
    let l = ask_windows();
    *known = Some((std::time::Instant::now(), l.clone()));
    l
}

fn ask_windows() -> Vec<App> {
    let ask = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-StartApps | % { $_.Name + \"`t\" + $_.AppID }";
    let out = Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", ask]).creation_flags(0x0800_0000).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    text.lines()
        .filter_map(|l| l.trim_start_matches('\u{feff}').split_once('\t'))
        .map(|(n, i)| App { name: n.trim().to_string(), id: i.trim().to_string() })
        .collect()
}

fn plain(text: &str) -> Vec<String> {
    const EXTRA: &[&str] = &["the", "a", "app", "application", "program", "برنامج", "تطبيق", "البرنامج", "التطبيق", "microsoft"];
    // Windows hides direction marks in some names: "الرسام" was not found because of them
    let text: String = text.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    words(&text)
        .into_iter()
        .map(|w| w.norm)
        .filter(|w| !EXTRA.contains(&w.as_str()))
        .map(|w| w.strip_prefix("ال").filter(|r| r.chars().count() > 2).unwrap_or(&w).to_string())
        .collect()
}

/// The programs meant by a name; several when it is not clear which.
fn matching(name: &str, all: &[App]) -> Vec<App> {
    let want = plain(name);
    if want.is_empty() {
        return Vec::new();
    }
    let (mut exact, mut near) = (Vec::new(), Vec::new());
    for a in all.iter().filter(|a| useful(a)) {
        let has = plain(&a.name);
        if has == want || has.concat() == want.concat() {
            exact.push(a.clone());
        } else if want.iter().all(|w| has.contains(w)) {
            near.push(a.clone());
        }
    }
    let mut found = if exact.is_empty() { near } else { exact };
    found.dedup_by(|a, b| a.name == b.name);
    found
}

/// Blocking, about a second.
pub fn find(name: &str) -> Vec<App> {
    matching(name, &list())
}

pub fn open(app: &App) -> bool {
    if cfg!(debug_assertions) && std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        return true;
    }
    crate::only::may_leave() && Command::new("explorer.exe").arg(format!("shell:AppsFolder\\{}", app.id)).spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_program_of_that_name() {
        let all: Vec<App> = ["Adobe Photoshop 2025", "الرسام", "Paint", "Visual Studio Code", "Visual Studio 2022", "Uninstall Steam", "Steam"]
            .iter()
            .map(|n| App { name: n.to_string(), id: n.to_string() })
            .collect();
        let names = |q: &str| matching(q, &all).into_iter().map(|a| a.name).collect::<Vec<_>>();
        assert_eq!(names("paint"), ["Paint"]);
        assert_eq!(names("رسام"), ["الرسام"]);
        assert_eq!(names("photoshop"), ["Adobe Photoshop 2025"]);
        assert_eq!(names("steam"), ["Steam"]);
        assert_eq!(matching("الرسام", &[App { name: "\u{200e}\u{200e}الرسام".into(), id: "p".into() }]).len(), 1);
        assert_eq!(names("visual studio").len(), 2);
        assert!(names("drawing program").is_empty() && names("").is_empty() && names("the program").is_empty());
    }
}