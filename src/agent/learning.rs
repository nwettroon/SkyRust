//! Lessons from finished tasks.

use super::*;

/// What the user began to teach when something was still missing: the next words belong to it.
pub(super) static LESSON: std::sync::Mutex<Option<(Instant, String)>> = std::sync::Mutex::new(None);

/// The user explains something in their own words: the model works out from the talk what is meant, where it belongs,
/// when to do it and how. `None`: nothing was taught.
pub(super) async fn learn_from(state: &Arc<AppState>, my_gen: u64, said: &str, sure: bool) -> Option<bool> {
    let begun = LESSON.lock().unwrap().take().filter(|l| l.0.elapsed() < Duration::from_secs(120)).map(|l| l.1);
    if !sure && begun.is_none() && !crate::skill::sounds_like_teaching(said) {
        return None;
    }
    // "When I say jump, press space": that needs no thinking and is carried out as it stands
    let alone = crate::intent::words(said);
    if begun.is_none() && alone.len() == 1 && matches!(alone[0].norm.as_str(), "learn" | "تعلم") {
        *LESSON.lock().unwrap() = Some((Instant::now(), said.to_string()));
        let (ar, en) = ("وش تبغاني أتعلم؟ قل لي اسمها وكيف أسويها.", "What should I learn? Tell me what it is called and how it is done.");
        answer(state, state.language().await, ar.into(), en.into()).await;
        return Some(true);
    }
    let last = state.last_goal.lock().unwrap().1.clone();
    if begun.is_none() && crate::learn::parse_lesson(said, &last).is_some_and(|l| crate::intent::parse_combo(&l.1).is_some()) {
        return None;
    }
    if let Some(rule) = crate::skill::rule(said).filter(|_| begun.is_none()) {
        state.add_memory(rule.clone()).await;
        let (mut ar, mut en) = (format!("حفظتها مثل ما قلت: {rule}"), format!("Learned, in your words: {rule}"));
        if !state.use_memory.load(Ordering::Relaxed) {
            ar.push_str(". بس الذاكرة موقوفة الحين، شغلها من الإعدادات.");
            en.push_str(". The memory is switched off now; turn it on in the settings.");
        }
        answer(state, state.language().await, ar, en).await;
        return Some(true);
    }
    let mut about: Vec<String> = Vec::new();
    let title: String = foreground_title().chars().take(80).collect();
    if !title.trim().is_empty() && !title.contains("SkyRust") {
        about.push(format!("In front on the screen: \"{title}\""));
    }
    let talk: Vec<String> = state.talk.lock().unwrap().iter().rev().take(5).rev().map(|(_, u, me)| format!("User: {u:.250}\nAssistant: {me:.250}")).collect();
    if !talk.is_empty() {
        about.push(format!("The conversation until now:\n{}", talk.join("\n")));
    }
    let before = state.last_said.lock().unwrap().clone().filter(|b| b.0.elapsed() < Duration::from_secs(600) && b.1 != said);
    if let Some((_, asked, did)) = before {
        about.push(format!("The last request was \"{asked:.200}\"{}", if did.is_empty() { String::new() } else { format!(", and the assistant did: {did:.200}") }));
    }
    // Only one question back: a new command right after it is a command, not the missing part
    let asked = begun.is_some();
    let whole = match &begun {
        Some(b) => {
            about.push(format!("Before, the user said \"{b:.500}\" and the assistant asked how that is done. If the new words tell it, put both together. If they are a request of their own, kind is none."));
            format!("{b} … {said}")
        }
        None => said.to_string(),
    };
    about.push(format!("The user says now: \"{said:.900}\""));
    if ["your memory", "ذاكرتك"].iter().any(|m| said.to_lowercase().contains(m)) {
        about.push("The user wants you to keep a fact: kind is fact, and how is that fact itself in one sentence, with the names and numbers, taken from the user's words or your last answer above. No steps.".into());
    }
    about.push(match crate::ollama::script_of(&whole) {
        Some(Language::Ar) => "Write name, where, when, how and question in Arabic, with the names of programs and keys as they are.".into(),
        _ => "Write name, where, when, how and question in English.".to_string(),
    });
    let ask = serde_json::json!([{ "role": "system", "content": crate::skill::LEARN }, { "role": "user", "content": about.join("\n\n") }]);
    let form = crate::skill::schema();
    let raw = tokio::select! {
        r = ask_mind(state, ask, Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return Some(false),
    };
    let mut skill = crate::skill::read(&raw.ok()?).filter(|s| !asked || s.question.is_empty())?;
    if skill.question.is_empty() {
        skill = crate::skill::as_said(skill, begun.as_deref(), said);
    }
    if skill.kind == "skill" && skill.question.is_empty() && !skill.verbatim {
        let mut told = whole.clone();
        for (_, u, _) in state.talk.lock().unwrap().iter() {
            told = format!("{told}. {u}");
        }
        if let Some((_, u, _)) = state.last_said.lock().unwrap().as_ref() {
            told = format!("{told}. {u}");
        }
        if !crate::skill::said_by_user(&skill.how, &told) {
            state.push_log("info", format!("🧠 ما حفظت «{}»: خطواتها ما قلتها أنت.", skill.name)).await;
            if asked {
                return None;
            }
            crate::skill::ask_for_steps(&mut skill);
        }
    }
    let lang = state.language().await;
    let (ar, en) = if !skill.question.is_empty() {
        *LESSON.lock().unwrap() = Some((Instant::now(), whole));
        (skill.question.clone(), skill.question.clone())
    } else if state.memory.read().await.knows(&skill.how) {
        ("هذي عندي من قبل، محفوظة.".to_string(), "I already know that one, it is saved.".to_string())
    } else if skill.kind == "fact" {
        state.add_memory(skill.how.clone()).await;
        (format!("حفظتها: {}", skill.how), format!("I will remember: {}", skill.how))
    } else {
        state.memory.write().await.teach_skill(&skill, false);
        state.push_log("info", format!("🧠 مهارة جديدة: {} | وين: {} | متى: {} | كيف: {}", skill.name, skill.place, skill.when, skill.how)).await;
        let place = if skill.place.is_empty() || skill.place == "anywhere" { String::new() } else { format!(" ({})", skill.place) };
        if skill.verbatim {
            (format!("حفظتها مثل ما قلت: {}", skill.how), format!("Learned, in your words: {}", skill.how))
        } else {
            (format!("تعلمتها: {}{place}. {}", skill.name, skill.how), format!("Learned: {}{place}. {}", skill.name, skill.how))
        }
    };
    let (mut ar, mut en) = (ar, en);
    if skill.question.is_empty() && !state.use_memory.load(Ordering::Relaxed) {
        ar.push_str(" بس الذاكرة موقوفة الحين، شغلها من الإعدادات.");
        en.push_str(" The memory is switched off now; turn it on in the settings.");
    }
    let told = if lang == Language::Ar { ar.clone() } else { en.clone() };
    answer(state, lang, ar, en).await;
    let mut talk = state.talk.lock().unwrap();
    talk.push_back((Instant::now(), said.to_string(), told));
    while talk.len() > 6 {
        talk.pop_front();
    }
    Some(true)
}

/// Something worked only after other tries: it is written down, unless the user is not happy with it.
pub(super) fn learn_alone(state: &Arc<AppState>, my_gen: u64, goal: String, tried: Vec<String>) {
    if !state.use_memory.load(Ordering::Relaxed) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        // A new request may be a complaint, and the graphics card is needed for it anyway
        if state.task_gen.load(Ordering::SeqCst) != my_gen || state.running_flag.load(Ordering::Relaxed) {
            return;
        }
        let title: String = foreground_title().chars().take(80).collect();
        let told = format!("In front on the screen: \"{title}\"\nThe request: \"{goal:.250}\"\nWhat was tried, in order:\n{}", tried.join("\n"));
        let ask = serde_json::json!([{ "role": "system", "content": crate::skill::ALONE }, { "role": "user", "content": told }]);
        let Ok(raw) = ask_mind(&state, ask, Some(&crate::skill::schema())).await else { return };
        let Some(skill) = crate::skill::read(&raw).filter(|s| s.kind == "skill" && s.question.is_empty() && !crate::skill::by_position(&s.how)) else { return };
        if state.memory.write().await.teach_skill(&skill, true) {
            state.push_log("info", format!("🧠 تعلمت لحالي: {} | وين: {} | كيف: {}", skill.name, skill.place, skill.how)).await;
        }
    });
}
