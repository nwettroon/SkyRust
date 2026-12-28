//! Doing what was understood.

use super::*;

/// Does what was understood. `None`: the usual way goes on.
pub(super) async fn carry_out(state: &Arc<AppState>, my_gen: u64, game: bool, goal: &str, before: (u64, String), mut acts: Vec<crate::brain::Act>) -> Option<bool> {
    // "Send him a message": to whom is not said, so it is written and the user looks at it before it goes out
    let sends = acts.len() > 1 && acts.last().is_some_and(|a| a.what == "press" && a.text.eq_ignore_ascii_case("enter")) && acts[acts.len() - 2].what == "type" && crate::message::may_send(goal);
    if !sends {
        return Box::pin(carry_out_all(state, my_gen, game, goal, before, acts)).await;
    }
    acts.pop();
    let words = acts.last().map(|a| a.text.clone()).unwrap_or_default();
    let ok = Box::pin(carry_out_all(state, my_gen, game, goal, before, acts)).await;
    if ok == Some(true) && !has_question(state) {
        if let Some(w) = front_window() {
            *UNSENT.lock().unwrap() = Some(Unsent { at: Instant::now(), message: crate::message::Message { words, ..Default::default() }, written: Some(w.0) });
            answer(state, state.language().await, "كتبتها وما أرسلتها. تأكد من الشخص، وقل «ارسلها».".into(), "I wrote it but did not send it. Check who it is for, then say: send it.".into()).await;
        }
    }
    ok
}

pub(super) async fn carry_out_all(state: &Arc<AppState>, my_gen: u64, game: bool, goal: &str, before: (u64, String), acts: Vec<crate::brain::Act>) -> Option<bool> {
    use crate::brain::{self, Run};
    let list: Vec<String> = acts.iter().map(|a| format!("{} {}", a.what, a.text).trim().to_string()).collect();
    let runs: Vec<Run> = acts.iter().map(brain::run).collect::<Option<_>>()?;
    let tasks = runs.iter().any(|r| matches!(r, Run::Task(_)));
    if tasks && crate::chores::cuts_network(goal) {
        return Some(run_system(state, state.language().await, crate::system::Request::WifiOff).await);
    }
    // The whole sentence tells the model more than the shortened one
    if !game && matches!(runs.as_slice(), [Run::Task(_)]) {
        return None;
    }
    if !game && locked_game().is_some() && acts.iter().any(|a| ["open_app", "open_site", "look_up", "new_tab", "switch_tab", "reopen_tab"].contains(&a.what.as_str()) || a.what.starts_with("search_")) {
        say_locked(state).await;
        return Some(false);
    }
    if let [only] = acts.as_slice() {
        if let Some(folder) = folder_act(only) {
            return Some(open_folder(state, folder).await);
        }
        if only.what == "click" && !game {
            if let Some(ok) = Box::pin(song_clicked(state, my_gen, &only.text)).await {
                return Some(ok);
            }
        }
        if ["click", "open_app"].contains(&only.what.as_str()) && near_folder(state, &only.text).await {
            return Some(true);
        }
    }
    let only_answers = runs.iter().all(|r| matches!(r, Run::Talk | Run::Screen | Run::LookUp(_)));
    // "What did I just ask you?" in the middle of a chat is not about the picture on the screen
    let chatting = state.talk.lock().unwrap().back().is_some_and(|t| t.0.elapsed() < Duration::from_secs(180));
    let past = crate::intent::words(goal).iter().any(|w| {
        matches!(
            w.norm.as_str(),
            "said" | "say" | "asked" | "ask" | "told" | "tell" | "remember" | "before" | "earlier"
                | "قلت" | "قلته" | "قلنا" | "سالت" | "سالتك" | "سالته" | "طلبت" | "تتذكر" | "تذكر" | "قبل"
        )
    });
    // In a game its own words stay with the game, and an unknown single word is asked about
    // "Now dogs" after a search for cats is no unknown word: the model linked it to that search
    let searched = |e: &(Instant, String, String)| {
        e.2.starts_with("search_") || crate::intent::words(&e.1).iter().any(|w| matches!(w.norm.as_str(), "search" | "google" | "ابحث" | "دور"))
    };
    let linked = !game && acts[0].what.starts_with("search_") && EARLIER.lock().unwrap().as_ref().is_some_and(|e| e.0.elapsed() < Duration::from_secs(180) && searched(e));
    let opens = matches!(acts[0].what.as_str(), "open_app" | "open_site");
    if !only_answers && (game || crate::intent::unknown_word(goal) && !linked && !opens && !matches!(runs.as_slice(), [Run::Chore(_, Some(_))])) {
        return None;
    }
    let eyes = state.eyes.load(Ordering::Relaxed);
    // The user wants the model to look for itself
    if eyes == EYES_PICTURE && matches!((runs.as_slice(), acts[0].what.as_str()), ([_], "click")) {
        return None;
    }
    // The taskbar is known without asking the model about the window in front
    if eyes != EYES_PICTURE && !game && runs.len() == 1 && acts[0].what == "click" && on_the_taskbar(goal).await.is_some() {
        return Some(run_step(state, my_gen, &Step { text: goal.to_string(), ..Default::default() }, String::new()).await);
    }
    // One thing to click that is there by name. "The students button" alone was left to guessing
    if let (Some(Run::Words(text)), "click", 1) = (runs.first(), acts[0].what.as_str(), runs.len()) {
        if let Some(target @ crate::target::Target::Named { .. }) = parse_target(text) {
            state.note_click(text);
            let windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
            let named = match find_target(&target, &windows) {
                Some(Found::Click { label, .. } | Found::Covered { label, .. }) => says_name(goal, &label),
                found => found.is_some(),
            };
            if named {
                return Some(run_step(state, my_gen, &Step { text: text.clone(), ..Default::default() }, String::new()).await);
            }
        }
    }
    // Not there under the user's words: the model looks at the screen and says what it is called there.
    // "I want to give money" is the link "Donate": 2 s instead of 15 s of trying.
    if runs.len() == 1 && !game && (acts[0].what == "click" || !linked && may_be_here(goal, &acts[0].what)) {
        if let Some(item) = thing_on_screen(state, my_gen, goal, acts[0].what != "click").await {
            if item.kind == ItemKind::Slider {
                if let Some(ok) = slide(state, my_gen, goal, &item).await {
                    return Some(ok);
                }
            } else if acts[0].what == "click" && !fits_click(state, my_gen, &acts[0].text, goal, &item).await {
                if is_cancelled(state, my_gen) {
                    return Some(false);
                }
                // A picture or a drawing has no name in Windows: for "the red circle" it offered Minimize
                if eyes != EYES_NAMES && is_there(state, my_gen, &acts[0].text).await {
                    return None;
                }
                state.step_failed.store(true, Ordering::Relaxed);
                ask_pick(state, state.language().await, Pick { items: vec![item], at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
                return Some(true);
            }
            return Some(run_act(state, my_gen, goal, Run::Do(vec![crate::target::click_action(&item)]), String::new()).await);
        }
    }
    if runs.len() == 1 && !game && acts[0].what == "click" && crate::uia::robot_check() {
        answer(state, state.language().await, ROBOT.0.into(), ROBOT.1.into()).await;
        return Some(false);
    }
    // Nothing on the screen is called so: something of a similar name is still better than guessing
    if let (Some(Run::Words(text)), "click", 1) = (runs.first(), acts[0].what.as_str(), runs.len()) {
        if let Some(target @ crate::target::Target::Named { .. }) = parse_target(text) {
            let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
            if find_target(&target, &windows).is_some() && !is_cancelled(state, my_gen) {
                return Some(run_step(state, my_gen, &Step { text: text.clone(), ..Default::default() }, String::new()).await);
            }
        }
    }
    if eyes == EYES_NAMES && !game && runs.len() == 1 && acts[0].what == "click" {
        let lang = state.language().await;
        let ar = "ما لقيته بين أسماء الأزرار اللي يعطيها ويندوز. من الإعدادات خل قراءة الشاشة «تلقائي» عشان أدور بالصورة.";
        answer(state, lang, ar.into(), "It is not among the names Windows gives me. Set screen reading to automatic and I will look at the picture too.".into()).await;
        return Some(false);
    }
    if runs.len() == 1 && !game && acts[0].what == "click" && !is_there(state, my_gen, &acts[0].text).await {
        if !is_cancelled(state, my_gen) {
            say_not_there(state, &acts[0].text).await;
        }
        return Some(false);
    }
    // "Continue playing" went on with the steps for the desktop: it dragged and clicked, and never pressed a key of the game
    let last = PLAYED.lock().unwrap().clone().filter(|p| p.0.elapsed() < Duration::from_secs(30 * 60)).map(|p| p.1);
    // It was also taken for a video that shall go on, in the middle of a game
    let on_with_game = matches!(runs.as_slice(), [Run::Game]) || acts.len() == 1 && acts[0].what == "play" && last.is_some() && crate::mend::only_plays_on(goal);
    if on_with_game && !game {
        if stands_in_game(state, &acts[0].text).await {
            let what = last.filter(|l| crate::mend::only_plays_on(goal) && !crate::mend::only_plays_on(l)).unwrap_or_else(|| goal.to_string());
            return Some(run_act(state, my_gen, &what, Run::Game, String::new()).await);
        }
    }
    // One thing to click: the whole sentence tells the model more than the shortened one
    if matches!((runs.as_slice(), acts[0].what.as_str()), ([_], "click" | "play_game")) {
        return None;
    }
    if only_answers {
        // "Again" still means the last real command
        *state.last_goal.lock().unwrap() = before.clone();
        return Some(match &runs[0] {
            // Looking is the rule: from the talk alone it claimed there was no such button
            Run::Screen if !(past && chatting) => {
                if crate::page::subject(goal).is_none() && !acts[0].text.is_empty() {
                    state.name_it(&acts[0].text);
                }
                let ok = answer_question(state, my_gen, goal).await;
                let reply = state.inner.read().await.last_reply.clone();
                let mut talk = state.talk.lock().unwrap();
                talk.push_back((Instant::now(), goal.to_string(), reply));
                while talk.len() > 6 {
                    talk.pop_front();
                }
                ok
            }
            Run::LookUp(_) => run_act(state, my_gen, goal, runs.into_iter().next()?, String::new()).await,
            _ => chat(state, my_gen, goal, &before.1).await,
        });
    }
    state.long_gen.store(if runs.len() > 1 { my_gen } else { 0 }, Ordering::SeqCst);
    let lang = state.language().await;
    let n = runs.len();
    let mut finished: Vec<String> = Vec::new();
    let mut missed: Vec<String> = Vec::new();
    REST.store(false, Ordering::SeqCst);
    for (i, (run, what)) in runs.into_iter().zip(&list).enumerate() {
        let mut run = run;
        let said_before = state.inner.read().await.last_reply.clone();
        *AT_STEP.lock().unwrap() = crate::brain::in_words(&acts[i], false);
        if let Some(folder) = folder_act(&acts[i]) {
            if !open_folder(state, folder).await {
                stuck(state, my_gen, goal, &acts, i, &said_before).await;
                return Some(false);
            }
            finished.push(what.clone());
            pause(state, my_gen, Duration::from_millis(700)).await;
            continue;
        }
        // The result of a search on YouTube is the video searched for, whatever the step calls it
        if n > 1 && acts[i].what == "click" {
            let searched = i > 0 && acts[i - 1].what == "search_youtube" && !says_first(goal)
                && crate::intent::words(&acts[i].text).iter().all(|w| !matches!(w.norm.as_str(), "second" | "third" | "fourth" | "fifth" | "last" | "channel"));
            let ok = if searched && (crate::mend::means_song(&acts[i].text) || means_the_result(&acts[i].text, &acts[i - 1].text)) {
                Box::pin(run_song(state, my_gen, lang, &format!("play the song {}", acts[i - 1].text.trim()))).await
            } else {
                Box::pin(song_clicked(state, my_gen, &acts[i].text)).await
            };
            match ok {
                Some(true) if !has_question(state) => {
                    finished.push(what.clone());
                    continue;
                }
                Some(true) => {
                    if i + 1 < n {
                        *WAITING.lock().unwrap() = Some((Instant::now(), goal.to_string(), acts[i + 1..].to_vec()));
                        REST.store(true, Ordering::SeqCst);
                    }
                    return Some(true);
                }
                Some(false) => {
                    stuck(state, my_gen, goal, &acts, i, &said_before).await;
                    return Some(false);
                }
                None => {}
            }
        }
        // "Search for Amazon and open the page": the first result only when the user said so. Otherwise what was
        // searched for, and when several fit the user is asked
        if let (true, Run::Words(text)) = (i > 0 && acts[i - 1].what == "search_google" && acts[i].what == "click", &run) {
            if means_the_result(text, &acts[i - 1].text) {
                let query = acts[i - 1].text.clone();
                let mut found = if says_first(goal) { Vec::new() } else { results_shown(state, my_gen, &query).await };
                if is_cancelled(state, my_gen) {
                    return Some(false);
                }
                let page = crate::choices::page_key(&foreground_title());
                if let Some(k) = crate::choices::known(&page, &query, &found).filter(|_| state.use_memory.load(Ordering::Relaxed)) {
                    state.push_log("info", "🧠 اخترت هذي قبل، أفتحها.").await;
                    found = vec![found[k].clone()];
                }
                run = match found.as_slice() {
                    [] => Run::Words(if says_first(goal) { "open the first website".into() } else { format!("click {query}") }),
                    [one] => Run::Do(vec![crate::target::click_action(one)]),
                    _ => {
                        if i + 1 < n {
                            *WAITING.lock().unwrap() = Some((Instant::now(), goal.to_string(), acts[i + 1..].to_vec()));
                            REST.store(true, Ordering::SeqCst);
                        }
                        ask_pick(state, lang, Pick { items: found, at: 0, open: true, asked: Instant::now(), line: None, want: Some((page, query)) }).await;
                        return Some(true);
                    }
                };
            }
        }
        // "Play the song X" was understood as a search for it, and the page of results was called done
        if let (true, "search_youtube", false) = (i + 1 == n && plays(goal), acts[i].what.as_str(), acts[i].text.trim().is_empty()) {
            let ok = Box::pin(run_song(state, my_gen, lang, &format!("play the song {}", acts[i].text.trim()))).await;
            if let Some(ok) = ok {
                return Some(ok && !is_cancelled(state, my_gen));
            }
        }
        // The screen after the last step may not be the one that was planned for
        // After scrolling the thing is only further down, and a small notice beside it was taken for a wall
        let scrolled = i.checked_sub(1).is_some_and(|b| acts[b].what.starts_with("scroll_"));
        if let (true, "click", Run::Words(text)) = (i > 0 && !scrolled, acts[i].what.as_str(), &run) {
            if let Some(seen) = in_the_way(state, my_gen, text).await {
                *WAITING.lock().unwrap() = Some((Instant::now(), goal.to_string(), acts[i..].to_vec()));
                if asks_later(state) {
                    return Some(true);
                }
                let (ar, en) = match seen {
                    Block::Robot => ROBOT,
                    Block::SignIn => ("طلعت لي صفحة تسجيل دخول. سجّل أنت، وبعدها قل «كمل».", "A sign-in page came up. Please sign in yourself, then say continue."),
                    Block::Popup => ("طلعت لي نافذة ما توقعتها. شف وش تبغى فيها، وبعدها قل «كمل».", "A window I did not expect came up. Please deal with it, then say continue."),
                };
                answer(state, lang, ar.into(), en.into()).await;
                return Some(true);
            }
            if is_cancelled(state, my_gen) {
                return Some(false);
            }
        }
        // The model writes "scroll_down 2", and the list that was named got lost
        if let dir @ ("scroll_down" | "scroll_up") = acts[i].what.as_str() {
            let dir = if dir == "scroll_up" { 1 } else { -1 };
            let said = acts[i].text.trim().parse::<u32>().ok().map(|t| t.clamp(1, 10));
            let place = crate::plan::plan(goal).iter().find_map(|s| crate::scroll::parse(&s.text)).filter(|o| o.dir == dir);
            if let Some(mut order) = place {
                order.times = said.unwrap_or(order.times);
                if !Box::pin(scroll_there(state, my_gen, goal, order)).await {
                    stuck(state, my_gen, goal, &acts, i, &said_before).await;
                    return Some(false);
                }
                finished.push(what.clone());
                continue;
            }
            let alone = acts.iter().filter(|a| a.what.starts_with("scroll_")).count() == 1;
            let times = said.unwrap_or(if n == 1 { crate::scroll::times(goal) } else { crate::context::times_said(goal).filter(|_| alone).map_or(1, |t| t.clamp(1, 10)) });
            let (point, turns) = same_list(goal).unwrap_or(((500, 500), 5));
            run = Run::Do(scrolls(dir * turns, point, times));
        }
        // "Go to the next tab three times": the model writes the step once and loses the number
        let mut rounds = rounds_said(goal, &acts, i);
        if let (true, Run::Do(a) | Run::Browser(a)) = (rounds > 1, &mut run) {
            if let Some(more) = repeated(a, rounds) {
                *a = more;
                rounds = 1;
            }
        }
        // Clicked only to be copied, moved or deleted: a double click opened the file instead
        let marks = acts[i].what == "click"
            && acts.get(i + 1).is_some_and(|a| a.what == "press" && matches!(a.text.to_lowercase().replace(' ', "").as_str(), "ctrl+c" | "ctrl+x" | "delete" | "f2"));
        if let (true, Run::Words(text)) = (marks, &run) {
            run = Run::Words(format!("select {}", text.strip_prefix("click ").unwrap_or(text)));
        }
        if let (true, "click", Run::Words(text)) = (n > 1, acts[i].what.as_str(), &run) {
            let mut windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
            let found = |w: &[crate::uia::UiWindow]| parse_target(text).is_some_and(|t| find_target(&t, w).is_some());
            // "Scroll down and click contact us": it lies further down than one turn, so on until it shows or the page ends
            if let dir @ (1 | -1) = match i.checked_sub(1).map(|b| acts[b].what.as_str()) { Some("scroll_down") => -1, Some("scroll_up") => 1, _ => 0 } {
                let places = |w: &[crate::uia::UiWindow]| w.iter().flat_map(|w| w.items.iter().map(|x| (x.name.clone(), x.rect))).collect::<Vec<_>>();
                let mut same = 0;
                for _ in 0..10 {
                    if found(&windows) || is_cancelled(state, my_gen) {
                        break;
                    }
                    let was = places(&windows);
                    let (point, turns) = same_list(goal).unwrap_or(((500, 500), 5));
                    run_act(state, my_gen, goal, Run::Do(scrolls(dir * turns, point, 1)), String::new()).await;
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
                    // An empty stretch of a page looks like its end
                    same = if places(&windows) == was { same + 1 } else { 0 };
                    if same == 3 {
                        break;
                    }
                }
            }
            if !found(&windows) {
                let seen = thing_on_screen(state, my_gen, text, false).await;
                let fits = match &seen {
                    Some(item) => fits_click(state, my_gen, text, goal, item).await,
                    None => false,
                };
                // What has no name in Windows is looked for in the picture
                let drawn = seen.is_some() && !fits && eyes != EYES_NAMES && is_there(state, my_gen, acts[i].text.trim()).await;
                if let Some(item) = seen.filter(|_| !drawn) {
                    if !fits {
                        if is_cancelled(state, my_gen) {
                            return Some(false);
                        }
                        if i + 1 < n {
                            *WAITING.lock().unwrap() = Some((Instant::now(), goal.to_string(), acts[i + 1..].to_vec()));
                            REST.store(true, Ordering::SeqCst);
                        }
                        ask_pick(state, lang, Pick { items: vec![item], at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
                        return Some(true);
                    }
                    let press = match crate::target::click_action(&item) {
                        Action::DoubleClick { x, y } if marks => Action::Click { x, y },
                        press => press,
                    };
                    run = Run::Do(vec![press]);
                } else if !drawn && !is_cancelled(state, my_gen) && !is_there(state, my_gen, acts[i].text.trim()).await {
                    say_not_there(state, acts[i].text.trim()).await;
                    stuck(state, my_gen, goal, &acts, i, &said_before).await;
                    return Some(false);
                }
            }
        }
        if rounds > 1 {
            crate::input::watch_presses();
        }
        let mut ok = run_act(state, my_gen, goal, run, finished.join("; ")).await;
        if rounds > 1 {
            let seen = crate::input::presses_seen();
            if ok && !has_question(state) && !is_cancelled(state, my_gen) {
                if let Some(all) = press_again(state, my_gen, &seen, rounds - 1).await {
                    ok = all;
                } else {
                    for _ in 1..rounds {
                        let Some(run) = crate::brain::run(&acts[i]).filter(|_| ok && !has_question(state) && !is_cancelled(state, my_gen)) else { break };
                        ok = run_act(state, my_gen, goal, run, finished.join("; ")).await;
                    }
                }
            }
        }
        if is_cancelled(state, my_gen) {
            return Some(false);
        }
        // It has a question: what comes after it waits for the answer
        if has_question(state) {
            if i + 1 < n {
                *WAITING.lock().unwrap() = Some((Instant::now(), goal.to_string(), acts[i + 1..].to_vec()));
                REST.store(true, Ordering::SeqCst);
            }
            return Some(true);
        }
        // A window that could not be closed has nothing to do with the folder to be opened after it
        let alone = |w: &str| w.starts_with("pc_") || w.starts_with("bluetooth") || ["close_window", "close_empty_tabs", "brighter", "darker", "minimize", "maximize"].contains(&w) || crate::chores::STEPS.contains(&w);
        if (!ok || state.step_failed.load(Ordering::Relaxed)) && n > 1 && alone(&acts[i].what) {
            state.step_failed.store(false, Ordering::Relaxed);
            state.push_log("warn", format!("⚠️ «{what}» ما ضبطت، أكمل الباقي.")).await;
            missed.push(what.clone());
            continue;
        }
        if !ok {
            stuck(state, my_gen, goal, &acts, i, &said_before).await;
            return Some(false);
        }
        finished.push(what.clone());
        if i + 1 < n {
            let quick = ["skip_", "scroll_", "video_", "pc_", "press", "type", "pause", "play", "fullscreen", "brighter", "darker", "bluetooth", "minimize", "maximize", "next_tab", "prev_tab", "timer", "disk_space", "screenshot"];
            // Clicks need the page to stand still again
            let quick = quick.iter().any(|q| acts[i].what.starts_with(q)) && acts[i].what != "play_game" && acts[i + 1].what != "click";
            settle(state, my_gen, if quick { Duration::from_millis(150) } else { Duration::from_secs(5) }).await;
        } else if acts[i].what == "search_google" {
            return Some(look_up(state, my_gen, goal, acts[i].text.trim(), true).await);
        }
    }
    if !missed.is_empty() {
        state.step_failed.store(true, Ordering::Relaxed);
        let left = missed.join(", ").replace('_', " ");
        let (ar, en) = if finished.is_empty() {
            (format!("ما ضبطت: {left}."), format!("I could not do this: {left}."))
        } else {
            (format!("سويت الباقي، بس ما ضبطت: {left}."), format!("I did the rest, but not this: {left}."))
        };
        note_did(&en);
        answer(state, lang, ar, en).await;
        return Some(false);
    }
    state.push_log("info", "✅ اكتملت المهمة.").await;
    Some(true)
}
