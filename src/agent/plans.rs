//! Plans of several steps.

use super::*;

pub(super) async fn show_plan(state: &AppState, steps: &[Step], current: usize) {
    // The list of jobs stays on the screen, not the steps of one of them
    if steps.len() < 2 || asks_later(state) {
        return;
    }
    state.inner.write().await.plan_steps = steps
        .iter()
        .enumerate()
        .map(|(i, s)| PlanStep {
            title: s.text.clone(),
            status: if i < current { "done" } else if i == current { "in_progress" } else { "pending" }.to_string(),
        })
        .collect();
}

/// Runs the steps of a long command one after another and stops at the first that fails.
pub(super) async fn run_plan(state: &Arc<AppState>, my_gen: u64, steps: Vec<Step>) -> bool {
    state.long_gen.store(my_gen, Ordering::SeqCst);
    let lang = state.language().await;
    let n = steps.len();
    if n > 1 {
        state.push_log("info", format!("📋 قسمت الأمر إلى {n} خطوات.")).await;
    }
    let mut finished: Vec<String> = Vec::new();
    let mut missed: Vec<String> = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        show_plan(state, &steps, i).await;
        if n > 1 {
            state.push_log("info", format!("➡️ خطوة {} من {n}: {}", i + 1, step.text)).await;
        }
        let before = front_window();
        let ok = run_step(state, my_gen, step, finished.join("; ")).await;
        if is_cancelled(state, my_gen) {
            return false;
        }
        // A window that stays open does not keep the folder after it from being opened
        let closes = crate::intent::words(&step.text).first().is_some_and(|w| matches!(w.norm.as_str(), "close" | "minimize" | "سكر" | "قفل" | "اقفل" | "اغلق" | "صغر"));
        if !ok && n > 1 && closes && !step.game {
            state.step_failed.store(false, Ordering::Relaxed);
            state.push_log("warn", format!("⚠️ «{}» ما ضبطت، أكمل الباقي.", step.text)).await;
            missed.push(step.text.clone());
            continue;
        }
        if !ok {
            if n > 1 {
                let ar = format!("وقفت عند الخطوة {} من {n}: {}", i + 1, step.text);
                let en = format!("I stopped at step {} of {n}: {}", i + 1, step.text);
                let why = state.inner.read().await.last_reply.clone();
                note_did(&format!("{en}, because: {why}"));
                let (ar, en) = if why.trim().is_empty() { (ar, en) } else { (format!("{ar}. {why}"), format!("{en}. {why}")) };
                answer(state, lang, ar, en).await;
            }
            return false;
        }
        finished.push(step.text.clone());
        if i + 1 < n && step.wait.is_none() {
            // The next step needs the program or page this one opened
            if opens_one_thing(&step.text) {
                for _ in 0..40 {
                    if front_window() != before || is_cancelled(state, my_gen) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            settle(state, my_gen, wait_after(&step.text)).await;
        }
    }
    show_plan(state, &steps, n).await;
    // "All steps are done" was said although nothing had been searched for
    let last = steps.last().map_or("", |s| s.text.as_str());
    if n > 1 && !asks_later(state) && !has_question(state) && crate::intent::words(last).iter().any(|w| matches!(w.norm.as_str(), "search" | "ابحث" | "play" | "شغل")) {
        if still_missing(state, my_gen, last).await.is_some() {
            state.step_failed.store(true, Ordering::Relaxed);
            note_did(&format!("the last step did not work: {last}"));
            answer(state, lang, format!("سويت الخطوات، بس ما أشوف إن الأخيرة ضبطت: {last}"), format!("I did the steps, but the last one does not look done: {last}")).await;
            return false;
        }
    }
    if is_cancelled(state, my_gen) {
        return false;
    }
    if !missed.is_empty() {
        state.step_failed.store(true, Ordering::Relaxed);
        let left = missed.join(", ");
        note_did(&format!("this did not work: {left}"));
        let (ar, en) = if finished.is_empty() {
            (format!("ما ضبطت: {left}."), format!("I could not do this: {left}."))
        } else {
            (format!("سويت الباقي، بس ما ضبطت: {left}."), format!("I did the rest, but not this: {left}."))
        };
        answer(state, lang, ar, en).await;
        return false;
    }
    if n > 1 {
        answer(state, lang, format!("خلصت كل الخطوات ({n})."), format!("All {n} steps are done.")).await;
    }
    true
}

/// How often step `i` is to be done. The model writes a step once, and the number that was said got lost.
pub(super) fn rounds_said(goal: &str, acts: &[crate::brain::Act], i: usize) -> u32 {
    let what = acts[i].what.as_str();
    // These have their own number, or mean nothing done twice
    if what.starts_with("scroll_") || what.starts_with("skip_") || matches!(what, "talk" | "screen" | "look_up" | "wait" | "find_file" | "play_game" | "type" | "open_app" | "open_site" | "search_google" | "search_youtube" | "task") || crate::chores::STEPS.contains(&what) {
        return 1;
    }
    // The model already wrote it out
    if acts.iter().filter(|a| **a == acts[i]).count() > 1 {
        return 1;
    }
    let said = if acts.len() == 1 {
        crate::seek::times(goal).or_else(|| crate::seek::tabs(goal).filter(|_| matches!(what, "new_tab" | "close_tab")))
    } else {
        // Which of the steps it belongs to is only sure when the sentence has as many parts
        let parts = plan(goal);
        (parts.len() == acts.len()).then(|| parts[i].times).flatten()
    };
    said.unwrap_or(1).clamp(1, 50)
}

/// How long a step may keep the next one waiting. A playing video never stands still, so it was always 5 seconds.
pub(super) fn wait_after(step: &str) -> Duration {
    let keys = fast_command(step, "").is_some_and(|f| f.verify_title.is_none() && repeated(&f.actions, 1).is_some());
    Duration::from_millis(if keys || crate::seek::parse(step).is_some() || crate::system::parse(step).is_some() { 150 } else { 5000 })
}

/// Sleeps, but wakes up as soon as the task is stopped.
pub(super) async fn pause(state: &AppState, my_gen: u64, d: Duration) {
    tokio::select! {
        _ = tokio::time::sleep(d) => {}
        _ = wait_cancelled(state, my_gen) => {}
    }
}

/// One step, repeated as often as it asks for. `false` when it failed or was stopped.
pub(super) async fn run_step(state: &Arc<AppState>, my_gen: u64, step: &Step, done_before: String) -> bool {
    if let Some(d) = step.wait {
        state.push_log("info", format!("⏱️ أنتظر {} ثانية.", d.as_secs())).await;
        pause(state, my_gen, d).await;
        return !is_cancelled(state, my_gen);
    }
    if !step.game && step.times.is_none() && step.every.is_none() {
        if let Some(folder) = crate::files::folder_to_open(&step.text) {
            return open_folder(state, folder).await && !is_cancelled(state, my_gen);
        }
        if let Some(ok) = run_words(state, my_gen, &step.text, step.total).await {
            return ok && !is_cancelled(state, my_gen);
        }
    }
    if let (Some(n), false, None, None, false) = (step.times, step.game, step.every, step.total, step.hold) {
        if let Some(ok) = run_quick(state, my_gen, &step.text, n).await {
            return ok && !is_cancelled(state, my_gen);
        }
    }
    let started = Instant::now();
    let deadline = step.total.map(|d| started + d);
    let mode = if step.game { AgentMode::Game } else { AgentMode::Desktop };
    let ctx = TaskCtx { deadline, chain: Some(done_before) };
    if step.game {
        state.push_log("info", "🎮 ألعب لين توقفني (F9 أو قل «وقف»).").await;
        return run_single_task(state, my_gen, mode, &step.text, None, ctx).await;
    }
    let (mut pass, mut failed) = (0u32, 0u32);
    let counted = step.times.filter(|n| *n > 1 && step.every.is_none() && step.total.is_none() && !step.hold);
    if counted.is_some() {
        crate::input::watch_presses();
    }
    loop {
        pass += 1;
        let at = Instant::now();
        state.step_failed.store(false, Ordering::Relaxed);
        let ok = run_single_task(state, my_gen, mode, &step.text, None, ctx.clone()).await
            && !state.step_failed.load(Ordering::Relaxed);
        if is_cancelled(state, my_gen) {
            return false;
        }
        if step.hold {
            if let Some(end) = deadline.filter(|_| ok) {
                pause(state, my_gen, end.saturating_duration_since(Instant::now())).await;
            }
            return ok && !is_cancelled(state, my_gen);
        }
        if !step.repeats() {
            return ok;
        }
        // It took one press: the other rounds are the same press, without asking the model again each time
        if let (Some(n), 1) = (counted, pass) {
            let seen = crate::input::presses_seen();
            if ok && !has_question(state) {
                if let Some(ok) = press_again(state, my_gen, &seen, n - 1).await {
                    state.push_log("info", format!("🔂 تكرر الأمر {n} مرة.")).await;
                    return ok;
                }
            }
        }
        failed = if ok { 0 } else { failed + 1 };
        if failed >= 3 {
            return false;
        }
        if step.times.is_some_and(|n| pass >= n) {
            break;
        }
        // Without an end the user needs time to see each round and stop it; a number of times is just done
        let gap = step.every.unwrap_or(Duration::from_millis(if step.times.is_some() { 150 } else { 1200 }));
        let next = if step.every.is_some() { at + gap } else { Instant::now() + gap };
        if deadline.is_some_and(|end| next >= end) {
            if let Some(end) = deadline {
                pause(state, my_gen, end.saturating_duration_since(Instant::now())).await;
            }
            break;
        }
        pause(state, my_gen, next.saturating_duration_since(Instant::now())).await;
        if is_cancelled(state, my_gen) {
            return false;
        }
    }
    state.push_log("info", format!("🔂 تكرر الأمر {pass} مرة.")).await;
    !is_cancelled(state, my_gen)
}

/// The model for this task. "Play the game" said in desktop mode uses the game model.
pub(super) fn model_for(g: &InnerState, mode: AgentMode) -> String {
    let game = mode == AgentMode::Game && g.mode != AgentMode::Game && !g.user_override_model;
    if game && g.available_models.contains(&g.game_model) {
        g.game_model.clone()
    } else {
        g.model.clone()
    }
}
