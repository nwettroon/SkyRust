//! Folders and programs.

use super::*;

pub(super) type Folder = (&'static str, &'static str, std::path::PathBuf);

/// One of the known folders inside a longer command: "click the downloads folder" was looked for on the screen.
pub(super) fn folder_act(a: &crate::brain::Act) -> Option<Folder> {
    let named = crate::intent::words(&a.text).iter().any(|w| matches!(w.norm.as_str(), "folder" | "folders" | "مجلد" | "ملف"));
    if !(a.what == "open_app" || a.what == "click" && named) {
        return None;
    }
    crate::files::folder_to_open(&crate::intent::fix_heard(&format!("open {}", a.text)))
}

/// "The loads folder": no such folder is to be seen, so the one of this PC that sounds like it is asked about.
pub(super) async fn near_folder(state: &Arc<AppState>, text: &str) -> bool {
    let t = crate::intent::words(text);
    if t.len() > 7 || !t.iter().any(|w| matches!(w.norm.as_str(), "folder" | "مجلد" | "المجلد")) {
        return false;
    }
    let bare = t.iter().map(|w| w.orig.as_str()).filter(|w| !["open", "go", "click", "to"].contains(&w.to_lowercase().as_str())).collect::<Vec<_>>().join(" ");
    let mut names = crate::mend::folders();
    names.extend(tokio::task::spawn_blocking(crate::files::desktop_folders).await.unwrap_or_default());
    let Some(known) = crate::mend::nearest(&bare, &names) else { return false };
    let windows = read_windows_within(4, Duration::from_millis(600), Duration::from_millis(2000)).await;
    if parse_target(&format!("open {bare}")).is_some_and(|t| find_target(&t, &windows).is_some()) {
        return false;
    }
    ask_meant(state, &format!("{known} folder"), format!("open the {known} folder")).await;
    true
}

pub(super) async fn open_folder(state: &Arc<AppState>, (ar, en, path): Folder) -> bool {
    if !crate::only::may_leave() {
        say_only(state).await;
        return false;
    }
    state.push_log("step", format!("⚡ فتح المجلد: {}", path.display())).await;
    let dry = std::env::var_os("SKYRUST_DRY_RUN").is_some();
    let ok = dry || std::process::Command::new("explorer.exe").arg(&path).spawn().is_ok();
    let (ar, en) = if ok { (format!("فتحت {ar}."), format!("Opened {en}.")) } else { (format!("ما قدرت أفتح {ar}."), format!("I could not open {en}.")) };
    answer(state, state.language().await, ar, en).await;
    ok
}

/// Whether the button that came closest is what the user means. The closest one was pressed whatever it was called.
pub(super) async fn fits_click(state: &Arc<AppState>, my_gen: u64, want: &str, goal: &str, item: &crate::uia::UiItem) -> bool {
    if let Some(fits) = crate::mend::click_fits(want, &item.name) {
        return fits;
    }
    let form = serde_json::json!({ "type": "object", "properties": { "fits": { "type": "boolean" } }, "required": ["fits"] });
    let ask = format!(
        "A user of a computer said: \"{goal:.300}\"\nFor that, \"{want:.120}\" is to be clicked. The only thing found has this name: \"{:.120}\"\n\
         Names can be in another language than the request, or use another word for the same thing (sign in and log in, give money and donate). \
         fits: true only if it is the thing the user means; false if it is something else.",
        item.name
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return false,
    };
    let fits = raw.ok().and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()).and_then(|v| v["fits"].as_bool()).unwrap_or(false);
    state.push_log("info", format!("🤔 «{want:.50}» هو «{:.50}»؟ {}", item.name, if fits { "إيه" } else { "لا، أسأل" })).await;
    fits
}

/// The program that was not found: "it is in the downloads folder" right after it tells where it is.
pub(super) static WHERE_IS: std::sync::Mutex<Option<(Instant, String)>> = std::sync::Mutex::new(None);

pub(super) async fn open_program(state: &Arc<AppState>, my_gen: u64, name: &str, path: &std::path::Path) -> bool {
    let (ids, front) = (crate::uia::window_ids(), front_window());
    state.push_log("step", format!("⚡ فتح: {}", path.display())).await;
    let dry = std::env::var_os("SKYRUST_DRY_RUN").is_some();
    let free = crate::only::may_leave();
    let ok = !is_cancelled(state, my_gen) && (!free || dry || std::process::Command::new("explorer.exe").arg(path).spawn().is_ok());
    ok && app_showed(state, my_gen, name, &ids, &front).await
}

/// The answer to "which folder is it in?": the program is looked for there, opened, and its place is kept.
pub(super) async fn told_where(state: &Arc<AppState>, my_gen: u64, said: &str) -> Option<bool> {
    let name = WHERE_IS.lock().unwrap().take().filter(|w| w.0.elapsed() < Duration::from_secs(120))?.1;
    // Something else is wanted now
    if crate::intent::looks_like_command(said) {
        return None;
    }
    let text = said.to_string();
    let (folder, dir) = tokio::task::spawn_blocking(move || crate::files::place_said(&text)).await.ok()??;
    let (at, wanted) = (dir.clone(), name.clone());
    let found = tokio::task::spawn_blocking(move || crate::files::in_folder(&at, &wanted)).await.unwrap_or_default();
    let lang = state.language().await;
    let Some(one) = found.iter().min_by_key(|f| (f.name.chars().count(), f.path.components().count())) else {
        *WHERE_IS.lock().unwrap() = Some((Instant::now(), name.clone()));
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, format!("دورت في {folder} وما لقيت «{name}». في أي مجلد هو؟"), format!("I looked in {folder} and did not find \"{name}\". Which folder is it in?")).await;
        return Some(false);
    };
    let ok = open_program(state, my_gen, &one.name, &one.path).await;
    if ok && state.use_memory.load(Ordering::Relaxed) {
        state.memory.write().await.teach_place(&name, &one.path);
        state.push_log("info", format!("📍 حفظت مكان «{name}»: {}", one.path.display())).await;
        answer(state, lang, format!("فتحت {} وحفظت مكانه.", one.name), format!("Opened {}, and I will remember where it is.", one.name)).await;
    }
    Some(ok)
}

/// A game that is not found by its name is often started by something called otherwise: the launchers of this PC, to
/// choose from. Empty when the name is no game.
pub(super) async fn launchers_for(state: &Arc<AppState>, my_gen: u64, name: &str) -> Vec<String> {
    let all = tokio::task::spawn_blocking(crate::files::starters).await.unwrap_or_default();
    let mut l: Vec<String> = all.into_iter().map(|f| f.name).filter(|n| n.to_lowercase().contains("launcher")).collect();
    l.sort();
    l.dedup();
    l.truncate(5);
    if l.is_empty() {
        return l;
    }
    let form = serde_json::json!({ "type": "object", "properties": { "game": { "type": "boolean" } }, "required": ["game"] });
    let ask = format!("Somebody wants to open \"{name:.80}\" on a computer. Is that the name of a video game?");
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return Vec::new(),
    };
    let game = raw.ok().and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()).and_then(|v| v["game"].as_bool()).unwrap_or(false);
    if game { l } else { Vec::new() }
}

/// A program of whatever PC this is, for a name that fits none by its letters: the model gets the list of what is there
/// now. "Minecraft" can stand there as the launcher that starts it.
pub(super) async fn likely_program(state: &Arc<AppState>, my_gen: u64, name: &str) -> Option<String> {
    let mut all = tokio::task::spawn_blocking(crate::files::starters).await.unwrap_or_default();
    let mut seen: Vec<String> = Vec::new();
    all.retain(|f| {
        let low = f.name.to_lowercase();
        let new = !["uninstall", "readme", "help"].iter().any(|b| low.contains(b)) && !seen.contains(&low);
        seen.push(low);
        new
    });
    let found = likely_file(state, my_gen, name, &all).await;
    state.push_log("info", format!("🤔 «{name}» من {} برنامج على الجهاز: {}", all.len(), found.as_deref().unwrap_or("ولا واحد"))).await;
    found
}

/// The user wants to hear or see it, not to look for it.
pub(super) fn plays(goal: &str) -> bool {
    let w: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| w.iter().any(|x| l.contains(&x.as_str()));
    has(&["play", "listen", "شغل", "وشغل", "شغلي", "اسمع"]) && !has(&["search", "find", "ابحث", "دور"])
}

/// The results of a search once the page has stopped growing: half loaded it showed one, and that one was opened.
pub(super) async fn results_shown(state: &Arc<AppState>, my_gen: u64, query: &str) -> Vec<crate::uia::UiItem> {
    let started = Instant::now();
    let mut before: Vec<crate::uia::UiItem> = Vec::new();
    while started.elapsed() < Duration::from_secs(8) && !is_cancelled(state, my_gen) {
        let windows = read_windows_within(1, Duration::from_millis(2500), Duration::from_millis(4000)).await;
        let now = crate::target::results_about(query, &windows).unwrap_or_default();
        let same = now.len() == before.len() && now.iter().zip(&before).all(|(a, b)| a.name == b.name && a.rect == b.rect);
        if same && !now.is_empty() {
            return now;
        }
        before = now;
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    before
}

pub(super) fn says_first(goal: &str) -> bool {
    crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "first" | "top" | "اول" | "الاول" | "الاولي"))
}

/// After a search, "the page" or the very words searched for mean its result.
pub(super) fn means_the_result(click: &str, query: &str) -> bool {
    let searched: Vec<String> = crate::intent::words(query).into_iter().map(|w| w.norm).collect();
    let general = |w: &str| {
        matches!(w, "click" | "open" | "the" | "a" | "on" | "first" | "top" | "official" | "page" | "result" | "results" | "site" | "website" | "link" | "it" | "one" | "search" | "homepage" | "home" | "of" | "for" | "google" | "bing" | "about" | "with" | "and")
    };
    crate::intent::words(click).iter().all(|w| general(&w.norm) || searched.contains(&w.norm) || !w.norm.chars().any(char::is_alphanumeric))
}
