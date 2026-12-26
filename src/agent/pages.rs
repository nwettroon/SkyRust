//! Videos, songs and pages in the browser.

use super::*;

/// What was said and what was really done for it. Asked why it stopped the video, it said that it did not.
pub(super) static DID: std::sync::Mutex<std::collections::VecDeque<(Instant, String, String)>> = std::sync::Mutex::new(std::collections::VecDeque::new());

pub(super) fn note_did(what: &str) {
    if let Some(d) = DID.lock().unwrap().back_mut().filter(|d| d.2.chars().count() < 260) {
        if !d.2.is_empty() {
            d.2.push_str("; ");
        }
        d.2.extend(what.chars().take(130));
    }
}

/// What was done for the last requests, without the one that is being answered now.
pub(super) fn done_lately(last: usize) -> String {
    let did = DID.lock().unwrap();
    let lines: Vec<String> = did
        .iter()
        .take(did.len().saturating_sub(1))
        .filter(|d| !d.2.is_empty() && d.0.elapsed() < Duration::from_secs(600))
        .map(|d| format!("- The user said \"{:.120}\", you did: {}", d.1, d.2))
        .collect();
    lines[lines.len().saturating_sub(last)..].join("\n")
}

pub(super) fn begin_did(goal: &str) {
    let mut did = DID.lock().unwrap();
    did.push_back((Instant::now(), goal.to_string(), String::new()));
    while did.len() > 6 {
        did.pop_front();
    }
}

/// Searching opens a page: not over a game. A playing video hides the mouse just like a game does, so a browser is
/// no game: because of that nothing was looked up and a president was made up.
pub(super) async fn can_search(state: &Arc<AppState>) -> bool {
    let page = !crate::only::on() || crate::only::window().map(crate::uia::program_of).is_some_and(|e| ["chrome", "msedge", "firefox", "brave", "opera", "vivaldi"].contains(&e.as_str()));
    page && state.inner.read().await.mode == AgentMode::Desktop && (!crate::input::mouse_is_captured() || crate::uia::front_is_browser())
}

/// The last question about the world in the talk.
pub(super) fn last_question(state: &AppState) -> Option<String> {
    // Also one that got no answer, because Google wanted to know who asks
    let mut asked: Vec<(Instant, String)> = state.talk.lock().unwrap().iter().map(|t| (t.0, t.1.clone())).collect();
    asked.extend(DID.lock().unwrap().iter().map(|d| (d.0, d.1.clone())));
    asked.sort_by_key(|a| a.0);
    asked.iter().rev().filter(|t| t.0.elapsed() < Duration::from_secs(600)).map(|t| crate::intent::strip_opening(&t.1).to_string()).find(|q| {
        let about_me = crate::intent::words(q).iter().any(|w| matches!(w.norm.as_str(), "you" | "your" | "انت" | "screen" | "tab" | "tabs"));
        is_question(q) && !about_me && q.split_whitespace().count() >= 3
    })
}

/// Whether what is to be clicked can be seen at all. "Halta from Kalami" was clicked twice somewhere.
pub(super) async fn is_there(state: &Arc<AppState>, my_gen: u64, what: &str) -> bool {
    let Ok(Ok(f)) = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 80, false, false)).await else { return true };
    let form = serde_json::json!({ "type": "object", "properties": { "seen": { "type": "string" }, "fits": { "type": "boolean" } }, "required": ["seen", "fits"] });
    let ask = format!(
        "The user wants to click \"{what}\". The words come from speech recognition and may be nonsense. In seen, name the button, link, icon or thing in this picture \
         that comes closest, as it is written or looks there. fits is true only if that really is what the user names; false if the words make no sense or it is something else."
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask, "images": [f.base64] }]), Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return false,
    };
    let Some(v) = raw.ok().and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()) else { return true };
    // "Subscribe" was asked for, "Subscribe" was seen, and it still said that this is something else
    let fits = v["fits"].as_bool().unwrap_or(true) || says_name(what, v["seen"].as_str().unwrap_or_default());
    state.push_log("info", format!("👁️ أدور «{what:.60}»: {:.60} ({})", v["seen"].as_str().unwrap_or_default(), if fits { "هو" } else { "مو هو" })).await;
    fits
}

pub(super) async fn say_not_there(state: &Arc<AppState>, what: &str) {
    state.step_failed.store(true, Ordering::Relaxed);
    let ar = format!("ما أشوف «{what}» على الشاشة، فما ضغطت شي. وش اسمه هناك؟");
    let en = format!("I can't see \"{what}\" on the screen, so I clicked nothing. What is it called there?");
    answer(state, state.language().await, ar, en).await;
}

/// When the quality of the video was asked for: a bare number after it is the answer.
pub(super) static QUALITY: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// "Change the quality to 480": through the menu of the player. It took three minutes of clicking around.
pub(super) async fn run_quality(state: &Arc<AppState>, lang: Language, goal: &str) -> Option<bool> {
    use crate::context::Quality;
    use crate::page::QualitySet;
    let asked = QUALITY.lock().unwrap().is_some_and(|q| q.elapsed() < Duration::from_secs(60));
    let want = crate::context::quality(goal, asked)?;
    let window = crate::uia::front_youtube()?;
    if std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        state.push_log("step", format!("⚙️ جودة الفيديو: {want:?}")).await;
        *QUALITY.lock().unwrap() = (want == Quality::Ask).then(Instant::now);
        return Some(true);
    }
    let done = tokio::task::spawn_blocking(move || {
        focus_window(window);
        crate::page::set_quality(window, want)
    })
    .await
    .ok()?;
    let (ok, ar, en) = match done {
        QualitySet::Done(q) => {
            *QUALITY.lock().unwrap() = Some(Instant::now());
            state.push_log("step", format!("⚙️ جودة الفيديو: {q}")).await;
            (true, format!("خليت الجودة {q}."), format!("The quality is now {q}."))
        }
        QualitySet::There(list) => {
            *QUALITY.lock().unwrap() = Some(Instant::now());
            let list = list.join(", ");
            (want == Quality::Ask, format!("أي جودة تبي؟ الموجود: {list}."), format!("Which quality? There is {list}."))
        }
        // Some other page of YouTube, without a player
        QualitySet::NoPlayer => (false, "ما لقيت إعدادات الجودة. افتح الفيديو نفسه أول.".into(), "I can't find the quality settings. Open the video itself first.".into()),
    };
    answer(state, lang, ar, en).await;
    Some(ok)
}

/// "Three new File Explorer tabs": they were opened in the browser.
pub(super) async fn run_folder_tabs(state: &Arc<AppState>, my_gen: u64, n: usize) -> bool {
    let folders = || crate::intent::close_request("close the folders").map(|r| crate::uia::windows_to_close(&r, &[])).unwrap_or_default();
    let mut open = folders();
    let mut left = n;
    if open.is_empty() {
        if !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::OpenApp { app: "explorer".into() }])).await {
            return false;
        }
        for _ in 0..25 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            open = folders();
            if !open.is_empty() || is_cancelled(state, my_gen) {
                break;
            }
        }
        left -= 1; // it opens with one
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let Some((window, _)) = open.first().cloned() else { return false };
    if !tokio::task::spawn_blocking(move || focus_window(window)).await.unwrap_or(false) || is_cancelled(state, my_gen) {
        return false;
    }
    let keys = (0..left).flat_map(|_| [Action::Hotkey { keys: vec!["ctrl".into(), "t".into()] }, Action::Wait { ms: 350 }]).collect::<Vec<_>>();
    let ok = keys.is_empty() || run_act_boxed(state, my_gen, crate::brain::Run::Do(keys)).await;
    if ok {
        answer(state, state.language().await, format!("فتحت {n} من تبويبات المجلدات."), format!("Opened {n} File Explorer {}.", if n == 1 { "tab" } else { "tabs" })).await;
    }
    ok
}

/// The request before this one, and what was done for it. The model decides whether the new one leans on it:
/// going by words like "it" missed "now dogs" and "a bit more".
pub(super) static EARLIER: std::sync::Mutex<Option<(Instant, String, String)>> = std::sync::Mutex::new(None);

/// "Show me the game you recommended" was searched for with exactly these words: its name stood only in the last answer.
pub(super) fn with_talk(state: &AppState, request: String) -> String {
    let talk = state.talk.lock().unwrap();
    let recent = talk.iter().filter(|t| t.0.elapsed() < Duration::from_secs(300) && !t.2.trim().is_empty());
    let said = crate::history::talk(recent.map(|t| (t.1.as_str(), t.2.as_str())), 2);
    crate::history::with_talk(&said, request)
}

pub(super) fn with_earlier(goal: &str) -> String {
    let earlier = EARLIER.lock().unwrap().clone().filter(|e| e.0.elapsed() < Duration::from_secs(180) && e.1 != goal);
    let Some((_, said, done)) = earlier else { return goal.to_string() };
    let done = if done.is_empty() { String::new() } else { format!(", done as: {done}") };
    format!(
        "(The request before this one: \"{said:.160}\"{done}. If the new request is complete by itself, forget that one. \
         If it only makes sense together with it: \"more\" or \"again\" is the same step, \"too much\" or \"put it back\" is the opposite step, \
         \"and dogs\" or \"no, dogs\" is the same step with the new thing.)\nNew request: {goal}"
    )
}

/// The videos of the YouTube page in front that have a title, those of an album or a mix last.
pub(super) async fn videos_on_page() -> Option<(String, Vec<crate::uia::UiItem>)> {
    let windows = read_windows_within(3, Duration::from_millis(1200), Duration::from_millis(2500)).await;
    let page = windows.iter().find(|w| crate::intent::is_youtube_browser_title(&w.title))?;
    let mut list = crate::target::videos(&page.items);
    list.retain(|v| crate::mend::is_title(&v.name));
    list.sort_by_key(|v| v.url.contains("list="));
    Some((page.title.clone(), list))
}

/// The video on the YouTube page in front whose title holds the name; `any`: one that holds most of it will do.
/// Never just the first: that opened another song and said it was playing.
pub(super) async fn song_on_page(name: &str, any: bool) -> Option<crate::uia::UiItem> {
    let (_, list) = videos_on_page().await?;
    if let Some(v) = list.iter().find(|v| crate::page::title_has(&v.name, name)) {
        return Some(v.clone());
    }
    let mut best: Option<(f32, &crate::uia::UiItem)> = None;
    for v in list.iter().filter(|v| any && !v.url.contains("list=")) {
        let s = crate::mend::title_share(&v.name, name);
        if s >= 0.6 && best.is_none_or(|b| s > b.0) {
            best = Some((s, v));
        }
    }
    best.map(|b| b.1.clone())
}

/// "Click the song", "click Lost on You" on YouTube: the video itself by its address. By the names of what can be clicked
/// it was the album in the corner, or an entry of its list. `None`: something else is meant.
pub(super) async fn song_clicked(state: &Arc<AppState>, my_gen: u64, click: &str) -> Option<bool> {
    if !crate::intent::is_youtube_browser_title(&foreground_title()) || crate::page::names_button(click) {
        return None;
    }
    let album = crate::intent::words(click).iter().any(|w| matches!(w.norm.as_str(), "album" | "playlist" | "mix" | "channel" | "tab" | "الالبوم" | "القائمه" | "القناه"));
    if album {
        return None;
    }
    let results = tokio::task::spawn_blocking(|| crate::page::link(crate::uia::front_browser()?)).await.ok().flatten().is_some_and(|l| l.contains("/results"));
    let name = if crate::mend::means_song(click) {
        crate::mend::searched_title(&foreground_title()).filter(|_| results)?
    } else {
        crate::mend::video_named(click).filter(|n| n.contains(' '))?
    };
    let v = song_on_page(&name, results).await?;
    state.push_log("info", format!("🎵 المقصود الفيديو نفسه: «{name}»")).await;
    Some(open_video(state, my_gen, &v).await)
}

/// Goes to the video's own address: nothing beside it can be hit.
pub(super) async fn open_video(state: &Arc<AppState>, my_gen: u64, v: &crate::uia::UiItem) -> bool {
    let lang = state.language().await;
    let Some(id) = crate::target::any_video_id(&v.url) else { return false };
    let name: String = v.name.chars().take(70).collect();
    let go = vec![
        Action::Hotkey { keys: vec!["ctrl".into(), "l".into()] },
        Action::TypeText { text: format!("https://www.youtube.com/watch?v={id}") },
        Action::KeyPress { key: "delete".into() },
        Action::KeyPress { key: "enter".into() },
    ];
    state.push_log("step", format!("🎵 أفتح: {name}")).await;
    let ok = run_act_boxed(state, my_gen, crate::brain::Run::Browser(go)).await;
    if ok {
        answer(state, lang, format!("شغلت: {name}"), format!("Playing: {name}")).await;
    }
    ok
}

/// "Open the song X": it used to stop at the search results.
pub(super) async fn run_song(state: &Arc<AppState>, my_gen: u64, lang: Language, goal: &str) -> Option<bool> {
    let crate::page::Song { mut name, new_tab } = crate::page::song(goal)?;
    if plan(goal).len() > 1 && crate::intent::parse_search(goal).is_none() {
        return None;
    }
    let before = state.sure_name.lock().unwrap().clone().filter(|f| f.0.elapsed() < Duration::from_secs(600));
    if let Some((_, said)) = before.filter(|f| crate::page::nearly(&name, &f.1)) {
        state.push_log("info", format!("👂 «{name}» قصدك فيها «{said}» اللي قلتها قبل.")).await;
        name = said;
    }
    state.name_it(&name);
    if new_tab {
        let url = format!("https://www.youtube.com/results?search_query={}", crate::input::url_encode_query(&name));
        // Also opens the browser when none is there
        if !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::OpenUrl { url }])).await {
            return Some(false);
        }
        tokio::time::sleep(Duration::from_millis(1500)).await; // the old tab is still in front
    } else {
        if let Some(v) = song_on_page(&name, false).await {
            *state.sure_name.lock().unwrap() = Some((Instant::now(), name));
            return Some(open_video(state, my_gen, &v).await);
        }
        let search = Step { text: format!("search youtube for {name}"), ..Default::default() };
        if !run_plan_boxed(state, my_gen, vec![search]).await {
            return Some(false);
        }
    }
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) && !is_cancelled(state, my_gen) {
        if let Some(v) = song_on_page(&name, started.elapsed() > Duration::from_secs(5)).await {
            return Some(open_video(state, my_gen, &v).await);
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    if !is_cancelled(state, my_gen) {
        let items: Vec<_> = videos_on_page().await.map(|p| p.1).unwrap_or_default().into_iter().filter(|v| !v.url.contains("list=") && v.rect[3] > v.rect[1]).take(5).collect();
        if items.len() > 1 {
            state.step_failed.store(true, Ordering::Relaxed);
            ask_pick(state, lang, Pick { items, at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
            return Some(true);
        }
        let (ar, en) = (format!("بحثت عن «{name}» بس ما لقيت فيديو أشغله."), format!("I searched for \"{name}\" but found no video to play."));
        answer(state, lang, ar, en).await;
    }
    Some(false)
}

/// YouTube's buttons and the link of the page, by name instead of by picture.
pub(super) async fn run_page(state: &Arc<AppState>, lang: Language, goal: &str) -> Option<bool> {
    use crate::page::{self, Pressed};
    if page::copies_link(goal) {
        let copied = tokio::task::spawn_blocking(|| {
            let link = page::link(crate::uia::front_browser()?)?;
            page::set_clipboard(&link).then_some(link)
        })
        .await
        .ok()?;
        let (ar, en) = match &copied {
            Some(l) => (format!("نسخت الرابط: {l}"), "Copied the link.".to_string()),
            None => ("ما قدرت أقرأ رابط الصفحة. لازم المتصفح يكون مفتوح.".into(), "I could not read the link. A browser has to be open.".into()),
        };
        state.name_it("link");
        answer(state, lang, ar, en).await;
        return Some(copied.is_some());
    }
    let button = page::button(goal)?;
    let pressed = tokio::task::spawn_blocking(move || crate::uia::front_youtube().map(|w| page::press(w, button))).await.ok()??;
    state.name_it(button.en);
    let (ok, ar, en) = match pressed {
        Pressed::Done => (true, format!("ضغطت {}.", button.ar), format!("Pressed {}.", button.en)),
        Pressed::Already => (true, format!("{} مضغوط من قبل.", button.ar), format!("{} is already on.", button.en)),
        Pressed::NotThere => (
            false,
            format!("ما لقيت زر {} في هذي الصفحة. افتح الفيديو نفسه أول.", button.ar),
            format!("There is no {} button on this page. Open the video itself first.", button.en),
        ),
    };
    state.push_log("step", format!("⚡ زر {} في الصفحة: {}", button.en, if ok { "تم" } else { "غير موجود" })).await;
    answer(state, lang, ar, en).await;
    Some(ok)
}
