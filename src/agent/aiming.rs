//! A second, enlarged look before a click whose place nobody but the model knows. On small made-up buttons one look at
//! the whole screen hit 11 of 30, and 20 of 30 with a look at half of it in full size.

use super::*;

/// Where a thing is, and how much of the screen the enlarged picture shows of its width and height.
pub(super) const HALF: f32 = 0.5;
pub(super) const CLOSER: f32 = 0.375;
pub(super) const CLOSEST: f32 = 0.25;

/// What Windows or its text recognition gave the place of, on the 0..1000 grid. Large areas say nothing about what
/// lies in them.
pub(super) fn known_places(rects: impl Iterator<Item = [i32; 4]>) -> Vec<[i32; 4]> {
    rects.filter(|r| (r[2] - r[0]) as i64 * (r[3] - r[1]) as i64 <= 1_000_000 / 12).collect()
}

pub(super) fn is_known(places: &[[i32; 4]], x: i32, y: i32) -> bool {
    places.iter().any(|r| (r[0]..=r[2]).contains(&x) && (r[1]..=r[3]).contains(&y))
}

/// Looks at the part of the screen around a place, enlarged. `Some(None)`: the thing is not there.
/// `None`: no picture or no answer.
pub(super) async fn look_closer(state: &Arc<AppState>, model: &str, live: bool, what: &str, (cx, cy): (i32, i32), share: f32, kv: u32) -> Option<Option<(i32, i32)>> {
    let (image, part, mon, size) = tokio::task::spawn_blocking(move || {
        let (px, py) = crate::screen::norm_to_px(cx, cy);
        crate::screen::capture_closer(px, py, share)
    })
    .await
    .ok()?
    .ok()?;
    let back = |x: i32, y: i32| {
        let (px, py) = crate::screen::norm_to_px_in(x.clamp(0, 1000), y.clamp(0, 1000), part);
        crate::screen::px_to_norm_in(px, py, mon)
    };
    let kv = if kv == 0 { 4096 } else { crate::llama_rt::size(kv) };
    if !live && crate::ollama::looks_closer_itself(model) {
        return Some(state.ollama.finds(model, None, what, &image, kv).await.map(|(x, y)| back(x, y)));
    }
    let pixels = !live && crate::px::answers_in_pixels(model);
    let (w, h) = if pixels { (size.0 as i64, size.1 as i64) } else { (1000, 1000) };
    let grid = if pixels { "in pixels of this picture" } else { "on a 0..1000 grid of this picture" };
    let prompt = format!(
        "This picture is an enlarged part of the user's screen. What has to be clicked: {what}\n\
         If it is in this picture, answer visible=true and its exact center (x,y) {grid}. If not, visible=false, x=0, y=0. JSON only."
    );
    let form = serde_json::json!({
        "type": "object",
        "properties": {
            "visible": { "type": "boolean" },
            "x": { "type": "integer", "minimum": 0, "maximum": w },
            "y": { "type": "integer", "minimum": 0, "maximum": h }
        },
        "required": ["visible", "x", "y"]
    });
    let v = if live {
        state.llama_omni.look(&prompt, &[image], None, &form).await.ok()?
    } else {
        state.ollama.look(model, &prompt, &image, &form, kv).await.ok()?
    };
    if v["visible"].as_bool() != Some(true) {
        return Some(None);
    }
    let on_grid = |v: i64, of: i64| (v.clamp(0, of) * 1000 / of.max(1)) as i32;
    Some(Some(back(on_grid(v["x"].as_i64()?, w), on_grid(v["y"].as_i64()?, h))))
}

/// What a click is for: the model's own words for it when they are there already, else the whole request.
pub(super) fn wanted_thing(goal: &str, model: &str) -> String {
    let why = crate::ollama::intent();
    // These describe the very thing they want to press: any other word only distracts it
    if crate::own::of(model).is_some() {
        return if why.is_empty() { goal.to_string() } else { why };
    }
    if why.is_empty() { goal.to_string() } else { format!("{why:.240} (the whole request: {goal:.200})") }
}

/// For `GuardedExecutor::aim`: puts a guessed click right. `None` leaves it as it is.
pub(super) fn aim(state: &Arc<AppState>, my_gen: u64, model: String, goal: String, places: Vec<[i32; 4]>, kv: u32) -> crate::guard::Aim {
    let state = state.clone();
    Box::new(move |x, y| {
        if is_known(&places, x, y) || crate::uia::under(x, y).is_some_and(|u| (u.button || u.field) && !u.surface && !u.name.is_empty()) {
            return None;
        }
        let started = Instant::now();
        let seen = tokio::runtime::Handle::current().block_on(async {
            let what = wanted_thing(&goal, &model);
            let seen = tokio::select! {
                s = tokio::time::timeout(Duration::from_secs(8), look_closer(&state, &model, false, &what, (x, y), HALF, kv)) => s.ok().flatten().flatten(),
                _ = wait_cancelled(&state, my_gen) => None,
            };
            if let Some((nx, ny)) = seen {
                state.push_log("info", format!("🔍 كبّرت الصورة قبل الضغط ({}ms): ({x},{y}) ← ({nx},{ny})", started.elapsed().as_millis())).await;
            }
            seen
        });
        Some(seen)
    })
}

/// Presses a place that was found after the first one did nothing, and says how much changed.
pub(super) async fn press_instead(state: &Arc<AppState>, my_gen: u64, mut exec: GuardedExecutor, (x, y): (i32, i32), before: &[u8], size: (u32, u32)) -> (GuardedExecutor, ExecReport, f32) {
    exec.aim = None;
    let speed = state.inner.read().await.cursor_speed;
    let st = state.clone();
    let (exec, report) = tokio::task::spawn_blocking(move || {
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: true };
        if !is_cancelled(&st, my_gen) {
            exec.feed(&Action::Click { x, y }, profile, &st.stop_flag);
        }
        let report = exec.finish_step();
        (exec, report)
    })
    .await
    .unwrap();
    let change = if report.summaries.is_empty() { 0.0 } else { wait_for_screen(state, my_gen, before, size, Instant::now()).await };
    (exec, report, change)
}

#[test]
fn only_small_named_things_need_no_second_look() {
    let places = known_places([[100, 100, 200, 140], [0, 0, 1000, 1000]].into_iter());
    assert_eq!(places.len(), 1);
    assert!(is_known(&places, 150, 120) && !is_known(&places, 500, 500));
}

/// Things on the real screen: `SKYRUST_LOOK` is a file with lines "what|x|y" in screen pixels. Looked for from a place
/// beside them. Clicks nothing.
#[cfg(debug_assertions)]
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn finds_what_is_beside_the_guess() {
    crate::screen::init_dpi_awareness();
    let state = AppState::new(crate::config::Config::default());
    let mon = crate::screen::active_monitor_rect();
    let list = std::fs::read_to_string(std::env::var("SKYRUST_LOOK").unwrap()).unwrap();
    for line in list.lines() {
        let p: Vec<&str> = line.split('|').collect();
        let (x, y): (i32, i32) = (p[1].trim().parse().unwrap(), p[2].trim().parse().unwrap());
        let guess = crate::screen::px_to_norm_in(x + 70, y - 60, mon);
        for share in [HALF, CLOSER, CLOSEST] {
            let t = Instant::now();
            let seen = look_closer(&state, "qwen3-vl:4b-instruct", false, p[0], guess, share, 8192).await;
            let off = seen.flatten().map(|(a, b)| {
                let (px, py) = crate::screen::norm_to_px_in(a, b, mon);
                (px - x, py - y)
            });
            println!("{} at {share}: off by {off:?} px (the guess: 70,-60), {} ms", p[0], t.elapsed().as_millis());
        }
    }
}