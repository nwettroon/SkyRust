//! Writing to somebody.

use super::*;

/// A message that waits for a word of the user: not written yet, because its chat was not found, or written and not sent.
#[derive(Clone)]
pub(super) struct Unsent {
    pub(super) at: Instant,
    pub(super) message: crate::message::Message,
    /// The window it stands in.
    pub(super) written: Option<isize>,
}

pub(super) static UNSENT: std::sync::Mutex<Option<Unsent>> = std::sync::Mutex::new(None);

/// A request to send somebody a message, or the answer to "shall I send it?". `None`: it is something else.
pub(super) async fn message_asked(state: &Arc<AppState>, my_gen: u64, goal: &str) -> Option<bool> {
    use crate::message;
    let lang = state.language().await;
    let waiting = UNSENT.lock().unwrap().take().filter(|u| u.at.elapsed() < Duration::from_secs(180));
    if let Some(u) = waiting {
        if message::says_no(goal) {
            begin_did(goal);
            answer(state, lang, "تمام، ما أرسلتها.".into(), "Okay, I did not send it.".into()).await;
            return Some(true);
        }
        if message::says_yes(goal) {
            begin_did(goal);
            let Some(window) = u.written else { return Some(deliver(state, my_gen, u.message, true).await) };
            if front_window().is_none_or(|w| w.0 != window) {
                let _ = tokio::task::spawn_blocking(move || focus_window(window)).await;
                pause(state, my_gen, Duration::from_millis(400)).await;
            }
            // Somewhere else the key would do something else
            if front_window().is_none_or(|w| w.0 != window) {
                answer(state, lang, "نافذة المحادثة راحت، وما أرسلت شي.".into(), "The chat window is gone, nothing was sent.".into()).await;
                return Some(false);
            }
            crate::danger::agreed_to(crate::danger::Kind::Send);
            return Some(send_now(state, my_gen, lang, &u.message).await);
        }
    }
    if !message::asks(goal) || !crate::plan::jobs(goal).is_empty() {
        return None;
    }
    begin_did(goal);
    let ask = serde_json::json!([{ "role": "system", "content": message::TAKE_APART }, { "role": "user", "content": goal }]);
    let form = message::form();
    let raw = tokio::select! {
        r = ask_mind(state, ask, Some(&form)) => r.unwrap_or_default(),
        _ = wait_cancelled(state, my_gen) => return Some(false),
    };
    let m = message::read(&raw, goal);
    state.push_log("info", format!("✉️ رسالة لـ«{}» في «{}»: {}", m.person, m.program, m.words)).await;
    if m.person.is_empty() || m.words.is_empty() {
        let (ar, en) = if m.person.is_empty() { ("لمين أرسلها؟ قل لي الأمر مع الاسم.", "Who is it for? Say it again with the name.") } else { ("وش أكتب له؟ قل لي الأمر مع الكلام.", "What shall I write? Say it again with the words.") };
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, ar.into(), en.into()).await;
        return Some(false);
    }
    Some(deliver(state, my_gen, m, false).await)
}

/// The window in front, as Windows describes it.
pub(super) async fn chat_window() -> Option<(isize, crate::uia::UiWindow)> {
    let front = front_window()?;
    let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    Some((front.0, windows.into_iter().next()?))
}

pub(super) fn chat_shows(person: &str, w: &crate::uia::UiWindow) -> bool {
    let fields: Vec<&str> = w.items.iter().filter(|i| i.kind == ItemKind::Field).map(|i| i.name.as_str()).collect();
    crate::message::is_open(person, &w.title, &fields)
}

/// Opens the chat with the person, writes the message, and sends it only where the chat says that it is theirs.
/// `opened`: the user says that the right chat is open now.
pub(super) async fn deliver(state: &Arc<AppState>, my_gen: u64, m: crate::message::Message, opened: bool) -> bool {
    use crate::brain::Run;
    use crate::message::Fit;
    let lang = state.language().await;
    let keep = |written: Option<isize>| *UNSENT.lock().unwrap() = Some(Unsent { at: Instant::now(), message: m.clone(), written });
    let in_front = front_window().is_some_and(|w| w.1.to_lowercase().contains(&m.program.to_lowercase()));
    if !m.program.is_empty() && !in_front && !opened {
        if !run_act_boxed(state, my_gen, Run::App(m.program.clone())).await {
            return false;
        }
        settle(state, my_gen, Duration::from_secs(5)).await;
        pause(state, my_gen, Duration::from_millis(700)).await;
    }
    let mut seen = chat_window().await;
    let mut sure = seen.as_ref().is_some_and(|(_, w)| chat_shows(&m.person, w));
    let mut whose = m.person.clone();
    if !sure && !is_cancelled(state, my_gen) {
        let mut best: Vec<(Fit, crate::uia::UiItem)> = Vec::new();
        for i in seen.iter().flat_map(|(_, w)| &w.items).filter(|i| i.kind != ItemKind::Field) {
            let fit = crate::message::fits(&m.person, &i.name);
            if fit > Fit::No && !best.iter().any(|b| b.1.name == i.name) {
                best.push((fit, i.clone()));
            }
        }
        let top = best.iter().map(|b| b.0).fold(Fit::No, |a, b| if b > a { b } else { a });
        best.retain(|b| b.0 == top);
        // "Sara" beside "Sara Work": the one that is called exactly so
        let exact: Vec<_> = best.iter().filter(|b| b.1.name.trim().eq_ignore_ascii_case(m.person.trim())).cloned().collect();
        if !exact.is_empty() {
            best = exact;
        }
        match best.as_slice() {
            [(fit, item)] => {
                whose = item.name.chars().take(40).collect();
                state.push_log("info", format!("✉️ أفتح محادثة: {whose}")).await;
                if !run_act_boxed(state, my_gen, Run::Do(vec![crate::target::click_action(item)])).await {
                    return false;
                }
                settle(state, my_gen, Duration::from_secs(3)).await;
                pause(state, my_gen, Duration::from_millis(500)).await;
                seen = chat_window().await;
                sure = *fit == Fit::Name && seen.as_ref().is_some_and(|(_, w)| chat_shows(&m.person, w));
            }
            _ if opened => whose = String::new(),
            several => {
                keep(None);
                state.step_failed.store(true, Ordering::Relaxed);
                let names = several.iter().take(4).map(|b| format!("«{:.30}»", b.1.name)).collect::<Vec<_>>().join("، ");
                let (ar, en) = if several.is_empty() {
                    (format!("ما لقيت «{}» قدامي، وما أرسلت شي. افتح محادثته وقل «ارسلها».", m.person), format!("I do not see {} here, and I sent nothing. Open the chat and say: send it.", m.person))
                } else {
                    (format!("لقيت أكثر من واحد: {names}. افتح المحادثة الصح وقل «ارسلها»."), format!("There is more than one: {names}. Open the right chat and say: send it."))
                };
                answer(state, lang, ar, en).await;
                return false;
            }
        }
    }
    if is_cancelled(state, my_gen) {
        return false;
    }
    // The box to write in: the one that names the person, else the lowest one. A search box stands at the top
    let field = seen.as_ref().and_then(|(id, w)| {
        let fields = || w.items.iter().filter(|i| i.kind == ItemKind::Field);
        let named = fields().find(|i| crate::message::is_open(&m.person, "", &[i.name.as_str()]));
        Some((*id, named.or_else(|| fields().max_by_key(|i| i.rect[1]))?.clone()))
    });
    let Some((window, field)) = field else {
        keep(None);
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, "ما لقيت خانة الكتابة، وما أرسلت شي. افتح المحادثة وقل «ارسلها».".into(), "I do not see where to write, and I sent nothing. Open the chat and say: send it.".into()).await;
        return false;
    };
    let write = vec![crate::target::click_action(&field), Action::Wait { ms: 250 }, Action::TypeText { text: m.words.clone() }];
    if !run_act_boxed(state, my_gen, Run::Do(write)).await || is_cancelled(state, my_gen) {
        return false;
    }
    if sure && front_window().is_some_and(|w| w.0 == window) {
        return send_now(state, my_gen, lang, &m).await;
    }
    keep(Some(window));
    let (ar, en) = if whose.is_empty() || whose == m.person {
        (format!("كتبتها، بس ما تأكدت إن المحادثة لـ«{}». أرسلها؟", m.person), format!("I wrote it, but I am not sure that this chat is {}'s. Shall I send it?", m.person))
    } else {
        (format!("كتبتها في محادثة «{whose}». أرسلها؟"), format!("I wrote it in the chat \"{whose}\". Shall I send it?"))
    };
    answer(state, lang, ar, en).await;
    true
}

pub(super) async fn send_now(state: &Arc<AppState>, my_gen: u64, lang: Language, m: &crate::message::Message) -> bool {
    pause(state, my_gen, Duration::from_millis(200)).await;
    if !m.person.is_empty() {
        crate::danger::next_sends(&format!("{}: {}", m.person, m.words));
    }
    if is_cancelled(state, my_gen) || !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::KeyPress { key: "enter".into() }])).await {
        return false;
    }
    answer(state, lang, format!("أرسلت لـ«{}»: {}", m.person, m.words), format!("Sent to {}: {}", m.person, m.words)).await;
    true
}
