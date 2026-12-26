//! Things in the way, and sliders.

use super::*;

/// The steps that wait until the user has dealt with a page that was not expected.
pub(super) static WAITING: std::sync::Mutex<Option<(Instant, String, Vec<crate::brain::Act>)>> = std::sync::Mutex::new(None);

/// "Continue", said after the user signed in.
pub(super) fn says_go_on(goal: &str) -> bool {
    let w: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
    let go = |w: &String| matches!(w.as_str(), "continue" | "done" | "finished" | "كمل" | "كملها" | "خلصت" | "سجلت" | "تم" | "استمر");
    let filler = |w: &String| matches!(w.as_str(), "i" | "am" | "im" | "i'm" | "now" | "please" | "ok" | "okay" | "it" | "طيب" | "خلاص" | "الحين" | "يلا");
    w.iter().any(go) && w.iter().all(|x| go(x) || filler(x))
}

pub(super) const ROBOT: (&str, &str) = (
    "الصفحة تبغى تتأكد إنك إنسان. سوّها أنت، وبعدها قل «كمل».",
    "The page wants to make sure you are a person. Please do that yourself, then say continue.",
);

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Block {
    Robot,
    SignIn,
    Popup,
}

/// Something other than the planned screen stands before the next step. What offers "Not now" is closed right away.
pub(super) async fn in_the_way(state: &Arc<AppState>, my_gen: u64, next: &str) -> Option<Block> {
    let target = parse_target(next);
    let there = |windows: &[crate::uia::UiWindow]| target.as_ref().is_some_and(|t| find_target(t, windows).is_some());
    let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    if there(&windows) || is_cancelled(state, my_gen) {
        return None; // the thing is there, nothing to think about
    }
    if crate::uia::robot_check() {
        return Some(Block::Robot);
    }
    let frame = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 80, false, false)).await.ok()?.ok()?;
    let ask = format!(
        "The picture shows the user's screen. The next step is: \"{next}\"\nDoes something block that step? \
         sign_in: a page that wants an e-mail or a password covers the way. popup: a dialog or offer covers the page. nothing: neither, or the next step belongs to it. \
         dismiss: the exact text of a button that puts it away without agreeing to anything (Not now, Skip, No thanks), else empty."
    );
    let form = serde_json::json!({
        "type": "object",
        "properties": {
            "blocked_by": { "type": "string", "enum": ["nothing", "sign_in", "popup"] },
            "dismiss": { "type": "string" }
        },
        "required": ["blocked_by", "dismiss"]
    });
    let messages = serde_json::json!([{ "role": "user", "content": ask, "images": [frame.base64] }]);
    let raw = tokio::select! {
        r = ask_mind(state, messages, Some(&form)) => r.ok()?,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let block = match v["blocked_by"].as_str()? {
        "sign_in" => Block::SignIn,
        "popup" => Block::Popup,
        _ => return None,
    };
    let name = v["dismiss"].as_str().unwrap_or("").trim().to_string();
    state.push_log("info", format!("👁️ شي غير متوقع قدام الخطوة: {block:?} {name}")).await;
    if only_puts_away(&name) {
        let text = format!("click {name}");
        if parse_target(&text).is_some_and(|t| matches!(find_target(&t, &windows), Some(Found::Click { .. })))
            && run_step(state, my_gen, &Step { text, ..Default::default() }, String::new()).await
        {
            settle(state, my_gen, Duration::from_secs(3)).await;
            return None;
        }
    }
    Some(block)
}

/// Where a slider should go, 0 to 1: a number is a percentage, else a step up or down. `None`: not said.
pub(super) fn slide_to(goal: &str, now: f32) -> Option<f32> {
    let w: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| w.iter().any(|x| l.contains(&x.as_str()));
    if let Some(n) = w.iter().find_map(|x| x.trim_end_matches('%').parse::<f32>().ok()) {
        return Some((n / 100.0).clamp(0.0, 1.0));
    }
    if has(&["max", "maximum", "full", "biggest", "highest", "اخر", "الاخر"]) {
        return Some(1.0);
    }
    if has(&["min", "minimum", "smallest", "lowest", "zero"]) {
        return Some(0.0);
    }
    let up = ["more", "bigger", "thicker", "larger", "higher", "louder", "increase", "raise", "up", "wider", "faster", "brighter", "stronger", "اكبر", "كبر", "اعرض", "اتخن", "ازيد", "زيد", "زود", "ارفع", "اعلى"];
    let down = ["less", "smaller", "thinner", "lower", "quieter", "decrease", "reduce", "down", "narrower", "slower", "darker", "اصغر", "صغر", "انحف", "ارق", "قلل", "نقص", "نزل", "اقل", "خفف"];
    if has(&up) {
        Some((now + 0.25).min(1.0))
    } else if has(&down) {
        Some((now - 0.25).max(0.0))
    } else {
        None
    }
}

/// Drags the handle of a slider in one movement and reads afterwards where it really went.
/// Arabic programs run some of them from right to left, so the other direction is tried when it went wrong.
pub(super) async fn slide(state: &Arc<AppState>, my_gen: u64, goal: &str, item: &crate::uia::UiItem) -> Option<bool> {
    let rect = item.rect;
    let read = || async move { tokio::task::spawn_blocking(move || crate::uia::slider_at(rect)).await.ok().flatten() };
    let start = read().await?;
    let want = slide_to(goal, start)?;
    let (w, h) = ((rect[2] - rect[0]) as f32, (rect[3] - rect[1]) as f32);
    let place = |v: f32, mirrored: bool| {
        // The handle's own size keeps it off both ends
        let v = 0.04 + if mirrored { 1.0 - v } else { v } * 0.92;
        if h > w {
            [(rect[0] + rect[2]) / 2, rect[3] - (v * h) as i32]
        } else {
            [rect[0] + (v * w) as i32, (rect[1] + rect[3]) / 2]
        }
    };
    let mut now = start;
    for mirrored in [false, true] {
        let (a, b) = (place(now, mirrored), place(want, mirrored));
        let points = (0..=8).map(|i| [a[0] + (b[0] - a[0]) * i / 8, a[1] + (b[1] - a[1]) * i / 8]).collect();
        if !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::DragPath { points }])).await || is_cancelled(state, my_gen) {
            return Some(false);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        now = read().await?;
        // The right way is enough, not every bar is evenly divided
        if (now - want).abs() < 0.08 || (now - start) * (want - start) > 0.0 && (now - start).abs() > 0.03 {
            break;
        }
    }
    state.push_log("info", format!("🎚️ «{:.40}» من {:.0}% إلى {:.0}%", item.name, start * 100.0, now * 100.0)).await;
    Some((now - start) * (want - start) > 0.0 || (now - want).abs() < 0.02)
}
