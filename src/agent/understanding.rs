//! What a command means.

use super::*;

/// Anything that is no exact command: the model says what is meant, talk or steps to do.
/// `None`: the usual way goes on.
pub(super) async fn run_understood(state: &Arc<AppState>, my_gen: u64, mode: AgentMode, goal: &str, before: (u64, String)) -> Option<bool> {
    let game = mode == AgentMode::Game;
    // The numbers and the name are in the words themselves: "skip three time" became the next video
    if let Some(secs) = crate::seek::parse(goal).filter(|_| !in_a_world()) {
        return Some(run_seek(state, my_gen, secs).await);
    }
    if let Some(wanted) = crate::locate::parse(goal) {
        return Some(run_find(state, my_gen, wanted).await);
    }
    if let Some(order) = windows_meant(goal).await.filter(|_| !game) {
        return Some(run_tile(state, my_gen, order).await);
    }
    if let Some(order) = crate::desk::parse(goal) {
        return Some(run_desk(state, my_gen, order).await);
    }
    if is_exact(goal) || (game && crate::input::mouse_is_captured() && !is_question(goal)) {
        return None;
    }
    let steps = plan(goal);
    if game || !starts_ahead(&steps) {
        let acts = understand(state, my_gen, goal).await;
        if is_cancelled(state, my_gen) {
            return Some(false);
        }
        return carry_out(state, my_gen, game, goal, before, acts?).await;
    }
    // "Open the browser, choose guest, then ...": it opens while the rest is still being thought about
    state.push_log("info", format!("⚡ أبدأ بـ«{}» وأفكر في الباقي.", steps[0].text)).await;
    state.long_gen.store(my_gen, Ordering::SeqCst);
    let opening = async {
        let front = front_window();
        let ok = run_step(state, my_gen, &steps[0], String::new()).await;
        for _ in 0..if ok { 40 } else { 0 } {
            if front_window() != front || is_cancelled(state, my_gen) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if ok {
            settle(state, my_gen, Duration::from_secs(5)).await;
        }
        ok
    };
    let (opened, acts) = tokio::join!(opening, understand(state, my_gen, goal));
    if is_cancelled(state, my_gen) {
        return Some(false);
    }
    if !opened {
        return carry_out(state, my_gen, game, goal, before, acts?).await;
    }
    let rest: Vec<&str> = steps[1..].iter().map(|s| s.text.as_str()).collect();
    // Drawing is known by its words, no model has to explain it
    if crate::uia::front_program("mspaint").is_some() && steps[1..].iter().all(|s| crate::paint::parse(&s.text).is_some()) {
        return Some(run_plan(state, my_gen, steps[1..].to_vec()).await);
    }
    if let Some(mut acts) = acts {
        if acts.first().is_some_and(|a| a.what == "open_app") {
            acts.remove(0);
        }
        if !acts.is_empty() {
            if let Some(ok) = carry_out(state, my_gen, game, &rest.join(" and "), before, acts).await {
                return Some(ok);
            }
        }
    }
    Some(run_plan(state, my_gen, steps[1..].to_vec()).await)
}

/// The user said the very name of the thing, not just a word that a headline happens to share:
/// "sign me in" once opened an article about signs.
pub(super) fn says_name(goal: &str, label: &str) -> bool {
    let said: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
    let name = crate::intent::words(label);
    !name.is_empty() && name.iter().all(|w| said.contains(&w.norm))
}

/// In a browser, "I am looking for a job" can mean the page's own "jobs" as well as a search:
/// the screen is looked at before leaving the page.
pub(super) fn may_be_here(goal: &str, what: &str) -> bool {
    // "Open example.com" says exactly where to go
    if what == "open_site" && names_address(goal) {
        return false;
    }
    let away = ["search", "google", "look", "find", "youtube", "ابحث", "دور", "قوقل", "جوجل", "يوتيوب", "اليوتيوب"];
    let looks_for = goal.to_lowercase().contains("looking for");
    // "You see a spider in the screen" clicked on it
    let looks = crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "see" | "screen" | "تشوف" | "الشاشه"));
    matches!(what, "search_google" | "open_site" | "back" | "press" | "screen")
        && !(what == "screen" && looks)
        && crate::intent::is_browser_title(&foreground_title())
        && !is_question(goal)
        && (looks_for || !crate::intent::words(goal).iter().any(|w| away.contains(&w.norm.as_str())))
}

/// A word like "example.com", not the end of a sentence and no number like 3.5.
pub(super) fn names_address(goal: &str) -> bool {
    goal.split_whitespace().any(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        w.rsplit_once('.').is_some_and(|(a, b)| a.chars().any(|c| c.is_ascii_alphanumeric()) && b.split('/').next().is_some_and(|e| e.len() >= 2 && e.chars().all(|c| c.is_ascii_alphabetic())))
    })
}

/// Several steps, and the first opens a program that the words name for sure. Not for sites:
/// "open YouTube and search for cats" is one search, not two pages.
pub(super) fn starts_ahead(steps: &[Step]) -> bool {
    let [first, _, ..] = steps else { return false };
    if first.game || first.repeats() || first.hold || first.wait.is_some() || !crate::plan::opens_one_thing(&first.text) {
        return false;
    }
    let words = crate::intent::words(&first.text);
    let Some(at) = words.iter().position(|w| matches!(w.norm.as_str(), "open" | "افتح" | "شغل")) else { return false };
    let name = |f: fn(&crate::intent::Word) -> &str| words[at + 1..].iter().map(f).collect::<Vec<_>>().join(" ");
    [name(|w| &w.orig), name(|w| &w.norm)].iter().any(|n| {
        crate::input::resolve_app_target(n).is_some_and(|k| !k.starts_with("http") && !k.eq_ignore_ascii_case(n))
    })
}

/// What the request asks for, as the steps the model made of it.
pub(super) async fn understand(state: &Arc<AppState>, my_gen: u64, goal: &str) -> Option<Vec<crate::brain::Act>> {
    use crate::brain;
    let started = Instant::now();
    // The live model made a Google search of "click the search box". What to click is said already
    if let Some(text) = crate::intent::click_what(goal) {
        if live_eyes(state).await.is_some() || state.live_acts() && !state.live_helper.load(Ordering::Relaxed) {
            state.push_log("info", format!("🧠 ضغطة وحدة: {text}")).await;
            if let Some(l) = state.last_said.lock().unwrap().as_mut() {
                l.2 = format!("click {text}");
            }
            return Some(vec![brain::Act { what: "click".into(), text }]);
        }
    }
    let said = brain::asked_in(&with_talk(state, with_earlier(goal)), &foreground_title());
    // What the user taught belongs to this decision as well: "open the inventory" became a click on a letter E
    let skills = if state.use_memory.load(Ordering::Relaxed) { state.memory.read().await.skills_for(goal) } else { String::new() };
    let said = if skills.is_empty() {
        said
    } else {
        format!("(The user taught you this. If the request is one of these, do exactly its steps; a key on the keyboard is press, never click:\n{skills})\n{said}")
    };
    let mut messages = serde_json::json!([{ "role": "system", "content": brain::PROMPT }, { "role": "user", "content": said }]);
    if SEES_FIRST.load(Ordering::Relaxed) && !(state.llama_mode_flag.load(Ordering::Relaxed) && (state.live_alone.load(Ordering::Relaxed) || state.direct_voice.load(Ordering::Relaxed))) {
        if let Ok(Ok(f)) = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(960, 540, 80, false, false)).await {
            messages[1]["content"] = serde_json::json!(format!("(The picture shows the user's screen now.)\n{said}"));
            messages[1]["images"] = serde_json::json!([f.base64]);
        }
    }
    let form = brain::schema();
    let mut thought = tokio::select! {
        r = ask_mind(state, messages.clone(), Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    // It forgot the last of several steps now and then: the parts are counted, and it is shown what they are
    let first = thought.as_ref().ok().and_then(|a| brain::read(a)).unwrap_or_default();
    let mut alone: Option<Vec<brain::Act>> = None;
    if let Some((parts, hint)) = brain::left_out(goal, &first) {
        messages.as_array_mut()?.extend([
            serde_json::json!({ "role": "assistant", "content": thought.as_deref().unwrap_or_default() }),
            serde_json::json!({ "role": "user", "content": hint }),
        ]);
        let again = tokio::select! {
            r = ask_mind(state, messages, Some(&form)) => r,
            _ = wait_cancelled(state, my_gen) => return None,
        };
        if again.as_ref().ok().and_then(|a| brain::read(a)).is_some_and(|a| a.len() > first.len() && a.len() <= parts.len()) {
            state.push_log("info", "🧠 نسيت خطوة، رجعت حسبتها.").await;
            thought = again;
        } else if let Some(last) = parts.last().filter(|_| parts.len() == first.len() + 1) {
            // Shown the parts it still gave the same answer: the last one is asked about by itself
            let bare = serde_json::json!([{ "role": "system", "content": brain::PROMPT }, { "role": "user", "content": last }]);
            let more = tokio::select! {
                r = ask_mind(state, bare, Some(&form)) => r,
                _ = wait_cancelled(state, my_gen) => return None,
            };
            if let Some([only]) = more.ok().and_then(|m| brain::read(&m)).as_deref() {
                if !matches!(only.what.as_str(), "talk" | "screen" | "new_tab") {
                    state.push_log("info", "🧠 نسيت خطوة، رجعت حسبتها.").await;
                    alone = Some(first.iter().cloned().chain([only.clone()]).collect());
                }
            }
        }
    }
    let acts = match thought {
        Ok(a) => {
            let mut acts = match alone {
                Some(both) => both,
                None => brain::read(&a)?,
            };
            crate::sense::settle(goal, &mut acts);
            // The number that was said counts, not the one the model made of it
            if acts.iter().all(|a| a.what.starts_with("skip_") && a.what == acts[0].what) {
                if let Some(secs) = crate::seek::amount(goal) {
                    acts.truncate(1);
                    acts[0].text = secs.to_string();
                }
            }
            // "Open any disk" is no button when nothing on the screen is called that; the model made up where to click
            if let Some(name) = bare_open(goal).filter(|_| acts.iter().all(|a| matches!(a.what.as_str(), "click" | "press"))) {
                let target = parse_target(&format!("click {name}"));
                let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
                if !target.is_some_and(|t| find_target(&t, &windows).is_some()) {
                    if let Some((_, known)) = heard_name(&name).await.filter(|k| crate::sound::score(&name, &k.1) >= 0.7) {
                        state.push_log("info", format!("👂 «{name}» أقرب لبرنامج «{known}» من زر في الشاشة.")).await;
                        acts = vec![brain::Act { what: "open_app".into(), text: name }];
                    }
                }
            }
            if let [only] = acts.as_mut_slice() {
                if only.what == "open_app" {
                    if let Some(name) = name_as_said(goal, &only.text).await {
                        state.push_log("info", format!("👂 قلت «{name}» مو «{}»، آخذ كلامك.", only.text)).await;
                        only.text = name;
                    }
                }
            }
            // After a search every question became one more: the capital of Japan was looked up. Asked about the bare words
            // the model decides again; "what about dogs" goes to the talk, which knows what was said before and can search too
            let asked_to = crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "search" | "google" | "look" | "find" | "ابحث" | "دور" | "قوقل" | "جوجل"));
            let searches = matches!(acts.as_slice(), [a] if a.what == "look_up" || a.what == "search_google" && is_question(goal));
            if searches && !asked_to && said != goal {
                let bare = serde_json::json!([{ "role": "system", "content": brain::PROMPT }, { "role": "user", "content": goal }]);
                let again = tokio::select! {
                    r = ask_mind(state, bare, Some(&form)) => r,
                    _ = wait_cancelled(state, my_gen) => return None,
                };
                if again.ok().and_then(|a| brain::read(&a)).is_some_and(|a| a[0].what == "talk") {
                    acts = vec![brain::Act { what: "talk".into(), text: String::new() }];
                }
            }
            // "Mute it" after the volume of the computer means the computer
            let before = EARLIER.lock().unwrap().clone().filter(|e| e.0.elapsed() < Duration::from_secs(180)).map(|e| e.2).unwrap_or_default();
            let names = crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "video" | "song" | "youtube" | "computer" | "pc" | "device" | "الفيديو" | "الاغنيه" | "اليوتيوب" | "الجهاز" | "الكمبيوتر"));
            if let ([only], false) = (acts.as_mut_slice(), names) {
                for (from, to) in [("video_", "pc_"), ("pc_", "video_")] {
                    if before.starts_with(to) && ["louder", "quieter", "mute", "unmute"].iter().any(|k| only.what == format!("{from}{k}")) {
                        only.what = only.what.replacen(from, to, 1);
                        break;
                    }
                }
            }
            acts
        }
        Err(e) => {
            state.push_log("info", format!("ما قدرت أحلل الكلام أول: {e}")).await;
            return None;
        }
    };
    let list: Vec<String> = acts.iter().map(|a| format!("{} {}", a.what, a.text).trim().to_string()).collect();
    state.push_log("info", format!("🧠 فهمت ({}ms): {}", started.elapsed().as_millis(), list.join(" ← "))).await;
    if let Some(l) = state.last_said.lock().unwrap().as_mut() {
        l.2 = list.join(", ");
    }
    Some(acts)
}
