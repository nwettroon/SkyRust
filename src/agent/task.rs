//! One task, step by step with the model.

use super::*;

pub(super) async fn run_single_task(
    state: &Arc<AppState>,
    my_gen: u64,
    mode: AgentMode,
    goal: &str,
    mut pending_audio_wav: Option<Vec<u8>>,
    ctx: TaskCtx,
) -> bool {
    let free = mode == AgentMode::Desktop && crate::ollama::is_free();
    crate::danger::job(goal);
    // "What is on my screen?" must be answered; in desktop mode the model starts clicking instead
    let mode = if mode == AgentMode::Desktop && !free && pending_audio_wav.is_none() && is_question(goal) {
        AgentMode::Ask
    } else {
        mode
    };
    let max_steps = match mode {
        AgentMode::Ask => 1,
        AgentMode::Desktop if free => state.config.max_steps_per_task.clamp(1, 12),
        // The small live model wanders off after a few steps, clicking things nobody asked for
        AgentMode::Desktop if state.live_acts() => {
            let limit = if needs_plan(goal) { 14 } else { 7 };
            state.config.max_steps_per_task.clamp(1, limit)
        }
        // One simple request that is not reached in a few steps only ends in random clicks
        AgentMode::Desktop => {
            let limit = if opens_one_thing(goal) { 6 } else if needs_plan(goal) { 40 } else { 15 };
            state.config.max_steps_per_task.clamp(1, limit)
        }
        AgentMode::Game => usize::MAX, // until F9, "stop" or a new command
    };

    let step_delay_ms = match mode {
        AgentMode::Game => state.config.game_step_delay_ms,
        _ => state.config.desktop_step_delay_ms,
    };

    let initial_virtual = state.ai_cursor.is_enabled() && mode != AgentMode::Game;
    let (init_model, init_lang) = {
        let guard = state.inner.read().await;
        (model_for(&guard, mode), guard.language)
    };
    let goal_urgency = detect_goal_urgency(goal);
    let desktop = mode == AgentMode::Desktop;
    let search = if desktop && !free { parse_search(goal) } else { None };
    let mut exec = GuardedExecutor::new(
        InputController::with_cursor(state.ai_cursor.clone(), initial_virtual),
        RepeatGuard::new(desktop, wants_repetition(goal)),
        search.as_ref().map(|s| s.query.clone()),
        if desktop && !free { scroll_direction(goal) } else { None },
    );
    exec.open_files = desktop && !only_selects(goal);
    let _cools = crate::ollama::CoolsDown;
    let mut nudged = false;
    // What was tried and whether it did anything
    let mut trace: Vec<String> = Vec::new();
    let mut history: Vec<String> = Vec::new();
    if let Some(before) = ctx.chain.as_ref().filter(|c| !c.is_empty()) {
        history.push(format!("Earlier, already finished (do NOT repeat): {before}"));
    }

    // The same command was done before from here: the same way again, with a look before and after every press
    let (mut trail, mut midway) = (crate::ways::Notes::default(), false);
    if desktop && pending_audio_wav.is_none() {
        match known_way(state, my_gen, goal).await {
            Went::None => {}
            Went::Cancelled => return false,
            Went::Whole => {
                if !crate::danger::is_held() {
                    answer(state, init_lang, "تم.".into(), "Done.".into()).await;
                }
                return true;
            }
            Went::Part(done, why, gone) => {
                history.push(told(&done, &why));
                midway = true;
                // One notice in the way does not make the old way a bad one
                trail = if gone { crate::ways::Notes::after(done) } else { crate::ways::Notes::not_kept() };
            }
        }
    }

    if desktop && !free && !midway && state.config.fast_commands && pending_audio_wav.is_none() {
        match try_direct(state, my_gen, goal, init_lang, goal_urgency, &mut exec, ctx.chain.is_some()).await {
            Direct::Finished(ok) => return ok,
            Direct::Unconfirmed => {
                history.push("Step 0: tried a direct shortcut, result not confirmed".to_string());
            }
            Direct::Missing(name) => {
                say_missing(state, init_lang, &name).await;
                return true;
            }
            Direct::NotHandled if crate::intent::unknown_word(goal) => {
                ask_to_teach(state, goal).await;
                return false;
            }
            Direct::NotHandled => {}
        }
    }

    // Looking for a button, the model sometimes opened another video instead
    if desktop && !free && pending_audio_wav.is_none() && crate::page::names_button(goal) {
        let windows = read_windows_within(2, Duration::from_millis(600), Duration::from_millis(1500)).await;
        exec.avoid = windows.iter().flat_map(|w| crate::target::videos_and_shorts(&w.items)).map(|i| i.rect).collect();
    }

    // Ensure only the active model is resident in VRAM/RAM before running

    // The size every other request has: with its own one Ollama loaded the model again, and once more for the next request
    let plan_ctx = {
        let size = state.ctx_beside_live(state.inner.read().await.kv_cache_tokens);
        if size == 0 { 4096 } else { crate::llama_rt::size(size) }
    };
    let use_llama_rt = state.live_acts() || (pending_audio_wav.is_some() && state.llama_mode_flag.load(Ordering::Relaxed));
    if !use_llama_rt {
        let _ = state.ollama.unload_all_except(Some(&init_model)).await;
    }

    let no_model = {
        let guard = state.inner.read().await;
        guard.ollama_ok && guard.available_models.is_empty()
    };
    if no_model && !use_llama_rt {
        let msg = match init_lang {
            Language::Ar => "ما فيه موديل محمّل. افتح صفحة الموديلات في SkyRust وحمّل واحد.",
            Language::En => "No model is installed. Open the Models page in SkyRust and download one.",
        };
        state.push_log("warn", msg).await;
        state.inner.write().await.last_reply = msg.to_string();
        state.present_reply(msg, init_lang).await;
        return false;
    }

    // Parallel Task Planning (Skydive-style): plan sub-steps in the background while Step 1 starts immediately!
    let memory_ctx = state.recall(goal, mode).await;
    if mode == AgentMode::Desktop && !free && !use_llama_rt && ctx.chain.is_none() {
        let st_plan = state.clone();
        let plan_model = init_model.clone();
        let plan_goal = goal.to_string();
        let plan_mem = memory_ctx.clone();
        tokio::spawn(async move {
            let steps_list = st_plan
                .ollama
                .plan_task(&plan_model, init_lang, &plan_goal, &plan_mem, plan_ctx)
                .await
                .unwrap_or_else(|_| vec![plan_goal.clone()]);
            if st_plan.task_gen.load(Ordering::SeqCst) != my_gen {
                return;
            }
            let plan_steps: Vec<PlanStep> = steps_list
                .into_iter()
                .enumerate()
                .map(|(idx, title)| PlanStep {
                    title,
                    status: if idx == 0 {
                        "in_progress".to_string()
                    } else {
                        "pending".to_string()
                    },
                })
                .collect();
            let count = plan_steps.len();
            st_plan.inner.write().await.plan_steps = plan_steps;
            if count > 1 {
                st_plan
                    .push_log("info", format!("📋 تم تقسيم المهمة إلى {count} خطوات مرتّبة (بالتوازي)."))
                    .await;
            }
        });
    }

    // Enable continuous background vision capture for instant ~0ms frame grabs
    let (init_w, init_h, init_q) = state.capture_params(mode).await;
    state.live_vision.configure(
        mode != AgentMode::Ask,
        init_w,
        init_h,
        init_q,
        mode == AgentMode::Game,
        false,
    );

    let mut completed_cleanly = false;
    // Told from the very first step: the model otherwise tends to click the box and stop there
    let mut warning: Option<String> = search.as_ref().map(|s| search_note(&s.query));
    let mut blocked_streak = 0u32;
    let mut no_effect_streak = 0u32;
    let mut empty_action_streak: u32 = 0;
    let mut model_errors = 0u32;
    let mut last_signature: Option<Vec<u8>> = None;
    let mut game_idle = 0u32;
    // Steering moves in a row that did nothing
    let (mut steered, mut dead_steering, mut steering_works) = (false, 0u32, false);
    let mut acted_at: Option<Instant> = None;
    let mut last_actions: Vec<Action> = Vec::new();
    crate::ollama::set_game_goal(goal);
    crate::ollama::ban_in_game(None);
    crate::ollama::set_game_heat(0);
    let mut stubborn = 0u32;
    let mut menu_tries = 0u32;
    let (mut same_move, mut same_count): (Option<Action>, u32) = (None, 0);
    let _view = (mode == AgentMode::Game).then_some(crate::games::ViewGuard);
    let mut looked_for_game: Option<Instant> = None;
    let (mut game_name, mut game) = (String::new(), crate::games::Game::default());
    let mut dead_since: Vec<(Instant, (i32, i32))> = Vec::new();
    let game_started = Instant::now();
    let mut last_spoken = String::new();
    // A guessed place whose click did nothing, and how often another one is looked for near it
    let (mut missed_at, mut looks_left): (Option<(i32, i32)>, u32) = (None, 2);
    const VOICE_PLACEHOLDER: &str = "Follow the user's spoken audio command.";
    let mut active_goal = goal.to_string();

    'steps: for step in 1..=max_steps {
        if state.stop_flag.load(Ordering::Relaxed)
            || state.task_gen.load(Ordering::SeqCst) != my_gen
        {
            break;
        }
        // What cannot be taken back is asked about at the end of the whole command
        if crate::danger::is_held() {
            break;
        }

        if ctx.deadline.is_some_and(|end| Instant::now() >= end) {
            completed_cleanly = true;
            let min = (game_started.elapsed().as_secs_f32() / 60.0).max(0.1);
            let (ar, en) = (format!("خلص الوقت، لعبت {min:.1} دقيقة."), format!("Time is up, I played for {min:.1} minutes."));
            answer(state, init_lang, ar, en).await;
            break;
        }

        if mode == AgentMode::Desktop
            && state.config.enable_failsafe_corner
            && is_mouse_in_failsafe_corner()
        {
            exec.controller.release_all_keys();
            state
                .emergency_stop("تحرك الماوس إلى الزاوية العلوية اليسرى (أمان)")
                .await;
            return false;
        }

        let step_start = Instant::now();
        // Read resolution & FPS settings live on each step so UI changes apply immediately
        let (target_w, target_h, quality) = state.capture_params(mode).await;
        let (target_fps, req_frames, step_model) = {
            let guard = state.inner.read().await;
            (
                guard.target_fps.clamp(0.2, 60.0),
                guard.frames_per_step.clamp(1, 6),
                model_for(&guard, mode),
            )
        };
        let omni_video = is_omni_video_model(&step_model) && mode != AgentMode::Ask;
        let burst_count = if mode == AgentMode::Ask {
            1
        } else if omni_video {
            req_frames.clamp(2, 6)
        } else {
            req_frames
        };
        let burst_interval_ms = (1000.0 / target_fps).clamp(16.0, 800.0) as u64;
        // Allow for timer jitter, otherwise every second frame is skipped at high rates
        let clip_gap_ms = (1000.0 / target_fps * 0.9).clamp(14.0, 500.0) as u128;
        state.live_vision.set_fps(target_fps);

        if step == 1 && omni_video {
            state
                .push_log(
                    "info",
                    format!("🎬 وضع بث الفيديو المباشر ({target_fps:.0} FPS / {burst_count} إطار) مفعّل للموديل {step_model}"),
                )
                .await;
        }

        // Keep background live vision buffer aligned with live resolution settings
        // The game was minimised or the user went to another window: keys would land there
        if let Some(w) = exec.only_window.filter(|w| mode == AgentMode::Game && !crate::uia::is_in_front(*w)) {
            exec.controller.release_all_keys();
            state.push_log("info", "⏸️ اللعبة مو قدامي، أنتظر لين ترجع لها.").await;
            while crate::uia::window_exists(w) && !crate::uia::is_in_front(w) {
                if is_cancelled(state, my_gen) {
                    break 'steps;
                }
                if ctx.deadline.is_some_and(|end| Instant::now() >= end) {
                    continue 'steps;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            exec.only_window = None;
            (looked_for_game, last_signature, acted_at) = (None, None, None);
            tokio::time::sleep(Duration::from_millis(400)).await;
            continue;
        }
        if mode == AgentMode::Game && exec.only_window.is_none() {
            exec.only_window = tokio::task::spawn_blocking(front_window).await.ok().flatten().map(|w| w.0);
        }
        if mode == AgentMode::Game && looked_for_game.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            let first = looked_for_game.is_none() || game_name.is_empty();
            looked_for_game = Some(Instant::now());
            let look = tokio::task::spawn_blocking(move || crate::uia::game_page(first));
            // The browser answers the first question slowly, and a click before that hits another game
            let patience = Duration::from_millis(if step > 1 { 1500 } else { 4000 });
            let mut page = tokio::time::timeout(patience, look).await.ok().and_then(|r| r.ok()).flatten();
            // While a game loads, the only things to click would be adverts and other games
            for _ in 0..5 {
                if step > 1 || is_cancelled(state, my_gen) || matches!(&page, Some((_, Some(_), _))) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(600)).await;
                let look = tokio::task::spawn_blocking(|| crate::uia::game_page(true));
                page = tokio::time::timeout(Duration::from_millis(1500), look).await.ok().and_then(|r| r.ok()).flatten();
            }
            let (title, area, mut text) = page.unwrap_or_default();
            let name = if area.is_some() { crate::games::name_of(&title) } else { String::new() };
            if area.is_none() && !game_name.is_empty() && crate::games::name_of(&title) == game_name && crate::uia::front_is_browser() {
                state.push_log("info", "🎮 الصفحة نزلت عن اللعبة، أرجع لها.").await;
                let st = state.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let up = Action::Hotkey { keys: vec!["ctrl".into(), "home".into()] };
                    let profile = MotionProfile { is_game: true, urgency: Urgency::Normal, speed: Default::default(), is_precision: false };
                    InputController::new().execute(&up, profile, &st.stop_flag);
                })
                .await;
                tokio::time::sleep(Duration::from_millis(500)).await;
                looked_for_game = None;
                last_signature = None;
                continue;
            }
            if area != crate::games::view() {
                crate::games::set_view(area);
                last_signature = None;
                dead_since.clear();
                if let Some(a) = area {
                    state.push_log("info", format!("🎮 أركز على اللعبة: {name} ({}x{})", a[2] - a[0], a[3] - a[1])).await;
                }
            }
            if !first {
                crate::games::save(&game_name, &game);
            }
            if !name.is_empty() && name != game_name {
                game = crate::games::load(&name);
                game.plays += 1;
                if text.is_empty() {
                    let look = tokio::task::spawn_blocking(|| crate::uia::game_page(true));
                    text = tokio::time::timeout(Duration::from_millis(1500), look).await.ok().and_then(|r| r.ok()).flatten().unwrap_or_default().2;
                }
                if let Some(how) = crate::games::how_to_play(&text) {
                    state.push_log("info", format!("📖 قريت طريقة اللعب: {how}")).await;
                    game.how = how;
                }
                crate::games::save(&name, &game);
                game_name = name;
            }
        }
        // The cross at the pointer covers small games and looks like a piece on the board
        let draw_cursor = mode == AgentMode::Game && crate::games::view().is_none();
        // Models point better without a coordinate ruler drawn over the picture (measured)
        let draw_grid = false;
        state.live_vision.configure(
            mode != AgentMode::Ask,
            target_w,
            target_h,
            quality,
            draw_cursor,
            draw_grid,
        );

        // In a game the picture must already show the last move
        if let Some(t) = acted_at.take() {
            let feed = state.live_vision.clone();
            let _ = tokio::task::spawn_blocking(move || feed.wait_newer_than(t + Duration::from_millis(30))).await;
        }
        // 1. Screen capture: prefer rolling clip from LiveFrameBuffer (~0ms wait!)
        let mut frames_b64: Vec<String> = Vec::with_capacity(burst_count);
        let mut last_frame = None;
        if (omni_video || burst_count > 1) && mode != AgentMode::Ask {
            let clip = state
                .live_vision
                .recent_clip(burst_count, clip_gap_ms, crate::screen::CLIP_MAX_AGE_MS, target_w, target_h);
            if let Some(newest) = clip.last() {
                if newest.captured_at.elapsed().as_millis() <= 250 {
                    for mut f in clip {
                        f.capture_ms = 0;
                        frames_b64.push(f.base64.clone());
                        last_frame = Some(f);
                    }
                }
            }
        }
        if frames_b64.is_empty() {
            for f_idx in 0..burst_count {
                if state.stop_flag.load(Ordering::Relaxed)
                    || state.task_gen.load(Ordering::SeqCst) != my_gen
                {
                    break;
                }
                let cached = if f_idx == 0 && mode != AgentMode::Ask {
                    state.live_vision.latest_fresh(180, target_w, target_h)
                } else {
                    None
                };
                let f = if let Some(mut cf) = cached {
                    cf.capture_ms = 0; // grabbed instantly from live background feed!
                    cf
                } else {
                    match tokio::task::spawn_blocking(move || {
                        capture_jpeg_with_grid(target_w, target_h, quality, draw_cursor, draw_grid)
                    })
                    .await
                    {
                        Ok(Ok(f)) => f,
                        Ok(Err(e)) => {
                            state
                                .push_log("error", format!("خطأ في التقاط الشاشة: {e}"))
                                .await;
                            state.live_vision.configure(false, target_w, target_h, quality, false, false);
                            return false;
                        }
                        Err(e) => {
                            state
                                .push_log("error", format!("خطأ داخلي في الالتقاط: {e}"))
                                .await;
                            state.live_vision.configure(false, target_w, target_h, quality, false, false);
                            return false;
                        }
                    }
                };
                frames_b64.push(f.base64.clone());
                last_frame = Some(f);
                if f_idx + 1 < burst_count {
                    tokio::time::sleep(Duration::from_millis(burst_interval_ms)).await;
                }
            }
        }
        let frame = match last_frame {
            Some(f) => f,
            None => break,
        };

        if let (AgentMode::Desktop, [only]) = (mode, frames_b64.as_mut_slice()) {
            if let Some(known) = studied(&frame, false).filter(|_| crate::fit::clicks(&step_model) != crate::fit::Keeps::No) {
                *only = known;
            }
        }

        exec.guard.begin_step(step);

        // While playing, tell the model whether its last move did anything
        if mode == AgentMode::Game {
            if let (Some(before), Some(last)) = (&last_signature, history.last_mut()) {
                let change = changed_percent(before, &frame.signature);
                let moved = change >= 0.1;
                game.record(&last_actions, moved);
                // Glowing boards and confetti always move a little: the same move over and over with
                // hardly any change counts as one that does nothing
                let same = match (last_actions.as_slice(), &same_move) {
                    ([Action::Click { x, y }], Some(Action::Click { x: a, y: b })) => (x - a).abs() <= 25 && (y - b).abs() <= 25,
                    ([Action::KeyHold { key, .. }], Some(Action::KeyHold { key: k, .. })) => key == k,
                    _ => false,
                };
                same_count = if same && change < 4.0 { same_count + 1 } else { 0 };
                same_move = last_actions.first().cloned();
                let limit = if matches!(same_move, Some(Action::Click { .. })) { 1 } else { 3 };
                let futile = same_count >= limit;
                if futile {
                    same_count = 0;
                    if matches!(same_move, Some(Action::KeyHold { .. })) {
                        warning = Some("WARNING: this key does nothing any more. The level is probably over: click the Next, Continue, Retry or Play button.".to_string());
                    }
                }
                let moved = moved && !futile;
                // Another screen or level: every place may work again
                if change > 25.0 {
                    dead_since.clear();
                } else if let (false, [Action::Click { x, y }]) = (moved, last_actions.as_slice()) {
                    dead_since.push((Instant::now(), (*x, *y)));
                }
                last.push_str(if moved { " -> screen changed" } else { " -> NO visible change" });
                game_idle = if moved { 0 } else { game_idle + 1 };
                if steered {
                    steering_works |= moved;
                    dead_steering = if moved { 0 } else { dead_steering + 1 };
                }
                // Small models repeat a blocked move forever: take it away until something changes
                if moved {
                    crate::ollama::ban_in_game(None);
                } else {
                    crate::ollama::ban_in_game(Some(&last_actions));
                }
                if game_idle > 0 && game_idle % 2 == 0 && press_start_button(state, my_gen).await {
                    history.push("Clicked the start button".to_string());
                    crate::ollama::ban_in_game(None);
                    dead_steering = 0;
                    game_idle = 0;
                    last_signature = None;
                    acted_at = Some(Instant::now());
                    continue;
                }
                if dead_steering >= 2 && !steering_works {
                    crate::ollama::ban_in_game(None);
                    dead_steering = 0;
                    exec.other_move_keys = !exec.other_move_keys;
                    state.push_log("info", "🎮 اللعبة ما تستجيب لأزرار الحركة، أجرب الثانية (WASD / الأسهم).").await;
                }
            }
            last_signature = Some(frame.signature.clone());
            if game_idle >= 3 {
                game_idle = 0;
                warning = Some(
                    "WARNING: the game did not react to your last moves. Do something else now: click a Start, Play, Continue or Restart button if one is visible, otherwise click the middle of the game to focus it, or use other keys."
                        .to_string(),
                );
            }
        }
        {
            let mut guard = state.inner.write().await;
            guard.latest_jpeg = frame.jpeg_bytes.clone();
            guard.telemetry.capture_ms = frame.capture_ms;
        }

        // 2. Ask Ollama VLM
        let (model, lang, cursor_speed, current_substep) = {
            let guard = state.inner.read().await;
            let sub = guard
                .plan_steps
                .iter()
                .find(|s| s.status == "in_progress")
                .map(|s| s.title.clone());
            (model_for(&guard, mode), guard.language, guard.cursor_speed, sub)
        };
        let mut memory_ctx = state.recall(&active_goal, mode).await;
        if free {
            let did = done_lately(2);
            if !did.is_empty() {
                memory_ctx.push_str(&format!("\nWhat you did for the requests before this one:\n{did}"));
            }
            let talk = state.talk.lock().unwrap();
            let said = crate::history::talk(talk.iter().filter(|t| t.0.elapsed() < Duration::from_secs(15 * 60)).map(|t| (t.1.as_str(), t.2.as_str())), 6);
            if !said.is_empty() {
                memory_ctx.push_str(&format!("\nThe conversation until now, oldest first:\n{said}"));
            }
        }
        if mode == AgentMode::Game {
            dead_since.retain(|d| d.0.elapsed() < Duration::from_secs(12));
            exec.dead_spots = dead_since.iter().map(|d| d.1).collect();
            memory_ctx = format!("{}{memory_ctx}", game.hint());
            if !exec.dead_spots.is_empty() && warning.is_none() {
                let spots: Vec<String> = exec.dead_spots.iter().map(|d| format!("({},{})", d.0, d.1)).collect();
                warning = Some(format!("Clicks at {} do nothing. Click a DIFFERENT place or use a key.", spots.join(" ")));
            }
        }
        // Without a pointer on the screen the game is played through the camera
        let mut world = mode == AgentMode::Game && crate::input::mouse_is_captured();
        // A pause menu or an open chest: the key that opened it also closes it. LFM3 never found "Back to Game"
        if mode == AgentMode::Game
            && !world
            && menu_tries < 2
            && game_name.contains("Minecraft")
            && !crate::uia::front_is_browser()
            && crate::world::parse_job(&active_goal, None).is_some()
        {
            menu_tries += 1;
            state.push_log("step", "🎮 أطلع من القائمة (Esc).").await;
            let st = state.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let profile = MotionProfile { is_game: true, urgency: Urgency::Normal, speed: Default::default(), is_precision: false };
                InputController::new().execute(&Action::KeyPress { key: "escape".into() }, profile, &st.stop_flag);
                std::thread::sleep(Duration::from_millis(500));
            })
            .await;
            world = crate::input::mouse_is_captured();
        }
        if world {
            menu_tries = 0;
            let lesson = if state.use_memory.load(Ordering::Relaxed) { state.memory.read().await.lesson(&active_goal) } else { None };
            if let Some(job) = crate::world::parse_job(&active_goal, lesson.as_ref().map(|l| l.1.as_str())) {
                *PLAYED.lock().unwrap() = Some((Instant::now(), active_goal.clone()));
                if let Some(ok) = play_world(state, my_gen, &job, &model, ctx.deadline).await {
                    completed_cleanly = ok;
                    break 'steps;
                }
                last_signature = None;
                continue;
            }
        }
        crate::ollama::set_game_world(world);
        if world {
            memory_ctx = format!("{}\n{memory_ctx}", crate::ollama::WORLD_HINT);
        }
        let virtual_now = state.ai_cursor.is_enabled() && mode != AgentMode::Game;
        let cursor_norm = if virtual_now {
            state.ai_cursor.position_norm()
        } else {
            (frame.cursor_x_norm, frame.cursor_y_norm)
        };
        // Exact element positions from Windows, so the model does not have to estimate them
        let mut spots: Vec<crate::history::Spot> = Vec::new();
        let mut places: Vec<[i32; 4]> = Vec::new();
        let mut som_legend: Option<String> = None;
        let mut bare = desktop;
        let elements = if desktop {
            let mut windows =
                read_windows_within(3, Duration::from_millis(300), Duration::from_millis(900))
                    .await
                    .into_iter();
            let here = tokio::task::spawn_blocking(where_now).await.unwrap_or_default();
            let front = windows.next();
            if front.is_none() {
                // Nothing could be read: a press now has no name
                trail.sees(crate::ways::Place::default(), &[]);
            }
            front.and_then(|mut front| {
                trail.sees(here, &front.items);
                bare = crate::reader::wanted(&front.items) && front.unnamed.len() < 3;
                // The PC depends on its Wi-Fi: nothing the model decides may press that switch
                let network = |i: &&crate::uia::UiItem| {
                    let n = i.name.to_lowercase();
                    i.kind == ItemKind::Control && ["wi-fi", "wifi", "airplane mode", "واي فاي", "wi‑fi", "وضع الطيران"].iter().any(|w| n.contains(w))
                };
                exec.avoid.extend(front.items.iter().filter(network).map(|i| i.rect));
                // Set-of-Marks: annotate unlabeled icon controls so the model reads exact centers
                if mode == AgentMode::Desktop
                    && frames_b64.len() == 1
                    && !front.unnamed.is_empty()
                    && (step > 1 || front.items.len() < 8 || studied(&frame, false).is_none())
                {
                    let marked: Vec<_> = front.unnamed.iter().take(18).collect();
                    let rects: Vec<[i32; 4]> = marked.iter().map(|i| i.rect).collect();
                    if let Some((_, b64)) =
                        crate::screen::draw_som_marks(&frame.jpeg_bytes, &rects, frame.monitor, quality)
                    {
                        frames_b64[0] = b64;
                        let parts: Vec<String> = marked
                            .iter()
                            .enumerate()
                            .map(|(idx, i)| {
                                let (cx, cy) = i.center_px();
                                let (nx, ny) =
                                    crate::screen::px_to_norm_in(cx, cy, frame.monitor);
                                let kind_lbl = match i.kind {
                                    ItemKind::Field => "field",
                                    _ => "icon",
                                };
                                format!("#{} {kind_lbl} ({nx},{ny})", idx + 1)
                            })
                            .collect();
                        som_legend = Some(format!(
                            "Unlabeled controls marked with amber numbers on screenshot: {}. Use their exact (x,y) center if clicking them.",
                            parts.join(", ")
                        ));
                    }
                }
                // Desktop icons and files stay reachable beside the front window
                front.items.extend(
                    windows.flat_map(|w| w.items).filter(|i| i.kind == ItemKind::File),
                );
                spots = crate::history::spots_in(&front.items, frame.monitor);
                places = spots.iter().map(|s| s.rect).chain(front.unnamed.iter().map(|i| grid_rect(i.rect, frame.monitor))).collect();
                describe_elements(&active_goal, &front, 40)
            })
        } else {
            None
        };
        let elements = match (elements, som_legend) {
            (Some(e), Some(l)) => Some(format!("{e}\n{l}")),
            (None, Some(l)) => Some(l),
            (e, None) => e,
        };
        // A program that names nothing, like a game or a drawing: Windows reads the words on the picture
        let read = if bare {
            let (jpeg, monitor) = (frame.jpeg_bytes.clone(), frame.monitor);
            tokio::task::spawn_blocking(move || crate::reader::things(&jpeg, monitor)).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        places.extend(read.iter().map(|i| grid_rect(i.rect, frame.monitor)));
        let places = known_places(places.into_iter());
        let elements = match (elements, crate::reader::describe(&read)) {
            (Some(e), Some(r)) => Some(format!("{e}\n{r}")),
            (e, r) => e.or(r),
        };
        // Where the program ends: what lies outside belongs to something else
        let elements = match crate::uia::front_box().filter(|_| desktop) {
            Some((title, [l, t, r, b])) => {
                let edges = format!("The window in front is \"{title:.60}\". It covers x {l} to {r} and y {t} to {b}: click and drag inside it, everything outside belongs to another program.");
                Some(elements.map_or(edges.clone(), |e| format!("{edges}\n{e}")))
            }
            None => elements,
        };
        let notes = match (warning.take(), elements.as_deref()) {
            (Some(w), Some(e)) => Some(format!("{e}\n{w}")),
            (Some(w), None) => Some(w),
            (None, e) => e.map(str::to_string),
        };
        let mut rt_history = history.clone();
        rt_history.extend(elements);
        let step_audio = pending_audio_wav.take();
        let had_audio = step_audio.is_some();
        let kv_cache_tokens = state.ctx_beside_live(state.inner.read().await.kv_cache_tokens);
        let hold_actions = desktop && had_audio && state.config.fast_commands;
        let front_before = if desktop { front_window() } else { None };
        let mut already_executed = false;
        let mut action_ms = 0u128;
        let mut report = ExecReport::default();
        let mut early_barge_break = false;

        let eyes = if desktop && !had_audio && model_errors == 0 && is_single_click(goal) { live_eyes(state).await } else { None };
        // Where neither Windows nor its text recognition knows the place, it is looked at once more, enlarged
        crate::ollama::clear_intent();
        let guesses = desktop && !use_llama_rt && eyes.is_none() && !wants_repetition(goal) && !crate::input::mouse_is_captured();
        exec.aim = (guesses && crate::ollama::detect_model_style(&model) == crate::ollama::ModelStyle::Json)
            .then(|| aim(state, my_gen, model.clone(), active_goal.clone(), places.clone(), kv_cache_tokens));
        let res = 'ask: { if let Some(eyes) = &eyes {
            tokio::select! {
                r = state.ollama.step(
                    eyes, mode, lang, goal, "", None, &history, &frames_b64, cursor_norm, notes.as_deref(), (target_w, target_h), EYES_CTX,
                ) => r,
                _ = wait_cancelled(state, my_gen) => break 'steps,
            }
        } else if use_llama_rt && mode != AgentMode::Ask {
            let (early_tx, mut early_rx) = tokio::sync::mpsc::unbounded_channel::<Action>();
            let early_profile = MotionProfile {
                is_game: mode == AgentMode::Game,
                urgency: goal_urgency.unwrap_or(Urgency::Normal),
                speed: cursor_speed,
                is_precision: false,
            };
            exec.controller.set_virtual_mode(virtual_now);
            let state_for_exec = state.clone();
            let exec_handle = tokio::task::spawn_blocking(move || {
                let mut act_start_opt: Option<Instant> = None;
                while let Some(act) = early_rx.blocking_recv() {
                    if state_for_exec.stop_flag.load(Ordering::Relaxed)
                        || state_for_exec.task_gen.load(Ordering::SeqCst) != my_gen
                    {
                        break;
                    }
                    let _ = act_start_opt.get_or_insert_with(Instant::now);
                    exec.feed(&act, early_profile, &state_for_exec.stop_flag);
                }
                let elapsed = act_start_opt
                    .map(|s| s.elapsed().as_millis())
                    .unwrap_or(0);
                let rep = exec.finish_step();
                (exec, rep, elapsed)
            });

            let llama_res = state
                .llama_omni
                .step_stream(
                    mode,
                    lang,
                    &active_goal,
                    &memory_ctx,
                    &rt_history,
                    &frames_b64,
                    step_audio.as_deref(),
                    cursor_norm,
                    kv_cache_tokens > 0,
                    &state.stop_flag,
                    // A spoken command is first checked against exact targets below
                    (!hold_actions).then_some(&early_tx),
                    (target_w, target_h),
                )
                .await;

            match llama_res {
                Ok((mr, ttft_ms, total_ms, emitted_count)) => {
                    // A field of its own for the spoken words was tried: LFM3-Omni wrote what stands on the screen into it
                    if let Some(q) = crate::page::asked(&mr.thought).filter(|_| hold_actions) {
                        drop(early_tx);
                        (exec, _, _) = exec_handle.await.unwrap();
                        if is_cancelled(state, my_gen) {
                            break 'steps;
                        }
                        state.push_log("user", format!("🗣️ ({total_ms}ms): {q}?")).await;
                        if let Some(what) = crate::page::subject(&q) {
                            state.name_it(&what);
                        }
                        state.live_vision.configure(false, 1280, 720, 85, false, false);
                        return answer_question(state, my_gen, &q).await;
                    }
                    let mut heard = if hold_actions { reported_commands(&mr.thought) } else { Vec::new() };
                    if heard.is_empty() && hold_actions {
                        heard.extend(crate::intent::plain_command(&mr.thought));
                    }
                    if let Some(h) = heard.first_mut() {
                        *h = crate::intent::fix_heard(crate::intent::strip_opening(h));
                    }
                    if !heard.is_empty() {
                        drop(early_tx);
                        (exec, _, _) = exec_handle.await.unwrap();
                        if is_cancelled(state, my_gen) {
                            break 'steps;
                        }
                        // "Press it", heard directly, leans on what was named before too
                        if let Some(meant) = state.resolve_it(&heard[0]) {
                            state.push_log("info", format!("🧠 «{}» تعني: {meant}", heard[0])).await;
                            let named = meant.strip_prefix("click ").filter(|w| w.contains(' ') && crate::page::button(w).is_none());
                            if let Some(what) = named {
                                if let Some(v) = song_on_page(what, false).await {
                                    state.live_vision.configure(false, 1280, 720, 85, false, false);
                                    return open_video(state, my_gen, &v).await;
                                }
                            }
                            heard = vec![meant];
                        } else if matches!(crate::page::refers(&heard[0]), Some(crate::page::It::Press | crate::page::It::Mark)) {
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            answer(state, lang, "وش تقصد بالضبط؟ قل لي اسمه.".into(), "Which one do you mean? Tell me its name.".into()).await;
                            return true;
                        } else if let Some(what) = crate::page::subject(&heard[0]) {
                            state.name_it(&what);
                        }
                        exec.open_files = !heard.iter().any(|h| only_selects(h));
                        active_goal = heard[0].clone();
                        state.inner.write().await.active_goal = heard[0].clone();
                        state
                            .push_log("user", format!("🗣️ ({total_ms}ms): {}", heard[0]))
                            .await;
                        if let Some(ok) = run_words(state, my_gen, &heard[0], None).await {
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            return ok;
                        }
                        if let Some((query, selects)) = crate::intent::parse_line(&heard[0]) {
                            if let Some(ok) = run_line(state, query, selects).await {
                                state.live_vision.configure(false, 1280, 720, 85, false, false);
                                return ok;
                            }
                        }
                        if let Some((what, shape)) = crate::intent::parse_where(&heard[0]) {
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            return run_where(state, my_gen, &what, shape).await;
                        }
                        if is_question(&heard[0]) {
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            return answer_question(state, my_gen, &heard[0]).await;
                        }
                        let steps = plan(&heard[0]);
                        if ctx.chain.is_none() && is_long(&steps) {
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            return run_plan_boxed(state, my_gen, steps).await;
                        }
                        let mut missing = None;
                        for h in &heard {
                            match try_direct(state, my_gen, h, lang, goal_urgency, &mut exec, false).await {
                                Direct::Finished(ok) => {
                                    state.live_vision.configure(false, 1280, 720, 85, false, false);
                                    return ok;
                                }
                                Direct::Unconfirmed => {
                                    missing = None;
                                    break;
                                }
                                Direct::Missing(name) => missing = Some(name),
                                Direct::NotHandled => {}
                            }
                        }
                        if let Some(name) = missing {
                            say_missing(state, lang, &name).await;
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            return true;
                        }
                        // Not a known target: the model's own actions run through the normal path
                        break 'ask Ok((mr, total_ms));
                    }
                    for rem in mr.actions.iter().skip(emitted_count) {
                        let _ = early_tx.send(rem.clone());
                    }
                    drop(early_tx);
                    let (returned, rep, ms) = exec_handle.await.unwrap();
                    exec = returned;
                    report = rep;
                    action_ms = ms;
                    already_executed = true;
                    state
                        .push_log(
                            "info",
                            format!("⚡ Llama RT: TTFT {ttft_ms}ms | total {total_ms}ms"),
                        )
                        .await;
                    Ok((mr, total_ms))
                }
                Err(e) => {
                    drop(early_tx);
                    let (returned, _, _) = exec_handle.await.unwrap();
                    exec = returned;
                    if state.stop_flag.load(Ordering::Relaxed)
                        || state.task_gen.load(Ordering::SeqCst) != my_gen
                    {
                        early_barge_break = true;
                    }
                    Err(e)
                }
            }
        } else if use_llama_rt {
            match state
                .llama_omni
                .step_stream(
                    mode,
                    lang,
                    &active_goal,
                    &memory_ctx,
                    &rt_history,
                    &frames_b64,
                    step_audio.as_deref(),
                    cursor_norm,
                    kv_cache_tokens > 0,
                    &state.stop_flag,
                    None,
                    (target_w, target_h),
                )
                .await
            {
                Ok((mr, ttft_ms, total_ms, _)) => {
                    state
                        .push_log(
                            "info",
                            format!("⚡ Llama RT: TTFT {ttft_ms}ms | total {total_ms}ms"),
                        )
                        .await;
                    Ok((mr, total_ms))
                }
                Err(e) => {
                    if state.stop_flag.load(Ordering::Relaxed)
                        || state.task_gen.load(Ordering::SeqCst) != my_gen
                    {
                        early_barge_break = true;
                    }
                    Err(e)
                }
            }
        } else if mode != AgentMode::Ask
            && crate::ollama::detect_model_style(&model) == crate::ollama::ModelStyle::Json
        {
            // Stream Ollama JSON actions early so pointer moves begin before `speak` finishes.
            let (early_tx, mut early_rx) = tokio::sync::mpsc::unbounded_channel::<Action>();
            let early_profile = MotionProfile {
                is_game: mode == AgentMode::Game,
                urgency: goal_urgency.unwrap_or(Urgency::Normal),
                speed: cursor_speed,
                is_precision: false,
            };
            exec.controller.set_virtual_mode(virtual_now);
            let state_for_exec = state.clone();
            let exec_handle = tokio::task::spawn_blocking(move || {
                let mut act_start_opt: Option<Instant> = None;
                while let Some(act) = early_rx.blocking_recv() {
                    if state_for_exec.stop_flag.load(Ordering::Relaxed)
                        || state_for_exec.task_gen.load(Ordering::SeqCst) != my_gen
                    {
                        break;
                    }
                    let _ = act_start_opt.get_or_insert_with(Instant::now);
                    exec.feed(&act, early_profile, &state_for_exec.stop_flag);
                }
                let elapsed = act_start_opt
                    .map(|s| s.elapsed().as_millis())
                    .unwrap_or(0);
                let rep = exec.finish_step();
                (exec, rep, elapsed)
            });

            let ollama_res = tokio::select! {
                r = state.ollama.step_stream(
                    &model,
                    mode,
                    lang,
                    goal,
                    &memory_ctx,
                    current_substep.as_deref(),
                    &history,
                    &frames_b64,
                    cursor_norm,
                    notes.as_deref(),
                    (target_w, target_h),
                    kv_cache_tokens,
                    Some(&early_tx),
                ) => Some(r),
                _ = wait_cancelled(state, my_gen) => None,
            };

            match ollama_res {
                Some(Ok((mr, llm_ms, emitted_count))) => {
                    for rem in mr.actions.iter().skip(emitted_count) {
                        let _ = early_tx.send(rem.clone());
                    }
                    drop(early_tx);
                    let (returned, rep, ms) = exec_handle.await.unwrap();
                    exec = returned;
                    report = rep;
                    action_ms = ms;
                    already_executed = true;
                    if exec.avoided {
                        state.step_failed.store(true, Ordering::Relaxed);
                        let ar = "ما لقيت هذا الزر في الصفحة، فما ضغطت على شي. جرّب تنزل الصفحة أو قل لي جنب وش.";
                        let en = "I can't find that button on the page, so I clicked nothing. Scroll to it or tell me what it is next to.";
                        answer(state, lang, ar.into(), en.into()).await;
                        return true;
                    }
                    Ok((mr, llm_ms))
                }
                Some(Err(e)) => {
                    drop(early_tx);
                    let (returned, rep, ms) = exec_handle.await.unwrap();
                    exec = returned;
                    if rep.summaries.is_empty() {
                        Err(e)
                    } else {
                        // Part of it is done already: asked again as if nothing had happened, it typed the text twice
                        state.push_log("warn", format!("انقطع رد الموديل بعد ما نفذت: {}", rep.summaries.join(", "))).await;
                        report = rep;
                        action_ms = ms;
                        already_executed = true;
                        let mut half = crate::ollama::parse_model_response("{\"thought\":\"\",\"actions\":[]}").unwrap_or_else(|_| unreachable!("an empty answer can be read"));
                        half.raw_json = "{\"actions\":[{\"type\":\"cut off\"}]}".into();
                        Ok((half, ms))
                    }
                }
                None => {
                    drop(early_tx);
                    let (returned, _, _) = exec_handle.await.unwrap();
                    exec = returned;
                    state.tts.drop_live();
                    break 'steps;
                }
            }
        } else {
            if mode == AgentMode::Ask {
                state.reply_aloud();
            }
            // Dropping the request on stop/new command frees the GPU for the next one
            tokio::select! {
                r = state.ollama.step(
                    &model,
                    mode,
                    lang,
                    goal,
                    &memory_ctx,
                    current_substep.as_deref(),
                    &history,
                    &frames_b64,
                    cursor_norm,
                    notes.as_deref(),
                    (target_w, target_h),
                    kv_cache_tokens,
                ) => r,
                _ = wait_cancelled(state, my_gen) => {
                    state.tts.drop_live();
                    break 'steps;
                }
            }
        } };

        if early_barge_break
            || state.stop_flag.load(Ordering::Relaxed)
            || state.task_gen.load(Ordering::SeqCst) != my_gen
        {
            break;
        }

        let (mut model_resp, llm_ms) = match res {
            Ok(pair) => {
                model_errors = 0;
                pair
            }
            // One unreadable answer is no reason to end a game or a longer task
            Err(e) if model_errors < if mode == AgentMode::Game { 8 } else { 1 } && mode != AgentMode::Ask && !had_audio => {
                model_errors += 1;
                state.push_log("warn", format!("رد غير مفهوم من الموديل، أعيد المحاولة: {e}")).await;
                pause(state, my_gen, Duration::from_millis(300 * model_errors as u64)).await;
                continue;
            }
            Err(e) => {
                let eng = if use_llama_rt { "Llama Omni" } else { "Ollama" };
                state
                    .push_log("error", format!("خطأ في التواصل مع {eng}: {e}"))
                    .await;
                state
                    .speak_if_enabled("تعذر الاتصال بموديل الذكاء الاصطناعي.")
                    .await;
                break;
            }
        };

        // The small voice model narrates its next step ("Click the Close button...") as if talking
        // to the user. Only a plain answer to a question, with no action, is really for them.
        let narrates = desktop && !free && use_llama_rt && (step > 1 || proposes_actions(&model_resp.raw_json));
        if narrates || leaks_prompt(&model_resp.speak) {
            model_resp.speak.clear();
        }
        // It decided to talk only: the answer itself comes as in a conversation, where it does not repeat itself
        let only_talks = free && (step == 1 || nudged && step == 2) && model_resp.actions.is_empty() && !proposes_actions(&model_resp.raw_json);
        // "Closing it for you now", and nothing was done: that is no answer to a request for work
        if only_talks && step == 1 && max_steps > 1 {
            nudged = true;
            state.push_log("info", "🔁 قال بيسويها وما أرسل أي حركة، أطلبها منه مرة ثانية.").await;
            history.push("Step 1: you gave NO action, so nothing happened on the computer. Give the actions that do it now.".to_string());
            continue;
        }
        if only_talks {
            model_resp.speak.clear();
            model_resp.done = true;
        }
        if had_audio && active_goal == VOICE_PLACEHOLDER {
            let inferred = if !model_resp.thought.trim().is_empty() {
                model_resp.thought.trim()
            } else {
                model_resp.speak.trim()
            };
            if !inferred.is_empty() {
                let short: String = inferred.chars().take(160).collect();
                active_goal = short.clone();
                state.inner.write().await.active_goal = short;
            }
        }

        {
            let mut guard = state.inner.write().await;
            guard.telemetry.llm_ms = llm_ms;
            guard.telemetry.steps_done = step;
            if !model_resp.speak.trim().is_empty() {
                guard.last_reply = model_resp.speak.trim().to_string();
            }
        }

        let spoken = model_resp.speak.trim();
        let is_duplicate_reply = !spoken.is_empty() && spoken == last_spoken;
        if !spoken.is_empty() && !is_duplicate_reply {
            last_spoken = spoken.to_string();
            state.push_log("ai", format!("🤖 {spoken}")).await;
            state.present_reply(spoken, lang).await;
        }

        // "I should respond naturally", it thought, and said nothing: then it is asked for the answer itself
        let silent = spoken.is_empty() && model_resp.actions.is_empty() && !proposes_actions(&model_resp.raw_json);
        if desktop && (step == 1 || nudged && step == 2) && silent && model_resp.done && !is_cancelled(state, my_gen) {
            state.live_vision.configure(false, 1280, 720, 85, false, false);
            state.push_log("info", if free { "💬 قرر إنها سوالف، ما ألمس الجهاز." } else { "💬 ما كتب رد، أطلبه منه." }).await;
            return talk_with(state, my_gen, &active_goal, "", free).await;
        }

        // 3. Execute the action batch; repeats are dropped by the guard
        if !already_executed && mode != AgentMode::Ask && !model_resp.actions.is_empty() {
            let actions = model_resp.actions.clone();
            let act_start = Instant::now();
            let effective_urgency = match goal_urgency {
                Some(u) => u,
                None => model_resp.urgency,
            };
            let profile = MotionProfile {
                is_game: mode == AgentMode::Game,
                urgency: effective_urgency,
                speed: cursor_speed,
                is_precision: false,
            };
            exec.controller.set_virtual_mode(virtual_now);
            let state_for_exec = state.clone();
            let (returned, rep) = tokio::task::spawn_blocking(move || {
                for act in &actions {
                    if is_cancelled(&state_for_exec, my_gen) {
                        break;
                    }
                    exec.feed(act, profile, &state_for_exec.stop_flag);
                }
                let rep = exec.finish_step();
                (exec, rep)
            })
            .await
            .unwrap();
            exec = returned;
            report = rep;
            action_ms = act_start.elapsed().as_millis();
            if exec.avoided {
                state.step_failed.store(true, Ordering::Relaxed);
                let ar = "ما لقيت هذا الزر في الصفحة، فما ضغطت على شي. جرّب تنزل الصفحة أو قل لي جنب وش.";
                let en = "I can't find that button on the page, so I clicked nothing. Scroll to it or tell me what it is next to.";
                answer(state, lang, ar.into(), en.into()).await;
                return true;
            }
        }

        let ExecReport {
            last_click,
            summaries,
            ran,
            dropped,
            submitted_search,
            opened_file,
            unfocused_typing,
        } = report;
        if mode == AgentMode::Game {
            stubborn = if summaries.is_empty() && !dropped.is_empty() { stubborn + 1 } else { 0 };
            crate::ollama::set_game_heat(stubborn);
            if stubborn > 0 {
                // Its own old moves are what it keeps repeating
                history.clear();
            }
            model_resp.done = false; // only the user or the clock ends a game
            acted_at = Some(Instant::now());
            last_actions = model_resp.actions.clone();
            steered = model_resp.actions.iter().any(crate::guard::is_move_key);
        }
        if unfocused_typing {
            model_resp.done = false; // nothing was typed, so it cannot be finished
        }
        if desktop && !summaries.is_empty() && summaries.iter().all(|s| s.starts_with("scroll")) && crate::intent::is_single_scroll(&active_goal) {
            model_resp.done = true;
        }

        // 4. See what the actions really did before deciding anything else
        let mut last_diff: Option<f32> = None;
        let mut page_stuck = false;
        if desktop && !summaries.is_empty() {
            let mut change = 0.0;
            // A folder or program window can take longer to appear than a page reaction
            if opened_file.is_some() {
                note_opened_window(state, &front_before).await;
            }
            for _ in 0..if opened_file.is_some() { 3 } else { 1 } {
                change = wait_for_screen(
                    state,
                    my_gen,
                    &frame.signature,
                    (target_w, target_h),
                    Instant::now(),
                )
                .await;
                if change > 0.0 || is_cancelled(state, my_gen) {
                    break;
                }
            }
            // Too little to see on the picture, but the page or program itself says that it is somewhere else now
            if change == 0.0 && front_before.is_some() && front_window() != front_before {
                change = 0.1;
            }
            // A video that plays beside it is no sign that the page went on
            if let Some(up) = only_scrolls(&model_resp.actions).filter(|_| summaries.iter().all(|s| s.starts_with("scroll"))) {
                let before = crate::shift::Grey::read(&frame.jpeg_bytes);
                let moved = match before {
                    Some(b) => page_moved(state, my_gen, b, (target_w, target_h), up).await,
                    None => None,
                };
                match moved {
                    Some(true) => change = change.max(0.1),
                    Some(false) => {
                        change = 0.0;
                        page_stuck = true;
                    }
                    None => {}
                }
            }
            if let Some(up) = only_scrolls(&model_resp.actions).filter(|_| page_stuck && model_resp.done) {
                let (ar, en) = did_not_move(up);
                answer(state, lang, ar, en).await;
            }
            last_diff = Some(change);
            exec.guard.set_effect(change > 0.0);
            trail.did(&ran, change > 0.0 || ran.iter().any(|a| matches!(a, Action::TypeText { .. })));
            no_effect_streak = if change > 0.0 { 0 } else { no_effect_streak + 1 };
            if change > 0.0 {
                (missed_at, looks_left) = (None, 2);
                exec.forget_aims();
            } else if let Some(p) = last_click.filter(|p| !is_known(&places, p.0, p.1)) {
                missed_at = Some(p);
            }
        }

        if let Some((cx, cy)) = last_click {
            if let Some(annotated) = draw_click_marker(&frame.jpeg_bytes, cx, cy) {
                let mut guard = state.inner.write().await;
                guard.latest_jpeg = annotated;
                guard.last_click = Some((cx, cy));
            }
        }

        {
            let mut guard = state.inner.write().await;
            guard.telemetry.action_ms = action_ms;
        }

        let joined = summaries.join(", ");
        let llama_log_name = if use_llama_rt {
            state.inner.read().await.llama_model.clone()
        } else {
            String::new()
        };
        let log_model = if let Some(eyes) = &eyes {
            eyes.as_str()
        } else if use_llama_rt {
            llama_log_name.as_str()
        } else {
            model.as_str()
        };
        state.file_log.log_step(
            step,
            mode.label_ar(),
            log_model,
            frame.capture_ms,
            llm_ms,
            action_ms,
            last_diff,
            &model_resp.raw_json,
            &joined,
            model_resp.done,
        );

        if free && !summaries.is_empty() {
            if let Some(l) = state.last_said.lock().unwrap().as_mut().filter(|l| l.2.len() < 200) {
                l.2 = format!("{} {joined}", l.2).trim().to_string();
            }
        }
        if !summaries.is_empty() {
            empty_action_streak = 0;
            state
                .push_log(
                    "step",
                    format!(
                        "خطوة #{step}: [{joined}] (cap {c}ms | llm {llm_ms}ms | act {action_ms}ms)",
                        c = frame.capture_ms
                    ),
                )
                .await;
            let effect = match last_diff {
                Some(d) if d > 0.0 => " -> screen changed",
                Some(_) => " -> NO visible change",
                None => "",
            };
            trace.push(format!("{}. {:.200} | {joined}{effect}", trace.len() + 1, model_resp.thought.trim()));
            note_did(&format!("because you thought: {}", model_resp.thought.trim()));
            history.push(if desktop {
                crate::history::line(step, &joined, &model_resp.thought, effect, &spots)
            } else {
                format!("Step {step}: {joined}{effect}")
            });
            if history.len() > 8 {
                history.remove(0);
            }
        } else if !dropped.is_empty() {
            history.push(format!("Step {step}: repeat of {} was blocked", unique_join(&dropped)));
        } else {
            empty_action_streak += 1;
            if !model_resp.thought.trim().is_empty() {
                history.push(format!("Step {step}: {}", model_resp.thought.trim()));
            }
            // Conversational auto-finish guard: prevent Desktop loop from repeating chat replies!
            if mode == AgentMode::Desktop && !model_resp.done {
                if !spoken.is_empty() || empty_action_streak >= 2 {
                    {
                        let mut guard = state.inner.write().await;
                        for s in &mut guard.plan_steps {
                            s.status = "done".to_string();
                        }
                    }
                    completed_cleanly = true;
                    state
                        .push_log("info", "✅ اكتمل الرد بدون حاجة لإجراءات إضافية.")
                        .await;
                    break;
                }
            }
        }

        if is_cancelled(state, my_gen) {
            break;
        }

        // "Done" cannot be true when the click changed nothing: look again instead of giving up
        if desktop && last_diff == Some(0.0) && last_click.is_some() {
            model_resp.done = false;
        }

        // "Open file X" is finished once it was opened: a second look only invites extra clicks
        if let Some(name) = opened_file.filter(|_| last_diff > Some(0.0) && summaries.len() == 1) {
            if parse_target(&active_goal).is_some() {
                for s in &mut state.inner.write().await.plan_steps {
                    s.status = "done".to_string();
                }
                completed_cleanly = true;
                if last_spoken.is_empty() {
                    let msg = match lang {
                        Language::Ar => format!("تم فتح: {name}"),
                        Language::En => format!("Opened: {name}"),
                    };
                    state.push_log("ai", format!("🤖 {msg}")).await;
                    state.inner.write().await.last_reply = msg.clone();
                    state.present_reply(&msg, lang).await;
                }
                state.push_log("info", "✅ اكتملت المهمة.").await;
                break;
            }
        }

        // "Open the video with the sword": once a click has opened something, another look only
        // makes a small model open the next thing as well
        if desktop && opens_one_thing(&active_goal) && last_click.is_some() {
            let new_title = front_window() != front_before;
            let enough = if names_video(&active_goal) { 10.0 } else { 30.0 };
            if last_diff > Some(0.0) && (new_title || last_diff >= Some(enough)) {
                for s in &mut state.inner.write().await.plan_steps {
                    s.status = "done".to_string();
                }
                completed_cleanly = true;
                if last_spoken.is_empty() {
                    let title: String = foreground_title().chars().take(60).collect();
                    answer(state, lang, format!("تم الفتح: {title}"), format!("Opened: {title}")).await;
                }
                state.push_log("info", "✅ اكتملت المهمة.").await;
                break;
            }
        }

        // "Click X" is finished after one click that did something: another look means a second click
        if desktop && last_diff > Some(0.0) && is_single_click(&active_goal) {
            if let [one] = summaries.as_slice() {
                if one.starts_with("click(") || one.starts_with("double_click(") {
                    for s in &mut state.inner.write().await.plan_steps {
                        s.status = "done".to_string();
                    }
                    completed_cleanly = true;
                    if last_spoken.is_empty() {
                        answer(state, lang, "تم الضغط.".into(), "Clicked.".into()).await;
                    }
                    state.push_log("info", "✅ اكتملت المهمة.").await;
                    break;
                }
            }
        }

        // A plain search is finished once the window title shows the query: no extra model call
        if submitted_search {
            if let Some(s) = search.as_ref().filter(|s| !s.followup) {
                if wait_for_title(state, my_gen, &s.query, Duration::from_millis(1500)).await {
                    for s in &mut state.inner.write().await.plan_steps {
                        s.status = "done".to_string();
                    }
                    completed_cleanly = true;
                    state.push_log("info", "✅ اكتملت المهمة.").await;
                    break;
                }
            }
        }

        if desktop && !model_resp.done {
            let only_repeats = summaries.is_empty() && !dropped.is_empty();
            blocked_streak = if only_repeats { blocked_streak + 1 } else { 0 };
            if only_repeats {
                state
                    .push_log("info", format!("🔁 تم منع تكرار: [{}]", unique_join(&dropped)))
                    .await;
            }
            if blocked_streak >= 2 && exec.guard.last_step_had_effect() {
                completed_cleanly = true;
                state
                    .push_log("info", "✅ نُفّذ الأمر وتغيرت الشاشة — توقفت بدل تكرار نفس الخطوة.")
                    .await;
                break;
            }
            // A blocked repeat, or a guessed click that did nothing: another place is looked for, closer each time
            let no_use = last_diff == Some(0.0) && last_click.is_some() || only_repeats && !exec.guard.last_step_had_effect();
            if let (true, Some(miss)) = (no_use && looks_left > 0, missed_at) {
                let share = if looks_left == 2 { CLOSER } else { CLOSEST };
                looks_left -= 1;
                let what = if !use_llama_rt && crate::own::of(&model).is_some() { wanted_thing(&active_goal, &model) } else if model_resp.thought.trim().is_empty() { active_goal.clone() } else { format!("{:.240} (the whole request: {active_goal:.200})", model_resp.thought.trim()) };
                let seen = tokio::select! {
                    s = tokio::time::timeout(Duration::from_secs(8), look_closer(state, &model, use_llama_rt, &what, miss, share, kv_cache_tokens)) => s.ok().flatten().flatten(),
                    _ = wait_cancelled(state, my_gen) => break 'steps,
                };
                if let Some(there) = seen.filter(|p| !exec.guard.tried_click(p.0, p.1)) {
                    state.push_log("info", format!("🔍 الضغطة ما سوت شي، قربت أكثر ولقيته في ({},{})", there.0, there.1)).await;
                    let (returned, report, change) = press_instead(state, my_gen, exec, there, &frame.signature, (target_w, target_h)).await;
                    exec = returned;
                    if is_cancelled(state, my_gen) || crate::danger::is_held() {
                        break;
                    }
                    if !report.summaries.is_empty() {
                        exec.guard.set_effect(change > 0.0);
                        trail.did(&report.ran, change > 0.0);
                        let effect = if change > 0.0 { " -> screen changed" } else { " -> NO visible change" };
                        let did = report.summaries.join(", ");
                        trace.push(format!("{}. a closer look at the same thing | {did}{effect}", trace.len() + 1));
                        history.push(format!("Step {step}, after a closer look: {did}{effect}"));
                        if change > 0.0 {
                            (missed_at, looks_left, blocked_streak, no_effect_streak) = (None, 2, 0, 0);
                            crate::ollama::set_game_heat(0);
                            exec.forget_aims();
                            if is_single_click(&active_goal) {
                                completed_cleanly = true;
                                answer(state, lang, "تم الضغط.".into(), "Clicked.".into()).await;
                                state.push_log("info", "✅ اكتملت المهمة.").await;
                                break;
                            }
                            continue;
                        }
                        missed_at = Some(there);
                    }
                }
            }
            // Asked the same way it gives the same answer: each blocked repeat makes the next choice a little freer
            crate::ollama::set_game_heat(blocked_streak.min(2));
            if blocked_streak >= 4 || no_effect_streak >= 4 {
                state.step_failed.store(true, Ordering::Relaxed);
                let msg = match lang {
                    Language::Ar => "ما قدرت أكمل: الضغط ما غيّر شيء على الشاشة. جرّب توضح الأمر أكثر.",
                    Language::En => "I got stuck: my actions are not changing the screen. Please rephrase the command.",
                };
                state.push_log("warn", msg).await;
                state.present_reply(msg, lang).await;
                break;
            }

            let mut notes: Vec<String> = Vec::new();
            if only_repeats {
                notes.push(format!(
                    "WARNING: you already did {}. It was NOT repeated. If the goal is achieved, set \"done\": true. Otherwise do the NEXT different action.",
                    unique_join(&dropped)
                ));
            } else if page_stuck {
                notes.push("WARNING: the page did not move. It may be at its end, or the mouse was not over the part that scrolls. Do not scroll the same way there again.".to_string());
            } else if last_diff == Some(0.0) {
                notes.push("WARNING: the last action changed nothing on screen. Use a different target or method.".to_string());
            }
            if only_repeats && blocked_streak >= 2 || no_effect_streak >= 2 {
                notes.push(OTHER_WAY.to_string());
            }
            if let Some(s) = search.as_ref().filter(|_| !exec.guard.has_typed()) {
                notes.push(search_note(&s.query));
            }
            if !notes.is_empty() {
                let w = notes.join("\n");
                if use_llama_rt {
                    history.push(w.clone());
                }
                warning = Some(w);
            }
        }

        if model_resp.step_done && !model_resp.done {
            let next_title = {
                let mut guard = state.inner.write().await;
                if let Some(pos) = guard.plan_steps.iter().position(|s| s.status == "in_progress") {
                    guard.plan_steps[pos].status = "done".to_string();
                    if pos + 1 < guard.plan_steps.len() {
                        guard.plan_steps[pos + 1].status = "in_progress".to_string();
                        Some(guard.plan_steps[pos + 1].title.clone())
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(nt) = next_title {
                state.push_log("info", format!("➡️ الانتقال للخطوة التالية: {nt}")).await;
            }
        }

        if model_resp.done {
            {
                let mut guard = state.inner.write().await;
                for s in &mut guard.plan_steps {
                    s.status = "done".to_string();
                }
            }
            completed_cleanly = true;
            state.push_log("info", "✅ اكتملت المهمة.").await;
            break;
        }

        if step == max_steps {
            state
                .push_log("warn", "تم الوصول إلى الحد الأقصى للخطوات.")
                .await;
            if desktop {
                let (ar, en) = ("ما قدرت أكمل الأمر، فوقفت بدل ما أضغط عشوائي.", "I could not finish this, so I stopped instead of clicking around.");
                answer(state, lang, ar.into(), en.into()).await;
            }
            break;
        }

        let step_elapsed_ms = step_start.elapsed().as_millis().max(1) as u64;
        let target_period_ms = (1000.0 / target_fps.max(0.2)) as u64;
        let wait_ms = if last_diff.is_some() {
            0 // wait_for_screen already waited exactly as long as needed
        } else if target_fps >= 8.0 {
            target_period_ms.saturating_sub(step_elapsed_ms)
        } else {
            target_period_ms
                .saturating_sub(step_elapsed_ms)
                .max(step_delay_ms.min(target_period_ms))
        };
        let total_ms = step_elapsed_ms + wait_ms;
        let actual_fps = ((1000.0 / total_ms.max(1) as f32) * 10.0).round() / 10.0;
        {
            state.inner.write().await.telemetry.actual_fps = actual_fps;
        }
        if wait_ms > 0 {
            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
        }
    }

    if desktop && completed_cleanly && trace.len() >= 3 && trace.iter().any(|t| t.ends_with("NO visible change")) {
        learn_alone(state, my_gen, goal.to_string(), trace);
    }

    if desktop && completed_cleanly && !crate::danger::is_held() && !is_cancelled(state, my_gen) {
        keep_way(state, my_gen, goal, trail).await;
    }

    crate::ollama::set_game_heat(0);
    exec.aim = None;
    // Stop background live vision capture so idle CPU stays ~0%
    state.live_vision.configure(false, 1280, 720, 85, false, false);

    // Always release any held keys on exit!
    let _ = tokio::task::spawn_blocking(move || {
        exec.controller.release_all_keys();
    })
    .await;

    completed_cleanly
}

/// For a model that is stuck on one click.
const OTHER_WAY: &str = "Clicking there does not work. Do it WITHOUT that click: a keyboard shortcut of this program, tab or the arrow keys and then enter, its menu (alt) or its search box, or scroll to find the thing.";

fn grid_rect(r: [i32; 4], mon: [i32; 4]) -> [i32; 4] {
    let (x0, y0) = crate::screen::px_to_norm_in(r[0], r[1], mon);
    let (x1, y1) = crate::screen::px_to_norm_in(r[2], r[3], mon);
    [x0, y0, x1, y1]
}
/// Clicks a visible Start / Play / Restart button of the game in front, if Windows knows of one.
pub(super) async fn press_start_button(state: &Arc<AppState>, my_gen: u64) -> bool {
    let windows = read_windows_within(1, Duration::from_millis(300), Duration::from_millis(600)).await;
    let Some(item) = windows.first().and_then(|w| w.items.iter().find(|i| i.kind == ItemKind::Control && crate::intent::starts_game(&i.name)))
    else {
        return false;
    };
    if is_cancelled(state, my_gen) {
        return false;
    }
    let (x, y) = item.center_norm();
    state.push_log("step", format!("🎮 ضغط زر البداية: {}", item.name)).await;
    let st = state.clone();
    let profile = MotionProfile { is_game: true, urgency: Urgency::Normal, speed: state.inner.read().await.cursor_speed, is_precision: false };
    let _ = tokio::task::spawn_blocking(move || {
        InputController::new().execute(&Action::Click { x, y }, profile, &st.stop_flag);
    })
    .await;
    true
}

pub(super) fn detect_goal_urgency(goal: &str) -> Option<Urgency> {
    let g = goal.to_lowercase();
    if [
        "بسرعة", "بسرعه", "سريع", "عاجل", "بسرعة فائقة", "fast", "quick", "hurry", "asap",
        "urgent", "rush",
    ]
    .iter()
    .any(|w| g.contains(w))
    {
        return Some(Urgency::Urgent);
    }
    if ["بهدوء", "بدقة", "شوي شوي", "على مهلك", "careful", "slowly", "precise"]
        .iter()
        .any(|w| g.contains(w))
    {
        return Some(Urgency::Careful);
    }
    None
}
