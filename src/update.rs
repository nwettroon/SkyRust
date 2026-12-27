//! Keeps SkyRust up to date. A newer version is downloaded beside the program, checked against the sum GitHub gives for it
//! and started once to see that it runs here. It takes the place of the old one when the program ends or starts, never in
//! the middle. The old one is kept until the new one has run for a while, and comes back if the new one does not.

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ASK: &str = "https://api.github.com/repos/nwettroon/SkyRust/releases?per_page=20";
const FILES: &str = "https://github.com/nwettroon/SkyRust/releases/download/";
pub const PAGE: &str = "https://github.com/nwettroon/SkyRust/releases/latest";
const NO_WINDOW: u32 = 0x0800_0000;
const MOST: u64 = 300 * 1024 * 1024;
/// A new version that ran this long is a good one.
const PROVEN: Duration = Duration::from_secs(60);
/// So many starts without that, and the old version comes back.
const STARTS: u32 = 3;

/// The number can be another one in a build for trying things out.
pub const VERSION: &str = match option_env!("SKYRUST_TRIAL_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// A newer version the user has to fetch, because it did not work by itself.
static NEWER: Mutex<Option<String>> = Mutex::new(None);
static READY: Mutex<Option<String>> = Mutex::new(None);
static NEWS: Mutex<Option<News>> = Mutex::new(None);
static AGAIN: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Stage {
    /// Downloaded and checked, waits for the program to end.
    Ready,
    /// In place, not proven yet.
    New,
    Good,
    /// Did not run here: not fetched again.
    Bad,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct State {
    version: String,
    stage: Stage,
    sum: String,
    notes: String,
    #[serde(default)]
    starts: u32,
    #[serde(default)]
    seen: bool,
}

/// What a new version brings, for the window. A line that begins with "# " is a heading.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct News {
    pub version: String,
    pub ar: Vec<String>,
    pub en: Vec<String>,
}

struct Release {
    version: String,
    url: String,
    sum: String,
    notes: String,
}

/// "v0.3.10" -> [0, 3, 10]
fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.trim().trim_start_matches(['v', 'V']).split('.');
    let mut next = || parts.next().map_or(Some(0), |p| p.parse().ok());
    let out = [next()?, next()?, next()?];
    parts.next().is_none().then_some(out)
}

/// Unfinished ones, like "0.4.0-beta", are not offered.
fn is_newer(there: &str, here: &str) -> bool {
    matches!((numbers(there), numbers(here)), (Some(a), Some(b)) if a > b)
}

pub fn newer() -> Option<String> {
    NEWER.lock().unwrap().clone()
}

/// The version that takes over when the program is closed.
pub fn ready() -> Option<String> {
    READY.lock().unwrap().clone()
}

pub fn news() -> Option<News> {
    NEWS.lock().unwrap().clone()
}

/// The user has read what is new.
pub fn seen() {
    *NEWS.lock().unwrap() = None;
    if let Some(mut s) = load() {
        s.seen = true;
        save(&s);
    }
}

fn program() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

fn folder() -> PathBuf {
    program().with_file_name("update")
}

fn load() -> Option<State> {
    crate::keep::load(folder().join("state.json"))
}

fn save(s: &State) {
    if let Ok(text) = serde_json::to_string_pretty(s) {
        crate::keep::save_or_say(folder().join("state.json"), &text);
    }
}

fn note(text: &str) {
    crate::crash::note("UPDATE", text);
}

/// Another address, only in builds for trying things out.
fn trial() -> Option<String> {
    if cfg!(debug_assertions) { std::env::var("SKYRUST_UPDATE_FROM").ok() } else { None }
}

/// The newest finished release with a file and a sum, and the notes of all that came after this version.
fn choose(list: &serde_json::Value, here: &str, any_place: bool) -> Option<Release> {
    let open = |r: &&serde_json::Value| r["draft"] != true && r["prerelease"] != true;
    let tag = |r: &serde_json::Value| r["tag_name"].as_str().unwrap_or_default().trim().trim_start_matches(['v', 'V']).to_string();
    let mut all: Vec<_> = list.as_array()?.iter().filter(open).filter(|r| is_newer(&tag(r), here)).collect();
    all.sort_by_key(|r| std::cmp::Reverse(numbers(&tag(r))));
    let first = all.first()?;
    let file = first["assets"].as_array().into_iter().flatten().find(|a| a["name"].as_str().is_some_and(|n| n.starts_with("SkyRust-Portable") && n.ends_with(".zip")));
    let text = |key: &str| file.and_then(|f| f[key].as_str()).unwrap_or_default().to_string();
    let url = text("browser_download_url");
    Some(Release {
        version: tag(first),
        // Without an address or a sum it is only shown, not fetched
        url: if any_place || url.starts_with(FILES) { url } else { String::new() },
        sum: text("digest").strip_prefix("sha256:").unwrap_or_default().to_lowercase(),
        notes: all.iter().filter_map(|r| r["body"].as_str()).collect::<Vec<_>>().join("\n\n"),
    })
}

/// The headings and points of the notes that are written in this language. Everything around them is about unpacking the file.
fn points(notes: &str, arabic: bool) -> Vec<String> {
    let mut parts: Vec<(String, Vec<String>)> = vec![Default::default()];
    for l in notes.lines().map(str::trim) {
        let plain = |s: &str| s.replace("**", "").replace('`', "").trim().to_string();
        if l.starts_with('#') {
            parts.push((plain(l.trim_start_matches('#')), vec![]));
        } else if let Some(p) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
            parts.last_mut().unwrap().1.push(plain(p));
        }
    }
    let is_arabic = |p: &(String, Vec<String>)| {
        let text = p.1.concat();
        let ar = text.chars().filter(|c| ('\u{0600}'..='\u{06FF}').contains(c)).count();
        ar > text.chars().filter(|c| c.is_ascii_alphabetic()).count()
    };
    parts.retain(|p| !p.1.is_empty());
    if parts.iter().any(|p| is_arabic(p) == arabic) {
        parts.retain(|p| is_arabic(p) == arabic);
    }
    let lines = parts.into_iter().flat_map(|(head, points)| (!head.is_empty()).then(|| format!("# {head}")).into_iter().chain(points));
    lines.take(40).collect()
}

async fn look(http: &reqwest::Client) -> Result<Option<Release>> {
    let place = trial();
    let answer = http.get(place.as_deref().unwrap_or(ASK)).header("Accept", "application/vnd.github+json").timeout(Duration::from_secs(15)).send().await?;
    Ok(choose(&answer.error_for_status()?.json().await?, VERSION, place.is_some()))
}

fn hex(sum: Sha256) -> String {
    sum.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn sum_of(file: &Path) -> Result<String> {
    let mut sum = Sha256::new();
    std::io::copy(&mut std::fs::File::open(file)?, &mut sum)?;
    Ok(hex(sum))
}

/// Starts it only to ask for its number: an antivirus that blocks it, or a broken file, shows here and not later.
fn says_version(exe: &Path) -> Result<String> {
    let mut child = Command::new(exe).arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(NO_WINDOW).spawn()?;
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            bail!("it does not answer");
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let out = child.wait_with_output()?;
    ensure!(out.status.success(), "it ended with {}", out.status);
    Ok(String::from_utf8_lossy(&out.stdout).trim().trim_start_matches("SkyRust ").to_string())
}

enum Failed {
    /// No internet, no room: another try later.
    Now(anyhow::Error),
    /// The file itself is no good here.
    File(anyhow::Error),
}

async fn fetch(http: &reqwest::Client, r: &Release, dir: &Path) -> std::result::Result<(), Failed> {
    let zip = dir.join("new.zip");
    let got = async {
        ensure!(!r.url.is_empty() && r.sum.len() == 64, "the release has no file with a sum");
        std::fs::create_dir_all(dir)?;
        let mut answer = http.get(&r.url).send().await?.error_for_status()?;
        let (mut file, mut sum, mut size) = (std::fs::File::create(&zip)?, Sha256::new(), 0u64);
        while let Some(part) = answer.chunk().await? {
            size += part.len() as u64;
            ensure!(size <= MOST, "the file is too large");
            file.write_all(&part)?;
            sum.update(&part);
        }
        file.sync_all()?;
        ensure!(hex(sum) == r.sum, "the file is not the one that was published");
        Ok(())
    };
    if let Err(e) = got.await {
        let _ = std::fs::remove_file(&zip);
        return Err(Failed::Now(e));
    }
    let (dir, version) = (dir.to_path_buf(), r.version.clone());
    let unpacked = tokio::task::spawn_blocking(move || {
        let done = unpack(&dir, &version);
        let _ = std::fs::remove_file(dir.join("new.zip"));
        let _ = std::fs::remove_dir_all(dir.join("unpacked"));
        done
    });
    unpacked.await.map_err(|e| Failed::Now(e.into()))?.map_err(Failed::File)
}

fn unpack(dir: &Path, version: &str) -> Result<()> {
    let to = dir.join("unpacked");
    let _ = std::fs::remove_dir_all(&to);
    std::fs::create_dir_all(&to)?;
    let tar = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\tar.exe");
    // Names in other letters in the archive must not get in the way: only the program is taken out
    let _ = Command::new(tar).args(["-xf", r"..\new.zip", "*skyrust.exe"]).current_dir(&to).creation_flags(NO_WINDOW).status()?;
    let found = std::iter::once(to.clone())
        .chain(std::fs::read_dir(&to)?.flatten().map(|e| e.path()))
        .map(|d| d.join("skyrust.exe"))
        .find(|f| f.is_file())
        .context("there is no program in the file")?;
    let says = says_version(&found).context("the new version does not start")?;
    ensure!(says == version, "it calls itself {says}, not {version}");
    let new = dir.join("skyrust.exe");
    let _ = std::fs::remove_file(&new);
    std::fs::rename(found, new)?;
    Ok(())
}

/// Two files change places. Windows lets a running program be renamed, but not written over.
fn swap(exe: &Path, new: &Path, old: &Path) -> Result<()> {
    let _ = std::fs::remove_file(old);
    ensure!(!old.exists(), "the version before is still in use");
    std::fs::rename(exe, old)?;
    if let Err(e) = std::fs::rename(new, exe) {
        std::fs::rename(old, exe).context("the old version could not be put back")?;
        return Err(e.into());
    }
    Ok(())
}

/// Puts the waiting version in place. True: the program on the disk is a new one now.
fn install() -> bool {
    let Some(mut s) = load().filter(|s| s.stage == Stage::Ready && is_newer(&s.version, VERSION)) else { return false };
    let dir = folder();
    let new = dir.join("skyrust.exe");
    let done = (|| {
        ensure!(sum_of(&new)? == s.sum, "the waiting file was changed");
        // Written first: a new program that finds no word about itself could not be taken back
        (s.stage, s.starts, s.seen) = (Stage::New, 0, false);
        save(&s);
        swap(&program(), &new, &dir.join("previous.exe"))
    })();
    match done {
        Ok(()) => note(&format!("{VERSION} -> {}", s.version)),
        Err(e) => {
            note(&format!("{} could not be put in place: {e:#}", s.version));
            // With the file still whole it is tried again next time
            if sum_of(&new).is_ok_and(|x| x == s.sum) {
                s.stage = Stage::Ready;
                save(&s);
            } else {
                let _ = std::fs::remove_file(folder().join("state.json"));
                let _ = std::fs::remove_file(folder().join("state.json.bak"));
            }
            return false;
        }
    }
    true
}

/// It has run long enough, or was closed in the usual way.
fn settle() {
    if let Some(mut s) = load().filter(|s| s.stage == Stage::New && s.version == VERSION) {
        s.stage = Stage::Good;
        save(&s);
    }
}

/// Starts the program anew. It waits for this one to be gone, since only one can run.
fn start_again(exe: &Path) -> bool {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();
    if let Some(at) = args.iter().position(|a| a == "--after") {
        args.drain(at..(at + 2).min(args.len()));
    }
    let started = Command::new(exe).args(args).args(["--after", &std::process::id().to_string()]).spawn();
    if let Err(e) = &started {
        note(&format!("could not start again: {e}"));
    }
    started.is_ok()
}

/// Waits for the one that started this one. Blocking, at most 15 seconds.
pub fn wait_for(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    unsafe {
        if let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(p, 15_000);
            let _ = CloseHandle(p);
        }
    }
}

/// At the start, before anything else runs. True: another version was started and this one has to end.
pub fn at_start() -> bool {
    let exe = program();
    let Some(mut s) = load() else { return false };
    if s.stage == Stage::Ready {
        // The computer was switched off, or the program went down, before it could be put in place
        return install() && start_again(&exe);
    }
    if s.stage != Stage::New || s.version != VERSION {
        return false;
    }
    s.starts += 1;
    let old = folder().join("previous.exe");
    if s.starts <= STARTS || !old.is_file() {
        save(&s);
        return false;
    }
    s.stage = Stage::Bad;
    save(&s);
    match swap(&exe, &old, &folder().join("broken.exe")) {
        Ok(()) => {
            note(&format!("{VERSION} did not keep running, the version before is back"));
            start_again(&exe)
        }
        Err(e) => {
            note(&format!("the version before could not be put back: {e:#}"));
            false
        }
    }
}

/// The next end of the program starts it again.
pub fn again() {
    AGAIN.store(true, Relaxed);
}

/// The one way out: a waiting version is put in place first.
pub fn leave() -> ! {
    static DONE: Mutex<bool> = Mutex::new(false);
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    if !std::mem::replace(&mut *done, true) {
        let exe = program();
        settle();
        install();
        if AGAIN.load(Relaxed) {
            start_again(&exe);
        }
    }
    std::process::exit(0)
}

/// After an update: a short message over everything, and what is new in the window until the user has read it.
async fn tell(state: &Arc<crate::agent::AppState>) {
    let Some(s) = load().filter(|s| matches!(s.stage, Stage::New | Stage::Good) && !s.seen && s.version == VERSION) else { return };
    *NEWS.lock().unwrap() = Some(News { version: s.version.clone(), ar: points(&s.notes, true), en: points(&s.notes, false) });
    state.push_log("info", format!("✨ تحدث SkyRust إلى الإصدار {}.", s.version)).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    let (ar, en) = (
        format!("تحدث SkyRust إلى الإصدار {}. المميزات والتحسينات الجديدة في نافذة التطبيق.", s.version),
        format!("SkyRust was updated to version {}. See what is new in its window.", s.version),
    );
    state.overlay.show_message("SkyRust", crate::say::t(&ar, &en), !crate::say::english(), 9000);
}

async fn round(state: &Arc<crate::agent::AppState>, http: &reqwest::Client) {
    let Ok(Some(r)) = look(http).await else { return }; // without internet nothing is said
    let had = load().filter(|s| s.version == r.version);
    if had.as_ref().is_some_and(|s| s.stage == Stage::Ready) {
        *READY.lock().unwrap() = Some(r.version);
        return;
    }
    if had.is_some_and(|s| s.stage == Stage::Bad) {
        *NEWER.lock().unwrap() = Some(r.version);
        return;
    }
    let dir = folder();
    let got = fetch(http, &r, &dir).await;
    let mut s = State { version: r.version.clone(), stage: Stage::Ready, sum: String::new(), notes: r.notes, starts: 0, seen: false };
    let failed = match got {
        Ok(()) => match sum_of(&dir.join("skyrust.exe")) {
            Ok(sum) => {
                s.sum = sum;
                save(&s);
                *NEWER.lock().unwrap() = None;
                *READY.lock().unwrap() = Some(r.version.clone());
                state.push_log("info", format!("⬇️ نزّلت الإصدار {}. يتركب لحاله إذا قفلت التطبيق.", r.version)).await;
                return;
            }
            Err(e) => e,
        },
        Err(Failed::Now(e)) => e,
        Err(Failed::File(e)) => {
            // What is new in this version was not read yet: that matters more than remembering the bad file
            if news().is_none() {
                s.stage = Stage::Bad;
                save(&s);
            }
            e
        }
    };
    note(&format!("{} was not fetched: {failed:#}", r.version));
    if ready().is_none() {
        *NEWER.lock().unwrap() = Some(r.version);
    }
}

/// Soon after the start and then twice a day.
pub async fn watch(state: Arc<crate::agent::AppState>) {
    tell(&state).await;
    let Ok(http) = reqwest::Client::builder().user_agent("SkyRust").connect_timeout(Duration::from_secs(10)).read_timeout(Duration::from_secs(60)).build() else { return };
    tokio::spawn(async {
        tokio::time::sleep(PROVEN).await;
        settle();
        if load().is_some_and(|s| s.stage == Stage::Good) {
            for rest in ["previous.exe", "broken.exe"] {
                let _ = std::fs::remove_file(folder().join(rest));
            }
        }
    });
    tokio::time::sleep(Duration::from_secs(if trial().is_some() { 2 } else { 20 })).await;
    loop {
        round(&state, &http).await;
        tokio::time::sleep(Duration::from_secs(12 * 3600)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_higher_number_is_newer() {
        assert!(is_newer("v0.3.1", "0.3.0") && is_newer("v0.10.0", "0.9.9") && is_newer("1", "0.9.9"));
        assert!(!is_newer("v0.3.0", "0.3.0") && !is_newer("v0.2.9", "0.3.0") && !is_newer("v0.4.0-beta", "0.3.0") && !is_newer("latest", "0.3.0"));
    }

    #[test]
    fn the_newest_finished_release_is_taken() {
        let one = |tag: &str, url: &str, pre: bool| json!({ "tag_name": tag, "prerelease": pre, "draft": false, "body": format!("- {tag}"),
            "assets": [{ "name": "source.txt" }, { "name": "SkyRust-Portable.zip", "browser_download_url": url, "digest": "sha256:AB" }] });
        let good = format!("{FILES}v0.5.0/SkyRust-Portable.zip");
        let list = json!([one("v0.4.0", "x", false), one("v0.6.0", "x", true), one("v0.5.0", &good, false), one("v0.3.0", "x", false)]);
        let r = choose(&list, "0.3.0", false).unwrap();
        assert_eq!((r.version.as_str(), r.url.as_str(), r.sum.as_str(), r.notes.as_str()), ("0.5.0", good.as_str(), "ab", "- v0.5.0\n\n- v0.4.0"));
        assert!(choose(&list, "0.5.0", false).is_none());
        // From anywhere else nothing is fetched
        assert!(choose(&json!([one("v9.0.0", "https://evil.example/SkyRust-Portable.zip", false)]), "0.3.0", false).unwrap().url.is_empty());
    }

    #[test]
    fn the_notes_are_shown_in_one_language() {
        let notes = "## New\n\n- **Music:** a command starts\n- `F8` works\n\n## الجديد\n\n- **الموسيقى:** صار يفرّق\n\n**Update:** close SkyRust";
        assert_eq!(points(notes, false), ["# New", "Music: a command starts", "F8 works"]);
        assert_eq!(points(notes, true), ["# الجديد", "الموسيقى: صار يفرّق"]);
        assert_eq!(points("- only English", true), ["only English"]);
        assert!(points("nothing listed", true).is_empty());
    }

    #[test]
    fn files_change_places_or_stay() {
        let dir = std::env::temp_dir().join(format!("skyrust_swap_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let [exe, new, old] = ["a.exe", "b.exe", "c.exe"].map(|n| dir.join(n));
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        std::fs::write(&exe, "one").unwrap();
        assert!(swap(&exe, &new, &old).is_err() && read(&exe) == "one");
        std::fs::write(&new, "two").unwrap();
        swap(&exe, &new, &old).unwrap();
        assert_eq!((read(&exe), read(&old), new.exists()), ("two".into(), "one".into(), false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Asks GitHub for real.
    #[tokio::test]
    #[ignore]
    async fn github_answers() {
        let http = reqwest::Client::builder().user_agent("SkyRust").build().unwrap();
        let list: serde_json::Value = http.get(ASK).send().await.unwrap().json().await.unwrap();
        let r = choose(&list, "0.1.0", false).unwrap();
        println!("{} {} {}\n{:#?}", r.version, r.url, r.sum, points(&r.notes, true));
        assert!(!r.url.is_empty() && r.sum.len() == 64);
    }
}
