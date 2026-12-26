//! Settings of the computer itself: sound, brightness, Bluetooth and removing programs.
//! Wi-Fi is never switched off: the computer would lose its connection.

use crate::intent::words;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Level {
    /// Percent to add; negative lowers.
    By(i32),
    To(i32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Volume(Level),
    Mute(bool),
    Brightness(Level),
    Bluetooth(bool),
    /// Go on with (true) or pause the video or song that is open.
    Play(bool),
    /// The volume slider of the player on the page, not the computer's.
    VideoVolume(Level),
    VideoUnmute,
    /// Asked to cut the network: refused.
    WifiOff,
    /// A page of the Windows settings.
    Page(&'static str),
    Uninstall(String),
}

fn has(t: &[String], list: &[&str]) -> bool {
    t.iter().any(|w| list.contains(&w.as_str()))
}

const OFF: &[&str] = &[
    "off", "disable", "stop", "اقفل", "قفل", "طفي", "اطفي", "طف", "اطفئ", "وقف", "اوقف", "ايقاف", "عطل", "افصل", "سكر", "تقفل", "تطفي", "توقف",
];
const ON: &[&str] = &["on", "enable", "شغل", "فعل", "تشغيل", "تفعيل", "تشغل", "تفعل"];
const UP: &[&str] = &["up", "raise", "increase", "louder", "higher", "brighter", "ارفع", "رفع", "زود", "زيد", "ترفع", "تزود"];
/// A second command in the same sentence: it has to be split first.
const MORE: &[&str] = &["then", "type", "search", "ثم", "بعدين", "وبعدين", "وبعدها", "اكتب", "واكتب", "ابحث", "وابحث", "وافتح", "وشغل"];
const DOWN: &[&str] = &[
    "down", "lower", "decrease", "reduce", "quieter", "dim", "نزل", "اخفض", "خفض", "قلل", "تقليل", "وطي", "قصر", "تنزل", "تقلل", "تخفض",
];

fn level(t: &[String]) -> Option<Level> {
    let number = t.iter().enumerate().find_map(|(i, w)| {
        let digits: String = w
            .chars()
            .filter_map(|c| match c {
                '٠'..='٩' => char::from_digit(c as u32 - '٠' as u32, 10),
                c if c.is_ascii_digit() => Some(c),
                _ => None,
            })
            .collect();
        digits.parse::<i32>().ok().filter(|n| *n <= 100).map(|n| (i, n))
    });
    let sign = if has(t, DOWN) {
        -1
    } else if has(t, UP) {
        1
    } else {
        0
    };
    match number {
        // "lower it by 20", "نزله ب 20"
        Some((i, n)) if sign != 0 && (i > 0 && matches!(t[i - 1].as_str(), "by" | "ب") || t[i].starts_with('ب')) => {
            Some(Level::By(sign * n))
        }
        Some((_, n)) => Some(Level::To(n)),
        None if has(t, &["max", "maximum", "full", "اعلي", "الاخر", "اخر", "كامل"]) => Some(Level::To(100)),
        None if has(t, &["half", "النص", "نص"]) => Some(Level::To(50)),
        None if sign != 0 => {
            let little = has(t, &["little", "bit", "slightly", "شوي", "شويه", "بسيط"]);
            Some(Level::By(sign * if little { 6 } else { 15 }))
        }
        None => None,
    }
}

/// "Pause the video", "كمل الفيديو" and nothing else.
fn media(t: &[String]) -> Option<bool> {
    const THING: &[&str] = &["video", "song", "music", "clip", "movie", "الفيديو", "الفديو", "المقطع", "الاغنيه"];
    let t: Vec<&str> = t.iter().map(|w| w.as_str()).filter(|w| !matches!(*w, "please" | "now" | "ok" | "okay" | "طيب" | "الحين" | "لي")).collect();
    let (first, rest) = t.split_first()?;
    if !rest.iter().all(|w| THING.contains(w) || matches!(*w, "the" | "this" | "it" | "هذا")) {
        return None;
    }
    let named = rest.iter().any(|w| THING.contains(w));
    match *first {
        "pause" => Some(false),
        "unpause" => Some(true),
        "stop" | "وقف" | "اوقف" if named => Some(false),
        "resume" | "continue" | "كمل" if named => Some(true),
        _ => None,
    }
}

pub fn parse(goal: &str) -> Option<Request> {
    let all = words(goal);
    let t: Vec<String> = all.iter().map(|w| w.norm.clone()).collect();
    if t.is_empty() || t.len() > 12 {
        return None;
    }
    if let Some(on) = media(&t) {
        return Some(Request::Play(on));
    }
    let wifi = has(&t, &["wifi", "wi-fi", "واي", "الواي", "وايفاي", "الوايفاي", "النت", "الانترنت", "internet", "الشبكه", "طيران", "الطيران", "airplane"]);
    if wifi {
        let plane = has(&t, &["طيران", "الطيران", "airplane"]);
        return if has(&t, OFF) || (plane && has(&t, ON)) { Some(Request::WifiOff) } else { None };
    }
    if has(&t, MORE) {
        return None;
    }
    if has(&t, &["bluetooth", "بلوتوث", "البلوتوث", "بلوتوت", "البلوتوت"]) {
        return if has(&t, OFF) {
            Some(Request::Bluetooth(false))
        } else if has(&t, ON) {
            Some(Request::Bluetooth(true))
        } else if has(&t, &["open", "افتح"]) {
            Some(Request::Page("ms-settings:bluetooth"))
        } else {
            None
        };
    }
    if has(&t, &["settings", "اعدادات", "الاعدادات"]) && has(&t, &["open", "افتح"]) {
        let page = if has(&t, &["sound", "volume", "الصوت", "صوت"]) {
            "ms-settings:sound"
        } else if has(&t, &["display", "screen", "الشاشه", "شاشه"]) {
            "ms-settings:display"
        } else if has(&t, &["apps", "programs", "التطبيقات", "البرامج"]) {
            "ms-settings:appsfeatures"
        } else if has(&t, &["update", "التحديث", "التحديثات"]) {
            "ms-settings:windowsupdate"
        } else if t.len() <= 3 && has(&t, &["windows", "ويندوز", "الجهاز"]) {
            "ms-settings:"
        } else {
            return None;
        };
        return Some(Request::Page(page));
    }
    if has(&t, &["open", "افتح"]) {
        return None;
    }
    // "Raise the YouTube volume, not the device's": only what comes before "not" is meant
    let meant = t.iter().position(|w| matches!(w.as_str(), "not" | "مو" | "مب" | "وليس")).filter(|i| *i > 0).unwrap_or(t.len());
    let player = t[..meant].iter().any(|w| {
        w.contains("youtube")
            || w.contains("يوتيوب")
            || matches!(w.as_str(), "video" | "video's" | "clip" | "player" | "الفيديو" | "الفديو" | "المقطع" | "المشغل")
    });
    if has(&t, &["mute", "اكتم", "كتم"]) && !has(&t, &["unmute", "الغ", "الغي", "فك"]) {
        return Some(if player { Request::VideoVolume(Level::To(0)) } else { Request::Mute(true) });
    }
    if player && (has(&t, &["unmute"]) || (has(&t, &["الكتم", "كتم"]) && has(&t, &["الغ", "الغي", "فك", "شيل"]))) {
        return Some(Request::VideoUnmute);
    }
    if has(&t, &["unmute"]) || (has(&t, &["الكتم", "كتم"]) && has(&t, &["الغ", "الغي", "فك", "شيل"])) {
        return Some(Request::Mute(false));
    }
    // "turn up the song's volume on the site" and the like still mean the computer's sound
    if has(&t, &["volume", "sound", "الصوت", "صوت", "صوته"]) {
        if let Some(l) = level(&t[..meant]) {
            return Some(if player { Request::VideoVolume(l) } else { Request::Volume(l) });
        }
        if player {
            return None; // "is the video's sound on?": not clear enough for these rules
        }
        return if has(&t, OFF) {
            Some(Request::Mute(true))
        } else if has(&t, ON) && t.len() <= 3 {
            Some(Request::Mute(false))
        } else {
            None
        };
    }
    if has(&t, &["brightness", "السطوع", "سطوع", "الاضاءه", "اضاءه"]) {
        return level(&t).map(Request::Brightness);
    }
    let named = has(&t, &["app", "application", "program", "game", "تطبيق", "برنامج", "التطبيق", "البرنامج", "لعبه"]);
    let removes = has(&t, &["remove", "delete", "احذف", "حذف", "امسح", "ازل", "شيل", "تحذف"]);
    let uninstall = has(&t, &["uninstall"]) || (has(&t, &["تثبيت"]) && has(&t, &["الغ", "الغي", "الغاء"]));
    if uninstall || (removes && named) {
        const SKIP: &[&str] = &[
            "app", "application", "program", "game", "تطبيق", "برنامج", "التطبيق", "البرنامج", "لعبه", "remove", "delete", "احذف", "حذف",
            "امسح", "ازل", "شيل", "تحذف", "uninstall", "تثبيت", "الغ", "الغي", "الغاء", "the", "please", "my", "from", "computer", "pc", "من",
            "الجهاز", "لي", "طيب", "ابغاك",
        ];
        let name: Vec<&str> = all.iter().filter(|w| !SKIP.contains(&w.norm.as_str())).map(|w| w.orig.as_str()).collect();
        return (!name.is_empty()).then(|| Request::Uninstall(name.join(" ")));
    }
    None
}

fn endpoint() -> windows::core::Result<IAudioEndpointVolume> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
    }
}

pub fn target(now: i32, l: Level) -> i32 {
    match l {
        Level::By(n) => now + n,
        Level::To(n) => n,
    }
    .clamp(0, 100)
}

/// Changes the volume and returns (before, after) in percent, as Windows reports it. Blocking.
pub fn set_volume(l: Level) -> anyhow::Result<(i32, i32)> {
    let v = endpoint()?;
    unsafe {
        let read = || v.GetMasterVolumeLevelScalar().map(|x| (x * 100.0).round() as i32);
        let before = read()?;
        let to = target(before, l);
        // Trying the program out once made the user's PC quieter
        if cfg!(debug_assertions) && std::env::var_os("SKYRUST_DRY_RUN").is_some() {
            return Ok((before, to));
        }
        v.SetMasterVolumeLevelScalar(to as f32 / 100.0, std::ptr::null())?;
        if to > 0 && v.GetMute()?.as_bool() {
            v.SetMute(false, std::ptr::null())?;
        }
        Ok((before, read()?))
    }
}

pub fn set_mute(on: bool) -> anyhow::Result<()> {
    if cfg!(debug_assertions) && std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        return Ok(());
    }
    unsafe { Ok(endpoint()?.SetMute(on, std::ptr::null())?) }
}

/// Brightness of the screen, if the monitor lets the computer change it. Blocking.
pub fn set_brightness(l: Level) -> anyhow::Result<(i32, i32)> {
    use windows::Win32::Devices::Display::*;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
    unsafe {
        let m = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut n = 0u32;
        GetNumberOfPhysicalMonitorsFromHMONITOR(m, &mut n)?;
        let mut list = vec![PHYSICAL_MONITOR::default(); n as usize];
        GetPhysicalMonitorsFromHMONITOR(m, &mut list)?;
        let mut out = Err(anyhow::anyhow!("the monitor does not allow it"));
        for p in &list {
            let h = p.hPhysicalMonitor;
            let (mut lo, mut now, mut hi) = (0u32, 0u32, 0u32);
            if GetMonitorBrightness(h, &mut lo, &mut now, &mut hi) != 0 && hi > lo {
                let span = (hi - lo) as i32;
                let before = (now - lo) as i32 * 100 / span;
                let to = target(before, l);
                if SetMonitorBrightness(h, lo + (to * span / 100) as u32) != 0 {
                    // Some monitors accept the value and ignore it: only what they report counts
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    if GetMonitorBrightness(h, &mut lo, &mut now, &mut hi) != 0 {
                        let after = (now - lo) as i32 * 100 / span;
                        if after != before || to == before {
                            out = Ok((before, after));
                        }
                    }
                }
            }
        }
        let _ = DestroyPhysicalMonitors(&list);
        out
    }
}

/// Switches only the Bluetooth radio. Returns whether it already was that way. Blocking.
pub fn set_bluetooth(on: bool) -> anyhow::Result<bool> {
    use windows::Devices::Radios::{Radio, RadioKind, RadioState};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let want = if on { RadioState::On } else { RadioState::Off };
    let radios = Radio::GetRadiosAsync()?.get()?;
    for r in radios {
        if r.Kind()? != RadioKind::Bluetooth {
            continue; // the Wi-Fi radio is in the same list
        }
        if r.State()? == want {
            return Ok(true);
        }
        Radio::RequestAccessAsync()?.get()?;
        r.SetStateAsync(want)?.get()?;
        anyhow::ensure!(r.State()? == want, "Windows did not allow it");
        return Ok(false);
    }
    anyhow::bail!("no Bluetooth radio")
}

/// Pauses or continues what plays, the way the media keys of a keyboard do, but never the wrong way
/// round. Returns whether it already was that way. Blocking.
pub fn set_playing(on: bool) -> anyhow::Result<bool> {
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let manager = Manager::RequestAsync()?.get()?;
    let mut all: Vec<Session> = manager.GetCurrentSession().into_iter().collect();
    all.extend(manager.GetSessions()?);
    // Only the program that was chosen, not the music of another one
    if let Some(exe) = crate::only::window().map(crate::uia::program_of) {
        all.retain(|s| s.SourceAppUserModelId().is_ok_and(|id| id.to_string().to_lowercase().contains(&exe)));
    }
    let plays = |s: &Session| s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|p| p == Status::Playing);
    let Some(s) = all.iter().find(|s| plays(s) != on) else {
        anyhow::ensure!(!all.is_empty(), "nothing is open that plays");
        return Ok(true);
    };
    if on && all.iter().any(plays) {
        return Ok(true); // something plays already, a second one would only be noise
    }
    if on { s.TryPlayAsync()?.get()? } else { s.TryPauseAsync()?.get()? };
    for _ in 0..12 {
        if plays(s) == on {
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    anyhow::bail!("the player did not react")
}

/// Moves what plays by so many seconds through Windows itself: exact, and the same for every player and site that
/// lets Windows move it. Returns how far it really went; `None` when no player can be moved this way. Blocking.
pub fn seek(secs: i32) -> Option<i32> {
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };
    const TICKS: f64 = 10_000_000.0;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    if cfg!(debug_assertions) && std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        return Some(secs);
    }
    let manager = Manager::RequestAsync().ok()?.get().ok()?;
    let mut all: Vec<Session> = manager.GetCurrentSession().into_iter().collect();
    all.extend(manager.GetSessions().ok()?);
    let of = |s: &Session, exe: &str| s.SourceAppUserModelId().is_ok_and(|id| id.to_string().to_lowercase().contains(exe));
    if let Some(exe) = crate::only::window().map(crate::uia::program_of) {
        all.retain(|s| of(s, &exe));
    }
    let plays = |s: &Session| s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|p| p == Status::Playing);
    // Second it stands at now: Windows keeps the one of the last change, and the time of it
    let read = |s: &Session| -> Option<(f64, f64)> {
        let l = s.GetTimelineProperties().ok()?;
        let (at, end) = (l.Position().ok()?.Duration as f64 / TICKS, l.EndTime().ok()?.Duration as f64 / TICKS);
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64() + 11_644_473_600.0 - l.LastUpdatedTime().ok()?.UniversalTime as f64 / TICKS;
        let rate = s.GetPlaybackInfo().and_then(|i| i.PlaybackRate()).and_then(|r| r.Value()).unwrap_or(1.0);
        Some(((at + if plays(s) { since.max(0.0) * rate } else { 0.0 }).min(end), end))
    };
    let movable = |s: &Session| s.GetPlaybackInfo().and_then(|i| i.Controls()).and_then(|c| c.IsPlaybackPositionEnabled()).unwrap_or(false) && read(s).is_some_and(|t| t.1 > 1.0);
    let front = crate::uia::front_window().map(|w| crate::uia::program_of(w.0)).filter(|e| !e.is_empty());
    // The video in front before music in the background
    all.sort_by_key(|s| (!front.as_ref().is_some_and(|e| of(s, e)), !plays(s)));
    // The one that is meant cannot be moved: another one must not jump instead
    let s = all.first().filter(|s| movable(s))?;
    let (before, end) = read(s)?;
    let started = std::time::Instant::now();
    let to = (before + f64::from(secs)).clamp(0.0, (end - 0.5).max(0.0));
    if !s.TryChangePlaybackPositionAsync((to * TICKS) as i64).ok()?.get().ok()? {
        return None;
    }
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let ran = if plays(s) { started.elapsed().as_secs_f64() } else { 0.0 };
        if read(s).is_some_and(|(now, _)| (now - ran - to).abs() < 1.5) {
            return Some((to - before).round() as i32);
        }
    }
    None
}

pub fn open_page(uri: &str) -> bool {
    if !crate::only::may_leave() {
        return false;
    }
    std::process::Command::new("explorer").arg(uri).spawn().is_ok()
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Program {
    #[serde(rename = "DisplayName")]
    pub name: String,
    #[serde(rename = "UninstallString")]
    pub command: String,
}

fn squeeze(s: &str) -> String {
    words(s).into_iter().map(|w| w.norm).collect::<String>().replace(['-', '_', '.'], "")
}

/// Installed programs whose name contains `name`, the closest first. Blocking.
pub fn find_programs(name: &str) -> Vec<Program> {
    use std::os::windows::process::CommandExt;
    const SCRIPT: &str = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; \
        $k='HKLM:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\*',\
        'HKLM:\\Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\*',\
        'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\*'; \
        ConvertTo-Json -Compress @(Get-ItemProperty $k -ErrorAction SilentlyContinue | \
        Where-Object { $_.DisplayName -and $_.UninstallString -and -not $_.SystemComponent } | \
        ForEach-Object { @{DisplayName=[string]$_.DisplayName; UninstallString=[string]$_.UninstallString} })";
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .creation_flags(0x0800_0000)
        .output();
    let all: Vec<Program> = out.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default();
    matching(all, name)
}

fn matching(all: Vec<Program>, name: &str) -> Vec<Program> {
    let want = squeeze(name);
    if want.chars().count() < 2 {
        return Vec::new();
    }
    let mut found: Vec<Program> = all.into_iter().filter(|p| squeeze(&p.name).contains(&want)).collect();
    found.sort_by_key(|p| p.name.len());
    found.dedup_by(|a, b| a.name == b.name);
    found
}

/// Starts the program's own uninstaller, which asks the user once more itself.
pub fn run_uninstaller(p: &Program) -> bool {
    use std::os::windows::process::CommandExt;
    if !crate::only::may_leave() {
        return false;
    }
    let mut cmd = p.command.trim().to_string();
    if cmd.to_lowercase().starts_with("msiexec") {
        cmd = cmd.replace("/I", "/X").replace("/i", "/X");
    }
    std::process::Command::new("cmd")
        .raw_arg(format!("/S /C \"{cmd}\""))
        .creation_flags(0x0800_0000)
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Request::*;

    #[test]
    fn understands_computer_settings() {
        for (g, want) in [
            ("ارفع الصوت", Volume(Level::By(15))),
            ("نزل الصوت شوي", Volume(Level::By(-6))),
            ("pause the video", Play(false)),
            ("وقف الفيديو", Play(false)),
            ("Unpause it", Play(true)),
            ("كمل الفيديو", Play(true)),
            ("raise the youtube sound volume", VideoVolume(Level::By(15))),
            ("increase the youtube sound volume, not the device sound", VideoVolume(Level::By(15))),
            ("نزل صوت اليوتيوب", VideoVolume(Level::By(-15))),
            ("raise the device volume, not youtube", Volume(Level::By(15))),
            ("خل الصوت 30", Volume(Level::To(30))),
            ("set the volume to 45%", Volume(Level::To(45))),
            ("lower the volume by 20", Volume(Level::By(-20))),
            ("اكتم الصوت", Mute(true)),
            ("unmute", Mute(false)),
            ("قلل السطوع", Brightness(Level::By(-15))),
            ("اقفل البلوتوث", Bluetooth(false)),
            ("turn on bluetooth", Bluetooth(true)),
            ("اقفل الواي فاي", WifiOff),
            ("turn off the wifi", WifiOff),
            ("شغل وضع الطيران", WifiOff),
            ("احذف تطبيق VLC", Uninstall("VLC".into())),
            ("uninstall Google Chrome", Uninstall("Google Chrome".into())),
            ("افتح اعدادات الصوت", Page("ms-settings:sound")),
        ] {
            assert_eq!(parse(g), Some(want), "{g}");
        }
        for g in ["افتح كروم ثم نزل الصوت", "ارفع الصوت وافتح يوتيوب", "افتح يوتيوب", "احذف الملف report", "شغل الفيديو الاول", "search for bluetooth speakers", "امش قدام"] {
            assert_eq!(parse(g), None, "{g}");
        }
    }

    #[test]
    fn programs_are_found_by_part_of_their_name() {
        let p = |n: &str| Program { name: n.into(), command: "x".into() };
        let all = vec![p("VLC media player"), p("Google Chrome"), p("Chrome Remote Desktop Host")];
        let names = |n: &str| matching(all.clone(), n).into_iter().map(|p| p.name).collect::<Vec<_>>();
        assert_eq!(names("vlc"), ["VLC media player"]);
        assert_eq!(names("chrome"), ["Google Chrome", "Chrome Remote Desktop Host"]);
        assert!(names("x").is_empty() && names("minecraft").is_empty());
    }
}
