//! Tabs, text and settings of the system.

use super::*;

/// Lessons, settings of the computer and keys held together: understood from the words alone.
/// "Go back to the YouTube tab", "close the unused tabs". `None`: it is about something else.
pub(super) async fn run_tabs(state: &Arc<AppState>, lang: Language, goal: &str) -> Option<bool> {
    use crate::tabs::{self, TabCommand};
    let mut command = tabs::parse(goal)?;
    if let TabCommand::Go { name, .. } = &mut command {
        if name.is_empty() {
            // Only right after going to a tab; otherwise "the second one" is something else
            let last = state.last_tab.lock().unwrap().clone().filter(|l| l.0.elapsed() < Duration::from_secs(120))?;
            *name = last.1;
        }
    }
    let Some(browser) = crate::uia::front_browser() else {
        if matches!(command, TabCommand::Go { maybe: true, .. }) {
            return None;
        }
        if let TabCommand::Go { name, .. } = &command {
            if let Some(ok) = open_instead(state, state.task_gen.load(Ordering::SeqCst), lang, &name.join(" ")).await {
                return Some(ok);
            }
        }
        answer(state, lang, "ما فيه متصفح مفتوح.".into(), "No browser is open.".into()).await;
        return Some(false);
    };
    enum Out {
        Went(String),
        Several(Vec<crate::uia::UiItem>),
        Closed(usize),
        Nothing,
    }
    let what = command.clone();
    let done = tokio::task::spawn_blocking(move || {
        let ctrl_w = press_ctrl_w;
        match what {
            // Nothing is closed when the one to keep is not there: then the name was heard wrong
            TabCommand::KeepOnly { name } => {
                if tabs::list(browser).iter().any(|t| tabs::fits(&t.item.name, &name)) {
                    Out::Closed(tabs::close(browser, |t| !tabs::fits(&t.item.name, &name), ctrl_w))
                } else {
                    Out::Nothing
                }
            }
            TabCommand::CloseNth { n, name } => {
                let list = tabs::list(browser);
                match list.iter().filter(|t| tabs::fits(&t.item.name, &name)).nth(n - 1).map(|t| t.item.rect) {
                    Some(at) => {
                        let left = std::cell::Cell::new(1);
                        Out::Closed(tabs::close(browser, |t| t.item.rect == at && left.replace(0) == 1, ctrl_w))
                    }
                    None => Out::Nothing,
                }
            }
            TabCommand::CloseEmpty => Out::Closed(tabs::close(browser, |t| tabs::is_empty(&t.item.name), ctrl_w)),
            TabCommand::CloseLast(n) => {
                let mut closed = 0;
                for _ in 0..n {
                    // By its place: several can have the same name
                    let Some(last) = tabs::list(browser).last().map(|t| t.item.rect) else { break };
                    let left = std::cell::Cell::new(1);
                    if tabs::close(browser, |t| t.item.rect == last && left.replace(0) == 1, ctrl_w) == 0 {
                        break;
                    }
                    closed += 1;
                    std::thread::sleep(Duration::from_millis(250)); // the others move up
                }
                Out::Closed(closed)
            }
            TabCommand::Close { name, all } => {
                let list = tabs::list(browser);
                let fitting: Vec<_> = list.iter().filter(|t| tabs::fits(&t.item.name, &name)).collect();
                match (fitting.len(), all) {
                    (0, _) => Out::Nothing,
                    (1, _) | (_, true) => Out::Closed(tabs::close(browser, |t| tabs::fits(&t.item.name, &name), ctrl_w)),
                    // Of several the one in front is meant
                    _ if fitting.iter().any(|t| t.current) => {
                        let left = std::cell::Cell::new(1);
                        Out::Closed(tabs::close(browser, |t| t.current && tabs::fits(&t.item.name, &name) && left.replace(0) == 1, ctrl_w))
                    }
                    _ => Out::Several(Vec::new()),
                }
            }
            TabCommand::Go { name, .. } => {
                let list = tabs::list(browser);
                let mut fitting: Vec<_> = list.iter().filter(|t| tabs::fits(&t.item.name, &name)).collect();
                if fitting.len() > 1 {
                    fitting.retain(|t| !t.current);
                }
                focus_window(browser);
                match fitting.as_slice() {
                    [] => Out::Nothing,
                    [one] if one.current || tabs::select(one) => Out::Went(one.item.name.clone()),
                    many => Out::Several(many.iter().map(|t| t.item.clone()).take(9).collect()),
                }
            }
        }
    })
    .await
    .ok()?;
    let named = match &command {
        TabCommand::Go { name, .. } | TabCommand::Close { name, .. } | TabCommand::KeepOnly { name } => name.join(" "),
        TabCommand::CloseNth { name, .. } => name.join(" "),
        TabCommand::CloseEmpty | TabCommand::CloseLast(_) => String::new(),
    };
    // "Go to YouTube" with no such tab stopped the whole command
    if let (Out::Nothing, TabCommand::Go { maybe: false, .. }) = (&done, &command) {
        if let Some(ok) = open_instead(state, state.task_gen.load(Ordering::SeqCst), lang, &named).await {
            return Some(ok);
        }
    }
    let (ok, ar, en) = match done {
        Out::Went(title) => {
            let t: String = title.chars().take(50).collect();
            (true, format!("رحت لتبويب: {t}"), format!("Switched to: {t}"))
        }
        Out::Several(items) if !items.is_empty() => {
            state.step_failed.store(true, Ordering::Relaxed);
            if let TabCommand::Go { name, .. } = command {
                *state.last_tab.lock().unwrap() = Some((Instant::now(), name));
            }
            ask_pick(state, lang, Pick { items, at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
            return Some(false);
        }
        Out::Several(_) => (
            false,
            format!("فيه أكثر من تبويب باسم «{named}». روح للي تبيه وقل: اقفل هذا التبويب."),
            format!("Several tabs are named \"{named}\". Go to the one you mean and say: close this tab."),
        ),
        Out::Closed(0) if command == TabCommand::CloseEmpty => (true, "ما فيه تبويبات فاضية.".into(), "There are no empty tabs.".into()),
        Out::Closed(0) => (false, "ما قدرت أقفل التبويب.".into(), "I could not close that tab.".into()),
        Out::Closed(n) => (true, format!("قفلت {n} من التبويبات."), format!("Closed {n} {}.", if n == 1 { "tab" } else { "tabs" })),
        // "Open the X tab" can be a button of that name
        Out::Nothing if matches!(command, TabCommand::Go { maybe: true, .. }) => return None,
        Out::Nothing => (false, format!("ما فيه تبويب مفتوح باسم «{named}»."), format!("No open tab is named \"{named}\".")),
    };
    note_did(&en);
    if let (TabCommand::Go { name, .. }, true) = (command, ok) {
        *state.last_tab.lock().unwrap() = Some((Instant::now(), name));
    }
    answer(state, lang, ar, en).await;
    Some(ok)
}

pub(super) async fn run_words(state: &Arc<AppState>, my_gen: u64, goal: &str, total: Option<Duration>) -> Option<bool> {
    use crate::intent::parse_combo;
    let lang = state.language().await;
    if let Some(jobs) = crate::paint::parse(goal) {
        if crate::uia::front_program("mspaint").is_some() {
            return Some(run_paint(state, my_gen, lang, jobs).await);
        }
    }
    if let Some((what, chore)) = chores_in_words(goal) {
        return Some(Box::pin(run_chore(state, my_gen, goal, what, Some(chore))).await);
    }
    if let Some(ok) = run_quality(state, lang, goal).await {
        return Some(ok);
    }
    if let Some(n) = crate::context::folder_tabs(goal) {
        return Some(run_folder_tabs(state, my_gen, n).await);
    }
    if let Some(secs) = crate::seek::parse(goal).filter(|_| !in_a_world()) {
        return Some(run_seek(state, my_gen, secs).await);
    }
    if let Some(wanted) = crate::locate::parse(goal) {
        return Some(run_find(state, my_gen, wanted).await);
    }
    if let Some(order) = windows_meant(goal).await.filter(|_| !in_a_world()) {
        return Some(run_tile(state, my_gen, order).await);
    }
    if let Some(order) = crate::desk::parse(goal) {
        return Some(run_desk(state, my_gen, order).await);
    }
    let complex = crate::plan::is_complex(goal);
    if !complex {
        if let Some(ok) = run_tabs(state, lang, goal).await {
            return Some(ok);
        }
        if let Some(ok) = run_page(state, lang, goal).await {
            return Some(ok);
        }
        if let Some(ok) = run_song(state, my_gen, lang, goal).await {
            return Some(ok);
        }
    }
    if state.lesson_gen.load(Ordering::SeqCst) != my_gen {
        let last = state.last_goal.lock().unwrap().1.clone();
        if let Some((on, how)) = crate::learn::parse_lesson(goal, &last) {
            state.memory.write().await.teach(&on, &how);
            state.push_log("info", format!("🧠 تعلمت: {on} ← {how}")).await;
            let (mut ar, mut en) = (format!("تعلمتها: «{on}» يعني {how}"), format!("Learned: \"{on}\" means {how}"));
            if !state.use_memory.load(Ordering::Relaxed) {
                ar.push_str(". بس الذاكرة موقوفة الحين، شغلها من الإعدادات.");
                en.push_str(". The memory is switched off now; turn it on in the settings.");
            }
            answer(state, lang, ar, en).await;
            return Some(true);
        }
        if let Some(what) = crate::learn::parse_forget(goal) {
            let found = state.memory.write().await.forget(&what);
            let (ar, en) = if found { ("تمام، نسيتها.", "Okay, forgotten.") } else { ("ما عندي شي متعلمه بهذا الاسم.", "I never learned that.") };
            answer(state, lang, ar.into(), en.into()).await;
            return Some(true);
        }
        let lesson = if state.use_memory.load(Ordering::Relaxed) { state.memory.read().await.lesson(goal) } else { None };
        let again = crate::intent::parse_repeat(lesson.as_ref().map_or(goal, |l| &l.1));
        if let Some(times) = again {
            return Some(run_again(state, my_gen, times).await);
        }
        let unknown = crate::intent::unknown_word(goal);
        if !crate::intent::is_question(goal) && (lesson.is_some() || !unknown) {
            // The steps of a longer command do not replace the command itself
            let mut last = state.last_goal.lock().unwrap();
            if last.0 != my_gen {
                *last = (my_gen, goal.to_string());
            }
        }
        if let Some((_, how)) = lesson {
            let steps = plan(&how);
            let known = |s: &Step| {
                s.wait.is_some()
                    || parse_combo(&s.text).is_some()
                    || crate::system::parse(&s.text).is_some()
                    || fast_command(&s.text, "").is_some()
                    || text_to_type(&s.text).is_some()
                    || parse_target(&s.text).is_some()
            };
            let whole = parse_combo(&how).is_some();
            // Hitting something in a 3D game needs aiming first: the model does that, with the lesson
            let uses_mouse = |s: &str| matches!(parse_combo(s), Some(Action::Combo { mouse, .. }) if !mouse.is_empty());
            let aims = crate::input::mouse_is_captured()
                && (uses_mouse(&how) || steps.iter().any(|s| uses_mouse(&s.text)))
                && crate::world::parse_job(goal, Some(&how)).is_some();
            // A word that means nothing by itself stands for its lesson, whatever that says
            if !aims && (whole || (!steps.is_empty() && (unknown || steps.iter().all(known)))) {
                state.push_log("info", format!("🧠 متعلمها من قبل: {how}")).await;
                state.lesson_gen.store(my_gen, Ordering::SeqCst);
                let steps = if whole { vec![Step { text: how, ..Default::default() }] } else { steps };
                let ok = run_plan_boxed(state, my_gen, steps).await;
                state.lesson_gen.store(0, Ordering::SeqCst);
                return Some(ok);
            }
        }
    }
    if complex {
        return None;
    }
    if let Some(mut req) = crate::system::parse(goal) {
        // "Mute it" in front of a video means the video, not the whole computer
        if let crate::system::Request::Mute(on) = req {
            let it = crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "it" | "اكتمه" | "اكتمها"));
            if it && crate::intent::is_youtube_browser_title(&foreground_title()) {
                req = if on { crate::system::Request::VideoVolume(crate::system::Level::To(0)) } else { crate::system::Request::VideoUnmute };
            }
        }
        if let crate::system::Request::Play(on) = req {
            let done = tokio::task::spawn_blocking(move || crate::system::set_playing(on)).await;
            let Ok(Ok(already)) = done else {
                return None; // a player Windows does not know about: the model looks for its button
            };
            state.push_log("step", format!("⚡ تنفيذ مباشر: [{}]", if on { "تشغيل" } else { "إيقاف مؤقت" })).await;
            let (ar, en) = match (on, already) {
                (true, false) => ("كملت التشغيل.", "Playing again."),
                (true, true) => ("هو شغال أصلاً.", "It is already playing."),
                (false, false) => ("وقفته مؤقتاً.", "Paused."),
                (false, true) => ("هو موقف أصلاً.", "It is already paused."),
            };
            answer(state, lang, ar.into(), en.into()).await;
            return Some(true);
        }
        return Some(run_system(state, lang, req).await);
    }
    let Some(Action::Combo { x, y, keys, mouse, mut ms }) = parse_combo(goal) else {
        return None;
    };
    if let Some(d) = total {
        ms = (d.as_millis() as u64).min(60_000);
    }
    let act = Action::Combo { x, y, keys, mouse, ms };
    let label = act.summary();
    let st = state.clone();
    let speed = state.inner.read().await.cursor_speed;
    let done = tokio::task::spawn_blocking(move || {
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
        InputController::new().execute(&act, profile, &st.stop_flag);
    })
    .await;
    state.push_log("step", format!("⚡ تنفيذ مباشر: [{label}]")).await;
    Some(done.is_ok() && !is_cancelled(state, my_gen))
}

pub(super) async fn run_system(state: &Arc<AppState>, lang: Language, req: crate::system::Request) -> bool {
    use crate::system::{self as sys, Request};
    type Said = (bool, (String, String), Option<sys::Program>);
    if matches!(req, Request::Brightness(_) | Request::Bluetooth(_) | Request::Page(_) | Request::Uninstall(_)) && !crate::only::may_leave() {
        say_only(state).await;
        return false;
    }
    state.push_log("step", format!("⚙️ إعدادات الجهاز: {req:?}")).await;
    let speed = state.inner.read().await.cursor_speed;
    let work = tokio::task::spawn_blocking(move || -> Said {
        let say = |ok: bool, ar: String, en: String| (ok, (ar, en), None);
        let failed = |e: anyhow::Error| (false, (format!("ما قدرت أسويها: {e}"), format!("I could not do it: {e}")), None);
        match req {
            Request::Volume(l) => match sys::set_volume(l) {
                Ok((from, to)) => say(true, format!("الصوت صار {to}% (كان {from}%)."), format!("Volume is now {to}% (was {from}%).")),
                Err(e) => failed(e),
            },
            Request::VideoVolume(_) | Request::VideoUnmute => {
                let want = |now: i32| match req {
                    Request::VideoVolume(l) => sys::target(now, l),
                    _ if now == 0 => 50,
                    _ => now,
                };
                let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
                let mut hand = InputController::new();
                let go = AtomicBool::new(false);
                let press = |k: &str| {
                    hand.execute(&Action::KeyPress { key: k.into() }, profile, &go);
                };
                match crate::uia::player_volume(want, press) {
                    Some((from, to)) if from == to && want(from) != from => say(
                        false,
                        format!("ما تغير صوت المشغل، باقي على {to}%."),
                        format!("The player's volume did not change, it is still {to}%."),
                    ),
                    Some((from, to)) => {
                        say(true, format!("صوت المشغل صار {to}% (كان {from}%)."), format!("The player's volume is now {to}% (was {from}%)."))
                    }
                    None => say(
                        false,
                        "ما لقيت مشغل فيديو ظاهر في المتصفح أغير صوته.".into(),
                        "I can't find a video player in the browser to change its volume.".into(),
                    ),
                }
            }
            Request::Play(on) => match sys::set_playing(on) {
                Ok(_) => say(true, "تم.".into(), "Done.".into()),
                Err(e) => failed(e),
            },
            Request::Mute(on) => match sys::set_mute(on) {
                Ok(()) if on => say(true, "كتمت الصوت.".into(), "Muted.".into()),
                Ok(()) => say(true, "رجعت الصوت.".into(), "The sound is back on.".into()),
                Err(e) => failed(e),
            },
            Request::Brightness(l) => match sys::set_brightness(l) {
                Ok((from, to)) => say(true, format!("السطوع صار {to}% (كان {from}%)."), format!("Brightness is now {to}% (was {from}%).")),
                Err(_) => say(
                    false,
                    "شاشتك ما تسمح بتغيير السطوع من الجهاز.".into(),
                    "This monitor does not let the computer change its brightness.".into(),
                ),
            },
            Request::Bluetooth(on) => match sys::set_bluetooth(on) {
                Ok(already) => {
                    let ar = match (on, already) {
                        (true, true) => "البلوتوث شغال من قبل.",
                        (true, false) => "شغلت البلوتوث.",
                        (false, true) => "البلوتوث مقفل من قبل.",
                        (false, false) => "قفلت البلوتوث.",
                    };
                    let en = format!("Bluetooth is {} {}.", if already { "already" } else { "now" }, if on { "on" } else { "off" });
                    say(true, ar.into(), en)
                }
                Err(e) => failed(e),
            },
            Request::WifiOff => say(
                false,
                "ما أقفل الشبكة، لأن الجهاز متصل عليها. تقدر تقفلها بنفسك.".into(),
                "I don't switch the network off, the computer needs it. You can do it yourself.".into(),
            ),
            Request::Page(uri) => say(sys::open_page(uri), "فتحت الإعدادات.".into(), "Opened the settings.".into()),
            Request::Uninstall(name) => match sys::find_programs(&name).into_iter().next() {
                None => {
                    sys::open_page("ms-settings:appsfeatures");
                    say(
                        false,
                        format!("ما لقيت برنامج باسم «{name}»، ففتحت لك قائمة التطبيقات."),
                        format!("I found no program named {name}, so I opened the list of apps."),
                    )
                }
                Some(p) => {
                    let ar = format!("تبغاني أحذف «{}» من الجهاز؟ قل إيه أو لا.", p.name);
                    let en = format!("Remove \"{}\" from this computer? Say yes or no.", p.name);
                    (true, (ar, en), Some(p))
                }
            },
        }
    });
    let Ok((ok, (ar, en), program)) = work.await else { return false };
    if let Some(p) = program {
        *state.pending_uninstall.lock().unwrap() = Some((Instant::now(), p));
    }
    if !ok {
        state.step_failed.store(true, Ordering::Relaxed);
    }
    answer(state, lang, ar, en).await;
    ok
}
