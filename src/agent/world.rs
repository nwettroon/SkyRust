//! Playing in a world.

use super::*;

/// Finds, reaches and works on things in a 3D game. `None`: back to the normal game loop, because
/// a menu opened or the time is over.
pub(super) async fn play_world(state: &Arc<AppState>, my_gen: u64, job: &crate::world::Job, model: &str, deadline: Option<Instant>) -> Option<bool> {
    use crate::world::{answer_schema, next_move, question, read_answer, Move};
    let lang = state.language().await;
    let live = state.live_acts();
    let (mut w, mut h, q) = state.capture_params(AgentMode::Game).await;
    let lfm = live && state.inner.read().await.llama_model.starts_with("lfm3");
    if lfm && w < 1280 {
        // In smaller pictures it points beside things; this one takes only 0.06 s longer
        (w, h) = (1280, 720);
    }
    let (ctx, speed) = {
        let g = state.inner.read().await;
        (crate::llama_rt::size(g.kv_cache_tokens), g.cursor_speed)
    };
    let pixels = if live { crate::llama_rt::live_in_pixels() } else { crate::px::answers_in_pixels(model) };
    let schema = if pixels { crate::px::schema(answer_schema(), (w, h)) } else { answer_schema() };
    let give_up = Instant::now() + Duration::from_secs(150);
    let mut controller = InputController::new();
    let (mut unseen, mut blocked, mut acted, mut done, mut misses) = (0u32, 0u32, false, 0u32, 0u32);
    // How wide the target was before the last walk
    let mut before_walk: Option<[i32; 4]> = None;
    state.push_log("info", format!("🎯 أدور «{}» وأوجه الكاميرا عليه.", job.target)).await;
    let st = state.clone();
    let measured = tokio::task::spawn_blocking(move || {
        let name = front_window().map(|w| crate::games::name_of(&w.1)).unwrap_or_default();
        let mut game = crate::games::load(&name);
        let first = game.half_turn == 0;
        if first {
            let picture = || capture_jpeg_with_grid(320, 180, 60, false, false).ok().map(|f| f.signature);
            game.half_turn = crate::input::measure_look(picture, &st.stop_flag).unwrap_or(0);
            crate::games::save(&name, &game);
        }
        crate::input::set_half_turn(game.half_turn);
        crate::input::level_camera();
        first.then_some(game.half_turn)
    })
    .await
    .ok()
    .flatten();
    if let Some(px) = measured {
        state.push_log("info", format!("🎥 قست حساسية الكاميرا: {px}")).await;
    }
    // Degrees below the horizon, by what the camera was told so far
    let mut pitch = 0f32;
    let window = front_window().map(|w| w.0);
    let mut wet: Option<Instant> = None;
    let mut swims = 0u32;
    // Whether what was hit last looks different afterwards: from the pictures, not from hoping
    let mut broke: Option<u32> = None;
    loop {
        if is_cancelled(state, my_gen) {
            return Some(false);
        }
        if let Some(p) = PLAYED.lock().unwrap().as_mut() {
            p.0 = Instant::now();
        }
        let told = HINT.lock().unwrap().take();
        if let Some(h) = told.filter(|_| crate::input::mouse_is_captured()) {
            let keys: Vec<String> = h.keys.iter().map(|k| k.to_string()).collect();
            let ms = if keys.is_empty() { 60 } else { 1300 };
            let y = crate::input::place(-pitch, crate::input::REACH.1);
            pitch = 0.0;
            let go = Action::Combo { x: h.turn, y, keys, mouse: String::new(), ms };
            state.push_log("step", format!("[3D] 🗣️ مثل ما قلت لي: {}", go.summary())).await;
            (blocked, before_walk, acted, broke) = (0, None, false, None);
            let st = state.clone();
            let Ok(c) = tokio::task::spawn_blocking(move || {
                if window.is_none_or(crate::uia::is_in_front) {
                    let profile = MotionProfile { is_game: true, urgency: Urgency::Normal, speed, is_precision: false };
                    controller.execute(&go, profile, &st.stop_flag);
                }
                controller
            })
            .await
            else {
                return Some(false);
            };
            controller = c;
            continue;
        }
        let away = window.is_some_and(|w| !crate::uia::is_in_front(w));
        if deadline.is_some_and(|end| Instant::now() >= end) || away || !crate::input::mouse_is_captured() {
            return None;
        }
        if deadline.is_none() && !job.many && Instant::now() > give_up {
            answer(state, lang, format!("ما قدرت أوصل لـ«{}».", job.target), format!("I could not get to the {}.", job.target)).await;
            return Some(false);
        }
        let started = Instant::now();
        let mut prompt = question(&job.target);
        if pixels {
            prompt = prompt.replace(crate::world::GRID, "in pixels of the picture");
        }
        let frame = match tokio::task::spawn_blocking(move || capture_jpeg_with_grid(w, h, q, false, false)).await {
            Ok(Ok(f)) => f,
            _ => return Some(false),
        };
        let bytes = frame.jpeg_bytes.clone();
        let sinking = tokio::task::spawn_blocking(move || {
            image::load_from_memory(&bytes).is_ok_and(|i| crate::world::under_water(&i.to_rgb8()))
        });
        if sinking.await.unwrap_or(false) {
            // Up for air and forward onto the bank; another direction when that did not help
            swims += 1;
            wet = Some(Instant::now());
            (blocked, before_walk, acted) = (0, None, false);
            let x = if swims % 3 == 0 { 950 } else { 500 };
            let y = crate::input::place(-pitch, crate::input::REACH.1);
            pitch = 0.0;
            state.push_log("step", format!("[3D] 🌊 تحت الموية، أسبح لفوق ({swims}).")).await;
            let up = Action::Combo { x, y, keys: vec!["w".into(), "space".into()], mouse: String::new(), ms: 1500 };
            let st = state.clone();
            let Ok(c) = tokio::task::spawn_blocking(move || {
                if window.is_none_or(crate::uia::is_in_front) {
                    let profile = MotionProfile { is_game: true, urgency: Urgency::Normal, speed, is_precision: false };
                    controller.execute(&up, profile, &st.stop_flag);
                }
                controller
            })
            .await
            else {
                return Some(false);
            };
            controller = c;
            continue;
        }
        let afloat = wet.is_some_and(|t| t.elapsed() < Duration::from_secs(4));
        if !afloat {
            swims = 0;
        }
        let ask = async {
            if live {
                state.llama_omni.look(&prompt, &[frame.base64.clone()], None, &schema).await
            } else {
                state.ollama.look(model, &prompt, &frame.base64, &schema, ctx).await
            }
        };
        let seen = tokio::select! {
            r = ask => r.ok().and_then(|v| {
                let v = if pixels { serde_json::from_str(&crate::px::to_grid(&v.to_string(), (w, h))).ok()? } else { v };
                read_answer(&v, lfm)
            }),
            _ = wait_cancelled(state, my_gen) => return Some(false),
        };
        let seen = seen.filter(|b| crate::world::plausible(job, *b));
        let look_ms = started.elapsed().as_millis();
        if let Some(old) = before_walk.take() {
            // The same thing at the same size after walking: something is in the way
            let stuck = seen.is_some_and(|b| {
                let (was, now) = (old[2] - old[0], b[2] - b[0]);
                (now - was).abs() * 100 <= was.max(20) * 8 && ((old[0] + old[2]) - (b[0] + b[2])).abs() < 160
            });
            blocked = if stuck { blocked + 1 } else { 0 };
        }
        // Gone from the middle after the work on it: this one is finished
        let worked = acted;
        // Trees stand close together: another one in the middle does not mean that this one is still whole, and one that
        // is no longer seen is not broken for that
        let still = match broke.take() {
            Some(change) if job.vanishes => change < crate::world::BROKE,
            _ => seen.is_some_and(|b| matches!(next_move(job, b, 0), Move::Act { x, .. } if (x - 500).abs() < 150)),
        };
        if worked && job.vanishes && still {
            misses += 1;
        }
        if worked && !(job.vanishes && still) {
            done += 1;
            misses = 0;
            if !job.many && deadline.is_none() {
                answer(state, lang, "تم، خلصتها.".into(), "Done.".into()).await;
                return Some(true);
            }
        }
        acted = false;
        let combo = |x, y, keys: &[&str], mouse: &str, ms| Action::Combo {
            x,
            y,
            keys: keys.iter().map(|k| k.to_string()).collect(),
            mouse: mouse.into(),
            ms,
        };
        let mut moves = match seen {
            None => {
                unseen += 1;
                blocked = 0;
                // Look all around, then try from another place
                if unseen % 6 == 0 {
                    vec![combo(500, 500, &["w"], "", 2000)]
                } else {
                    vec![combo(980, 500, &[], "", 60)]
                }
            }
            Some(b) => {
                unseen = 0;
                match next_move(job, b, blocked) {
                    Move::Turn { x, y } => vec![combo(x, y, &[], "", 60)],
                    Move::Walk { x, y, ms, jump } => {
                        before_walk = Some(b);
                        match blocked {
                            // Something stands in the way: around it, a little further each time
                            2.. if blocked % 2 == 0 => {
                                // The other side when the first one did not help, and jumping along the way
                                let side = if blocked % 4 == 2 { "d" } else { "a" };
                                vec![combo(500, 500, &[side, "w", "space"], "", 500 + 250 * blocked.min(6) as u64)]
                            }
                            _ => vec![combo(x, y, if jump { &["w", "space"] } else { &["w"] }, "", ms)],
                        }
                    }
                    // Hit without effect: still out of reach, so step closer first
                    Move::Act { x, .. } if worked && misses > 0 => {
                        vec![combo(x, 500, &["w"], "", 350)]
                    }
                    Move::Act { x, y } => {
                        acted = true;
                        if job.mouse.is_empty() && job.keys.is_empty() {
                            vec![combo(x, y, &["w"], "", 300)]
                        } else {
                            let work = Action::Combo { x: 500, y: 500, keys: job.keys.clone(), mouse: job.mouse.clone(), ms: job.ms };
                            vec![combo(x, y, &[], "", 60), work]
                        }
                    }
                }
            }
        };
        // What a broken block drops lies where it stood
        if worked && !still && job.vanishes && job.mouse == "left" {
            moves.insert(0, combo(500, 500, &["w"], "", 550));
            before_walk = None;
        }
        for m in moves.iter_mut() {
            if let Action::Combo { y, keys, mouse, .. } = m {
                // The hit itself follows a turn and must not move the camera
                if mouse.is_empty() || *y != 500 {
                    *y = crate::world::keep_level(job, *y, pitch, !keys.is_empty() || seen.is_none());
                }
                pitch += crate::input::angle(*y, crate::input::REACH.1);
            }
        }
        // Only just out of the water: whoever stops jumping sinks again
        if afloat {
            for m in moves.iter_mut() {
                if let Action::Combo { keys, mouse, ms, .. } = m {
                    if mouse.is_empty() && !keys.iter().any(|k| k == "space") {
                        keys.push("space".into());
                        *ms = (*ms).max(300);
                    }
                }
            }
        }
        // Small errors add up: start from the horizon again
        let relevel = unseen > 0 && unseen % 6 == 0;
        if relevel {
            pitch = 0.0;
        }
        let label = moves.iter().map(|m| m.summary()).collect::<Vec<_>>().join(", ");
        state.push_log("step", format!("[3D] {} seen={seen:?} look={look_ms}ms blocked={blocked} done={done}: {label}", job.target)).await;
        if let (Some(end), Some(Action::Combo { ms, .. })) = (deadline, moves.last_mut()) {
            *ms = (*ms).min(end.saturating_duration_since(Instant::now()).as_millis() as u64);
        }
        let st = state.clone();
        let checks = acted && job.vanishes;
        let Ok((c, change)) = tokio::task::spawn_blocking(move || {
            if relevel {
                crate::input::level_camera();
            }
            let picture = || {
                std::thread::sleep(Duration::from_millis(120));
                let f = capture_jpeg_with_grid(1280, 720, 85, false, false).ok()?;
                Some(image::load_from_memory(&f.jpeg_bytes).ok()?.to_rgb8())
            };
            let mut change = None;
            for m in &moves {
                if window.is_some_and(|w| !crate::uia::is_in_front(w)) {
                    break;
                }
                let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
                let hits = checks && matches!(m, Action::Combo { mouse, .. } if mouse == "left");
                let before = if hits { picture() } else { None };
                controller.execute(m, profile, &st.stop_flag);
                if let (Some(a), Some(b)) = (before, if hits { picture() } else { None }) {
                    change = Some(crate::world::hit_change(&a, &b));
                }
            }
            // The picture must show the end of the move
            std::thread::sleep(Duration::from_millis(60));
            (controller, change)
        })
        .await
        else {
            return Some(false);
        };
        controller = c;
        if let Some(change) = change {
            broke = Some(change);
            state.push_log("info", format!("🪓 تغيّر مكان الضربة {change}%: {}", if change >= crate::world::BROKE { "انكسر" } else { "ما انكسر" })).await;
        }
    }
}
