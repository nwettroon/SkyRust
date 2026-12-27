//! Looking at the screen ahead of time.

use super::*;

/// Keeps the names of what is on the screen up to date while the microphone is open, so that they are there
/// when the command comes. Looks at a tiny picture and asks Windows again only when it changed.
pub async fn watch_screen(state: Arc<AppState>) {
    let mut last: Option<(Vec<u8>, Option<(isize, String)>)> = None;
    let mut read_at = Instant::now();
    // A playing video changes all the time: then it is read ever more rarely
    let mut gap = Duration::from_secs(2);
    loop {
        tokio::time::sleep(Duration::from_millis(600)).await;
        let idle = state.always_listen_flag.load(Ordering::Relaxed) && !state.running_flag.load(Ordering::Relaxed);
        if !idle || state.eyes.load(Ordering::Relaxed) == EYES_PICTURE || crate::input::mouse_is_captured() {
            last = None;
            continue;
        }
        let shot = tokio::task::spawn_blocking(|| (capture_jpeg_with_grid(320, 180, 40, false, false), front_window())).await;
        let Ok((Ok(f), front)) = shot else { continue };
        let same_window = last.as_ref().is_some_and(|l| l.1 == front);
        let same = same_window && last.as_ref().is_some_and(|l| changed_percent(&l.0, &f.signature) < 0.4);
        if same && crate::uia::still_good() {
            gap = Duration::from_secs(2);
        } else if !same_window || read_at.elapsed() >= gap {
            crate::uia::read_now();
            read_at = Instant::now();
            gap = if same_window { (gap * 2).min(Duration::from_secs(10)) } else { Duration::from_secs(2) };
            last = Some((f.signature, front));
        }
    }
}

/// The model that decides what a request means looks at the screen itself, instead of knowing only the window's name.
pub static SEES_FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the model has already taken in while the user was speaking: the picture for clicking by eye, and the one for
/// choosing among the names of the buttons.
#[derive(Clone)]
pub(super) struct Studied {
    pub(super) at: Instant,
    /// Not cut short by a command: the model has all of it.
    pub(super) ready: bool,
    pub(super) front: Option<(isize, String)>,
    pub(super) model: String,
    pub(super) lang: Language,
    pub(super) full: CapturedFrame,
    pub(super) small: CapturedFrame,
}

pub(super) static STUDIED: std::sync::Mutex<Option<Studied>> = std::sync::Mutex::new(None);

/// Places that change all the time by themselves, like a playing video, and when that was last seen.
pub(super) static MOVING: std::sync::Mutex<Option<(Instant, Vec<bool>)>> = std::sync::Mutex::new(None);

/// The places that changed in at least half of the last looks.
pub(super) fn moving(looks: &VecDeque<Vec<u8>>) -> Vec<bool> {
    let size = looks.back().map_or(0, Vec::len);
    let pairs: Vec<_> = looks.iter().zip(looks.iter().skip(1)).filter(|(a, b)| a.len() == size && b.len() == size).collect();
    (0..size).map(|i| pairs.len() >= 4 && pairs.iter().filter(|(a, b)| a[i].abs_diff(b[i]) > 2).count() * 2 >= pairs.len()).collect()
}

/// How much has changed (0..100), leaving out what always moves. If that is a large part, nothing is left out.
pub(super) fn really_changed(a: &[u8], b: &[u8], moves: &[bool]) -> f32 {
    let skipped = moves.iter().filter(|m| **m).count();
    if a.len() != b.len() || moves.len() != a.len() || skipped * 5 > moves.len() * 2 {
        return changed_percent(a, b);
    }
    let changed = a.iter().zip(b).zip(moves).filter(|((x, y), m)| !**m && x.abs_diff(**y) > 2).count();
    changed as f32 * 100.0 / (a.len() - skipped).max(1) as f32
}

/// So little has changed (a clock, a blinking caret) that every button is still where it was.
pub(super) fn same_screen(a: &CapturedFrame, b: &CapturedFrame) -> bool {
    let moves = MOVING.lock().unwrap().clone().filter(|m| m.0.elapsed() < Duration::from_secs(4)).map(|m| m.1).unwrap_or_default();
    a.target_w == b.target_w && a.target_h == b.target_h && a.view == b.view && really_changed(&a.signature, &b.signature, &moves) < 0.3
}

/// The picture the model knows already, if the screen still looks like that. Otherwise the new one counts.
pub(super) fn studied(now: &CapturedFrame, small: bool) -> Option<String> {
    let s = STUDIED.lock().unwrap().clone().filter(|s| s.at.elapsed() < Duration::from_secs(240) && s.front == front_window())?;
    let known = if small { s.small } else { s.full };
    same_screen(&known, now).then_some(known.base64)
}

/// From the first word on, the model looks at the screen, and again whenever it changes: when the command is complete,
/// the picture has been taken in.
pub fn open_eyes(state: &Arc<AppState>) {
    if state.running_flag.load(Ordering::Relaxed) || LOOKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let st = state.clone();
    tokio::spawn(async move {
        let (w, h, q) = st.active_capture_params().await;
        st.live_vision.configure(true, w, h, q, false, false);
        let (mut first, mut quiet) = (true, 0);
        // Only a noise, or a command that needed no picture: it ends by itself
        while quiet < 16 && !st.running_flag.load(Ordering::Relaxed) {
            let hears = st.vad_hearing_flag.load(Ordering::Relaxed) || st.recording_flag.load(Ordering::Relaxed);
            if hears || first {
                tokio::select! {
                    _ = study_screen(&st, (w, h, q), false) => {}
                    // The command is there: it goes first
                    _ = async { while !st.running_flag.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_millis(30)).await } } => {}
                }
            }
            first = false;
            quiet = if hears { 0 } else { quiet + 1 };
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if !st.running_flag.load(Ordering::Relaxed) {
            st.live_vision.configure(false, w, h, q, false, false);
        }
        LOOKING.store(false, Ordering::SeqCst);
    });
}

pub(super) static LOOKING: AtomicBool = AtomicBool::new(false);
/// The model that clicks and its helper were seen on the graphics card together.
pub(super) static BOTH_FIT: AtomicBool = AtomicBool::new(false);

pub(super) fn early_mark(model: &str) -> u8 {
    use crate::fit::Keeps;
    if is_omni_video_model(model) || !sees_images(model) {
        return 3;
    }
    let Some(f) = crate::fit::known(model) else { return 0 };
    let alone = crate::ollama::detect_model_style(model) == crate::ollama::ModelStyle::Json;
    let works = if alone { f.clicks != Keeps::No || f.names != Keeps::No } else { f.clicks != Keeps::No && BOTH_FIT.load(Ordering::Relaxed) };
    if works { 1 } else { 2 }
}

/// Speaking, or a command: whatever is done meanwhile stops at once.
pub(super) async fn until_needed(state: &Arc<AppState>) {
    while !needed(state) {
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

pub(super) fn needed(state: &Arc<AppState>) -> bool {
    [&state.running_flag, &state.vad_hearing_flag, &state.recording_flag].iter().any(|f| f.load(Ordering::Relaxed))
}

/// While nobody speaks: once the screen has been still for a moment the model takes it in, one time for each screen, so
/// the command finds it ready. A model that is new to the program is tried first.
pub async fn look_at_rest(state: Arc<AppState>) {
    let mut looks: VecDeque<Vec<u8>> = VecDeque::new();
    let mut front = None;
    let mut still = 0u32;
    let mut done: Option<(Vec<u8>, Option<(isize, String)>, String)> = None;
    let mut tried: Option<(Instant, String)> = None;
    loop {
        tokio::time::sleep(Duration::from_millis(700)).await;
        let live = state.llama_mode_flag.load(Ordering::Relaxed);
        if live || state.running_flag.load(Ordering::Relaxed) || crate::input::mouse_is_captured() || crate::uia::front_fills_screen() {
            looks.clear();
            still = 0;
            continue;
        }
        let (model, mode, here, kv, on_card) = {
            let g = state.inner.read().await;
            let here = g.available_models.contains(&g.model);
            let on_card: Vec<String> = g.loaded_models.iter().filter(|m| m.size_vram_mb * 10 >= m.size_mb * 9).map(|m| m.name.clone()).collect();
            (g.model.clone(), g.mode, here, state.ctx_beside_live(g.kv_cache_tokens), on_card)
        };
        if crate::ollama::detect_model_style(&model) != crate::ollama::ModelStyle::Json {
            let helper = names_model(&state).await;
            if on_card.contains(&model) && helper.is_some_and(|h| on_card.contains(&h)) {
                BOTH_FIT.store(true, Ordering::Relaxed);
            }
        }
        if mode != AgentMode::Desktop || !here {
            continue;
        }
        let new = early_mark(&model) == 0 && !tried.as_ref().is_some_and(|t| t.1 == model && t.0.elapsed() < Duration::from_secs(1800));
        if new && !needed(&state) && !LOOKING.swap(true, Ordering::SeqCst) {
            state.push_log("info", "🔎 موديل جديد: أفحص إذا يقدر يحلل الشاشة قبل أمرك (مرة وحدة بس).").await;
            let started = Instant::now();
            tokio::select! {
                outcome = state.ollama.try_early(&model, kv) => {
                    match outcome {
                        Ok(fit) => {
                            crate::fit::save(&model, fit);
                            let said = if early_mark(&model) == 1 { "🟢 ضبط معه: يحلل الشاشة قبل أمرك." } else { "🔵 ما ضبط معه: يشتغل عادي، بس يحلل الشاشة بعد أمرك." };
                            state.push_log("info", format!("{said} ({} ثانية)", started.elapsed().as_secs())).await;
                        }
                        Err(e) => {
                            tracing::warn!("trying {model}: {e}");
                            tried = Some((Instant::now(), model.clone()));
                        }
                    }
                }
                // Tried again at the next quiet moment
                _ = until_needed(&state) => {}
            }
            LOOKING.store(false, Ordering::SeqCst);
            continue;
        }
        // Only while commands can come: an open window alone must not keep the graphics card busy
        let recent = MIND_USED.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(600));
        let ready = state.always_listen_flag.load(Ordering::Relaxed) || recent;
        if !state.rest_look.load(Ordering::Relaxed) || !ready || state.eyes.load(Ordering::Relaxed) == EYES_NAMES {
            continue;
        }
        let shot = tokio::task::spawn_blocking(|| (capture_jpeg_with_grid(320, 180, 40, false, false), front_window())).await;
        let Ok((Ok(small), now_front)) = shot else { continue };
        if now_front != front {
            looks.clear();
            still = 0;
        }
        front = now_front;
        looks.push_back(small.signature);
        if looks.len() > 7 {
            looks.pop_front();
        }
        let moves = moving(&looks);
        let sig = looks.back().unwrap();
        let calm = looks.len() > 1 && really_changed(&looks[looks.len() - 2], sig, &moves) < 0.4;
        *MOVING.lock().unwrap() = Some((Instant::now(), moves.clone()));
        still = if calm { still + 1 } else { 0 };
        let same = done.as_ref().is_some_and(|d| d.1 == front && d.2 == model && really_changed(&d.0, sig, &moves) < 0.3);
        if still < 2 || same || needed(&state) || LOOKING.swap(true, Ordering::SeqCst) {
            continue;
        }
        let seen = sig.clone();
        let size = state.active_capture_params().await;
        tokio::select! {
            _ = study_screen(&state, size, true) => done = Some((seen, front.clone(), model)),
            _ = until_needed(&state) => {}
        }
        LOOKING.store(false, Ordering::SeqCst);
    }
}

/// The model that chooses among the names of the buttons: the chosen one, or the helper of one that only knows clicks.
pub(super) async fn names_model(state: &Arc<AppState>) -> Option<String> {
    let g = state.inner.read().await;
    let able = |m: &&str| g.available_models.iter().any(|a| a == m) && crate::ollama::detect_model_style(m) == crate::ollama::ModelStyle::Json;
    let found = [g.model.as_str(), g.desktop_model.as_str(), "qwen3-vl:4b-instruct", "qwen3-vl:2b-instruct"].into_iter().find(able);
    found.map(str::to_string)
}

pub(super) async fn study_screen(state: &Arc<AppState>, (w, h, q): (u32, u32, u8), resting: bool) {
    use crate::fit::Keeps;
    let eyes = state.eyes.load(Ordering::Relaxed);
    if eyes == EYES_NAMES || state.llama_mode_flag.load(Ordering::Relaxed) || crate::input::mouse_is_captured() {
        return;
    }
    let (model, mode, lang, kv) = {
        let g = state.inner.read().await;
        (g.model.clone(), g.mode, g.language, state.ctx_beside_live(g.kv_cache_tokens))
    };
    let namer = names_model(state).await.filter(|m| eyes != EYES_PICTURE && crate::fit::names(m) != Keeps::No);
    // A model that only clicks needs a helper to understand. If the card has no room for both, they would push each other out
    let alone = crate::ollama::detect_model_style(&model) == crate::ollama::ModelStyle::Json;
    let clicks = crate::fit::clicks(&model) != Keeps::No && (alone || BOTH_FIT.load(Ordering::Relaxed));
    if mode != AgentMode::Desktop || (namer.is_none() && !clicks) {
        return;
    }
    let shots = tokio::task::spawn_blocking(move || Some((capture_jpeg_with_grid(w, h, q, false, false).ok()?, capture_jpeg_with_grid(1280, 720, 80, false, false).ok()?)));
    let Some((full, small)) = shots.await.ok().flatten() else { return };
    let front = front_window();
    let before = STUDIED.lock().unwrap().clone().filter(|s| s.ready && s.front == front && s.model == model && s.lang == lang && s.at.elapsed() < Duration::from_secs(200));
    // A playing video changes all the time: not more often than every two seconds
    if before.is_some_and(|s| same_screen(&s.full, &full) || s.at.elapsed() < Duration::from_secs(2)) {
        return;
    }
    let (big, little) = (full.base64.clone(), small.base64.clone());
    let size = (full.target_w, full.target_h);
    let at = Instant::now();
    *STUDIED.lock().unwrap() = Some(Studied { at, ready: false, front, model: model.clone(), lang, full, small });
    let started = Instant::now();
    if let Some(namer) = &namer {
        // The names of the buttons come before the command in the question, so they can be read now as well
        let list = if resting {
            let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
            windows.first().map(|w| names_head(false, &names_list(w, false).1))
        } else {
            None
        };
        if state.ollama.study(namer, None, &little, list.as_deref(), crate::fit::names(namer), kv).await.is_err() {
            return;
        }
    }
    if clicks && state.ollama.study_step(&model, lang, &big, size, kv).await.is_err() {
        return;
    }
    if let Some(s) = STUDIED.lock().unwrap().as_mut().filter(|s| s.at == at) {
        s.ready = true;
    }
    let ms = started.elapsed().as_millis();
    if resting {
        tracing::info!("took in the screen at rest ({ms} ms)");
    } else {
        state.push_log("info", format!("👁️ حللت الشاشة وأنت تتكلم ({ms}ms).")).await;
    }
}

/// When the understanding model was last asked. Ollama puts it away after 5 minutes.
pub(super) static MIND_USED: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// Loads the understanding model while the user is still speaking: the first command waited 4 s for it.
pub fn wake_mind(state: &Arc<AppState>) {
    let alone = state.live_alone.load(Ordering::Relaxed) || state.direct_voice.load(Ordering::Relaxed);
    let fresh = MIND_USED.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(280));
    if fresh || (alone && state.llama_mode_flag.load(Ordering::Relaxed)) {
        return;
    }
    let st = state.clone();
    tokio::spawn(async move {
        let hello = serde_json::json!([{ "role": "system", "content": crate::brain::PROMPT }, { "role": "user", "content": "hello" }]);
        let _ = ask_mind(&st, hello, Some(&crate::brain::schema())).await;
    });
}

/// Asks the model that understands best, without a picture. In live mode that is not the live one:
/// it hears well but understood only half of the test requests.
pub(super) async fn ask_mind(state: &Arc<AppState>, messages: serde_json::Value, form: Option<&serde_json::Value>) -> anyhow::Result<String> {
    *MIND_USED.lock().unwrap() = Some(Instant::now());
    let live = state.llama_mode_flag.load(Ordering::Relaxed);
    // The first command right after the start: the list of models was not there yet, and it clicked instead of talking
    let unknown = state.inner.read().await.available_models.is_empty();
    if unknown {
        state.refresh_health().await;
    }
    let (model, num_ctx) = {
        let g = state.inner.read().await;
        let able = |m: &str| {
            g.available_models.iter().any(|a| a == m) && crate::ollama::detect_model_style(m) == crate::ollama::ModelStyle::Json
        };
        let own = if live { None } else { Some(g.model.clone()).filter(|m| able(m)) };
        let alone = live && (state.live_alone.load(Ordering::Relaxed) || state.direct_voice.load(Ordering::Relaxed));
        let model = own.or_else(|| {
            if alone {
                return None; // loading the second model is what the user switched off
            }
            [g.desktop_model.as_str(), "qwen3-vl:4b-instruct", "qwen3-vl:2b-instruct"].into_iter().find(|m| able(m)).map(str::to_string)
        });
        // The same size as for pictures, or Ollama loads the model again. Next to the live model the card is nearly full.
        let size = state.ctx_beside_live(g.kv_cache_tokens);
        (model, if size == 0 { 4096 } else { crate::llama_rt::size(size) })
    };
    let answer = match model {
        Some(m) => state.ollama.say(&m, &messages, form, num_ctx).await,
        None if live => state.llama_omni.say(&messages, form).await,
        None => anyhow::bail!("no model that can talk"),
    }?;
    anyhow::ensure!(!answer.is_empty(), "empty answer");
    Ok(answer)
}
