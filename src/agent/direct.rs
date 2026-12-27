//! Commands that need no model.

use super::*;

/// Runs an unambiguous command directly. Returns the executor and whether the goal is reached.
pub(super) enum Direct {
    /// Done, or stopped by the user (`false`).
    Finished(bool),
    /// Something ran but its result could not be seen: let the model look.
    Unconfirmed,
    /// The named file is not on the screen, so nothing was clicked.
    Missing(String),
    NotHandled,
}

pub(super) async fn say_missing(state: &Arc<AppState>, lang: Language, name: &str) {
    state.step_failed.store(true, Ordering::Relaxed);
    answer(
        state,
        lang,
        format!("ما لقيت ملف أو مجلد باسم «{name}» على الشاشة."),
        format!("I can't find a file or folder named \"{name}\" on the screen."),
    )
    .await;
}

/// Says and logs a final answer.
pub(super) async fn answer(state: &Arc<AppState>, lang: Language, ar: String, en: String) {
    let msg = match lang {
        Language::Ar => ar,
        Language::En => en,
    };
    state.push_log("ai", format!("🤖 {msg}")).await;
    state.inner.write().await.last_reply = msg.clone();
    // In a long command the questions come at the end, when they can be answered
    if asks_later(state) && msg.trim_end().ends_with(['?', '؟']) {
        return;
    }
    state.present_reply(&msg, lang).await;
}

/// Waits for a window to appear after opening a file and remembers it for "close the file".
pub(super) async fn note_opened_window(state: &AppState, before: &Option<(isize, String)>) -> bool {
    for _ in 0..30 {
        let now = front_window();
        if now.is_some() && now != *before {
            let handle = now.map_or(0, |w| w.0);
            state.opened_window.store(handle, Ordering::Relaxed);
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

pub fn short_title(title: &str) -> String {
    let t: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > 48 { t.chars().take(47).chain(['…']).collect() } else { t }
}

/// What the open programs are called in the list. Two of the same name get a number.
pub(super) fn named_once(all: Vec<(isize, String, String)>) -> Vec<(isize, String)> {
    let mut out: Vec<(isize, String)> = Vec::new();
    for (w, title, _) in all {
        let name = short_title(&title);
        let mut one = name.clone();
        for n in 2.. {
            if !out.iter().any(|o| o.1 == one) {
                break;
            }
            one = format!("{name} ({n})");
        }
        out.push((w, one));
    }
    out
}

/// Something outside of the one program was wanted.
pub(super) async fn say_only(state: &Arc<AppState>) {
    let (gone, name) = (crate::only::gone(), short_title(&crate::only::name().unwrap_or_default()));
    crate::only::refused();
    state.step_failed.store(true, Ordering::Relaxed);
    // Closed, it was still the only one allowed: every request after that was turned down
    let goal = state.inner.read().await.active_goal.clone();
    if gone && !goal.trim().is_empty() && !asks_later(state) {
        *MEANT.lock().unwrap() = Some((Instant::now(), goal));
        let (ar, en) = (
            format!("«{name}» مقفل. تبغاني أشتغل على الجهاز كامل؟ قل نعم أو لا."),
            format!("\"{name}\" is closed. Shall I work on the whole computer? Say yes or no."),
        );
        answer(state, state.language().await, ar, en).await;
        return;
    }
    let (ar, en) = if gone {
        (format!("«{name}» مقفل. اختر تطبيق ثاني أو «الجهاز كامل» من صفحة الأوامر."), format!("\"{name}\" is closed. Choose another program or the whole computer on the commands page."))
    } else {
        (
            format!("أنا أشتغل على «{name}» بس، فما سويت شي براه. إذا تبغاه، اختر «الجهاز كامل» من صفحة الأوامر."),
            format!("I only work on \"{name}\", so I did nothing outside of it. If you want that, choose the whole computer on the commands page."),
        )
    };
    answer(state, state.language().await, ar, en).await;
}

/// Whether a program that was started really shows itself. "Opened Steam" was said without a look, and it had not.
pub(super) async fn app_showed(state: &Arc<AppState>, my_gen: u64, name: &str, ids: &[isize], front: &Option<(isize, String)>) -> bool {
    if crate::only::was_refused() {
        say_only(state).await;
        return false;
    }
    if std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        return true;
    }
    let started = Instant::now();
    let told = crate::intent::words(name).into_iter().map(|w| w.norm).filter(|w| w.chars().count() > 3).collect::<Vec<_>>();
    while started.elapsed() < Duration::from_secs(9) && !is_cancelled(state, my_gen) {
        let now = front_window();
        let in_front = |t: &str| told.iter().any(|w| t.to_lowercase().contains(w.as_str()));
        // It was open already and only came forward, or stood there before
        let there = started.elapsed() > Duration::from_millis(900) && now.as_ref().is_some_and(|w| in_front(&w.1));
        if there || now.is_some() && now != *front || crate::uia::window_ids().iter().any(|w| !ids.contains(w)) {
            if let Some(w) = now.filter(|w| front.as_ref().is_none_or(|f| f.0 != w.0)) {
                state.opened_window.store(w.0, Ordering::Relaxed);
            }
            state.push_log("info", format!("🪟 ظهرت نافذة بعد {}ms.", started.elapsed().as_millis())).await;
            return true;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    if !is_cancelled(state, my_gen) {
        state.step_failed.store(true, Ordering::Relaxed);
        let ar = format!("حاولت أفتح {name}، بس ما طلعت له نافذة.");
        answer(state, state.language().await, ar, format!("I tried to open {name}, but no window came up.")).await;
    }
    false
}

/// What the user said, when this step comes from it; else the step itself.
pub(super) fn own_words(state: &AppState, goal: &str) -> String {
    let said = state.last_said.lock().unwrap().as_ref().map(|l| l.1.clone()).unwrap_or_default();
    if said.is_empty() { goal.to_string() } else { said }
}

/// A game stands in front. Any game: it keeps the mouse, or did so before in the same window, or it was played here,
/// or it fills the whole screen without being a browser.
pub(super) async fn in_game(state: &AppState) -> bool {
    static KNOWN: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());
    let Some((window, _)) = front_window() else { return false };
    if crate::uia::front_is_browser() {
        return false;
    }
    let playing = state.inner.read().await.mode == AgentMode::Game;
    let mut known = KNOWN.lock().unwrap();
    if (playing || crate::input::mouse_is_captured()) && !known.contains(&window) {
        known.push(window);
    }
    known.contains(&window) || crate::uia::fills_screen(window)
}

/// The same for a request to play. In its menu a game lets go of the mouse: then it is the program that was chosen, or
/// the one the model named, `called`, by the title it read.
pub(super) async fn stands_in_game(state: &AppState, called: &str) -> bool {
    if in_game(state).await {
        return true;
    }
    let Some((window, title)) = front_window().filter(|_| !crate::uia::front_is_browser()) else { return false };
    let called = called.trim().to_lowercase();
    crate::only::window() == Some(window) || called.chars().count() > 2 && title.to_lowercase().contains(&called)
}

/// The game the user wants to stay in: its window.
pub(super) static LOCKED: std::sync::Mutex<Option<isize>> = std::sync::Mutex::new(None);

pub(super) fn locked_game() -> Option<isize> {
    let mut l = LOCKED.lock().unwrap();
    *l = l.filter(|w| crate::uia::window_exists(*w));
    *l
}

pub(super) async fn say_locked(state: &Arc<AppState>) {
    state.step_failed.store(true, Ordering::Relaxed);
    let ar = "قلت لي ما أسوي شي برا اللعبة، فما سويتها. قل «تقدر تطلع برا اللعبة» وأسويها.";
    answer(state, state.language().await, ar.into(), "You told me to do nothing outside the game, so I left it. Say: you can leave the game.".into()).await;
}

/// The steps after a question belong to its answer and not only to "continue".
pub(super) static REST: AtomicBool = AtomicBool::new(false);

/// What was called out while playing, for the next move; and the last thing that was played.
pub(super) static HINT: std::sync::Mutex<Option<crate::mend::Hint>> = std::sync::Mutex::new(None);
pub(super) static PLAYED: std::sync::Mutex<Option<(Instant, String)>> = std::sync::Mutex::new(None);

/// Runs commands whose target can be determined exactly, without the vision model.
pub(super) async fn try_direct(
    state: &Arc<AppState>,
    my_gen: u64,
    goal: &str,
    lang: Language,
    urgency: Option<Urgency>,
    exec: &mut GuardedExecutor,
    in_chain: bool,
) -> Direct {
    let mut plan = fast_command(goal, &foreground_title());
    if let Some(Action::Scroll { delta, x, y }) = plan.as_mut().and_then(|p| p.actions.first_mut()) {
        if let Some((point, turns)) = same_list(goal) {
            (*x, *y, *delta) = (Some(point.0), Some(point.1), delta.signum() * turns);
        } else if let Some((window, _)) = front_window() {
            let order = crate::scroll::Order { dir: delta.signum(), times: 1, place: String::new() };
            *SCROLLED.lock().unwrap() = Some(Scrolled { at: Instant::now(), window, point: (500, 500), turns: 5, order });
        }
    }
    if let Some(text) = text_to_type(goal).filter(|_| in_chain && plan.is_none()) {
        // The step before this one opened or clicked the place to type in
        plan = Some(FastPlan {
            actions: vec![Action::TypeText { text: text.clone() }],
            reply_ar: format!("كتبت: {text}"),
            reply_en: format!("Typed: {text}"),
            verify_title: None,
        });
    }
    if let Some((what, by_title)) = described_video(goal).filter(|_| plan.is_none()) {
        match find_described_video(state, my_gen, lang, &what, by_title, in_chain).await {
            Seen::Video(item) => {
                let (x, y) = item.center_norm();
                let name: String = item.name.chars().take(60).collect();
                plan = Some(FastPlan {
                    actions: vec![Action::Click { x, y }],
                    reply_ar: format!("تم فتح: {name}"),
                    reply_en: format!("Opened: {name}"),
                    verify_title: None,
                });
            }
            Seen::Unsure(items) => {
                state.step_failed.store(true, Ordering::Relaxed);
                ask_pick(state, lang, Pick { items, at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
                return Direct::Finished(true);
            }
            Seen::Nothing => {
                state.step_failed.store(true, Ordering::Relaxed);
                let ar = format!("ما شفت فيديو عليه «{what}» في الفيديوهات الظاهرة، فما ضغطت على شي.");
                let en = format!("I don't see a video with \"{what}\" among the ones on screen, so I clicked nothing.");
                answer(state, lang, ar, en).await;
                return Direct::Finished(true);
            }
            Seen::Unknown => {}
        }
        if is_cancelled(state, my_gen) {
            return Direct::Finished(false);
        }
    }
    let mut opens_file = false;
    let closing = if plan.is_none() { close_request(goal) } else { None };
    if let Some(req) = closing {
        close_asked(state, my_gen, lang, req).await;
        return Direct::Finished(true);
    }
    if let Some((query, true)) = crate::intent::parse_line(goal).filter(|_| in_chain && plan.is_none()) {
        if let Some(ok) = run_line(state, query, true).await {
            return Direct::Finished(ok);
        }
    }
    if let Some(sel) = crate::intent::parse_select_text(goal).filter(|_| plan.is_none()) {
        let (from, to) = (sel.from.clone(), sel.to.clone());
        let done = tokio::task::spawn_blocking(move || crate::uia::select_text(&from, to.as_deref())).await;
        match done {
            Ok(Some(Ok(text))) => {
                let short: String = text.chars().take(50).collect();
                state.push_log("step", format!("⚡ تحديد النص: «{short}»")).await;
                let keys = sel.then.map(|k| Action::Hotkey { keys: vec!["ctrl".into(), k.into()] });
                let Some(key) = keys else {
                    answer(state, lang, format!("حددت: {short}"), format!("Selected: {short}")).await;
                    return Direct::Finished(true);
                };
                plan = Some(FastPlan {
                    actions: vec![key],
                    reply_ar: format!("تم: {short}"),
                    reply_en: format!("Done: {short}"),
                    verify_title: None,
                });
            }
            Ok(Some(Err(missing))) => {
                state.step_failed.store(true, Ordering::Relaxed);
                let (ar, en) = (format!("ما لقيت «{missing}» في النص المفتوح."), format!("I can't find \"{missing}\" in the open text."));
                answer(state, lang, ar, en).await;
                return Direct::Finished(true);
            }
            // This program does not share its text: the model drags over what it sees
            _ => {}
        }
    }    let inside = find_in_place(goal).filter(|(_, p)| plan.is_none() && *p != Place::Windows);
    if let Some((query, place)) = inside {
        let target = if place == Place::Folder { front_folder() } else { front_window() };
        let focused = match target {
            Some((handle, _)) => tokio::task::spawn_blocking(move || focus_window(handle)).await.unwrap_or(false),
            None => false,
        };
        if !focused {
            let (ar, en) = if place == Place::Folder {
                ("ما فيه مجلد مفتوح أبحث فيه. افتح المجلد أول.", "No folder is open. Open the folder first.")
            } else {
                ("ما فيه ملف مفتوح أبحث فيه. افتح الملف أول.", "No file is open. Open the file first.")
            };
            state.step_failed.store(true, Ordering::Relaxed);
            answer(state, lang, ar.into(), en.into()).await;
            return Direct::Finished(true);
        }
        plan = Some(FastPlan {
            actions: vec![
                Action::Hotkey { keys: vec!["ctrl".into(), "f".into()] },
                Action::Wait { ms: 450 },
                Action::TypeText { text: query.clone() },
                Action::KeyPress { key: "enter".into() },
            ],
            reply_ar: format!("بحثت عن: {query}"),
            reply_en: format!("Searched for: {query}"),
            verify_title: None,
        });
    }
    let typing = parse_type_into(goal).filter(|_| plan.is_none());
    // What is typed into a search box is searched for
    let searches = parse_search(goal).is_some();
    if let Some((text, field)) = typing {
        let windows =
            read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
        if is_cancelled(state, my_gen) {
            return Direct::Finished(false);
        }
        if let Some(item) = crate::target::find_field(&field, &windows) {
            let (x, y) = item.center_norm();
            let mut actions = vec![Action::Click { x, y }, Action::TypeText { text: text.clone() }];
            if searches {
                // Over what was searched for before
                actions.insert(1, Action::Hotkey { keys: vec!["ctrl".into(), "a".into()] });
                actions.push(Action::KeyPress { key: "enter".into() });
            }
            plan = Some(FastPlan {
                actions,
                reply_ar: format!("كتبت «{text}» في {}", item.name),
                reply_en: format!("Typed \"{text}\" in {}", item.name),
                verify_title: None,
            });
        }
    }
    let by_picture = state.eyes.load(Ordering::Relaxed) == EYES_PICTURE;
    if plan.is_none() && !by_picture {
        if let Some(item) = on_the_taskbar(goal).await {
            let (x, y) = item.center_norm();
            let label: String = item.name.lines().next().unwrap_or_default().chars().take(40).collect();
            state.push_log("info", format!("🎯 من شريط المهام: {label}")).await;
            plan = Some(FastPlan {
                actions: vec![Action::Click { x, y }],
                reply_ar: format!("ضغطت على: {label}"),
                reply_en: format!("Clicked: {label}"),
                verify_title: None,
            });
        }
    }
    let target = parse_target(goal).filter(|t| !(by_picture && matches!(t, crate::target::Target::Named { .. })));
    if let (None, Some(target)) = (&plan, target) {
        state.note_click(goal);
        let mut windows =
            read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
        // Search results that were opened a moment ago may still be loading
        let video = matches!(target, crate::target::Target::Video(_));
        for _ in 0..if in_chain && video { 8 } else { 0 } {
            if find_target(&target, &windows).is_some() || is_cancelled(state, my_gen) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
        }
        if is_cancelled(state, my_gen) {
            return Direct::Finished(false);
        }
        let (mut actions, action, label) = match find_target(&target, &windows) {
            Some(Found::Click { action, label }) => (vec![], action, label),
            // By the user's own words, not by what the model made of them
            Some(Found::Covered { label, .. }) if !crate::mend::may_uncover(&own_words(state, goal), &label, in_game(state).await || locked_game().is_some()) => {
                state.push_log("info", format!("🙅 «{label}» أيقونة ورا النوافذ، وما أظنك تقصدها.")).await;
                return Direct::NotHandled;
            }
            Some(Found::Covered { action, label }) => {
                let show_desktop = Action::Hotkey {
                    keys: vec!["win".into(), "d".into()],
                };
                (vec![show_desktop, Action::Wait { ms: 700 }], action, label)
            }
            Some(Found::Ask(items)) => {
                let want = crate::target::wanted(goal).map(|w| (crate::choices::page_key(&foreground_title()), w));
                let known = want.as_ref().filter(|_| state.use_memory.load(Ordering::Relaxed));
                match known.and_then(|(page, want)| crate::choices::known(page, want, &items)) {
                    Some(n) => {
                        state.push_log("info", "🧠 تذكرت اختيارك السابق في هذي الصفحة.").await;
                        (vec![], crate::target::click_action(&items[n]), items[n].name.chars().take(60).collect())
                    }
                    None => {
                        state.step_failed.store(true, Ordering::Relaxed);
                        ask_pick(state, lang, Pick { items, at: 0, open: true, asked: Instant::now(), line: None, want }).await;
                        return Direct::Finished(true);
                    }
                }
            }
            None => {
                return match missing_file(&target, &windows) {
                    Some(name) => Direct::Missing(name),
                    None => Direct::NotHandled,
                }
            }
        };
        state
            .push_log("info", format!("🎯 تم تحديد العنصر بالاسم: {label}"))
            .await;
        opens_file = matches!(action, Action::DoubleClick { .. });
        actions.push(action);
        plan = Some(FastPlan {
            actions,
            reply_ar: format!("{}: {label}", if is_single_click(goal) { "ضغطت على" } else { "تم فتح" }),
            reply_en: format!("{}: {label}", if is_single_click(goal) { "Clicked" } else { "Opened" }),
            verify_title: None,
        });
    }
    let Some(plan) = plan else {
        return Direct::NotHandled;
    };
    let profile = MotionProfile {
        is_game: false,
        urgency: urgency.unwrap_or(Urgency::Normal),
        speed: state.inner.read().await.cursor_speed,
        is_precision: false,
    };
    // The executor is moved into a worker thread and handed back
    let placeholder =
        GuardedExecutor::new(InputController::new(), RepeatGuard::new(false, false), None, None);
    let taken = std::mem::replace(exec, placeholder);
    let (returned, ok) = run_fast_plan(state, my_gen, taken, plan, profile, opens_file).await;
    *exec = returned;
    if ok || is_cancelled(state, my_gen) {
        Direct::Finished(ok)
    } else {
        Direct::Unconfirmed
    }
}

pub(super) async fn run_fast_plan(
    state: &Arc<AppState>,
    my_gen: u64,
    mut exec: GuardedExecutor,
    mut plan: FastPlan,
    profile: MotionProfile,
    opens_file: bool,
) -> (GuardedExecutor, bool) {
    let before = front_window();
    let started = Instant::now();
    let st = state.clone();
    let actions = std::mem::take(&mut plan.actions);
    let opens_app = actions.iter().any(|a| matches!(a, Action::OpenApp { .. })).then(crate::uia::window_ids);
    let wheel = only_scrolls(&actions);
    let (returned, report, page) = tokio::task::spawn_blocking(move || {
        let page = wheel.and_then(|_| page_now(LOOK));
        for act in &actions {
            if is_cancelled(&st, my_gen) {
                break;
            }
            exec.feed(act, profile, &st.stop_flag);
        }
        let report = exec.finish_step();
        (exec, report, page)
    })
    .await
    .unwrap();
    if opens_file && !is_cancelled(state, my_gen) && !note_opened_window(state, &before).await {
        // Slow programs may still be loading, so do not click again
        plan.reply_ar.push_str(" (ما ظهرت نافذة للحين)");
        plan.reply_en.push_str(" (no window has appeared yet)");
    }
    if let (Some(up), Some(page)) = (wheel, page) {
        if page_moved(state, my_gen, page, LOOK, up).await == Some(false) {
            (plan.reply_ar, plan.reply_en) = did_not_move(up);
        }
    }
    let ok = match &plan.verify_title {
        Some(q) => wait_for_title(state, my_gen, q, Duration::from_secs(5)).await,
        None => true,
    };
    if is_cancelled(state, my_gen) || crate::danger::is_held() {
        return (returned, !is_cancelled(state, my_gen));
    }
    if let Some(ids) = opens_app {
        let said = state.last_said.lock().unwrap().as_ref().map_or(String::new(), |l| l.1.clone());
        // Of a long command only this step: "I tried to open to YouTube and search for minecraft hous"
        let said = if crate::plan::joined(&said) { AT_STEP.lock().unwrap().clone() } else { said };
        let name = said.split_once(' ').map_or("it".to_string(), |s| s.1.trim_end_matches(['.', '!', '?']).chars().take(40).collect());
        if !app_showed(state, my_gen, &name, &ids, &before).await {
            // It has been said, and clicking around would not help
            state.push_log("step", format!("⚡ تنفيذ مباشر: [{}] (ما ظهرت نافذة)", report.summaries.join(", "))).await;
            return (returned, true);
        }
    }
    state
        .push_log(
            "step",
            format!(
                "⚡ تنفيذ مباشر: [{}] ({}ms)",
                report.summaries.join(", "),
                started.elapsed().as_millis()
            ),
        )
        .await;
    if ok {
        let lang = state.language().await;
        let reply = match lang {
            Language::Ar => plan.reply_ar,
            Language::En => plan.reply_en,
        };
        state.inner.write().await.last_reply = reply.clone();
        state.present_reply(&reply, lang).await;
        state.push_log("info", "✅ اكتملت المهمة.").await;
    }
    (returned, ok)
}
