//! Finding things on the screen and acting on them.

use super::*;

/// Which of the things on the screen the user means. Windows gives their names and exact places in any language,
/// so the model neither has to read small Arabic words in a picture nor to guess where to click: it picks a number.
/// `sure`: only a real match counts, because the request may not be about this screen at all.
pub(super) async fn thing_on_screen(state: &Arc<AppState>, my_gen: u64, goal: &str, sure: bool) -> Option<crate::uia::UiItem> {
    thing_among(state, my_gen, goal, sure, false).await
}

/// The things of a window that have a name, each once, and the numbered list of them for the model.
pub(super) fn names_list(window: &crate::uia::UiWindow, sliders: bool) -> (Vec<&crate::uia::UiItem>, String) {
    let all = &window.items;
    let mut items: Vec<&crate::uia::UiItem> = Vec::new();
    let mut list = String::new();
    // Links are only found in the page, so what lies above the first one belongs to the browser itself:
    // asked for the newest posts it once took a button of the window
    let top = all.iter().filter(|i| i.kind == ItemKind::Link).map(|i| i.rect[1]).min().unwrap_or(0);
    let browser = crate::intent::is_browser_title(&window.title);
    let outer = |i: &crate::uia::UiItem| browser && i.rect[3] <= top;
    for item in all.iter().filter(|i| !outer(i)).chain(all.iter().filter(|i| outer(i))).filter(|i| !sliders || i.kind == ItemKind::Slider) {
        let name: String = item.name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(45).collect();
        if name.is_empty() || items.iter().any(|i| i.name == item.name && i.url == item.url) {
            continue;
        }
        if list.len() > 4200 {
            break;
        }
        items.push(item);
        let bar = match item.kind {
            ItemKind::Slider => " (slider: makes that more or less)",
            _ if outer(item) => " (button of the browser, not of the page)",
            _ => "",
        };
        list.push_str(&format!("{}: {name}{bar}\n", items.len()));
    }
    (items, list)
}

/// The question as far as it does not depend on the command.
pub(super) fn names_head(blind: bool, list: &str) -> String {
    let sees = if blind { "The user looks at a screen. " } else { "The picture shows the user's screen. " };
    format!("{sees}These things on it can be clicked:\n{list}\n")
}

pub(super) async fn thing_among(state: &Arc<AppState>, my_gen: u64, goal: &str, sure: bool, only_all: bool) -> Option<crate::uia::UiItem> {
    let eyes = state.eyes.load(Ordering::Relaxed);
    if eyes == EYES_PICTURE {
        return None;
    }
    // Without a picture "what comes closest" is only a guess, and it was clicked
    let sure = sure || eyes == EYES_NAMES;
    let (windows, frame) = tokio::join!(
        read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)),
        tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 80, false, false))
    );
    let frame = frame.ok()?.ok()?;
    let keeps = match names_model(state).await {
        Some(m) if !state.llama_mode_flag.load(Ordering::Relaxed) => crate::fit::names(&m),
        _ => crate::fit::Keeps::No,
    };
    // "Make the brush thicker" once took the pencil: more or less of something is a slider, if there is one for it
    let all = &windows.first()?.items;
    let sliders = !only_all && slide_to(goal, 0.5).is_some() && all.iter().any(|i| i.kind == ItemKind::Slider);
    let (items, list) = names_list(windows.first()?, sliders);
    // Too few names: the program tells Windows nothing about itself, so the picture has to do
    if items.is_empty() || (eyes == EYES_AUTO && items.len() < 5 && !sliders) {
        // Unless the very words that were said stand there once
        if let Some(crate::target::Target::Named { name, file: false }) = parse_target(goal).filter(|_| crate::reader::wanted(all)) {
            let (jpeg, monitor) = (frame.jpeg_bytes.clone(), frame.monitor);
            let read = tokio::task::spawn_blocking(move || crate::reader::things(&jpeg, monitor)).await.unwrap_or_default();
            return crate::reader::exactly(&name.join(" "), &read).cloned();
        }
        return None;
    }
    let ask = format!(
        "{}The user says: \"{goal}\"\n\
         The names can be in another language than the request: go by what they mean. \
         Buttons and menu entries of the page itself come before headlines that only share a word. {}",
        names_head(eyes == EYES_NAMES, &list),
        if sure {
            "Which one does that? Answer with its number, or 0 if none of them does it."
        } else {
            "Which one does that, or comes closest to it? Answer with its number; 0 only if nothing there has to do with the request."
        }
    );
    let form = serde_json::json!({ "type": "object", "properties": { "number": { "type": "integer" } }, "required": ["number"] });
    let messages = if eyes == EYES_NAMES {
        serde_json::json!([{ "role": "user", "content": ask }])
    } else {
        let picture = studied(&frame, true).filter(|_| keeps != crate::fit::Keeps::No).unwrap_or(frame.base64);
        if keeps == crate::fit::Keeps::Apart {
            serde_json::json!([crate::ollama::picture_message(&[picture]), { "role": "user", "content": ask }])
        } else {
            serde_json::json!([{ "role": "user", "content": ask, "images": [picture] }])
        }
    };
    let raw = tokio::select! {
        r = ask_mind(state, messages, Some(&form)) => r.ok()?,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let n = usize::try_from(v["number"].as_i64()?).ok()?;
    if n == 0 && sliders {
        return Box::pin(thing_among(state, my_gen, goal, sure, true)).await;
    }
    let item = items.get(n.checked_sub(1)?).copied().cloned()?;
    state.push_log("info", format!("👁️ شفت {} زر، المقصود رقم {n}: {:.50}", items.len(), item.name)).await;
    Some(item)
}

pub(super) async fn run_act(state: &Arc<AppState>, my_gen: u64, goal: &str, run: crate::brain::Run, done_before: String) -> bool {
    use crate::brain::Run;
    let lang = state.language().await;
    let step = |text: String| Step { text, ..Default::default() };
    let actions = match run {
        Run::Talk => return chat(state, my_gen, goal, "").await,
        Run::Screen => return answer_question(state, my_gen, goal).await,
        Run::LookUp(query) => {
            if can_search(state).await {
                return look_up(state, my_gen, goal, &query, false).await;
            }
            return chat(state, my_gen, goal, "").await;
        }
        Run::System(req) => return run_system(state, lang, req).await,
        Run::Chore(what, chore) => return Box::pin(run_chore(state, my_gen, goal, &what, chore)).await,
        Run::Task(text) => return run_step(state, my_gen, &step(text), done_before).await,
        Run::Words(text) => return run_step(state, my_gen, &step(text), done_before).await,
        Run::Wait(d) => return run_step(state, my_gen, &Step { wait: Some(d), ..Default::default() }, done_before).await,
        Run::Game => return run_step(state, my_gen, &Step { text: goal.to_string(), game: true, ..Default::default() }, done_before).await,
        Run::Tile(Some(order)) => return run_tile(state, my_gen, order).await,
        Run::Tile(None) => {
            state.step_failed.store(true, Ordering::Relaxed);
            answer(state, lang, "أي نافذة، ووين أحطها؟ مثل: حط المتصفح يسار والمفكرة يمين.".into(), "Which window, and where to? For example: put the browser on the left and Notepad on the right.".into()).await;
            return false;
        }
        // After "choose guest" the page belongs in that very window; opened from outside it lands in another profile
        Run::Do(actions) if done_before.contains("click ") && crate::intent::is_browser_title(&foreground_title()) => match actions.as_slice() {
            [Action::OpenUrl { url }] => vec![
                Action::Hotkey { keys: vec!["ctrl".into(), "t".into()] },
                Action::Wait { ms: 300 },
                Action::TypeText { text: url.clone() },
                Action::KeyPress { key: "enter".into() },
            ],
            _ => actions,
        },
        Run::Browser(actions) => {
            let there = tokio::task::spawn_blocking(|| crate::uia::front_browser().map(focus_window)).await.unwrap_or(None);
            if there == Some(false) {
                answer(state, lang, "المتصفح مفتوح، بس ويندوز ما خلاني أقدمه للأمام. اضغط عليه وقلها مرة ثانية.".into(), "The browser is open, but Windows did not let me bring it to the front. Click on it and say it again.".into()).await;
                return false;
            }
            if there.is_none() {
                answer(state, lang, "ما فيه متصفح مفتوح.".into(), "No browser is open.".into()).await;
                return false;
            }
            actions
        }
        Run::Do(actions) => actions,
        Run::Seek(secs) => return run_seek(state, my_gen, secs).await,
        Run::Point(what) if what.trim().is_empty() || crate::page::asks_which(goal) => return run_which(state, my_gen, goal, looked_lately(state)).await,
        Run::Point(what) => return Box::pin(run_where(state, my_gen, &what, None)).await,
        Run::Desk(Some(order)) if !matches!(order, crate::desk::Order::Put { .. } | crate::desk::Order::Near { .. }) || crate::desk::says_where(goal) => return run_desk(state, my_gen, order).await,
        Run::Desk(_) => {
            state.step_failed.store(true, Ordering::Relaxed);
            answer(state, lang, "أي أيقونة، ووين أحطها؟ مثل: انقل أيقونة الرسام فوق يمين.".into(), "Which icon, and where to? For example: move the Paint icon to the top right.".into()).await;
            return false;
        }
        Run::Find(name) => return run_find(state, my_gen, crate::locate::Wanted { name, kind: crate::locate::Kind::Any }).await,
        Run::App(name) => {
            let text = format!("open {name}");
            if fast_command(&text, "").is_some() {
                return run_step(state, my_gen, &step(text), done_before).await;
            }
            // "Painter" is Paint, whatever it was called
            if let Some(known) = crate::input::resolve_app_target(&name).filter(|k| ["mspaint", "msedge"].contains(&k.as_str()) || !k.eq_ignore_ascii_case(&name)) {
                let (ids, front) = (crate::uia::window_ids(), front_window());
                return run_act_boxed(state, my_gen, Run::Do(vec![Action::OpenApp { app: known }])).await && app_showed(state, my_gen, &name, &ids, &front).await;
            }
            // An icon of that name on the screen, else the programs of this PC
            if let Some(target) = parse_target(&text) {
                let windows = read_windows_within(4, Duration::from_millis(600), Duration::from_millis(2000)).await;
                if matches!(find_target(&target, &windows), Some(Found::Click { .. } | Found::Covered { .. })) {
                    return run_step(state, my_gen, &step(text), done_before).await;
                }
            }
            // Never the first thing the Start menu happens to offer: that opened Photoshop for a drawing program
            let wanted = name.clone();
            let found = tokio::task::spawn_blocking(move || crate::apps::find(&wanted)).await.unwrap_or_default();
            if found.is_empty() {
                // Where the user said it is; it may lie elsewhere by now
                let kept = if state.use_memory.load(Ordering::Relaxed) { state.memory.read().await.place_of(&name) } else { None };
                if let Some((_, path)) = kept.as_ref().filter(|k| k.1.exists()) {
                    return open_program(state, my_gen, &name, path).await;
                }
                // A shortcut that Windows does not list as a program, by its full name
                let wanted = kept.as_ref().and_then(|k| Some(k.1.file_stem()?.to_string_lossy().to_string())).unwrap_or_else(|| name.clone());
                let links = tokio::task::spawn_blocking(move || crate::files::fitting(&crate::files::starters(), &wanted)).await.unwrap_or_default();
                if let Some(link) = links.first().filter(|l| links.iter().all(|o| o.name == l.name)) {
                    if let Some((known, old)) = &kept {
                        state.push_log("info", format!("📍 «{known}» ما عاد في {}، لقيته في {}", old.display(), link.path.display())).await;
                        state.memory.write().await.teach_place(known, &link.path);
                    }
                    return open_program(state, my_gen, &link.name, &link.path).await;
                }
                *WHERE_IS.lock().unwrap() = Some((Instant::now(), name.clone()));
                if let Some((known, old)) = kept {
                    state.step_failed.store(true, Ordering::Relaxed);
                    let was = old.parent().and_then(|p| p.file_name()).map_or_else(|| old.display().to_string(), |n| n.to_string_lossy().to_string());
                    answer(state, lang, format!("«{known}» كان في مجلد {was} وما عاد موجود هناك. وين صار؟"), format!("{known} was in the folder {was}, but it is not there any more. Where is it now?")).await;
                    return false;
                }
                // By sound alone it asked for "Antigravity" when Minecraft was said
                let heard = match heard_name(&name).await {
                    Some((true, known)) => Some((true, known)),
                    unsure => {
                        let close = unsure.map(|u| u.1).filter(|k| crate::sound::score(&name, k) >= 0.7);
                        likely_program(state, my_gen, &name).await.or(close).map(|k| (false, k))
                    }
                };
                if is_cancelled(state, my_gen) {
                    return false;
                }
                match heard {
                    Some((true, known)) => {
                        state.push_log("info", format!("👂 «{name}» قريبة من «{known}»، أفتحه.")).await;
                        return run_act_boxed(state, my_gen, Run::App(known)).await;
                    }
                    Some((false, known)) => {
                        ask_meant(state, &known, format!("open {known}")).await;
                        return true;
                    }
                    None => {
                        if let Some(host) = site_called(state, my_gen, &name).await {
                            WHERE_IS.lock().unwrap().take();
                            ask_site(state, &name, &host).await;
                            return true;
                        }
                        let l = launchers_for(state, my_gen, &name).await;
                        if is_cancelled(state, my_gen) {
                            return false;
                        }
                        if !l.is_empty() {
                            state.step_failed.store(true, Ordering::Relaxed);
                            let ar = format!("ما لقيت «{name}» بهالاسم. هذي مشغلات الألعاب على جهازك: {}. أي واحد يشغلها؟ قل افتح واسمه.", l.join("، "));
                            let en = format!("I found nothing called \"{name}\". These game launchers are on this PC: {}. Which one starts it? Say open and its name.", l.join(", "));
                            answer(state, lang, ar, en).await;
                            return false;
                        }
                    }
                }
            }
            let names: Vec<&str> = found.iter().take(4).map(|a| a.name.as_str()).collect();
            let (ok, ar, en) = match found.as_slice() {
                [] => (false, format!("ما لقيت برنامج اسمه «{name}». في أي مجلد هو؟"), format!("I found no program called \"{name}\". Which folder is it in?")),
                [one] => {
                    let (ids, front) = (crate::uia::window_ids(), front_window());
                    let ok = !is_cancelled(state, my_gen) && crate::apps::open(one);
                    crate::sound::used(&one.name);
                    if ok && !app_showed(state, my_gen, &one.name, &ids, &front).await {
                        return false;
                    }
                    (ok, format!("أفتح {}.", one.name), format!("Opening {}.", one.name))
                }
                _ => (
                    true,
                    format!("لقيت أكثر من برنامج: {}. أي واحد؟ قل افتح واسمه كامل.", names.join("، ")),
                    format!("I found several programs: {}. Which one? Say open and its full name.", names.join(", ")),
                ),
            };
            answer(state, lang, ar, en).await;
            return ok;
        }
    };
    let speed = state.inner.read().await.cursor_speed;
    let label: Vec<String> = actions.iter().map(|a| a.summary()).collect();
    let st = state.clone();
    let wheel = only_scrolls(&actions);
    let done = tokio::task::spawn_blocking(move || {
        let page = wheel.and_then(|_| page_now(LOOK));
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
        let mut hand = st.hand();
        for a in &actions {
            if is_cancelled(&st, my_gen) {
                break;
            }
            hand.execute(a, profile, &st.stop_flag);
        }
        page
    })
    .await;
    // The user said no, or is asked later: nothing was pressed
    if is_cancelled(state, my_gen) || crate::danger::is_held() {
        return false;
    }
    state.push_log("step", format!("⚡ تنفيذ مباشر: [{}]", label.join(", "))).await;
    let ok = done.is_ok();
    if let (Some(up), Ok(Some(page))) = (wheel, done) {
        if page_moved(state, my_gen, page, LOOK, up).await == Some(false) {
            let (ar, en) = did_not_move(up);
            answer(state, lang, ar, en).await;
        }
    }
    ok && !crate::danger::is_held() && !is_cancelled(state, my_gen)
}

/// A game that holds the pointer. YouTube hides it too while a video plays, and that is no game.
pub(super) fn in_a_world() -> bool {
    crate::input::mouse_is_captured() && !crate::uia::front_is_browser()
}

/// Moves the video by exactly so many seconds, all presses in one go. It pressed the 10 second key once, whatever
/// number was said.
pub(super) async fn run_seek(state: &Arc<AppState>, my_gen: u64, secs: i32) -> bool {
    let lang = state.language().await;
    let speed = state.inner.read().await.cursor_speed;
    let st = state.clone();
    let done = tokio::task::spawn_blocking(move || {
        if is_cancelled(&st, my_gen) {
            return None;
        }
        // Near the end it goes less far, and that is right
        if let Some(went) = crate::system::seek(secs) {
            return Some((secs.abs() - went.abs(), true));
        }
        let tube = crate::uia::front_youtube();
        if !tube.or_else(crate::uia::front_browser).is_some_and(focus_window) {
            return None;
        }
        let bar = crate::uia::video_bar(true);
        // Without a video on the page the keys would write or turn over something else
        if tube.is_none() && bar.is_none() {
            return None;
        }
        let (mut tens, mut fives, left) = crate::seek::presses(secs);
        if tube.is_none() {
            // Only YouTube knows the keys for ten
            (tens, fives) = (0, fives + 2 * tens);
        }
        let (ten, five) = if secs > 0 { ("l", "right") } else { ("j", "left") };
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
        let mut hand = st.hand();
        for (key, n) in [(ten, tens), (five, fives)] {
            for _ in 0..n {
                if is_cancelled(&st, my_gen) {
                    return Some((0, false));
                }
                hand.execute(&Action::KeyPress { key: key.into() }, profile, &st.stop_flag);
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        let mut off = left;
        // One or two seconds more or less: no key does that, the bar does when it is long enough
        if let Some((_, _, all)) = bar.filter(|_| left != 0) {
            std::thread::sleep(Duration::from_millis(250));
            if let Some((r, now, _)) = crate::uia::video_bar(false).filter(|b| b.2 == all && all / f64::from(b.0[2] - b.0[0]) <= 1.0) {
                let to = (now + f64::from(left * secs.signum())).clamp(0.0, all);
                let x = r[0] + (f64::from(r[2] - r[0]) * to / all).round() as i32;
                let (x, y) = crate::screen::px_to_norm(x, (r[1] + r[3]) / 2);
                if !is_cancelled(&st, my_gen) {
                    hand.execute(&Action::Click { x, y }, profile, &st.stop_flag);
                    off = 0;
                }
            }
        }
        Some((off, true))
    })
    .await;
    let Ok(Some((off, ok))) = done else {
        answer(state, lang, "ما لقيت فيديو أقدر أحركه.".into(), "I found no video that I can move.".into()).await;
        return false;
    };
    if !ok || is_cancelled(state, my_gen) {
        return false;
    }
    let went = secs - off * secs.signum();
    state.push_log("step", format!("⏩ حركت الفيديو {went:+} ثانية (المطلوب {secs:+}).")).await;
    if off != 0 {
        answer(state, lang, format!("أقرب شي قدرت عليه {} ثانية.", went.abs()), format!("The closest I could do was {} seconds.", went.abs())).await;
    }
    true
}

/// What is to be done with the open windows, if the words are about them.
pub(super) async fn windows_meant(goal: &str) -> Option<crate::tile::Order> {
    let (order, sure) = crate::tile::parse(goal)?;
    if sure || crate::tile::lately(&order) {
        return Some(order);
    }
    // "Put Chrome on the left": only a window if Chrome is open
    let o = order.clone();
    tokio::task::spawn_blocking(move || crate::tile::all_open(&o)).await.unwrap_or(false).then_some(order)
}

/// Arranges the open windows and says what became of it.
pub(super) async fn run_tile(state: &Arc<AppState>, my_gen: u64, order: crate::tile::Order) -> bool {
    use crate::tile::{Order, Outcome};
    let lang = state.language().await;
    if crate::appwin::step_aside() {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let at = Instant::now();
    let o = order.clone();
    let out = tokio::task::spawn_blocking(move || crate::tile::run(&o, my_gen)).await.unwrap_or(Outcome::Refused(Vec::new()));
    state.push_log("step", format!("🪟 النوافذ: {order:?} ← {out:?} ({}ms)", at.elapsed().as_millis())).await;
    if is_cancelled(state, my_gen) {
        return false;
    }
    let list = |l: &[String]| l.join(", ");
    let (ok, ar, en) = match out {
        Outcome::Done { names, missing, overlap } => {
            let (mut ar, mut en) = match &order {
                Order::Undo => ("رجعت النوافذ مثل ما كانت.".to_string(), "The windows are back as they were.".to_string()),
                Order::Tile => (format!("رتبت {} نوافذ على الشاشة.", names.len()), format!("I arranged {} windows on the screen.", names.len())),
                Order::Share { .. } => (format!("قسمت الشاشة بين {}.", names.join(" و ")), format!("The screen is split between {}.", names.join(" and "))),
                Order::Big(_) => (format!("كبرت {}.", list(&names)), format!("Maximized {}.", list(&names))),
                Order::Small(_) => (format!("نزلت {}.", list(&names)), format!("Minimized {}.", list(&names))),
                Order::Front(_) => (format!("جبت {} قدام.", list(&names)), format!("{} is in front.", list(&names))),
                Order::Only(_) => (format!("خليت {} بس.", list(&names)), format!("Only {} is left.", list(&names))),
                Order::Put(_) => (format!("حطيت {} مكانها.", list(&names)), format!("Placed {}.", list(&names))),
                _ => (format!("غيرت حجم {}.", list(&names)), format!("Resized {}.", list(&names))),
            };
            if !overlap.is_empty() {
                ar.push_str(&format!(" بس {} ما تصغر أكثر، فبعضها فوق بعض.", list(&overlap)));
                en.push_str(&format!(" But {} would not get smaller, so they overlap.", list(&overlap)));
            }
            if !missing.is_empty() {
                ar.push_str(&format!(" {} مو مفتوح.", list(&missing)));
                en.push_str(&format!(" {} is not open.", list(&missing)));
            }
            (missing.is_empty(), ar, en)
        }
        Outcome::Maybe { said, name } => {
            ask_meant(state, &name, order.ask(&said, &name)).await;
            return true;
        }
        Outcome::Missing { said, there } => {
            let all: Vec<_> = there.into_iter().map(|name| crate::files::Found { name, path: Default::default() }).collect();
            if let Some(name) = likely_file(state, my_gen, &said, &all).await {
                ask_meant(state, &name, order.ask(&said, &name)).await;
                return true;
            }
            (false, format!("«{said}» مو مفتوح. افتحه أول وبعدها أرتبه لك."), format!("\"{said}\" is not open. Open it first, then I can arrange it."))
        }
        Outcome::Same(name) => (true, format!("{name} على هالحجم أصلاً، وما فيه مساحة أكثر."), format!("{name} is that size already, there is no more room.")),
        Outcome::TooFew => (false, "ما فيه نوافذ كافية مفتوحة.".into(), "There are not enough open windows.".into()),
        Outcome::NothingToUndo => (false, "ما غيرت مكان أي نافذة، فما عندي شي أرجعه.".into(), "I have not moved any window, so there is nothing to put back.".into()),
        Outcome::Refused(l) => (false, format!("ما قدرت أغير {}. يمكن يشتغل كمسؤول أو معلق.", list(&l)), format!("I could not change {}. It may run as administrator, or hang.", list(&l))),
    };
    if !ok {
        state.step_failed.store(true, Ordering::Relaxed);
    }
    answer(state, lang, ar, en).await;
    ok
}

/// Moves icons on the desktop and says what really changed.
pub(super) async fn run_desk(state: &Arc<AppState>, my_gen: u64, order: crate::desk::Order) -> bool {
    use crate::desk::{Order, Outcome};
    let lang = state.language().await;
    if !crate::only::may_leave() {
        say_only(state).await;
        return false;
    }
    state.push_log("step", format!("🗂️ أيقونات سطح المكتب: {}", order.say())).await;
    let o = order.clone();
    let out = tokio::task::spawn_blocking(move || crate::desk::run(&o)).await.unwrap_or(Outcome::Refused);
    if is_cancelled(state, my_gen) {
        return false;
    }
    let (ok, ar, en) = match out {
        Outcome::Moved { moved, auto_off, names, .. } => {
            let (mut ar, mut en) = match &order {
                Order::Undo => ("رجعت الأيقونات مثل ما كانت.".to_string(), "The icons are back where they were.".to_string()),
                Order::Arrange { .. } => (format!("رتبت سطح المكتب، نقلت {moved} أيقونة. إذا ما عجبك قل: رجع الأيقونات."), format!("Your desktop is arranged, I moved {moved} icons. If you don\u{2019}t like it, say: put the icons back.")),
                _ if names.len() <= 3 => (format!("نقلت {}.", names.join("، ")), format!("Moved {}.", names.join(", "))),
                _ => (format!("نقلت {moved} أيقونة."), format!("Moved {moved} icons.")),
            };
            if auto_off {
                ar.push_str(" وقفت الترتيب التلقائي حق ويندوز، لأنه يرجعها مكانها.");
                en.push_str(" I switched off the auto arrange of Windows, because it pulls them back.");
            }
            (true, ar, en)
        }
        Outcome::Same => (true, "هي أصلاً كذا.".into(), "They are that way already.".into()),
        Outcome::Maybe { said, name } => {
            ask_meant(state, &name, order.with(&said, &name).say()).await;
            return true;
        }
        Outcome::Several(l) => {
            let l = l.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
            (false, format!("لقيت أكثر من وحدة: {l}. قل لي الاسم كامل."), format!("I found several: {l}. Tell me the full name."))
        }
        Outcome::Missing { said, there } => {
            // The name can be written in another language there
            let all: Vec<_> = there.into_iter().map(|name| crate::files::Found { name, path: Default::default() }).collect();
            if let Some(name) = likely_file(state, my_gen, &said, &all).await {
                ask_meant(state, &name, order.with(&said, &name).say()).await;
                return true;
            }
            (false, format!("ما فيه أيقونة باسم «{said}» على سطح المكتب."), format!("There is no icon called \"{said}\" on the desktop."))
        }
        Outcome::Full => (false, "ما تكفي مساحة سطح المكتب لها كلها، فما حركت شي.".into(), "They do not all fit on the desktop, so I moved nothing.".into()),
        Outcome::NothingToUndo => (false, "ما حركت أيقونات من يوم اشتغلت، فما عندي شي أرجعه.".into(), "I have not moved any icons since I was started, so there is nothing to put back.".into()),
        Outcome::Refused => (false, "ويندوز ما خلاني أحركها.".into(), "Windows did not let me move them.".into()),
        Outcome::NoDesktop => (false, "ما قدرت أوصل لسطح المكتب.".into(), "I could not reach the desktop.".into()),
    };
    if !ok {
        state.step_failed.store(true, Ordering::Relaxed);
    }
    answer(state, lang, ar, en).await;
    ok
}

/// The last question about the screen and what was answered: "which one?" is about that.
pub(super) static LOOKED: std::sync::Mutex<Option<(Instant, String, String)>> = std::sync::Mutex::new(None);

pub(super) async fn note_looked(state: &AppState, question: &str) {
    let reply = state.inner.read().await.last_reply.clone();
    if !reply.trim().is_empty() {
        *LOOKED.lock().unwrap() = Some((Instant::now(), question.to_string(), reply));
    }
}

/// The answer about the screen that "which one?" means, unless something else was named since.
pub(super) fn looked_lately(state: &AppState) -> Option<(String, String)> {
    let l = LOOKED.lock().unwrap().clone().filter(|l| l.0.elapsed() < Duration::from_secs(300))?;
    let newer = state.focus.lock().unwrap().as_ref().is_some_and(|f| f.0 > l.0);
    (!newer).then_some((l.1, l.2))
}

/// How sure the model is that this part of the screen shows it.
pub(super) async fn shows(state: &Arc<AppState>, rects: &[[i32; 4]], names: &[String]) -> Vec<f64> {
    let r = rects.to_vec();
    let Ok(Ok(parts)) = tokio::task::spawn_blocking(move || crate::screen::capture_parts(&r, 448)).await else { return vec![0.0; rects.len()] };
    let (model, kv) = {
        let g = state.inner.read().await;
        (g.model.clone(), state.ctx_beside_live(g.kv_cache_tokens))
    };
    let eyes = live_eyes(state).await;
    let live = state.live_acts() && eyes.is_none();
    let (model, kv) = eyes.map_or((model, kv), |e| (e, EYES_CTX));
    let mut out = Vec::new();
    for (p, name) in parts.iter().zip(names) {
        let check = format!("Does this picture show: {name}? Answer with one word, yes or no.");
        out.push(if live { state.llama_omni.yes_chance(&check, p).await } else { state.ollama.yes_chance(&model, &check, p, crate::llama_rt::size(kv)).await }.unwrap_or(0.0));
    }
    out
}

/// Finds things in the picture of the screen, with a frame around each. `about` says which ones.
pub(super) async fn frames_of(state: &Arc<AppState>, my_gen: u64, about: &str) -> Vec<(String, [i32; 4], f64)> {
    let Ok(Ok(f)) = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 85, false, false)).await else { return Vec::new() };
    let mon = f.monitor;
    let form = serde_json::json!({ "type": "object", "properties": { "things": { "type": "array", "maxItems": 6, "items": {
        "type": "object",
        "properties": { "label": { "type": "string" }, "bbox_2d": { "type": "array", "items": { "type": "integer" }, "minItems": 4, "maxItems": 4 } },
        "required": ["label", "bbox_2d"]
    } } }, "required": ["things"] });
    let ask = format!(
        "This picture is the user\u{2019}s screen now. {about}\nGive every such thing that you can really see in the picture its label (a few plain words that tell it from the others) and bbox_2d [x1, y1, x2, y2], \
         tight around it, each number from 0 to 1000. Only the things themselves, not the text that talks about them. An empty list if none is there."
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask, "images": [f.base64] }]), Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return Vec::new(),
    };
    let found = match raw.and_then(|r| Ok(serde_json::from_str::<serde_json::Value>(&r)?)) {
        Ok(v) => boxes_in(&v, mon),
        Err(e) => {
            state.push_log("warn", format!("ما قدرت أقرأ أماكن الأشياء: {e}")).await;
            Vec::new()
        }
    };
    if found.is_empty() {
        return Vec::new();
    }
    // What Windows knows by place it knows exactly
    let windows = read_windows_within(2, Duration::from_millis(1000), Duration::from_millis(2000)).await;
    let known: Vec<[i32; 4]> = windows.iter().flat_map(|w| w.items.iter().map(|i| i.rect)).collect();
    let (names, rects): (Vec<String>, Vec<[i32; 4]>) = found
        .into_iter()
        .map(|(n, r)| (n, known.iter().copied().filter(|k| overlap(*k, r) > 0.6).max_by(|a, b| overlap(*a, r).total_cmp(&overlap(*b, r))).unwrap_or(r)))
        .unzip();
    let sure = shows(state, &rects, &names).await;
    let all: Vec<_> = names.into_iter().zip(rects).zip(sure).map(|((n, r), s)| (n, r, s)).collect();
    state.push_log("info", format!("👁️ {}", all.iter().map(|a| format!("«{:.40}» {:?} {:.0}%", a.0, a.1, a.2 * 100.0)).collect::<Vec<_>>().join(" | "))).await;
    all.into_iter().filter(|a| a.2 >= 0.3).collect()
}

/// The frames that the model gave, in pixels. The same thing twice counts once, and the whole screen is no answer.
pub(super) fn boxes_in(v: &serde_json::Value, mon: [i32; 4]) -> Vec<(String, [i32; 4])> {
    let mut out: Vec<(String, [i32; 4])> = Vec::new();
    for t in v["things"].as_array().into_iter().flatten() {
        let b: Vec<i32> = t["bbox_2d"].as_array().into_iter().flatten().filter_map(|n| n.as_i64()).map(|n| n.clamp(0, 1000) as i32).collect();
        let (Some(name), &[x0, y0, x1, y1]) = (t["label"].as_str().map(str::trim).filter(|n| !n.is_empty()), b.as_slice()) else { continue };
        if x1 - x0 < 4 || y1 - y0 < 4 || (x1 - x0) * (y1 - y0) > 900_000 {
            continue;
        }
        let (a, b) = (crate::screen::norm_to_px_in(x0, y0, mon), crate::screen::norm_to_px_in(x1, y1, mon));
        let r = [a.0, a.1, b.0, b.1];
        if !out.iter().any(|o| overlap(o.1, r) > 0.6) {
            out.push((name.to_string(), r));
        }
    }
    out
}

/// The part that two rectangles share, of what they cover together: 0 to 1.
pub(super) fn overlap(a: [i32; 4], b: [i32; 4]) -> f64 {
    let area = |r: [i32; 4]| f64::from((r[2] - r[0]).max(0)) * f64::from((r[3] - r[1]).max(0));
    let both = area([a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]);
    both / (area(a) + area(b) - both).max(1.0)
}

/// "Which one do you mean?", "mark it for me": a frame around what the last answer was about, numbers when it is several.
pub(super) async fn run_which(state: &Arc<AppState>, my_gen: u64, said: &str, looked: Option<(String, String)>) -> bool {
    let lang = state.language().await;
    if crate::appwin::step_aside() {
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
    let talked = looked.or_else(|| state.talk.lock().unwrap().back().filter(|t| t.0.elapsed() < Duration::from_secs(300)).map(|t| (t.1.clone(), t.2.clone())));
    let Some((asked, reply)) = talked else {
        answer(state, lang, "وش تقصد بالضبط؟ قل لي اسمه.".into(), "Which one do you mean? Tell me its name.".into()).await;
        return true;
    };
    let tongue = if lang == Language::Ar { " Write the labels in Arabic." } else { "" };
    let about = format!("Before, the user asked you about the screen: \"{asked:.300}\" You answered: \"{reply:.500}\" Now the user says: \"{said:.150}\", and wants to see on the screen what your answer is about: only what your answer names, nothing else. If your answer says that it is not there or that you do not see it, the list is empty.{tongue}");
    let found = frames_of(state, my_gen, &about).await;
    if is_cancelled(state, my_gen) {
        return false;
    }
    show_found(state, lang, found).await
}

pub(super) async fn show_found(state: &Arc<AppState>, lang: Language, found: Vec<(String, [i32; 4], f64)>) -> bool {
    const STAY_MS: u64 = 12_000;
    let short = |n: &str| n.chars().take(60).collect::<String>();
    match found.as_slice() {
        [] => {
            let ar = "ما عاد أشوفه على الشاشة الحين. إذا كان في فيديو، رجعه شوي واسألني مرة ثانية.";
            answer(state, lang, ar.into(), "I can\u{2019}t see it on the screen any more. If it was in a video, go back a little and ask me again.".into()).await;
        }
        [(name, rect, sure)] => {
            crate::mark::show(crate::mark::Shape::Square, *rect, STAY_MS);
            let name = short(name);
            let (ar, en) = if *sure >= 0.7 { (format!("هذا: {name}."), format!("This one: {name}.")) } else { (format!("مو متأكد، بس أتوقع هذا: {name}."), format!("I\u{2019}m not sure, but I think it is this one: {name}.")) };
            answer(state, lang, ar, en).await;
        }
        many => {
            crate::mark::show_numbers(&many.iter().map(|m| m.1).collect::<Vec<_>>(), STAY_MS);
            // Six times "menu item" helps nobody
            if many.iter().all(|m| m.0 == many[0].0) {
                let (n, name) = (many.len(), short(&many[0].0));
                answer(state, lang, format!("لقيت {n}، كلها {name}. حددتها لك بالأرقام."), format!("I found {n}, all of them {name}. They are marked with numbers.")).await;
                return true;
            }
            let list = many.iter().enumerate().map(|(i, m)| format!("{}: {}", i + 1, short(&m.0))).collect::<Vec<_>>().join(", ");
            answer(state, lang, format!("حددتها لك بالأرقام. {list}."), format!("I marked them with numbers. {list}.")).await;
        }
    }
    true
}

/// Looks for a file, folder or program among the files of this PC and shows it.
pub(super) async fn run_find(state: &Arc<AppState>, my_gen: u64, wanted: crate::locate::Wanted) -> bool {
    use crate::locate::{self, Kind};
    let lang = state.language().await;
    if wanted.name.trim().is_empty() {
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, "وش اسمه؟ قل لي: دور لي مجلد، واسمه.".into(), "What is it called? Say: find the folder, and its name.".into()).await;
        return false;
    }
    if !crate::only::may_leave() {
        say_only(state).await;
        return false;
    }
    let name = wanted.name.clone();
    state.push_log("info", format!("🔎 أدور في الجهاز عن «{name}»...")).await;
    let ask = wanted.clone();
    let found = tokio::task::spawn_blocking(move || locate::find(&ask));
    let found = tokio::select! {
        f = found => f.unwrap_or_default(),
        _ = wait_cancelled(state, my_gen) => return false,
    };
    let Some(first) = found.first().cloned() else {
        // "Any disk" is AnyDesk
        if matches!(wanted.kind, Kind::Any | Kind::App) {
            if let Some((_, known)) = heard_name(&name).await {
                ask_meant(state, &known, format!("open {known}")).await;
                return true;
            }
        }
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, format!("دورت في جهازك وما لقيت «{name}»."), format!("I looked on this PC and found nothing called \"{name}\".")).await;
        return false;
    };
    let path = first.path.clone();
    let ok = tokio::task::spawn_blocking(move || locate::show(&path)).await.unwrap_or(false);
    state.push_log("step", format!("📂 لقيت {}: {}", found.len(), found.iter().take(5).map(|f| f.path.display().to_string()).collect::<Vec<_>>().join(" | "))).await;
    let place = |f: &crate::files::Found| f.path.parent().and_then(|p| p.file_name()).map_or_else(|| f.path.display().to_string(), |p| p.to_string_lossy().to_string());
    let (ar, en) = if let [one] = found.as_slice() {
        (format!("لقيته في {}.", place(one)), format!("Found it in {}.", place(one)))
    } else {
        let more = found.iter().skip(1).take(3).map(place).collect::<Vec<_>>().join(", ");
        (
            format!("لقيت {} بهالاسم. عرضت لك اللي في {}، والباقي في: {more}.", found.len(), place(&first)),
            format!("I found {} with that name. This one is in {}, others are in: {more}.", found.len(), place(&first)),
        )
    };
    answer(state, lang, ar, en).await;
    ok
}

/// A step made only of keys or the wheel, done `n` times in one go. Each round waited more than a second before.
pub(super) async fn run_quick(state: &Arc<AppState>, my_gen: u64, text: &str, n: u32) -> Option<bool> {
    if let Some(secs) = crate::seek::parse(text) {
        return Some(run_seek(state, my_gen, secs.saturating_mul(n as i32).clamp(-21_600, 21_600)).await);
    }
    let fast = fast_command(text, &foreground_title()).filter(|f| f.verify_title.is_none())?;
    let actions = repeated(&fast.actions, n.min(100))?;
    let ok = run_act_boxed(state, my_gen, crate::brain::Run::Do(actions)).await;
    if ok {
        state.push_log("info", format!("🔂 تكرر الأمر {n} مرة.")).await;
    }
    Some(ok)
}
