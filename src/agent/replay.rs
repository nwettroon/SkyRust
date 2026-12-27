//! Going a way that worked before. Every press is looked at first and afterwards; at the first difference it stops and the
//! model goes on from there with its own eyes.

use super::*;
use crate::ways::{self, Place as At, Step as Known, Way};

/// The program in front, and in a browser the site. Blocking.
pub(super) fn where_now() -> At {
    let Some((window, _)) = front_window() else { return At::default() };
    let program = crate::uia::program_of(window);
    let browser = crate::uia::front_is_browser();
    let site = if browser { crate::page::link(window) } else { None };
    // "https://www.example.com/a/b" -> "www.example.com"
    let site = site.and_then(|u| u.split('/').nth(2).map(str::to_string)).unwrap_or_default();
    At { program, site }
}

pub(super) enum Went {
    /// There is no way for this command from here.
    None,
    Whole,
    /// What was done, why it stopped, and whether the way is forgotten now.
    Part(Vec<Known>, String, bool),
    Cancelled,
}

async fn look() -> (At, Vec<crate::uia::UiItem>) {
    crate::uia::forget_ahead();
    let read = read_windows_within(1, Duration::from_millis(1200), Duration::from_millis(2500));
    let (place, windows) = tokio::join!(tokio::task::spawn_blocking(where_now), read);
    (place.unwrap_or_default(), windows.into_iter().next().map(|w| w.items).unwrap_or_default())
}

/// What stands at the place that is about to be pressed really is that thing: a notice over it would get the click.
fn on_top(item: &crate::uia::UiItem) -> bool {
    let (x, y) = item.center_norm();
    let Some(u) = crate::uia::under(x, y) else { return false };
    let (a, b) = (u.name.to_lowercase(), item.name.to_lowercase());
    // The box of a link or an entry often has no name of its own at its middle
    !a.is_empty() && (a.contains(&b) || b.contains(&a)) || u.field && item.kind == ItemKind::Field
}

/// Ready for this step: the right program, the thing is there, and nothing over it. `Err` says what is different.
async fn ready(state: &AppState, my_gen: u64, step: &Known, wait: Duration) -> Result<Action, String> {
    let started = Instant::now();
    loop {
        let (place, items) = look().await;
        let why = if place != step.place {
            format!("another window is in front ({} {})", place.program, place.site)
        } else if let Some(on) = &step.on {
            match on.find(&items) {
                Some(item) => {
                    let it = item.clone();
                    if tokio::task::spawn_blocking(move || on_top(&it)).await.unwrap_or(false) {
                        let (x, y) = item.center_norm();
                        return Ok(if matches!(step.act, Action::DoubleClick { .. }) { Action::DoubleClick { x, y } } else { Action::Click { x, y } });
                    }
                    format!("something lies over \"{:.40}\"", on.name)
                }
                None => format!("\"{:.40}\" is not there", on.name),
            }
        } else if matches!(step.act, Action::TypeText { .. }) {
            // Letters without a field are shortcuts
            if tokio::task::spawn_blocking(|| crate::uia::focused().is_some_and(|f| f.field)).await.unwrap_or(false) {
                return Ok(step.act.clone());
            }
            "no text field has the cursor".to_string()
        } else {
            return Ok(step.act.clone());
        };
        if started.elapsed() >= wait || is_cancelled(state, my_gen) {
            return Err(why);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Does the command the way it worked before, if there is one from here.
pub(super) async fn known_way(state: &Arc<AppState>, my_gen: u64, goal: &str) -> Went {
    if !state.use_memory.load(Ordering::Relaxed) || !ways::has(goal) {
        return Went::None;
    }
    let place = tokio::task::spawn_blocking(where_now).await.unwrap_or_default();
    let Some(way) = ways::known(goal, &place) else { return Went::None };
    let started = Instant::now();
    let n = way.steps.len();
    let (speed, mut done) = (state.inner.read().await.cursor_speed, Vec::<Known>::new());
    for (i, step) in way.steps.iter().enumerate() {
        // Before the first press nothing was lost: another page of the same program is no fault of the way
        let act = match ready(state, my_gen, step, if i == 0 { Duration::ZERO } else { Duration::from_secs(4) }).await {
            Ok(a) => a,
            Err(_) if is_cancelled(state, my_gen) => return Went::Cancelled,
            Err(why) if i == 0 => {
                state.push_log("info", format!("🧠 أعرف طريقة لهذا، بس الشاشة غير ({why})، فأفكر من جديد.")).await;
                return Went::None;
            }
            Err(why) => return stopped(state, &way, done, why).await,
        };
        if i == 0 {
            state.push_log("info", format!("🧠 سويتها قبل، أمشي نفس الطريق ({n} خطوات) وأتأكد عند كل ضغطة.")).await;
        }
        let (st, a) = (state.clone(), act.clone());
        let typed = matches!(act, Action::TypeText { .. });
        let ran = tokio::task::spawn_blocking(move || {
            let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
            let mut hand = st.hand();
            // A name instead of the place, so what a file or a close button would do is checked as well
            if let Action::Click { x, y } | Action::DoubleClick { x, y } = &a {
                if crate::uia::is_forbidden_click(*x, *y) {
                    return false;
                }
            }
            hand.execute(&a, profile, &st.stop_flag);
            true
        });
        let ran = ran.await.unwrap_or(false);
        if is_cancelled(state, my_gen) {
            return Went::Cancelled;
        }
        if crate::danger::is_held() {
            return Went::Whole;
        }
        if !ran {
            return stopped(state, &way, done, "this press is not allowed".into()).await;
        }
        note_did(&act.summary());
        done.push(step.clone());
        pause(state, my_gen, Duration::from_millis(if typed { 120 } else { 200 })).await;
        if step.then.is_empty() {
            continue;
        }
        // What came up the first time has to come up again
        let since = Instant::now();
        loop {
            let (_, items) = look().await;
            if ways::came(&step.then, &items) {
                break;
            }
            if is_cancelled(state, my_gen) {
                return Went::Cancelled;
            }
            if since.elapsed() > Duration::from_secs(5) {
                return stopped(state, &way, done, "the screen after it looks different".into()).await;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    ways::worked(&way);
    state.push_log("step", format!("⚡ خلصت بالطريق المحفوظ: {n} خطوات في {:.1} ثانية.", started.elapsed().as_secs_f32())).await;
    Went::Whole
}

async fn stopped(state: &Arc<AppState>, way: &Way, done: Vec<Known>, why: String) -> Went {
    let gone = ways::went_wrong(way);
    let more = if gone { " نسيت هالطريق لأنه ما ضبط مرتين." } else { "" };
    state.push_log("info", format!("🧠 وقفت الطريق المحفوظ بعد {} خطوات ({why})، وأكمل بعيوني.{more}", done.len())).await;
    Went::Part(done, why, gone)
}

/// What the model is told when it takes over in the middle.
pub(super) fn told(done: &[Known], why: &str) -> String {
    let list: Vec<String> = done
        .iter()
        .map(|s| match (&s.on, &s.act) {
            (Some(t), _) => format!("clicked \"{:.40}\"", t.name),
            (None, a) => a.summary(),
        })
        .collect();
    format!("Step 0: already done for this goal: {}. Then it stopped, because {why}. Look at the screen and go on from here, in another way if needed.", list.join(", "))
}

/// Writes the way down once the command is done and the screen stands still.
pub(super) async fn keep_way(state: &Arc<AppState>, my_gen: u64, goal: &str, mut notes: crate::ways::Notes) {
    if !state.use_memory.load(Ordering::Relaxed) || notes.way(goal).is_none() {
        return;
    }
    let (place, items) = look().await;
    if is_cancelled(state, my_gen) {
        return;
    }
    notes.sees(place, &items);
    if let Some(way) = notes.way(goal).filter(|_| !notes.unfinished(goal)) {
        let n = way.steps.len();
        if ways::learn(way) {
            state.push_log("info", format!("🧠 حفظت الطريقة ({n} خطوات) عشان المرة الجاية تكون أسرع.")).await;
        }
    }
}