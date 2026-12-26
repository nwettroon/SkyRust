//! Conversation and looking things up.

use super::*;

/// Presses the same thing `n` more times. `None` when it was more than one press, or something else lies there now.
pub(super) async fn press_again(state: &Arc<AppState>, my_gen: u64, seen: &[Action], n: u32) -> Option<bool> {
    if let [Action::Click { x, y }] = seen {
        let (x, y) = (*x, *y);
        let under = move || crate::uia::name_at(x, y);
        let first = tokio::task::spawn_blocking(under).await.ok().flatten()?;
        for _ in 0..n {
            // Two clicks that follow closer than this are a double click
            pause(state, my_gen, Duration::from_millis(550)).await;
            if is_cancelled(state, my_gen) {
                return Some(false);
            }
            if tokio::task::spawn_blocking(under).await.ok().flatten().as_ref() != Some(&first) {
                state.push_log("warn", "تغير اللي تحت المؤشر، وقفت التكرار.").await;
                return Some(false);
            }
            if !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::Click { x, y }])).await {
                return Some(false);
            }
        }
        return Some(true);
    }
    let actions = repeated(seen, n)?;
    Some(run_act_boxed(state, my_gen, crate::brain::Run::Do(actions)).await)
}

/// The same keys again and again, with only as much time between them as programs need. `None`: more than keys.
pub(super) fn repeated(actions: &[Action], n: u32) -> Option<Vec<Action>> {
    let gap = match actions {
        [Action::Scroll { .. }] => 90,
        [Action::KeyPress { .. }] => 40,
        // Pages back and forward, or a video that has to load
        [Action::Hotkey { keys }] if keys.iter().any(|k| k == "alt") || keys.iter().any(|k| k == "n") && keys.iter().any(|k| k == "shift") => 700,
        [Action::Hotkey { .. }] => 120,
        _ => return None,
    };
    let mut out = actions.to_vec();
    for _ in 1..n {
        out.push(Action::Wait { ms: gap });
        out.extend_from_slice(actions);
    }
    Some(out)
}

/// An answer like in any conversation: it knows what was said before and what it did last.
pub(super) async fn chat(state: &Arc<AppState>, my_gen: u64, said: &str, last_command: &str) -> bool {
    talk_with(state, my_gen, said, last_command, false).await
}

/// Searches Google (unless that is done already), reads what came up and tells the user.
pub(super) async fn look_up(state: &Arc<AppState>, my_gen: u64, said: &str, query: &str, opened: bool) -> bool {
    let lang = state.language().await;
    if !opened {
        state.push_log("info", format!("🔎 جوابها يتغير أو ما يعرفه، يبحث عن: {query}")).await;
        let search = crate::brain::Act { what: "search_google".into(), text: query.to_string() };
        let Some(run) = crate::brain::run(&search) else { return false };
        if !run_act_boxed(state, my_gen, run).await {
            return false;
        }
    }
    // The page is there when its text no longer grows
    let started = Instant::now();
    let first_word = crate::intent::words(query).into_iter().map(|w| w.orig.to_lowercase()).max_by_key(|w| w.chars().count()).unwrap_or_default();
    let mut text = String::new();
    let mut still = 0;
    while started.elapsed() < Duration::from_secs(9) && still < 2 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        if is_cancelled(state, my_gen) {
            return false;
        }
        if !foreground_title().to_lowercase().contains(&first_word) {
            continue;
        }
        let now = tokio::task::spawn_blocking(|| crate::uia::front_text(9000)).await.ok().flatten().unwrap_or_default();
        still = if now.len() > 600 && now.len() == text.len() { still + 1 } else { 0 };
        text = now;
        if crate::brain::search_refused(&text) {
            break;
        }
    }
    if crate::brain::search_refused(&text) {
        let ar = "جوجل يبغى يتأكد إنك إنسان، فما طلعت النتائج. سوّها أنت في الصفحة، وبعدها اسألني مرة ثانية.";
        answer(state, lang, ar.into(), "Google wants to make sure you are a person, so there are no results yet. Please do that on the page, then ask me again.".into()).await;
        return false;
    }
    if crate::uia::robot_check() {
        answer(state, lang, ROBOT.0.into(), ROBOT.1.into()).await;
        return false;
    }
    let page: String = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n").chars().take(4500).collect();
    if page.chars().count() < 200 {
        answer(state, lang, format!("فتحت لك البحث عن «{query}»، بس ما قدرت أقرأ النتائج."), format!("I opened the search for \"{query}\", but I could not read the results.")).await;
        return true;
    }
    let tongue = if lang == Language::Ar { "Answer in simple Arabic, the way people in the Gulf talk." } else { "Answer in English." };
    let ask = serde_json::json!([
        { "role": "system", "content": format!("{} {tongue}", crate::brain::FOUND) },
        { "role": "user", "content": format!("The user said: \"{said}\"\nSearched for: {query}\nText of the page:\n{page}\n\n({tongue})") }
    ]);
    state.reply_aloud();
    let reply = tokio::select! {
        r = ask_mind(state, ask, None) => r,
        _ = wait_cancelled(state, my_gen) => {
            state.tts.drop_live();
            return false;
        }
    };
    let reply = match reply {
        Ok(r) => r,
        Err(e) => {
            state.push_log("error", format!("ما قدرت أقرأ النتيجة: {e}")).await;
            return false;
        }
    };
    {
        let mut talk = state.talk.lock().unwrap();
        talk.push_back((Instant::now(), said.to_string(), reply.clone()));
        while talk.len() > 6 {
            talk.pop_front();
        }
    }
    answer(state, crate::ollama::script_of(&reply).unwrap_or(lang), reply.clone(), reply).await;
    true
}

/// `look`: the words are about the screen, so the model sees it while it answers.
pub(super) async fn talk_with(state: &Arc<AppState>, my_gen: u64, said: &str, last_command: &str, look: bool) -> bool {
    const KEEP: Duration = Duration::from_secs(15 * 60);
    let is_arabic = |t: &str| t.chars().any(|c| ('\u{0621}'..='\u{064A}').contains(&c));
    let mut system = crate::brain::CHAT.to_string();
    system.push_str(match state.language().await {
        Language::Ar => " Answer in simple Arabic, the way people in the Gulf talk. The user may speak English too.",
        Language::En => " Answer in English. The user may speak Arabic too.",
    });
    let earlier = EARLIER.lock().unwrap().clone().filter(|e| e.0.elapsed() < Duration::from_secs(300) && !e.2.is_empty() && !e.2.starts_with("talk"));
    if let Some((_, asked, did)) = earlier {
        system.push_str(&format!("\nJust before, the user said \"{asked:.160}\" and you did this on the computer: {did:.200}"));
    } else if !last_command.is_empty() {
        system.push_str(&format!("\nThe last thing the user had you do: {last_command}"));
    }
    let did = done_lately(4);
    if !did.is_empty() {
        system.push_str(&format!("\nWhat you really did on the computer in the last minutes, the newest last:\n{did}"));
    }
    let may_search = !look && can_search(state).await;
    if may_search {
        system.push_str(crate::brain::OR_SEARCH);
        system.push_str(&crate::brain::today());
    } else if !look {
        system.push_str(crate::brain::NO_SEARCH);
    }
    let title: String = foreground_title().chars().take(80).collect();
    if !title.trim().is_empty() && !title.contains("SkyRust") {
        system.push_str(&format!("\nIn front on the screen now: {title}"));
    }
    let about = state.recall(said, AgentMode::Ask).await;
    if !about.is_empty() {
        system.push_str(&format!("\nWhat you know about the user:\n{about}"));
    }
    let mut messages = vec![serde_json::json!({ "role": "system", "content": system })];
    {
        let mut talk = state.talk.lock().unwrap();
        talk.retain(|t| t.0.elapsed() < KEEP);
        // What was done without a word stands above already
        for (_, user, me) in talk.iter().filter(|t| !t.2.trim().is_empty()) {
            messages.push(serde_json::json!({ "role": "user", "content": user }));
            messages.push(serde_json::json!({ "role": "assistant", "content": me }));
        }
    }
    // Asked in translated words it answered in English, whatever stood above
    let answer_in = match state.language().await {
        Language::Ar if !is_arabic(said) => "\n(Answer in Arabic.)",
        // After a talk in Arabic it stayed with it
        Language::En if messages.iter().skip(1).any(|m| m["content"].as_str().is_some_and(is_arabic)) => "\n(Answer in English.)",
        _ => "",
    };
    messages.push(serde_json::json!({ "role": "user", "content": format!("{said}{answer_in}") }));
    if look {
        if let Ok(Ok(f)) = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(960, 540, 80, false, false)).await {
            messages[0]["content"] = serde_json::json!(format!("{}\nThe picture shows the user's screen now. Answer from what you really see there.", messages[0]["content"].as_str().unwrap_or_default()));
            if let Some(last) = messages.last_mut() {
                last["images"] = serde_json::json!([f.base64]);
            }
        }
    }
    state.reply_aloud();
    let reply = tokio::select! {
        r = ask_mind(state, serde_json::Value::Array(messages), None) => r,
        _ = wait_cancelled(state, my_gen) => {
            state.tts.drop_live();
            return false;
        }
    };
    let reply = match reply {
        Ok(r) => r,
        Err(e) => {
            state.push_log("error", format!("ما قدرت أرد: {e}")).await;
            return false;
        }
    };
    if let Some(query) = crate::brain::wants_search(&reply).filter(|_| may_search) {
        return look_up(state, my_gen, said, &query, false).await;
    }
    {
        let mut talk = state.talk.lock().unwrap();
        talk.push_back((Instant::now(), said.to_string(), reply.clone()));
        while talk.len() > 6 {
            talk.pop_front();
        }
    }
    // Read out by the voice of the language it is written in
    answer(state, if is_arabic(&reply) { Language::Ar } else { Language::En }, reply.clone(), reply).await;
    if look {
        note_looked(state, said).await;
    }
    true
}

pub(super) async fn ask_to_teach(state: &Arc<AppState>, goal: &str) {
    let (lang, word) = (state.language().await, goal.trim());
    if state.inner.read().await.mode != AgentMode::Game {
        if let Some((_, known)) = heard_name(word).await {
            return ask_meant(state, &known, format!("open {known}")).await;
        }
        let ar = format!("سمعت «{word}» بس. وش تبغاني أسوي؟");
        let en = format!("I only heard \"{word}\". What should I do?");
        return answer(state, lang, ar, en).await;
    }
    let ar = format!("ما أعرف «{word}». علمني، مثل: لما أقولك {word} اضغط w و shift");
    let en = format!("I don't know \"{word}\" yet. Teach me, like: when I say {word}, press w and shift");
    answer(state, lang, ar, en).await;
}
