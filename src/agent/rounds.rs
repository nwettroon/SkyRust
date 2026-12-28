//! The loop that takes tasks one after the other, and what it waits for.

use super::*;

pub(super) async fn run_agent_loop(
    state: Arc<AppState>,
    mut my_gen: u64,
    mut mode: AgentMode,
    mut goal: String,
    mut first_audio_wav: Option<Vec<u8>>,
) {
    loop {
        let audio = first_audio_wav.take();
        // Our own window must neither cover the screen nor receive the clicks and keys
        if mode == AgentMode::Ask {
            crate::appwin::hide_from_capture(true);
        } else if crate::appwin::step_aside() {
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
        let there = if opens_something(&goal) { crate::uia::window_ids() } else { Vec::new() };
        // One program only: it has to be in front, or its picture is black
        crate::only::refused();
        if crate::only::on() {
            let _ = tokio::task::spawn_blocking(crate::only::come_forward).await;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        let completed_cleanly = if crate::only::gone() && crate::intent::looks_like_command(&goal) {
            say_only(&state).await;
            false
        } else {
            run_goal(&state, my_gen, mode, &goal, audio).await
        };
        if crate::only::refused() && !is_cancelled(&state, my_gen) {
            say_only(&state).await;
        }
        if !there.is_empty() && completed_cleanly {
            tokio::spawn(async move {
                // Programs take a moment to show their window
                tokio::time::sleep(Duration::from_millis(2500)).await;
                let mut opened = OPENED.lock().unwrap();
                opened.retain(|o| o.0.elapsed() < Duration::from_secs(900));
                let new: Vec<isize> = crate::uia::window_ids().into_iter().filter(|w| !there.contains(w) && !opened.iter().any(|o| o.1 == *w)).collect();
                opened.extend(new.into_iter().map(|w| (Instant::now(), w)));
            });
        }
        crate::appwin::hide_from_capture(false);

        if !completed_cleanly
            || state.stop_flag.load(Ordering::Relaxed)
            || state.task_gen.load(Ordering::SeqCst) != my_gen
        {
            break;
        }

        // Pull next queued task cleanly in a loop (no async recursion!)
        let next_task = state.inner.write().await.task_queue.pop_front();
        match next_task {
            Some(next) => {
                my_gen = state.task_gen.fetch_add(1, Ordering::SeqCst) + 1;
                mode = next.mode;
                goal = next.text;
                {
                    let mut guard = state.inner.write().await;
                    guard.mode = mode;
                    state.apply_mode_model(&mut guard);
                    guard.active_goal = goal.clone();
                    guard.plan_steps.clear();
                    guard.telemetry.steps_done = 0;
                }
                state
                    .push_log("info", format!("▶️ بدء المهمة التالية من الطابور: {goal}"))
                    .await;
            }
            None => break,
        }
    }

    if state.task_gen.load(Ordering::SeqCst) == my_gen {
        state.running_flag.store(false, Ordering::SeqCst);
    }
}

/// Finds things on the screen for a live model that acts alone: 14 of 16 test clicks in 0.45 s, the live
/// one 10. It understands spoken commands badly, so it is asked for nothing but clicks.
pub(super) async fn live_eyes(state: &Arc<AppState>) -> Option<String> {
    if !state.live_acts() || !state.live_helper.load(Ordering::Relaxed) {
        return None;
    }
    let g = state.inner.read().await;
    if !g.ollama_ok || !g.llama_model.starts_with("lfm3-omni") {
        return None;
    }
    g.available_models.iter().find(|m| m.to_lowercase().contains("lfm3-vl")).cloned()
}

/// Room for one picture and the command; more would only take memory from the live model.
pub(super) const EYES_CTX: u32 = 4096;

/// Loaded before the first command, which would wait for it otherwise.
pub(super) fn wake_live_eyes(state: &Arc<AppState>) {
    let st = state.clone();
    tokio::spawn(async move {
        if let Some(eyes) = live_eyes(&st).await {
            st.push_log("info", format!("👁️ موديل البث يسمع ويرد، و{eyes} يحدد الأماكن على الشاشة.")).await;
            let hello = serde_json::json!([{ "role": "user", "content": "hello" }]);
            let _ = st.ollama.say(&eyes, &hello, None, EYES_CTX).await;
        }
    });
}

/// Best guess from the name; the agent is useless with a text-only model.
pub(super) fn sees_images(model: &str) -> bool {
    let m = model.to_lowercase();
    ["vl", "omni", "gui", "ui-tars", "vision", "llava", "gemma3", "gemma4", "minicpm-v"]
        .iter()
        .any(|k| m.contains(k))
        || crate::own::of(model).is_some()
}

/// How long a reply stays on screen: a long one takes longer to read and to be spoken.
pub(super) fn reading_ms(text: &str, least: u64) -> u64 {
    (5000 + text.chars().count() as u64 * 75).clamp(least.min(60_000), 60_000)
}

pub(super) fn active_llama_tts_supported(llama_model: &str) -> bool {
    resolve_llama_model(llama_model)
        .map(|r| r.option.supports_tts)
        .unwrap_or(false)
}

pub(super) fn search_note(query: &str) -> String {
    format!(
        "The text \"{query}\" has NOT been typed yet. If the search box is visible or focused, output click on it, type_text \"{query}\", and key_press enter together now."
    )
}

/// True when the raw answer lists any action, even one that could not be understood.
pub(super) fn proposes_actions(raw: &str) -> bool {
    raw.split_once("\"actions\"").is_some_and(|(_, rest)| {
        let list: String = rest.chars().filter(|c| !c.is_whitespace()).take(3).collect();
        list == ":[{"
    })
}

/// Small models sometimes repeat their own instructions as if they were the answer.
pub fn leaks_prompt(speak: &str) -> bool {
    let s = speak.to_lowercase();
    [
        "consecutive frames",
        "oldest to newest",
        "live video stream",
        "spoken audio command",
        "respond with json",
        "elements on screen with",
    ]
    .iter()
    .any(|p| s.contains(p))
}

pub(super) fn is_cancelled(state: &AppState, my_gen: u64) -> bool {
    state.stop_flag.load(Ordering::Relaxed) || state.task_gen.load(Ordering::SeqCst) != my_gen
}

pub(super) async fn wait_cancelled(state: &AppState, my_gen: u64) {
    while !is_cancelled(state, my_gen) {
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// Waits until the screen has reacted to the last action and stopped changing, so the next
/// decision is never made on a picture taken before a tab or page appeared.
/// Returns the percentage of the screen that changed.
pub(super) async fn wait_for_screen(
    state: &AppState,
    my_gen: u64,
    before: &[u8],
    size: (u32, u32),
    acted_at: Instant,
) -> f32 {
    const NO_REACTION_MS: u128 = 800;
    const MAX_MS: u128 = 1600;
    let mut last: Option<CapturedFrame> = None;
    let mut change = 0.0f32;
    let mut stable = 0;
    while !is_cancelled(state, my_gen) {
        let elapsed = acted_at.elapsed().as_millis();
        if let Some(f) = state.live_vision.latest_fresh(400, size.0, size.1) {
            let is_new = f.captured_at > acted_at
                && last.as_ref().map_or(true, |l| f.captured_at > l.captured_at);
            if is_new {
                change = changed_percent(before, &f.signature);
                if let Some(l) = &last {
                    if changed_percent(&l.signature, &f.signature) < 1.0 {
                        stable += 1;
                    } else {
                        stable = 0;
                    }
                }
                last = Some(f);
            }
        }
        if (change > 0.0 && stable >= 2) || (change == 0.0 && elapsed >= NO_REACTION_MS) || elapsed >= MAX_MS
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(35)).await;
    }
    change
}

/// Polls the active window title until it shows the searched text.
pub(super) async fn wait_for_title(state: &AppState, my_gen: u64, query: &str, max: Duration) -> bool {
    let start = Instant::now();
    loop {
        if title_shows_query(&foreground_title(), query) {
            return true;
        }
        if start.elapsed() >= max || is_cancelled(state, my_gen) {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
