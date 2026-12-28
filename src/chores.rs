//! Work on files and on the computer as a whole that Windows does itself: no clicking through folders for it.
//! What deletes something or ends the user's session is only described here; `agent/chores.rs` asks before it.

use crate::files::Found;
use crate::intent::words;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Power {
    Off,
    Restart,
}

/// When something is to happen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum When {
    In(Duration),
    /// Hour and minute. `true`: said without morning or evening, so the next of both counts.
    At(u32, u32, bool),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Chore {
    NewFolder { name: String, place: Option<String> },
    Rename { from: String, to: String },
    Zip(String),
    Screenshot,
    Timer { when: When, about: String },
    TimerOff,
    /// Of this drive, or of all.
    Disk(Option<char>),
    Wallpaper(String),
    Trash(String),
    EmptyBin,
    Power(Power, Option<When>),
    PowerCancel,
}

pub const STEPS: &[&str] = &[
    "new_folder", "rename_file", "zip_file", "delete_file", "empty_bin", "set_wallpaper", "screenshot", "disk_space", "timer", "timer_off", "shut_down",
];

fn bare(s: &str) -> String {
    s.trim().trim_matches(['"', '\'', '«', '»', '“', '”']).trim().to_string()
}

/// A step of the model as a chore. `None`: something is missing in it.
pub fn from_step(what: &str, text: &str) -> Option<Chore> {
    let text = text.trim();
    Some(match what {
        "new_folder" => {
            let cut = [" in ", " on ", " inside ", " في ", " على "].iter().filter_map(|w| text.rfind(w).map(|at| (at, w.len()))).max_by_key(|c| c.0);
            let (name, place) = match cut {
                Some((at, n)) => (&text[..at], Some(bare(&text[at + n..])).filter(|p| !p.is_empty())),
                None => (text, None),
            };
            Chore::NewFolder { name: file_name(&bare(name))?, place }
        }
        "rename_file" => {
            let (at, n) = [" to ", " -> ", " إلى ", " الى "].iter().filter_map(|w| text.rfind(w).map(|at| (at, w.len()))).max_by_key(|c| c.0)?;
            let from = bare(&text[..at]);
            Chore::Rename { from: Some(from).filter(|f| !f.is_empty())?, to: file_name(&bare(&text[at + n..]))? }
        }
        "zip_file" => Chore::Zip(Some(bare(text)).filter(|t| !t.is_empty())?),
        "delete_file" => Chore::Trash(Some(bare(text)).filter(|t| !t.is_empty())?),
        "set_wallpaper" => Chore::Wallpaper(Some(bare(text)).filter(|t| !t.is_empty())?),
        "empty_bin" => Chore::EmptyBin,
        "screenshot" => Chore::Screenshot,
        "timer_off" => Chore::TimerOff,
        "disk_space" => {
            let letter = |w: &str| (w.len() == 1).then(|| w.chars().next()).flatten().filter(|c| c.is_ascii_alphabetic()).map(|c| c.to_ascii_uppercase());
            Chore::Disk(text.split(|c: char| !c.is_alphanumeric()).find_map(letter))
        }
        "timer" => {
            let (time, about) = text.split_once('|').unwrap_or((text, ""));
            Chore::Timer { when: when(time)?, about: bare(about) }
        }
        "shut_down" => {
            let t: Vec<String> = words(text).into_iter().map(|w| w.norm).collect();
            let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.as_str()));
            if has(&["cancel", "stop", "no", "الغاء", "الغ"]) {
                return Some(Chore::PowerCancel);
            }
            // It would have been switched off instead
            if has(&["sleep", "hibernate", "lock", "logout", "نوم"]) {
                return None;
            }
            let kind = if has(&["restart", "reboot", "اعاده"]) { Power::Restart } else { Power::Off };
            let at = when(text);
            // A time was said and not understood: not at once then
            if at.is_none() && (t.iter().any(|w| crate::plan::number(w).is_some() && !matches!(w.as_str(), "a" | "an")) || has(&["in", "at", "after", "بعد"])) {
                return None;
            }
            Chore::Power(kind, at)
        }
        _ => return None,
    })
}

/// Only a name: nothing in it leads into another folder.
fn file_name(s: &str) -> Option<String> {
    let clean: String = s.chars().filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c)).take(100).collect();
    let clean = clean.trim().trim_end_matches(['.', ' ']).trim_start_matches('.').to_string();
    let stem = clean.split('.').next().unwrap_or_default().to_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit());
    (!clean.is_empty() && !device).then_some(clean)
}

/// "10 minutes", "an hour and a half", "نص ساعة": all of it added up. A number alone is no time.
pub fn duration(text: &str) -> Option<Duration> {
    let t: Vec<String> = words(text).into_iter().map(|w| w.norm).collect();
    let unit = |w: &str| {
        Some(match w {
            "second" | "seconds" | "sec" | "secs" | "s" | "ثانيه" | "ثواني" | "ثانية" => 1.0,
            "minute" | "minutes" | "min" | "mins" | "m" | "دقيقه" | "دقايق" | "دقائق" => 60.0,
            "hour" | "hours" | "h" | "hr" | "hrs" | "ساعه" | "ساعات" => 3600.0f64,
            _ => return None,
        })
    };
    let two = |w: &str| match w {
        "ساعتين" => Some(7200.0),
        "دقيقتين" => Some(120.0),
        "ثانيتين" => Some(2.0),
        _ => None,
    };
    let half = |w: &str| matches!(w, "half" | "نص" | "نصف");
    let (mut sum, mut n, mut halved, mut last) = (0.0f64, None::<f64>, false, None::<f64>);
    for w in &t {
        let w = w.as_str();
        // "10min" is one word
        let digits = w.chars().take_while(|c| c.is_ascii_digit()).count();
        let glued = (digits > 0 && digits < w.len()).then(|| unit(&w[digits..]).zip(w[..digits].parse::<f64>().ok())).flatten();
        if let Some((u, v)) = glued {
            sum += u * v;
            (n, halved, last) = (None, false, Some(u));
        } else if let Some(v) = two(w) {
            sum += v;
            last = Some(v / 2.0);
        } else if let Some(u) = unit(w) {
            sum += if halved { u * 0.5 } else { u * n.unwrap_or(1.0) };
            (n, halved, last) = (None, false, Some(u));
        } else if half(w) {
            halved = true;
        } else if w == "quarter" || w == "ربع" {
            sum += 900.0;
            (n, halved) = (None, false);
        } else if let Some(v) = more_numbers(w).or_else(|| crate::plan::number(w).map(f64::from)) {
            // "Twenty five"; "half an hour" is no whole one
            if !(halved && matches!(w, "a" | "an")) {
                n = Some(match n {
                    Some(tens) if tens >= 20.0 && tens % 10.0 == 0.0 && v < 10.0 => tens + v,
                    _ => v,
                });
            }
        }
    }
    // "An hour and a half"
    if halved {
        sum += last? * 0.5;
    }
    (sum >= 1.0 && sum <= 7.0 * 86_400.0).then(|| Duration::from_secs(sum as u64))
}

fn more_numbers(w: &str) -> Option<f64> {
    Some(match w {
        "eleven" => 11.0,
        "twelve" => 12.0,
        "thirteen" => 13.0,
        "fourteen" => 14.0,
        "sixteen" => 16.0,
        "seventeen" => 17.0,
        "eighteen" => 18.0,
        "nineteen" => 19.0,
        _ => return None,
    })
}

/// "21:00", "9 pm", "at 7:30", or how long from now.
pub fn when(text: &str) -> Option<When> {
    let low = text.to_lowercase().replace("p.m.", "pm").replace("a.m.", "am");
    let evening = ["pm", "evening", "tonight", "afternoon", "مساء", "العصر", "الليل"].iter().any(|w| low.contains(w));
    let morning = !evening && (low.split(|c: char| !c.is_alphabetic()).any(|w| w == "am") || low.contains("morning") || low.contains("صباح"));
    let clock = |h: u32, m: u32| {
        let open = h >= 1 && h <= 12 && !evening && !morning;
        let h = match h {
            12 if morning => 0,
            1..=11 if evening => h + 12,
            h => h,
        };
        (h < 24 && m < 60).then_some(When::At(h, m, open))
    };
    for part in low.split_whitespace() {
        if let Some((h, m)) = part.split_once(':') {
            let digits = |s: &str| s.chars().take_while(char::is_ascii_digit).collect::<String>();
            if let (Ok(hour), Ok(min)) = (h.trim_start_matches(|c: char| !c.is_ascii_digit()).parse::<u32>(), digits(m).parse::<u32>()) {
                // "09:00" is written the way a clock with 24 hours shows it
                return match clock(hour, min)? {
                    When::At(h, m, true) if part.starts_with('0') => Some(When::At(h, m, false)),
                    at => Some(at),
                };
            }
        }
    }
    if let Some(d) = duration(&low) {
        return Some(When::In(d));
    }
    if evening || morning || low.trim_start().starts_with("at ") {
        let spaced = low.replace("pm", " pm").replace("am", " am");
        let n = words(&spaced).into_iter().find_map(|w| more_numbers(&w.norm).or_else(|| crate::plan::number(&w.norm).filter(|_| !matches!(w.norm.as_str(), "a" | "an")).map(f64::from)))?;
        return clock(n as u32, 0);
    }
    None
}

/// Seconds since midnight here and now.
fn now_of_day() -> u32 {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    t.wHour as u32 * 3600 + t.wMinute as u32 * 60 + t.wSecond as u32
}

fn until_at(when: When, now: u32) -> Duration {
    const DAY: u32 = 86_400;
    match when {
        When::In(d) => d,
        When::At(h, m, open) => {
            let away = |h: u32| match ((h % 24) * 3600 + m * 60 + DAY - now % DAY) % DAY {
                0 => DAY,
                n => n,
            };
            Duration::from_secs(if open { away(h).min(away(h + 12)) } else { away(h) } as u64)
        }
    }
}

pub fn until(when: When) -> Duration {
    until_at(when, now_of_day())
}

/// The time of day it will be then, like 21:05.
pub fn clock_in(d: Duration) -> String {
    let s = (now_of_day() as u64 + d.as_secs()) % 86_400;
    format!("{}:{:02}", s / 3600, s % 3600 / 60)
}

pub fn spoken(d: Duration, arabic: bool) -> String {
    let s = d.as_secs();
    let parts = [(s / 3600, "ساعة", "hour"), (s % 3600 / 60, "دقيقة", "minute"), (s % 60, "ثانية", "second")];
    let l: Vec<String> = parts.iter().filter(|p| p.0 > 0).map(|p| if arabic { format!("{} {}", p.0, p.1) } else { format!("{} {}{}", p.0, p.2, if p.0 == 1 { "" } else { "s" }) }).collect();
    l.join(if arabic { " و" } else { " and " })
}

/// Trying the program out must not touch the user's files.
fn dry() -> bool {
    cfg!(debug_assertions) && std::env::var_os("SKYRUST_DRY_RUN").is_some()
}

fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain([0, 0]).collect()
}

/// The user's own files: what lies in the folders Windows made for them, and one level deeper.
pub fn mine() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for id in [&FOLDERID_Desktop, &FOLDERID_Downloads, &FOLDERID_Documents, &FOLDERID_Pictures, &FOLDERID_Videos, &FOLDERID_Music] {
        if let Some(d) = crate::files::known(id) {
            list(&d, 1, &mut out);
        }
    }
    out
}

fn list(dir: &Path, deep: u8, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let (path, Ok(kind)) = (e.path(), e.file_type()) else { continue };
        let name = e.file_name().to_string_lossy().to_lowercase();
        if name.starts_with('.') || name == "desktop.ini" || out.len() > 50_000 {
            continue;
        }
        if kind.is_dir() && !kind.is_symlink() && deep > 0 {
            list(&path, deep - 1, out);
        }
        out.push(path);
    }
}

/// Every file of that name, and whether the name is the very same. "report" can be a PDF and a Word file: both are given.
pub fn named(all: &[PathBuf], name: &str) -> (Vec<Found>, bool) {
    let norm = |s: &str| words(&s.replace(['-', '_', '.', '(', ')'], " ")).into_iter().map(|w| w.norm).collect::<Vec<_>>();
    let small = |w: &String| matches!(w.as_str(), "the" | "file" | "folder" | "my" | "picture" | "image" | "called" | "named" | "ملف" | "مجلد" | "صوره");
    let full = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let stem = |p: &Path| if p.is_dir() { full(p) } else { p.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() };
    let said = name.trim().to_lowercase();
    let found = |l: Vec<&PathBuf>| l.into_iter().map(|p| Found { name: full(p), path: p.clone() }).collect::<Vec<_>>();
    let same: Vec<&PathBuf> = all.iter().filter(|p| full(p).to_lowercase() == said).collect();
    if !same.is_empty() {
        return (found(same), true);
    }
    let (whole, core): (Vec<String>, Vec<String>) = (norm(name), norm(name).into_iter().filter(|w| !small(w)).collect());
    for want in [&whole, &core] {
        let same: Vec<&PathBuf> = all.iter().filter(|p| !want.is_empty() && (norm(&stem(p)) == *want || norm(&full(p)) == *want)).collect();
        if !same.is_empty() {
            return (found(same), true);
        }
    }
    if core.is_empty() {
        return (Vec::new(), false);
    }
    (found(all.iter().filter(|p| { let have = norm(&full(p)); core.iter().all(|w| have.contains(w)) }).collect()), false)
}

/// A name beside what is already there.
fn free(dir: &Path, stem: &str, ext: &str) -> Option<PathBuf> {
    (1..200).map(|n| dir.join(if n == 1 { format!("{stem}{ext}") } else { format!("{stem} ({n}){ext}") })).find(|p| !p.exists())
}

pub fn new_folder(dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let to = dir.join(name);
    if to.exists() {
        anyhow::bail!("«{name}» is already there");
    }
    if !dry() {
        std::fs::create_dir(&to)?;
    }
    Ok(to)
}

/// Keeps the ending of a file, and never takes the place of another one.
pub fn rename(from: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let ending = from.extension().filter(|_| !from.is_dir()).map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let name = if name.to_lowercase().ends_with(&ending.to_lowercase()) { name.to_string() } else { format!("{name}{ending}") };
    let to = from.with_file_name(&name);
    // Only other capital letters: the "other" file is this one
    let itself = to.to_string_lossy().to_lowercase() == from.to_string_lossy().to_lowercase();
    if to.exists() && !itself {
        anyhow::bail!("«{name}» is already there");
    }
    if !dry() {
        std::fs::rename(from, &to)?;
    }
    Ok(to)
}

/// Packs a file or folder beside itself. `stop` ends it, and nothing half done stays. Blocking.
pub fn zip(from: &Path, stop: impl Fn() -> bool) -> anyhow::Result<PathBuf> {
    use std::os::windows::process::CommandExt;
    // The names come in the environment, so that nothing in them is read as a command
    const SCRIPT: &str = "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.IO.Compression,System.IO.Compression.FileSystem; \
        $f=$env:SKY_FROM; $t=$env:SKY_TO; $u=[Text.Encoding]::UTF8; \
        if ([IO.Directory]::Exists($f)) { [IO.Compression.ZipFile]::CreateFromDirectory($f,$t,'Optimal',$true,$u) } \
        else { $z=[IO.Compression.ZipFile]::Open($t,'Create',$u); try { [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($z,$f,[IO.Path]::GetFileName($f),'Optimal') } finally { $z.Dispose() } }";
    let dir = from.parent().ok_or_else(|| anyhow::anyhow!("no folder"))?;
    let stem = if from.is_dir() { from.file_name() } else { from.file_stem() }.unwrap_or_default().to_string_lossy().to_string();
    let to = free(dir, &stem, ".zip").ok_or_else(|| anyhow::anyhow!("no free name"))?;
    if dry() {
        return Ok(to);
    }
    let mut child = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("SKY_FROM", from)
        .env("SKY_TO", &to)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()?;
    let ok = loop {
        if let Some(s) = child.try_wait()? {
            break s.success();
        }
        if stop() {
            let _ = child.kill();
            let _ = child.wait();
            break false;
        }
        std::thread::sleep(Duration::from_millis(80));
    };
    if !ok {
        let _ = std::fs::remove_file(&to);
        anyhow::bail!("it could not be packed");
    }
    Ok(to)
}

pub fn screenshot() -> anyhow::Result<PathBuf> {
    let dir = crate::files::known(&FOLDERID_Pictures).ok_or_else(|| anyhow::anyhow!("no pictures folder"))?.join("Screenshots");
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let name = format!("SkyRust {}-{:02}-{:02} {:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    if dry() {
        return Ok(dir.join(format!("{name}.jpg")));
    }
    std::fs::create_dir_all(&dir)?;
    let to = free(&dir, &name, ".jpg").ok_or_else(|| anyhow::anyhow!("no free name"))?;
    crate::screen::save_screen(&to)?;
    Ok(to)
}

/// Letter, free and whole size in GB of the drives built into this PC.
pub fn drives() -> Vec<(char, u64, u64)> {
    use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW};
    let mut out = Vec::new();
    for letter in 'A'..='Z' {
        let root = wide(Path::new(&format!("{letter}:\\")));
        let root = PCWSTR(root.as_ptr());
        let (mut free, mut all) = (0u64, 0u64);
        // Neither a network place nor a card reader without a card: they can keep one waiting
        if unsafe { GetDriveTypeW(root) == 3 && GetDiskFreeSpaceExW(root, Some(&mut free), Some(&mut all), None).is_ok() } {
            out.push((letter, free >> 30, all >> 30));
        }
    }
    out
}

pub fn is_picture(p: &Path) -> bool {
    p.extension().is_some_and(|x| ["jpg", "jpeg", "png", "bmp"].iter().any(|k| x.eq_ignore_ascii_case(k)))
}

pub fn wallpaper(p: &Path) -> anyhow::Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER};
    if dry() {
        return Ok(());
    }
    let mut name = wide(p);
    unsafe { SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, Some(name.as_mut_ptr() as *mut _), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE)? };
    Ok(())
}

/// Into the recycle bin. Where there is none, Windows asks the user before it is gone for good.
pub fn trash(p: &Path) -> anyhow::Result<()> {
    use windows::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW};
    if dry() {
        return Ok(());
    }
    let from = wide(p);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_WANTNUKEWARNING.0) as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    let aborted = op.fAnyOperationsAborted.as_bool();
    if code != 0 || aborted || p.exists() {
        anyhow::bail!("Windows did not delete it");
    }
    Ok(())
}

/// How many things are in the recycle bin.
pub fn in_bin() -> Option<i64> {
    use windows::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};
    let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.ok()?;
    Some(info.i64NumItems)
}

pub fn empty_bin() -> anyhow::Result<()> {
    if dry() {
        return Ok(());
    }
    // No question, no progress window, no sound: the user has said yes already
    unsafe { windows::Win32::UI::Shell::SHEmptyRecycleBinW(None, PCWSTR::null(), 7)? };
    Ok(())
}

/// Not forced: a program with unsaved work can still hold it up.
pub fn power(p: Power) -> anyhow::Result<()> {
    use std::os::windows::process::CommandExt;
    if dry() {
        return Ok(());
    }
    let how = if p == Power::Restart { "/r" } else { "/s" };
    let ok = std::process::Command::new("shutdown").args([how, "/t", "0"]).creation_flags(0x0800_0000).status()?.success();
    if !ok {
        anyhow::bail!("Windows refused");
    }
    Ok(())
}

/// "اضغط ملف التقرير بصيغة zip" is no click. The name of what is to be packed.
pub fn packs(text: &str) -> Option<String> {
    let t = words(text);
    let small = |w: &str| matches!(w, "please" | "can" | "you" | "the" | "file" | "folder" | "to" | "into" | "in" | "as" | "a" | "an" | "zip" | "zipped" | "compressed" | "archive" | "format" | "called" | "named" | "my" | "ملف" | "الملف" | "مجلد" | "المجلد" | "الي" | "في" | "بصيغه" | "صيغه" | "مضغوط" | "كملف" | "بملف" | "لي" | "اسمه" | "لو" | "سمحت");
    let first = t.iter().position(|w| !matches!(w.norm.as_str(), "please" | "can" | "you" | "لو" | "سمحت" | "ممكن"))?;
    let verb = matches!(t[first].norm.as_str(), "compress" | "zip" | "pack" | "press" | "اضغط" | "تضغط");
    let zip = t.iter().skip(first + 1).any(|w| matches!(w.norm.as_str(), "zip" | "مضغوط"));
    if !verb || !zip || crate::plan::parts(text).len() > 1 {
        return None;
    }
    // Beside a button that says so it is a click after all
    if t.iter().any(|w| matches!(w.norm.as_str(), "button" | "زر" | "on" | "علي" | "icon" | "ايقونه")) {
        return None;
    }
    let name = t[first + 1..].iter().filter(|w| !small(&w.norm)).map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ");
    let name = bare(&name);
    (!name.is_empty() && !["this", "it", "هذا", "هذي"].contains(&name.to_lowercase().as_str())).then_some(name)
}

/// Whether the words call off a shutdown (`true`) or a reminder (`false`).
pub fn cancels(text: &str) -> Option<bool> {
    let t: Vec<String> = words(text).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.as_str()));
    if t.len() > 6 || !has(&["cancel", "stop", "close", "abort", "remove", "delete", "الغ", "الغي", "الغاء", "وقف", "شيل", "كنسل", "احذف", "امسح"]) {
        return None;
    }
    if has(&["shutdown", "restart", "الاطفاء", "اطفاء", "الطفي"]) || t.windows(2).any(|w| w[0] == "shutting" && w[1] == "down" || w[0] == "اعاده" && w[1] == "التشغيل") {
        return Some(true);
    }
    has(&["timer", "alarm", "reminder", "notification", "alert", "التنبيه", "تنبيه", "التذكير", "المؤقت", "المنبه", "منبه"]).then_some(false)
}

/// "Switch off the Wi-Fi", "turn on airplane mode": the computer is reached over its network, so this is never done.
pub fn cuts_network(text: &str) -> bool {
    let t: Vec<String> = words(&text.replace("Wi-Fi", "wifi").replace("wi-fi", "wifi").replace("WI-FI", "wifi")).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.as_str()));
    let off = has(&["off", "disable", "disconnect", "deactivate", "forget", "cut", "stop", "kill", "اقفل", "طفي", "طف", "افصل", "وقف", "عطل", "سكر", "قطع"]);
    let on = has(&["on", "enable", "activate", "شغل", "فعل"]);
    off && has(&["wifi", "network", "internet", "ethernet", "lan", "الواي", "واي", "الوايفاي", "الشبكه", "الانترنت", "النت"]) || on && has(&["airplane", "aeroplane", "flight", "الطيران"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_become_chores() {
        let folder = |t: &str| match from_step("new_folder", t) {
            Some(Chore::NewFolder { name, place }) => Some((name, place)),
            _ => None,
        };
        assert_eq!(folder("trips on the desktop"), Some(("trips".into(), Some("the desktop".into()))));
        assert_eq!(folder("رحلات في المستندات"), Some(("رحلات".into(), Some("المستندات".into()))));
        assert_eq!(folder("\"taxes\""), Some(("taxes".into(), None)));
        assert_eq!(folder(r"..\..\Windows"), Some(("Windows".into(), None)));
        assert_eq!((folder(".."), folder("nul"), folder("")), (None, None, None));
        assert_eq!(from_step("rename_file", "letter to mom to letter 2"), Some(Chore::Rename { from: "letter to mom".into(), to: "letter 2".into() }));
        assert_eq!(from_step("rename_file", "10"), None);
        assert_eq!((from_step("disk_space", "drive D"), from_step("disk_space", "")), (Some(Chore::Disk(Some('D'))), Some(Chore::Disk(None))));
        assert_eq!(from_step("timer", "7 minutes | the oven"), Some(Chore::Timer { when: When::In(Duration::from_secs(420)), about: "the oven".into() }));
        assert_eq!(from_step("shut_down", "off"), Some(Chore::Power(Power::Off, None)));
        assert_eq!(from_step("shut_down", "restart 2 hours"), Some(Chore::Power(Power::Restart, Some(When::In(Duration::from_secs(7200))))));
        // Never at once when a time was said that is not understood
        assert_eq!((from_step("shut_down", "off in 20"), from_step("shut_down", "off after the movie"), from_step("shut_down", "sleep")), (None, None, None));
        assert_eq!(from_step("shut_down", "cancel"), Some(Chore::PowerCancel));
    }

    #[test]
    fn times_are_understood() {
        let secs = |t: &str| duration(t).map(|d| d.as_secs());
        for (t, want) in [("ten minutes", 600), ("an hour and a half", 5400), ("half an hour", 1800), ("twenty five minutes", 1500), ("1 hour 20 minutes", 4800), ("45min", 2700), ("ساعتين", 7200), ("نص ساعة", 1800), ("10 دقايق", 600)] {
            assert_eq!(secs(t), Some(want), "{t}");
        }
        assert_eq!((secs("10"), secs("soon")), (None, None));
        assert_eq!((when("21:30"), when("9 pm"), when("at nine"), when("7am"), when("09:00")), (Some(When::At(21, 30, false)), Some(When::At(21, 0, false)), Some(When::At(9, 0, true)), Some(When::At(7, 0, false)), Some(When::At(9, 0, false))));
        assert_eq!((when("25:00"), when("later")), (None, None));
        let at = |w: When, h: u32| until_at(w, h * 3600).as_secs() / 3600;
        assert_eq!((at(When::At(9, 0, true), 10), at(When::At(9, 0, true), 22), at(When::At(9, 0, false), 10), at(When::At(9, 0, false), 9)), (11, 11, 23, 24));
        assert_eq!(spoken(Duration::from_secs(5400), false), "1 hour and 30 minutes");
    }

    #[test]
    fn files_of_one_name_are_all_found() {
        let all: Vec<PathBuf> = [r"C:\x\report.pdf", r"C:\x\report.docx", r"C:\x\old report.pdf", r"C:\x\beach.jpg"].iter().map(PathBuf::from).collect();
        let n = |s: &str| { let (l, sure) = named(&all, s); (l.len(), sure) };
        assert_eq!((n("report"), n("report.pdf"), n("the file report"), n("old"), n("the file"), n("cat")), ((2, true), (1, true), (2, true), (1, false), (0, false), (0, false)));
    }

    #[test]
    fn work_on_files_in_a_folder_of_its_own() {
        let dir = std::env::temp_dir().join(format!("skyrust_chores_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let made = new_folder(&dir, "صور الرحلة").unwrap();
        assert!(made.is_dir() && new_folder(&dir, "صور الرحلة").is_err());
        std::fs::write(made.join("a.txt"), "hello").unwrap();
        std::fs::write(dir.join("b.txt"), "other").unwrap();
        assert!(rename(&made.join("a.txt"), "ملف").unwrap().ends_with("ملف.txt"));
        std::fs::write(dir.join("c.txt"), "x").unwrap();
        assert!(rename(&dir.join("c.txt"), "b").is_err());
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "other");
        let packed = zip(&made, || false).unwrap();
        assert!(std::fs::metadata(&packed).unwrap().len() > 100 && packed.ends_with("صور الرحلة.zip"));
        assert!(zip(&dir.join("b.txt"), || true).is_err() && !dir.join("b.zip").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plain_words_need_no_model() {
        assert_eq!(packs("اضغط ملف skyrust trial 77 بصيغة zip").as_deref(), Some("skyrust trial 77"));
        assert_eq!(packs("compress the folder holiday photos into a zip").as_deref(), Some("holiday photos"));
        for t in ["اضغط على زر zip", "press the zip button", "اضغط ارسال", "open the zip file report", "zip"] {
            assert_eq!(packs(t), None, "{t}");
        }
        assert_eq!((cancels("الغ التنبيه"), cancels("cancel the shutdown"), cancels("الغ الإطفاء")), (Some(false), Some(true), Some(true)));
        assert_eq!((cancels("cancel the order"), cancels("set an alarm"), cancels("وقف التشغيل"), cancels("shut down the computer")), (None, None, None, None));
    }

    #[test]
    fn the_network_stays_on() {
        for t in ["turn off the Wi-Fi", "disconnect from the internet", "turn on airplane mode", "اقفل الواي فاي", "شغل وضع الطيران"] {
            assert!(cuts_network(t), "{t}");
        }
        for t in ["turn on night light", "open the network settings", "turn off notifications", "turn on the wifi"] {
            assert!(!cuts_network(t), "{t}");
        }
    }

    #[test]
    fn drives_have_room() {
        let d = drives();
        assert!(!d.is_empty() && d.iter().all(|d| d.1 <= d.2 && d.2 > 0));
    }
}
