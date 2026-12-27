//! Arabic commands in English and back.

use super::*;

/// What a task has to know about the longer command it belongs to.
#[derive(Default, Clone)]
pub(super) struct TaskCtx {
    /// Stop playing at this moment.
    pub(super) deadline: Option<Instant>,
    /// Part of a longer command: what has been finished before it.
    pub(super) chain: Option<String>,
}

/// Boxed: a spoken command turns out to be long only inside `run_single_task`.
pub(super) fn run_plan_boxed<'a>(
    state: &'a Arc<AppState>,
    my_gen: u64,
    steps: Vec<Step>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
    Box::pin(run_plan(state, my_gen, steps))
}

pub(super) fn run_act_boxed<'a>(state: &'a Arc<AppState>, my_gen: u64, run: crate::brain::Run) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
    Box::pin(run_act(state, my_gen, "", run, String::new()))
}

pub(super) fn run_goal_boxed<'a>(state: &'a Arc<AppState>, my_gen: u64, mode: AgentMode, goal: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
    Box::pin(run_goal(state, my_gen, mode, goal, None))
}

/// "Again": the last real command once more.
pub(super) async fn run_again(state: &Arc<AppState>, my_gen: u64, times: u32) -> bool {
    let last = state.last_goal.lock().unwrap().1.clone();
    let lang = state.language().await;
    if last.is_empty() {
        answer(state, lang, "ما فيه أمر قبله أكرره.".into(), "There is no command to repeat yet.".into()).await;
        return true;
    }
    state.last_goal.lock().unwrap().0 = my_gen;
    state.push_log("info", format!("🔂 أعيد آخر أمر ({times}): {last}")).await;
    let mode = state.inner.read().await.mode;
    let mode = if mode == AgentMode::Ask { AgentMode::Desktop } else { mode };
    for n in 0..times {
        if n > 0 {
            settle(state, my_gen, Duration::from_secs(2)).await;
        }
        if is_cancelled(state, my_gen) || !run_goal_boxed(state, my_gen, mode, &last).await {
            return false;
        }
    }
    true
}

/// The list of ready commands is off: the model gets the words, the screen and what was said before, and decides.
pub(super) async fn run_free(state: &Arc<AppState>, my_gen: u64, goal: &str) -> bool {
    *EARLIER.lock().unwrap() = state.last_said.lock().unwrap().replace((Instant::now(), goal.to_string(), String::new()));
    state.inner.write().await.last_reply.clear();
    let before = crate::history::talk(state.talk.lock().unwrap().iter().map(|t| (t.1.as_str(), t.2.as_str())), 3);
    let ask = serde_json::json!([
        { "role": "system", "content": crate::brain::DECIDE },
        { "role": "user", "content": crate::ollama::free_words(goal, &if before.is_empty() { String::new() } else { format!("The conversation until now:\n{before}") }) }
    ]);
    let form = serde_json::json!({ "type": "object", "properties": { "kind": { "type": "string", "enum": ["teach", "talk", "screen", "work"] } }, "required": ["kind"] });
    let started = Instant::now();
    let kind = tokio::select! {
        r = ask_mind(state, ask, Some(&form)) => r.ok().and_then(|a| serde_json::from_str::<serde_json::Value>(&a).ok()).and_then(|v| v["kind"].as_str().map(str::to_string)).unwrap_or_default(),
        _ = wait_cancelled(state, my_gen) => return false,
    };
    let means = match kind.as_str() {
        "talk" => "سوالف، ما ألمس الجهاز",
        "screen" => "سؤال عن الشاشة",
        "teach" => "يعلمني شي",
        _ => "شغل على الجهاز",
    };
    state.push_log("info", format!("🧪 الموديل قرر ({}ms): {means}.", started.elapsed().as_millis())).await;
    let ok = match kind.as_str() {
        "talk" => chat(state, my_gen, goal, "").await,
        "screen" => talk_with(state, my_gen, goal, "", true).await,
        "teach" => match learn_from(state, my_gen, goal, true).await {
            Some(ok) => return ok,
            None => chat(state, my_gen, goal, "").await,
        },
        _ => match close_request(goal) {
            // The model decided that something is to be closed; which window that is, Windows knows better than a picture
            Some(req) => close_asked(state, my_gen, state.language().await, req).await,
            // Inside a 3D game there is no pointer to click with: the keys and the camera of a game are needed
            None if crate::input::mouse_is_captured() => {
                let ctx = TaskCtx { deadline: Some(Instant::now() + Duration::from_secs(30)), ..Default::default() };
                run_single_task(state, my_gen, AgentMode::Game, goal, None, ctx).await
            }
            None => run_single_task(state, my_gen, AgentMode::Desktop, goal, None, TaskCtx::default()).await,
        },
    };
    // Only what was said: with "(did: click(607,131))" behind it, the model read such notes out in its next answers
    let me = state.inner.read().await.last_reply.clone();
    let mut talk = state.talk.lock().unwrap();
    if talk.back().is_none_or(|t| t.1 != goal || t.0.elapsed() > Duration::from_secs(20)) {
        talk.push_back((Instant::now(), goal.to_string(), me));
        while talk.len() > 6 {
            talk.pop_front();
        }
    }
    ok
}

/// Which model translates: the chosen one, unless it is bad at Arabic and a better one is here. Holo turned
/// "delete the file named homework" into another file.
pub(super) fn translator(chosen: &str, there: &[String]) -> String {
    let good = translates_well;
    if good(chosen) {
        return chosen.to_string();
    }
    let better = there.iter().find(|m| m.contains("qwen3-vl:4b")).or_else(|| there.iter().find(|m| good(m)));
    better.map_or(chosen, |m| m.as_str()).to_string()
}

pub(super) fn translates_well(m: &str) -> bool {
    let m = m.to_lowercase();
    ["gui-owl", "qwen3-vl:4b", "qwen3-vl:8b", "gemma4"].iter().any(|g| m.contains(g))
}

/// The small model does better with the Arabic words themselves: it turned "less light" into "turn the volume down".
/// Of 30 commands it understood 26 as they were said, and 24 in its own translation.
pub(super) fn better_untranslated(model: &str) -> bool {
    model.to_lowercase().contains("qwen3-vl:2b")
}

/// True when a deterministic zero-LLM Rust parser handles this Arabic command directly,
/// allowing us to skip the separate Ollama translation round-trip completely (0ms).
pub(super) fn is_direct_arabic_command(said: &str) -> bool {
    let g = crate::intent::strip_opening(said);
    let clicks = plan(g).iter().any(|s| fast_command(&s.text, "").is_none() && close_request(&s.text).is_none() && crate::system::parse(&s.text).is_none() && parse_target(&s.text).is_some());
    is_exact(g) && !clicks
        || crate::seek::parse(g).is_some()
        || crate::locate::parse(g).is_some()
        || crate::page::asks_which(g)
        || crate::tile::parse(g).is_some_and(|o| o.1 || crate::tile::lately(&o.0) || crate::tile::all_open(&o.0))
        || matches!(crate::desk::parse(g), Some(crate::desk::Order::Arrange { .. } | crate::desk::Order::Undo))
        || crate::files::folder_to_open(g).is_some()
        || crate::files::parse(g).is_some()
        || crate::files::parse_paste(g).is_some()
        || crate::scroll::parse(g).is_some()
        || crate::intent::parse_line(g).is_some()
        || crate::intent::parse_where(g).is_some()
        || crate::tabs::parse(g).is_some()
        || crate::page::copies_link(g)
        || crate::page::button(g).is_some()
        || crate::page::song(g).is_some()
        || crate::mend::game_only(g).is_some()
        || crate::mend::asks_learned(g)
        || crate::mend::numbers_on(g)
        || crate::mend::tries_again(g)
}

/// What was said in Arabic, in English. `None`: nothing to translate, or it did not work and the words stay as they are.
pub(super) async fn in_english(state: &Arc<AppState>, said: &str) -> Option<String> {
    // The live model on its own is the only one on the card, and too weak at this
    if !state.translate.load(Ordering::Relaxed) || state.llama_mode_flag.load(Ordering::Relaxed) || crate::ollama::script_of(said) != Some(Language::Ar) {
        return None;
    }
    // Zero-LLM fast path for deterministic Arabic commands.
    if is_direct_arabic_command(said) {
        return None;
    }
    // "When I say jump, press space": what will be said stays as it is, only what to do is translated
    if let Some((on, how)) = crate::learn::parse_lesson(said, "") {
        if translated_by(state).await.is_none() {
            return None;
        }
        return Some(format!("when I say {on}, {}", to_english(state, &how).await?));
    }
    if translated_by(state).await.is_none() {
        return None;
    }
    to_english(state, said).await
}

/// The jobs of an Arabic command in English, one line each. Translated as one text a "then" got lost and two jobs
/// became one. `None` when the lines do not come back one for one.
pub(super) async fn jobs_in_english(state: &Arc<AppState>, jobs: &[String]) -> Option<Vec<String>> {
    let list = jobs.iter().enumerate().map(|(i, j)| format!("{}. {j}", i + 1)).collect::<Vec<_>>().join("\n");
    if in_english_wanted(state, &list) {
        let text = to_english(state, &list).await?;
        // Mostly every line begins with its number again
        let mut rest = text.as_str();
        let mut out: Vec<String> = Vec::new();
        for i in 1..=jobs.len() {
            let at = rest.find(&format!("{i}. "))?;
            rest = &rest[at + format!("{i}. ").len()..];
            let end = if i < jobs.len() { rest.find(&format!("{}. ", i + 1))? } else { rest.len() };
            let one = rest[..end].trim().trim_end_matches([',', '.', ';']).trim().to_string();
            if one.is_empty() {
                return None;
            }
            out.push(one);
            rest = &rest[end..];
        }
        return Some(out);
    }
    None
}

pub(super) fn in_english_wanted(state: &AppState, said: &str) -> bool {
    state.translate.load(Ordering::Relaxed) && !state.llama_mode_flag.load(Ordering::Relaxed) && crate::ollama::script_of(said) == Some(Language::Ar)
}

/// The model that translates, unless there is only one that should not.
pub(super) async fn translated_by(state: &Arc<AppState>) -> Option<String> {
    if state.inner.read().await.available_models.is_empty() {
        state.refresh_health().await;
    }
    let g = state.inner.read().await;
    Some(translator(&g.model, &g.available_models)).filter(|m| !better_untranslated(m))
}

pub(super) async fn to_english(state: &Arc<AppState>, said: &str) -> Option<String> {
    let model = translated_by(state).await?;
    let num_ctx = {
        let g = state.inner.read().await;
        // The size every other request has, or Ollama loads the model again
        let size = state.ctx_beside_live(g.kv_cache_tokens);
        if size == 0 { 4096 } else { crate::llama_rt::size(size) }
    };
    let ask = serde_json::json!([{ "role": "system", "content": crate::brain::TRANSLATE }, { "role": "user", "content": said }]);
    let form = serde_json::json!({ "type": "object", "properties": { "english": { "type": "string" } }, "required": ["english"] });
    let started = Instant::now();
    let answer = tokio::time::timeout(Duration::from_secs(25), state.ollama.say(&model, &ask, Some(&form), num_ctx)).await;
    let english = answer.ok().and_then(|a| a.ok()).and_then(|a| serde_json::from_str::<serde_json::Value>(&a).ok()).and_then(|v| v["english"].as_str().map(|t| t.trim().to_string()));
    match english.filter(|t| t.chars().any(|c| c.is_ascii_alphabetic())) {
        Some(t) => {
            state.push_log("info", format!("🌐 ترجمة ({}ms): {t}", started.elapsed().as_millis())).await;
            Some(t)
        }
        None => {
            state.push_log("warn", "🌐 ما قدرت أترجم، أعطيت الموديل كلامك مثل ما هو.").await;
            None
        }
    }
}
