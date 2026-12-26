//! Closing pages and programs, and copying.

use super::*;

/// The thing on the taskbar a click is meant for.
pub(super) async fn on_the_taskbar(goal: &str) -> Option<crate::uia::UiItem> {
    // Cheap to rule out without looking
    if !is_single_click(&goal.replace(" and ", " ")) && !goal.to_lowercase().contains("task") && !goal.contains("شريط") {
        return None;
    }
    let front = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    let bar = tokio::task::spawn_blocking(crate::uia::taskbar).await.unwrap_or_default();
    crate::target::on_taskbar(goal, front.first().map_or(&[][..], |w| &w.items), &bar)
}

/// Windows that appeared because the user asked for something to be opened: "close them" means these.
pub(super) static OPENED: std::sync::Mutex<Vec<(Instant, isize)>> = std::sync::Mutex::new(Vec::new());

pub(super) fn opens_something(goal: &str) -> bool {
    crate::intent::words(goal).iter().any(|w| {
        matches!(w.norm.as_str(), "open" | "run" | "start" | "launch" | "show" | "افتح" | "شغل" | "يفتح" | "تفتح" | "وريني" | "افتحي" | "شغلي" | "افتحها" | "افتحهم")
    })
}

/// Closes a window with its own pointer going to the X, so that the user sees who does it. Blocking.
pub(super) fn close_visibly(state: &AppState, handle: isize, speed: CursorSpeed) -> bool {
    let at = crate::uia::close_button(handle).filter(|_| state.ai_cursor.is_enabled() && focus_window(handle));
    let mon = crate::screen::monitor_of_window(windows::Win32::Foundation::HWND(handle as *mut _))
        .unwrap_or_else(crate::screen::active_monitor_rect);
    if let Some((x, y)) = at.filter(|p| p.0 >= mon[0] && p.1 >= mon[1] && p.0 < mon[2] && p.1 < mon[3]) {
        let (nx, ny) = crate::screen::px_to_norm_in(x, y, mon);
        let to = Action::Move { x: nx, y: ny };
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
        state.hand().execute(&to, profile, &state.stop_flag);
        if state.stop_flag.load(Ordering::Relaxed) {
            return false;
        }
        state.ai_cursor.flash_click();
    }
    close_window(handle)
}

/// Whether a page in the browser is meant and not the browser itself, whose name ends the title.
pub(super) fn names_page(names: &[String], title: &str, exe: &str) -> bool {
    let browser = title.rsplit(['-', '—']).next().unwrap_or("");
    !crate::intent::names_window(names, browser, exe) && !names.iter().any(|n| matches!(n.as_str(), "browser" | "المتصفح" | "متصفح"))
}

/// "Close X", "close it", "close them". It only says closed when the window is really gone.
pub(super) async fn close_asked(state: &Arc<AppState>, my_gen: u64, lang: Language, req: crate::intent::CloseRequest) -> bool {
    let opened = state.opened_window.load(Ordering::Relaxed);
    let speed = state.inner.read().await.cursor_speed;
    let mut list: Vec<(isize, String)> = if req.all || req.many && req.names.is_empty() {
        let ours: Vec<isize> = OPENED.lock().unwrap().iter().filter(|o| o.0.elapsed() < Duration::from_secs(900)).map(|o| o.1).collect();
        crate::uia::windows_to_close(&req, &ours)
    } else {
        window_to_close(&req, opened).into_iter().collect()
    };
    if list.is_empty() && !req.names.is_empty() {
        let said = req.names.join(" ");
        // It may be the name of a tab and not of a window
        let names = req.names.clone();
        let tabs = tokio::task::spawn_blocking(move || {
            let Some(browser) = crate::uia::front_browser() else { return 0 };
            if !crate::tabs::list(browser).iter().any(|t| crate::tabs::fits(&t.item.name, &names)) {
                return 0;
            }
            crate::tabs::close(browser, |t| crate::tabs::fits(&t.item.name, &names), press_ctrl_w)
        });
        let n = tabs.await.unwrap_or(0);
        if n > 0 {
            answer(state, lang, format!("قفلت تبويب «{said}»."), format!("Closed the {said} tab.")).await;
            return true;
        }
        if let Some((sure, known)) = crate::sound::best(&said, &crate::uia::open_names()) {
            if !sure {
                ask_meant(state, &known, format!("close {known}")).await;
                return true;
            }
            state.push_log("info", format!("👂 «{said}» قريبة من «{known}».")).await;
            list = close_request(&format!("close {known}")).and_then(|r| window_to_close(&r, opened)).into_iter().collect();
        }
    }
    if list.is_empty() {
        // Never let the model hunt for a window that is not there
        let what = req.names.join(" ");
        let (ar, en) = if !what.is_empty() {
            (format!("ما لقيت نافذة مفتوحة باسم «{what}»."), format!("I can't find an open window named \"{what}\"."))
        } else if req.many {
            ("ما فيه ملفات أو نوافذ فتحتها لك وباقية مفتوحة. وش اسم اللي تبيني أقفله؟".to_string(), "Nothing I opened for you is still open. What is the name of the one to close?".to_string())
        } else {
            ("ما فيه نافذة مفتوحة أقفلها.".to_string(), "There is no open window to close.".to_string())
        };
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, ar, en).await;
        return false;
    }
    let (mut closed, mut left): (Vec<String>, Vec<(isize, String)>) = (Vec::new(), Vec::new());
    for (handle, title) in list {
        if is_cancelled(state, my_gen) {
            return false;
        }
        let name: String = title.chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}')).take(50).collect();
        // "Close YouTube" is the page and not the browser it is open in, with everything else in there
        let page = req.names.is_empty() || names_page(&req.names, &title, &crate::uia::program_of(handle));
        let one_tab = crate::intent::is_browser_title(&title) && !req.window && !req.many && !req.all && page;
        // "All of them" is the whole window with its tabs
        let file = req.file && !req.all;
        let tabs = req.all && req.folder;
        let st = state.clone();
        let done = tokio::task::spawn_blocking(move || {
            // Only the tab or the file that was asked for, not everything open in the same window
            if (one_tab || file && has_other_tabs(handle)) && focus_window(handle) {
                press_ctrl_w();
                return (true, true);
            }
            // Closed whole, Windows asks whether all the tabs are meant, and waits
            for _ in 0..30 {
                if !tabs || !has_other_tabs(handle) || is_cancelled(&st, my_gen) || !focus_window(handle) {
                    break;
                }
                press_ctrl_w();
                std::thread::sleep(Duration::from_millis(220));
            }
            if tabs && !crate::uia::window_ids().contains(&handle) {
                return (true, false);
            }
            (close_visibly(&st, handle, speed), false)
        });
        let (ok, inside) = done.await.unwrap_or((false, false));
        state.push_log("step", format!("⚡ إغلاق {}: {name} (closed={ok})", if inside { "التبويب" } else { "النافذة" })).await;
        if ok {
            closed.push(if inside { format!("{} ({})", name.rsplit_once(" - ").map_or(name.as_str(), |n| n.0), if lang == Language::Ar { "التبويب فقط" } else { "only the tab" }) } else { name });
        } else {
            left.push((handle, name));
        }
    }
    let gone = closed.join(", ");
    let Some((handle, name)) = left.first().cloned() else {
        answer(state, lang, format!("تم إغلاق: {gone}"), format!("Closed: {gone}")).await;
        return true;
    };
    let (mut ar, mut en) = if crate::uia::out_of_reach(handle) {
        (
            format!("ما قدرت أقفل {name}: يشتغل بصلاحية المسؤول، وويندوز يمنع أي برنامج عادي يلمسه. اقفله أنت، أو شغلني كمسؤول."),
            format!("I could not close {name}: it runs as administrator, and Windows does not let an ordinary program touch it. Close it yourself, or start me as administrator."),
        )
    } else {
        (
            format!("طلبت إغلاق {name} لكنه ما زال مفتوح، يمكن ينتظر ردك على سؤال."),
            format!("I asked {name} to close but it is still open. It may be waiting for your answer."),
        )
    };
    if !gone.is_empty() {
        (ar, en) = (format!("قفلت: {gone}. {ar}"), format!("Closed: {gone}. {en}"));
    }
    state.step_failed.store(true, Ordering::Relaxed);
    answer(state, lang, ar, en).await;
    false
}

pub(super) fn press_ctrl_w() {
    let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed: CursorSpeed::Normal, is_precision: false };
    let keys = Action::Hotkey { keys: vec!["ctrl".into(), "w".into()] };
    InputController::new().execute(&keys, profile, &AtomicBool::new(false));
}

/// Copies a file or shortcut by its name. When nothing has that name the model says which one could be meant, and
/// the user is asked before anything is copied.
pub(super) async fn copy_asked(state: &Arc<AppState>, my_gen: u64, copy: crate::files::Copy) -> Option<bool> {
    let lang = state.language().await;
    let (name, sure, source, to) = (copy.name.as_str(), copy.sure, copy.from, copy.to);
    let wanted = name.to_string();
    let open = crate::files::shown_in(&foreground_title());
    let (found, all) = tokio::task::spawn_blocking(move || {
        let mut all = crate::files::all();
        // The folder in front of the user is the one they mean
        if let Some(dir) = open.filter(|_| source.is_none()).and_then(|p| p.folder()) {
            let here: Vec<_> = all.iter().filter(|f| f.path.parent() == Some(dir.as_path())).cloned().collect();
            let found = crate::files::fitting(&here, &wanted);
            if !found.is_empty() {
                return (found, here);
            }
        }
        if let Some(dir) = source.and_then(|p| p.folder()) {
            all.retain(|f| f.path.parent() == Some(dir.as_path()));
        }
        (crate::files::fitting(&all, &wanted), all)
    })
    .await
    .unwrap_or_default();
    // "Copy hello": only when there really is one file of that name
    if !sure && found.len() != 1 {
        return None;
    }
    let (in_ar, in_en) = source.map_or((String::new(), String::new()), |p| (format!(" في {}", p.ar()), format!(" in {}", p.en())));
    let (ok, ar, en) = match found.as_slice() {
        [] => {
            if let Some(like) = likely_file(state, my_gen, name, &all).await {
                let from = source.map_or(String::new(), |p| format!(" from {}", p.en()));
                let to = to.map_or(String::new(), |p| format!(" to {}", p.en()));
                ask_meant(state, &like, format!("copy the file \"{like}\"{from}{to}")).await;
                return Some(true);
            }
            // Games are often started by something with another name
            let mut near: Vec<&str> = all.iter().map(|f| f.name.as_str()).filter(|n| n.to_lowercase().contains("launcher")).collect();
            near.dedup();
            near.truncate(4);
            let (ar, en) = if near.is_empty() { (String::new(), String::new()) } else { (format!(" لقيت بس: {}.", near.join("، ")), format!(" There is only: {}.", near.join(", "))) };
            (
                false,
                format!("ما لقيت شي اسمه «{name}»{in_ar}.{ar} وش اسم الملف بالضبط؟"),
                format!("I found nothing called \"{name}\"{in_en}.{en} What is the file called exactly?"),
            )
        }
        [one] => match to {
            Some(place) => put_copy(state, &one.path, place).await,
            None => {
                let path = one.path.clone();
                let done = tokio::task::spawn_blocking(move || crate::files::to_clipboard(&path)).await.unwrap_or(false);
                if done {
                    state.push_log("step", format!("⚡ نسخت الملف للحافظة: {}", one.path.display())).await;
                    (true, format!("نسخت {}. وين ألصقه؟", one.name), format!("Copied {}. Where should I paste it?", one.name))
                } else {
                    (false, format!("ما قدرت أنسخ {}.", one.name), format!("I could not copy {}.", one.name))
                }
            }
        },
        many => {
            let list: Vec<&str> = many.iter().take(5).map(|f| f.name.as_str()).collect();
            (
                false,
                format!("لقيت أكثر من واحد: {}. أي واحد؟ قل انسخ واسمه كامل.", list.join("، ")),
                format!("I found several: {}. Which one? Say copy and its full name.", list.join(", ")),
            )
        }
    };
    if !ok {
        state.step_failed.store(true, Ordering::Relaxed);
    }
    answer(state, lang, ar, en).await;
    Some(ok)
}

/// The file that was copied last, where it is now.
pub(super) static LAST_COPY: std::sync::Mutex<Option<(Instant, std::path::PathBuf)>> = std::sync::Mutex::new(None);

/// "Open the copy", "افتح النسخة": the model looked for a button called copy.
pub(super) fn opens_the_copy(goal: &str) -> bool {
    let w: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
    let copy = |x: &str| matches!(x, "copy" | "copied" | "النسخه" | "نسخه" | "المنسوخ" | "المنسوخه" | "نسخته" | "نسختها");
    let small = |x: &str| matches!(x, "the" | "a" | "that" | "this" | "new" | "file" | "one" | "you" | "just" | "i" | "made" | "now" | "please" | "الملف" | "اللي" | "الجديده" | "هذي" | "هذا" | "لي");
    w.first().is_some_and(|f| matches!(f.as_str(), "open" | "start" | "launch" | "افتح" | "شغل")) && w[1..].iter().any(|x| copy(x)) && w[1..].iter().all(|x| copy(x) || small(x))
}

/// Copies the file into the folder and tells what became of it, in both languages.
pub(super) async fn put_copy(state: &Arc<AppState>, file: &std::path::Path, place: crate::files::Place) -> (bool, String, String) {
    let from = file.to_path_buf();
    let name = file.file_name().unwrap_or_default().to_string_lossy().to_string();
    let done = tokio::task::spawn_blocking(move || {
        let dir = place.folder().ok_or_else(|| std::io::Error::other("folder not found"))?;
        if from.parent() == Some(dir.as_path()) {
            *LAST_COPY.lock().unwrap() = Some((Instant::now(), from));
            return Ok(None);
        }
        let to = crate::files::copy_to(&from, &dir)?;
        *LAST_COPY.lock().unwrap() = Some((Instant::now(), to.clone()));
        Ok(Some(to))
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())));
    match done {
        Ok(Some(to)) => {
            let made = to.file_name().unwrap_or_default().to_string_lossy().to_string();
            state.push_log("step", format!("⚡ نسخ الملف: {} ← {}", to.display(), file.display())).await;
            (true, format!("نسخت {made} إلى {}.", place.ar()), format!("Copied {made} to {}.", place.en()))
        }
        Ok(None) => (true, format!("{name} موجود أصلاً في {}.", place.ar()), format!("{name} is already in {}.", place.en())),
        Err(e) => (false, format!("ما قدرت أنسخ {name}: {e}"), format!("I could not copy {name}: {e}")),
    }
}

/// "Minecraft" can be a file called "LegacyLauncher": only somebody who knows such programs can tell.
pub(super) async fn likely_file(state: &Arc<AppState>, my_gen: u64, name: &str, all: &[crate::files::Found]) -> Option<String> {
    let names: Vec<&str> = all.iter().map(|f| f.name.as_str()).filter(|n| n.chars().count() < 60).take(150).collect();
    let list: Vec<String> = names.iter().enumerate().map(|(i, n)| format!("{}: {n}", i + 1)).collect();
    let ask = format!(
        "These files and shortcuts are on the computer:\n{}\nThe user asks for \"{name}\", and none has that name. Which one could be it under another name, in another language, or the launcher that starts it? \
         The launcher of a different game is not it. The user is asked before anything happens. Answer with its number, or 0 if none could be.",
        list.join("\n")
    );
    let form = serde_json::json!({ "type": "object", "properties": { "number": { "type": "integer" } }, "required": ["number"] });
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r.ok()?,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    let n = serde_json::from_str::<serde_json::Value>(&raw).ok()?["number"].as_u64()? as usize;
    names.get(n.checked_sub(1)?).map(|n| n.to_string())
}
