//! Asking which one is meant, and described videos.

use super::*;

/// Boxed because a spoken question is only recognised inside `run_single_task` itself.
pub(super) fn answer_question<'a>(
    state: &'a Arc<AppState>,
    my_gen: u64,
    question: &'a str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
    Box::pin(async move {
        let ok = run_single_task(state, my_gen, AgentMode::Ask, question, None, TaskCtx::default()).await;
        if ok {
            note_looked(state, question).await;
        }
        ok
    })
}

/// The last click was wrong: goes back, forgets it and shows everything that could be meant.
pub(super) async fn retry_click(state: &Arc<AppState>, my_gen: u64, said: &str, last: LastClick) -> bool {
    let lang = state.language().await;
    crate::choices::forget(&last.page, &last.want);
    let title = foreground_title();
    let back = crate::intent::words(said).iter().any(|w| matches!(w.norm.as_str(), "back" | "return" | "ارجع" | "رجع" | "رجعني"));
    if crate::intent::is_browser_title(&title) && (back || crate::choices::page_key(&title) != last.page) {
        let st = state.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed: CursorSpeed::Normal, is_precision: false };
            let keys = Action::Hotkey { keys: vec!["alt".into(), "left".into()] };
            InputController::new().execute(&keys, profile, &st.stop_flag);
        })
        .await;
        state.push_log("step", "⚡ تنفيذ مباشر: [hotkey(alt+left)]").await;
        settle(state, my_gen, Duration::from_secs(5)).await;
    }
    let windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    if is_cancelled(state, my_gen) {
        return false;
    }
    let items = crate::target::alike(&last.want, &windows);
    if items.is_empty() {
        let ar = "ما لقيت شي ثاني بهذا الاسم. وصّفه لي أكثر.";
        answer(state, lang, ar.into(), "I can't find anything else with that name. Please describe it differently.".into()).await;
        return true;
    }
    let want = Some((last.page, last.want));
    ask_pick(state, lang, Pick { items, at: 0, open: true, asked: Instant::now(), line: None, want }).await;
    true
}

/// Marks all candidates with numbers, or points at the next one and asks whether it is right.
pub(super) async fn ask_pick(state: &Arc<AppState>, lang: Language, pick: Pick) {
    ask_pick_after(state, lang, pick, ("", "")).await
}

/// The same with something said before the question.
pub(super) async fn ask_pick_after(state: &Arc<AppState>, lang: Language, mut pick: Pick, lead: (&str, &str)) {
    if asks_later(state) {
        let list: Vec<String> = pick.items.iter().map(|x| format!("{:.40}", crate::tabs::title(&x.name))).collect();
        state.push_log("info", format!("❓ احترت بين {}: {}. أسألك بعد ما أخلص الباقي.", list.len(), list.join(" | "))).await;
        *state.pending_pick.lock().unwrap() = Some(pick);
        return;
    }
    if pick.numbered() {
        let rects: Vec<[i32; 4]> = pick.items.iter().map(|i| i.rect).collect();
        crate::mark::show_numbers(&rects, PICK_WAIT.as_millis() as u64);
        let n = rects.len();
        let list: Vec<String> = pick.items.iter().enumerate().map(|(i, x)| format!("{}: {:.40}", i + 1, crate::tabs::title(&x.name))).collect();
        state.push_log("info", format!("🔢 الاقتراحات: {}", list.join(" | "))).await;
        pick.asked = Instant::now();
        *state.pending_pick.lock().unwrap() = Some(pick);
        let ar = format!("{}لقيت {n} ممكن تقصدها. أي رقم؟", lead.0);
        answer(state, lang, ar, format!("{}I found {n} that you could mean. Which number?", lead.1)).await;
        return;
    }
    let item = &pick.items[pick.at];
    let shape = if pick.line.is_some() { crate::mark::Shape::Line } else { crate::mark::Shape::Circle };
    if item.rect != [0; 4] {
        crate::mark::show(shape, item.rect, PICK_WAIT.as_millis() as u64);
    }
    let name: String = item.name.chars().take(50).collect();
    let (n, of) = (pick.at + 1, pick.items.len());
    let ar = format!("{}هذا هو؟ «{name}» ({n} من {of}) قل إيه أو لا.", lead.0);
    let en = format!("{}Is it this one? \"{name}\" ({n} of {of}) Say yes or no.", lead.1);
    pick.asked = Instant::now();
    *state.pending_pick.lock().unwrap() = Some(pick);
    answer(state, lang, ar, en).await;
}

/// The user said yes, no or a number.
pub(super) async fn answer_pick(state: &Arc<AppState>, my_gen: u64, mut pick: Pick, reply: Reply) {
    let lang = state.language().await;
    match reply {
        Reply::Yes => {}
        Reply::Take(n) => pick.at = n,
        Reply::Cancel => {
            let ar = "تمام، ما ضغطت على شي.";
            return answer(state, lang, ar.into(), "Okay, I clicked nothing.".into()).await;
        }
        Reply::Unclear => return ask_pick(state, lang, pick).await,
        Reply::No => {
            pick.at += 1;
            if !pick.numbered() && pick.at < pick.items.len() {
                ask_pick(state, lang, pick).await;
            } else {
                let ar = "هذي كل اللي لقيتها. وصّفه لي أكثر.";
                answer(state, lang, ar.into(), "That was all I found. Please describe it differently.".into()).await;
            }
            return;
        }
    }
    let old = pick.items[pick.at].clone();
    if let (Some(q), true) = (pick.line.clone(), pick.open) {
        let at = pick.at;
        let now = tokio::task::spawn_blocking(move || crate::uia::find_lines(&q, Some(at))).await.ok().flatten();
        let ok = now.is_some_and(|l| l.get(at).is_some_and(|i| i.name == old.name));
        let (ar, en) = if ok {
            (format!("حددت: {}", old.name), format!("Selected: {}", old.name))
        } else {
            ("تغير النص. عطني الأمر مرة ثانية.".into(), "The text changed. Please say it again.".into())
        };
        answer(state, lang, ar, en).await;
        return;
    }    if !pick.open {
        answer(state, lang, "تمام.".into(), "Great.".into()).await;
        return;
    }
    if crate::appwin::step_aside() {
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
    // The page may have moved while the question was open
    let windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    let same: Vec<crate::uia::UiItem> = windows
        .iter()
        .flat_map(|w| crate::target::videos_and_shorts(&w.items).into_iter().chain(w.items.clone()))
        .filter(|i| match crate::target::any_video_id(&old.url) {
            Some(id) => crate::target::any_video_id(&i.url) == Some(id),
            None => crate::tabs::title(&i.name) == crate::tabs::title(&old.name) && i.url == old.url && i.kind == old.kind,
        })
        .collect();
    let far = |i: &crate::uia::UiItem| (i.rect[0] - old.rect[0]).abs() + (i.rect[1] - old.rect[1]).abs();
    let Some(item) = same.iter().min_by_key(|i| far(i)) else {
        let ar = "تغيرت الشاشة وما عاد أشوفه. عطني الأمر مرة ثانية.";
        answer(state, lang, ar.into(), "The screen changed and I no longer see it. Please say it again.".into()).await;
        return;
    };
    if is_cancelled(state, my_gen) {
        return;
    }
    if let Some((page, want)) = pick.want.take() {
        if state.use_memory.load(Ordering::Relaxed) {
            crate::choices::learn(&page, &want, &old, pick.at);
            state.push_log("info", format!("🧠 حفظت اختيارك لـ«{want}» في هذي الصفحة.")).await;
        }
        *state.last_click.lock().unwrap() = Some(LastClick { at: Instant::now(), page, want });
    }
    let action = crate::target::click_action(item);
    let (st, speed) = (state.clone(), state.inner.read().await.cursor_speed);
    let virtual_mode = state.ai_cursor.is_enabled();
    state.push_log("step", format!("⚡ تنفيذ مباشر: [{}]", action.summary())).await;
    let _ = tokio::task::spawn_blocking(move || {
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
        InputController::with_cursor(st.ai_cursor.clone(), virtual_mode).execute(&action, profile, &st.stop_flag);
    })
    .await;
    let name: String = crate::tabs::title(&item.name).chars().take(60).collect();
    answer(state, lang, format!("تم فتح: {name}"), format!("Opened: {name}")).await;
}

/// "Select the line with X" / "where is line 3". Lines that fit equally well are underlined one by
/// one until the user says yes. `None` when the open program does not offer its text.
pub(super) async fn run_line(state: &Arc<AppState>, query: crate::intent::LineQuery, selects: bool) -> Option<bool> {
    let lang = state.language().await;
    let q = query.clone();
    let lines = tokio::task::spawn_blocking(move || crate::uia::find_lines(&q, None)).await.ok().flatten()?;
    if lines.is_empty() {
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, "ما لقيت هذا السطر في النص المفتوح.".into(), "I can't find that line in the open text.".into()).await;
        return Some(true);
    }
    if lines.len() > 1 {
        state.step_failed.store(true, Ordering::Relaxed);
        ask_pick(state, lang, Pick { items: lines, at: 0, open: selects, asked: Instant::now(), line: Some(query), want: None }).await;
        return Some(true);
    }
    let name: String = lines[0].name.chars().take(60).collect();
    if selects || lines[0].rect == [0; 4] {
        let _ = tokio::task::spawn_blocking(move || crate::uia::find_lines(&query, Some(0))).await;
        answer(state, lang, format!("حددت: {name}"), format!("Selected: {name}")).await;
    } else {
        crate::mark::show(crate::mark::Shape::Line, lines[0].rect, 9000);
        answer(state, lang, format!("هنا: {name}"), format!("Here: {name}")).await;
    }
    Some(true)
}

/// "Where is X": points at it. Exact when Windows knows its name, otherwise the model's best guess.
pub(super) async fn run_where(
    state: &Arc<AppState>,
    my_gen: u64,
    what: &str,
    shape: Option<crate::mark::Shape>,
) -> bool {
    use crate::mark::Shape;
    const STAY_MS: u64 = 9000;
    let lang = state.language().await;
    if let Some((desc, by_title)) = described_video(&format!("open {what}")) {
        let items = match find_described_video(state, my_gen, lang, &desc, by_title, false).await {
            Seen::Video(v) => vec![v],
            Seen::Unsure(v) => v,
            _ => Vec::new(),
        };
        match items.as_slice() {
            [] => {}
            [one] => {
                crate::mark::show(shape.unwrap_or(Shape::Square), one.rect, STAY_MS);
                let name: String = one.name.chars().take(60).collect();
                answer(state, lang, format!("هنا: {name}"), format!("Here: {name}")).await;
                return true;
            }
            _ => {
                ask_pick(state, lang, Pick { items, at: 0, open: false, asked: Instant::now(), line: None, want: None }).await;
                return true;
            }
        }
    }
    let windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    let items = crate::target::named_items(what, &windows);
    if let [one] = items.as_slice() {
        crate::mark::show(shape.unwrap_or(Shape::Circle), one.rect, STAY_MS);
        let name: String = one.name.chars().take(60).collect();
        answer(state, lang, format!("هنا: {name}"), format!("Here: {name}")).await;
        return true;
    }
    if !items.is_empty() {
        ask_pick(state, lang, Pick { items, at: 0, open: false, asked: Instant::now(), line: None, want: None }).await;
        return true;
    }
    if is_cancelled(state, my_gen) {
        return false;
    }
    // Only the eyes are left. The place where the model would have clicked was one point for one thing
    let tongue = if lang == Language::Ar { " Write the labels in Arabic." } else { "" };
    let found = frames_of(state, my_gen, &format!("The user wants to be shown on it: \"{what:.200}\".{tongue}")).await;
    if is_cancelled(state, my_gen) {
        return false;
    }
    match (found.as_slice(), shape) {
        ([], _) => answer(state, lang, format!("ما لقيت «{what}» على الشاشة."), format!("I can't find \"{what}\" on the screen.")).await,
        ([(_, rect, _)], Some(shape)) => {
            crate::mark::show(shape, *rect, STAY_MS);
            answer(state, lang, format!("هنا «{what}»."), format!("Here is \"{what}\".")).await;
        }
        _ => return show_found(state, lang, found).await,
    }
    true
}
pub(super) enum Seen {    Video(crate::uia::UiItem),
    /// Several could be meant, the likeliest first.
    Unsure(Vec<crate::uia::UiItem>),
    /// The videos were looked at and none fits.
    Nothing,
    /// Not on a page with videos, or the model could not be asked.
    Unknown,
}

/// Finds "the video with the sword on it": looks at every thumbnail on its own, because a small
/// model that sees the whole page picks by title or by guess.
pub(super) async fn find_described_video(
    state: &Arc<AppState>,
    my_gen: u64,
    lang: Language,
    what: &str,
    by_title: bool,
    never_ask: bool,
) -> Seen {
    // The certainty of a plain yes/no was right far more often than a score the model makes up
    let prompt = format!("Does this picture show: {what}? Answer with one word, yes or no.");
    let want: Vec<String> = crate::intent::words(what).into_iter().map(|w| w.norm).collect();
    let live = state.live_acts();
    let (model, ctx) = {
        let g = state.inner.read().await;
        (g.model.clone(), crate::llama_rt::size(state.ctx_beside_live(g.kv_cache_tokens)))
    };
    let (mut page, mut waited) = (0, 0);
    while page < 3 {
        let windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
        let Some(w) = windows.iter().find(|w| crate::intent::is_youtube_browser_title(&w.title)) else {
            return Seen::Unknown;
        };
        let mut vids = crate::target::videos_and_shorts(&w.items);
        if vids.iter().any(|v| v.rect[3] - v.rect[1] < 56) {
            let pictures = tokio::task::spawn_blocking(crate::uia::video_pictures).await.unwrap_or_default();
            for v in &mut vids {
                let id = crate::target::any_video_id(&v.url);
                if let Some(p) = pictures.iter().find(|p| crate::target::any_video_id(&p.url) == id) {
                    *v = p.clone();
                }
            }
        }
        vids.retain(|v| v.rect[2] - v.rect[0] >= 100 && v.rect[3] - v.rect[1] >= 56);
        vids.truncate(16);
        if vids.is_empty() {
            if waited < 3 {
                waited += 1; // the page may still be loading
                tokio::time::sleep(Duration::from_millis(700)).await;
                continue;
            }
            return Seen::Unknown;
        }
        let titled = vids.iter().find(|v| {
            let have: Vec<String> = crate::intent::words(&v.name).into_iter().map(|w| w.norm).collect();
            want.iter().all(|w| have.contains(w))
        });
        if let (true, Some(v)) = (by_title, titled) {
            return Seen::Video(v.clone());
        }
        if !by_title {
            if page == 0 {
                let (ar, en) = ("أشوف صور الفيديوهات...", "Looking at the thumbnails...");
                state.overlay.show_message("SkyRust", if lang == Language::Ar { ar } else { en }, lang.is_rtl(), 4000);
            }
            let rects: Vec<[i32; 4]> = vids.iter().map(|v| v.rect).collect();
            let parts = tokio::task::spawn_blocking(move || crate::screen::capture_parts(&rects, 448)).await;
            let Ok(Ok(parts)) = parts else { return Seen::Unknown };
            let started = Instant::now();
            let mut fits: Vec<(f64, usize)> = Vec::new();
            let mut seen = Vec::new();
            for (i, part) in parts.into_iter().enumerate() {
                let ask = async {
                    if live {
                        state.llama_omni.yes_chance(&prompt, &part).await
                    } else {
                        state.ollama.yes_chance(&model, &prompt, &part, ctx).await
                    }
                };
                let v = tokio::select! {
                    v = ask => v,
                    _ = wait_cancelled(state, my_gen) => return Seen::Unknown,
                };
                let Ok(mut score) = v else { continue };
                let title = crate::intent::words(&vids[i].name);
                if score >= 0.4 && want.iter().any(|w| title.iter().any(|t| t.norm == *w)) {
                    score += 0.1; // picture and title agree
                }
                seen.push(format!("{}:{score:.3} {}", i + 1, vids[i].name.chars().take(30).collect::<String>()));
                if score >= 0.5 {
                    fits.push((score, i));
                }
            }
            state.file_log.log("LOOK", &seen.join(" | "));
            state
                .push_log("info", format!("🖼️ شفت {} صورة فيديو ({}ms)", seen.len(), started.elapsed().as_millis()))
                .await;
            fits.sort_by(|a, b| b.0.total_cmp(&a.0));
            if let Some((score, i)) = fits.first().copied() {
                let rival = fits.get(1).is_some_and(|(s, _)| score - s < 0.1);
                if never_ask || (score >= 0.8 && !rival) {
                    return Seen::Video(vids[i].clone());
                }
                return Seen::Unsure(fits.iter().take(6).map(|(_, i)| vids[*i].clone()).collect());
            }
            if seen.is_empty() {
                return Seen::Unknown;
            }
            if let Some(v) = titled {
                return Seen::Video(v.clone());
            }
        }
        if page < 2 {
            let stop = state.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let profile = MotionProfile {
                    is_game: false,
                    urgency: Urgency::Normal,
                    speed: CursorSpeed::from_str_lossy("fast"),
                    is_precision: false,
                };
                let down = Action::Scroll { delta: -6, x: Some(500), y: Some(600) };
                InputController::new().execute(&down, profile, &stop.stop_flag);
            })
            .await;
            settle(state, my_gen, Duration::from_millis(2500)).await;
        }
        page += 1;
        if is_cancelled(state, my_gen) {
            return Seen::Unknown;
        }
    }
    Seen::Nothing
}

/// Waits until the screen has stopped moving.
pub(super) async fn settle(state: &AppState, my_gen: u64, max: Duration) {
    let started = Instant::now();
    let mut last: Option<Vec<u8>> = None;
    let mut still = 0;
    while started.elapsed() < max && still < 2 && !is_cancelled(state, my_gen) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let Ok(Ok(f)) = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(320, 180, 40, false, false)).await else {
            return;
        };
        still = if last.as_ref().is_some_and(|l| changed_percent(l, &f.signature) < 1.5) { still + 1 } else { 0 };
        last = Some(f.signature);
    }
}
