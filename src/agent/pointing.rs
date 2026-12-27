//! Scrolling to a thing and naming it.

use super::*;

/// The last scroll: "scroll down" after it goes on in the same list, and "no, the left one" corrects it.
#[derive(Clone)]
pub(super) struct Scrolled {
    pub(super) at: Instant,
    pub(super) window: isize,
    pub(super) point: (i32, i32),
    pub(super) turns: i32,
    pub(super) order: crate::scroll::Order,
}
pub(super) static SCROLLED: std::sync::Mutex<Option<Scrolled>> = std::sync::Mutex::new(None);
pub(super) const SCROLL_KEPT: Duration = Duration::from_secs(180);

/// Where the last scroll was, for one that names no place. "The page" is the middle again.
pub(super) fn same_list(goal: &str) -> Option<((i32, i32), i32)> {
    if crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "page" | "الصفحه" | "صفحه")) {
        return None;
    }
    let window = front_window()?.0;
    let mut last = SCROLLED.lock().unwrap();
    let l = last.as_mut().filter(|l| l.at.elapsed() < SCROLL_KEPT && l.window == window && !l.order.place.is_empty())?;
    l.at = Instant::now();
    Some((l.point, l.turns))
}

/// Where the model would click for this, without clicking.
pub(super) async fn point_at(state: &Arc<AppState>, my_gen: u64, goal: &str) -> Option<(i32, i32)> {
    let lang = state.language().await;
    let (w, h, q) = state.capture_params(AgentMode::Desktop).await;
    let frame = tokio::task::spawn_blocking(move || capture_jpeg_with_grid(w, h, q, false, false)).await.ok()?.ok()?;
    let images = [frame.base64];
    let eyes = live_eyes(state).await;
    let live = state.live_acts() && eyes.is_none();
    let (model, kv) = {
        let g = state.inner.read().await;
        eyes.map_or((g.model.clone(), state.ctx_beside_live(g.kv_cache_tokens)), |e| (e, EYES_CTX))
    };
    let ask = async {
        if live {
            let r = state.llama_omni.step_stream(AgentMode::Desktop, lang, goal, "", &[], &images, None, (500, 500), kv > 0, &state.stop_flag, None, (w, h));
            r.await.map(|r| r.0)
        } else {
            state.ollama.step(&model, AgentMode::Desktop, lang, goal, "", None, &[], &images, (500, 500), None, (w, h), kv).await.map(|r| r.0)
        }
    };
    tokio::select! {
        r = ask => r.ok()?.actions.iter().find_map(|a| a.last_click_norm()),
        _ = wait_cancelled(state, my_gen) => None,
    }
}

/// Puts the mouse over the list that is meant and turns the wheel there.
pub(super) async fn scroll_there(state: &Arc<AppState>, my_gen: u64, goal: &str, order: crate::scroll::Order) -> bool {
    let lang = state.language().await;
    let Some((window, _)) = front_window() else { return false };
    let areas = tokio::task::spawn_blocking(move || crate::scroll::areas(window)).await.unwrap_or_default();
    let mon = crate::screen::active_monitor_rect();
    let sw = mon[2] - mon[0];
    let norm = |r: [i32; 4]| {
        let (x0, y0) = crate::screen::px_to_norm_in(r[0], r[1], mon);
        let (x1, y1) = crate::screen::px_to_norm_in(r[2], r[3], mon);
        ((x0 + x1) / 2, (y0 + y1) / 2)
    };
    let mut found = crate::scroll::only_one(&areas, &order.place, sw).map(|r| (norm(r), crate::scroll::turns(r[3] - r[1]), "ويندوز"));
    if found.is_none() {
        if let Some((x, y)) = point_at(state, my_gen, &format!("click the {}", order.place)).await {
            let around = crate::scroll::around(&areas, crate::screen::norm_to_px_in(x, y, mon), sw);
            // The very middle is what it says when there is no such list: the page was scrolled instead
            let guessed = around.is_none() && (x - 500).abs() <= 3 && (y - 500).abs() <= 3;
            found = (!guessed).then(|| around.map_or(((x, y), 6, "الصورة"), |r| (norm(r), crate::scroll::turns(r[3] - r[1]), "الصورة")));
        }
    }
    if is_cancelled(state, my_gen) {
        return false;
    }
    let Some((point, turns, by)) = found else {
        answer(state, lang, format!("ما لقيت «{}» على الشاشة.", order.place), format!("I can't find the {} on the screen.", order.place)).await;
        return false;
    };
    state.push_log("info", format!("📜 السكرول في «{}» عند ({},{}) من {by}، {} مرة.", order.place, point.0, point.1, order.times)).await;
    if let Some(l) = state.last_said.lock().unwrap().as_mut() {
        l.2 = format!("scroll_{} in the {}", if order.dir > 0 { "up" } else { "down" }, order.place);
    }
    let actions = scrolls(order.dir * turns, point, order.times);
    *SCROLLED.lock().unwrap() = Some(Scrolled { at: Instant::now(), window, point, turns, order });
    run_act(state, my_gen, goal, crate::brain::Run::Do(actions), String::new()).await
}

pub(super) fn scrolls(delta: i32, (x, y): (i32, i32), times: u32) -> Vec<Action> {
    let one = Action::Scroll { delta, x: Some(x), y: Some(y) };
    let mut out = vec![one.clone()];
    for _ in 1..times {
        out.extend([Action::Wait { ms: 90 }, one.clone()]);
    }
    out
}

/// These only turn the wheel, all the same way: `true` = up.
pub(super) fn only_scrolls(actions: &[Action]) -> Option<bool> {
    let mut up = None;
    for a in actions {
        match a {
            Action::Scroll { delta, .. } if *delta != 0 && up.is_none_or(|u| u == (*delta > 0)) => up = Some(*delta > 0),
            Action::Wait { .. } => {}
            _ => return None,
        }
    }
    up
}

/// Large enough for `crate::shift`.
pub(super) const LOOK: (u32, u32) = (1280, 720);

/// The screen for `crate::shift`. Blocking.
pub(super) fn page_now((w, h): (u32, u32)) -> Option<crate::shift::Grey> {
    crate::shift::Grey::read(&capture_jpeg_with_grid(w, h, 75, false, false).ok()?.jpeg_bytes)
}

/// Whether the page went up or down after the wheel was turned. It says yes as soon as that is seen, and no only
/// when the screen has had time for it. None: it cannot be told.
pub(super) async fn page_moved(state: &AppState, my_gen: u64, before: crate::shift::Grey, size: (u32, u32), up: bool) -> Option<bool> {
    use crate::shift::{scrolled, Seen};
    let before = Arc::new(before);
    let mut last: Option<Arc<crate::shift::Grey>> = None;
    for wait in [150, 200, 250, 250] {
        tokio::time::sleep(Duration::from_millis(wait)).await;
        if is_cancelled(state, my_gen) {
            return None;
        }
        let (b, earlier) = (before.clone(), last.clone());
        let look = move || {
            let now = page_now(size)?;
            // What differs from the look before this one moves by itself, or the page has not come to rest yet
            let seen = scrolled(&b, &now, earlier.as_deref(), up);
            Some((seen, Arc::new(now)))
        };
        let (seen, now) = tokio::task::spawn_blocking(look).await.ok()??;
        match seen {
            Seen::Moved => return Some(true),
            // Slow programs need a moment before anything happens
            Seen::Still if wait == 250 => return Some(false),
            Seen::New if last.is_some() => return None,
            _ => last = Some(now),
        }
    }
    None
}
pub(super) fn did_not_move(up: bool) -> (String, String) {
    if up {
        ("ما تحركت الصفحة، يمكن أنت في أولها.".into(), "The page did not move, it may be at its top.".into())
    } else {
        ("ما تحركت الصفحة، يمكن وصلت لآخرها.".into(), "The page did not move, it may be at its end.".into())
    }
}

/// The words alone say exactly what to do, so nobody has to think about them.
pub fn is_exact(goal: &str) -> bool {
    use crate::intent::{parse_combo, parse_select_text};
    let title = foreground_title();
    let one = |g: &str| {
        let named = crate::intent::words(g).iter().any(|w| {
            matches!(w.norm.as_str(), "file" | "folder" | "video" | "ملف" | "الملف" | "مجلد" | "المجلد" | "فيديو" | "الفيديو")
        });
        crate::system::parse(g).is_some()
            || parse_combo(g).is_some()
            || fast_command(g, &title).is_some()
            || text_to_type(g).is_some()
            || described_video(g).is_some()
            || close_request(g).is_some()
            || parse_select_text(g).is_some()
            || find_in_place(g).is_some()
            || parse_type_into(g).is_some()
            // "Open YouTube and recommend the video for me" was taken for a click on a video, and nobody thought about it
            || (named && !crate::plan::joined(g) && parse_target(g).is_some())
            || matches!(parse_target(g), Some(crate::target::Target::Result(..)))
    };
    !is_question(goal) && !crate::plan::is_complex(goal) && plan(goal).iter().all(|s| s.game || s.wait.is_some() || one(&s.text))
}

/// A command with a name that sounded like one that exists, waiting for the user's yes.
pub(super) static MEANT: std::sync::Mutex<Option<(Instant, String)>> = std::sync::Mutex::new(None);

/// "Do you mean NVIDIA App?"
pub(super) async fn ask_meant(state: &Arc<AppState>, name: &str, command: String) {
    *MEANT.lock().unwrap() = Some((Instant::now(), command));
    if asks_later(state) {
        return;
    }
    let name: String = if name.eq_ignore_ascii_case("taskmgr") { "Task Manager".into() } else { name.chars().take(50).collect() };
    answer(state, state.language().await, format!("تقصد «{name}»؟ قل نعم أو لا."), format!("Do you mean {name}? Say yes or no.")).await;
}

/// The words that stand where the name of a program stands: "open the app that called Any Disk".
pub(super) fn name_in(goal: &str) -> Option<String> {
    let t = crate::intent::words(goal);
    let at = |l: &[&str]| t.iter().rposition(|w| l.contains(&w.norm.as_str()));
    let small = |w: &str| matches!(w, "the" | "a" | "an" | "my" | "me" | "app" | "application" | "program" | "please" | "up" | "that" | "it" | "for" | "now" | "again");
    let app = |w: &str| matches!(w, "app" | "application" | "program");
    let from = at(&["called", "named"]).or_else(|| at(&["open", "launch", "start", "run", "find"]))? + 1;
    let end = t.iter().enumerate().skip(from).find(|(i, w)| matches!(w.norm.as_str(), "on" | "in" | "and" | "then" | "from") || app(&w.norm) && *i > from + 1).map_or(t.len(), |e| e.0);
    let name = t[from..end].iter().filter(|w| !small(&w.norm)).map(|w| w.orig.as_str()).collect::<Vec<_>>();
    (!name.is_empty() && name.len() <= 4).then(|| name.join(" "))
}

/// The name in a sentence that is only "open NAME".
pub(super) fn bare_open(goal: &str) -> Option<String> {
    let t = crate::intent::words(goal);
    let small = |w: &str| matches!(w, "the" | "a" | "my" | "me" | "for" | "please" | "app" | "program" | "now" | "can" | "you" | "تطبيق" | "برنامج" | "لي" | "الحين" | "ممكن");
    let mut rest = t.iter().filter(|w| !small(&w.norm));
    let opens = rest.next().is_some_and(|w| matches!(w.norm.as_str(), "open" | "launch" | "start" | "run" | "افتح" | "شغل"));
    let name: Vec<_> = rest.map(|w| w.orig.as_str()).collect();
    let more = t.iter().any(|w| matches!(w.norm.as_str(), "and" | "then" | "in" | "on" | "from" | "و" | "في" | "من" | "ثم"));
    (opens && !more && (1..=4).contains(&name.len())).then(|| name.join(" "))
}

/// "Any Disk" became "Disk Cleanup": when what was said sounds more like another program that is there, it stays.
pub(super) async fn name_as_said(goal: &str, made: &str) -> Option<String> {
    let said = name_in(goal)?;
    if said.eq_ignore_ascii_case(made.trim()) {
        return None;
    }
    let (_, known) = heard_name(&said).await?;
    let (a, b) = (crate::sound::score(&said, &known), crate::sound::score(&said, made));
    (a >= 0.7 && a > b + 0.1 && !known.eq_ignore_ascii_case(made.trim())).then_some(said)
}

/// The program or site of this PC that the heard name sounds like, and whether that is sure.
pub(super) async fn heard_name(name: &str) -> Option<(bool, String)> {
    let heard = name.to_string();
    let found = tokio::task::spawn_blocking(move || {
        let mut all = crate::apps::names();
        // Also what was never installed and only lies in the downloads
        for f in crate::files::starters() {
            if !all.iter().any(|n| n.eq_ignore_ascii_case(&f.name)) {
                all.push(f.name);
            }
        }
        all.extend(crate::sound::SITES.iter().map(|s| s.to_string()));
        crate::sound::best(&heard, &all)
    });
    found.await.ok()?.filter(|f| !f.1.eq_ignore_ascii_case(name.trim()))
}
