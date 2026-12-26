//! Drawing.

use super::*;

/// Names from Windows with the picture, and the picture alone where there are no names.
pub const EYES_AUTO: u8 = 0;
pub const EYES_NAMES: u8 = 1;
pub const EYES_PICTURE: u8 = 2;

/// What was drawn in Paint since it was last cleared: name, colour, lines on the screen.
pub(super) type Drawn = (String, Option<usize>, Vec<Vec<[i32; 2]>>);
pub(super) static DRAWN: std::sync::Mutex<Vec<Drawn>> = std::sync::Mutex::new(Vec::new());
/// The colour Paint was last set to, which erasing in white has to give back.
pub(super) static INK: std::sync::Mutex<usize> = std::sync::Mutex::new(9);

/// Draws, recolours and erases in Paint.
pub(super) async fn run_paint(state: &Arc<AppState>, my_gen: u64, lang: Language, jobs: Vec<crate::paint::Job>) -> bool {
    use crate::paint::{self, Job};
    const WHITE: usize = 10;
    let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    let items = windows.first().map(|w| w.items.clone()).unwrap_or_default();
    let click = |i: &crate::uia::UiItem| {
        let (x, y) = i.center_norm();
        Action::Click { x, y }
    };
    let pick = |c: usize| items.iter().find(|i| paint::is_color(&i.name, c)).map(click);
    let brush = items.iter().find(|i| matches!(i.name.trim(), "Brushes" | "الفرش" | "Brush" | "فرشاة")).map(click);
    let lines = |l: &[Vec<[i32; 2]>]| l.iter().map(|p| Action::DragPath { points: p.clone() }).collect::<Vec<_>>();
    let picture = || async { tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 90, false, false)).await.ok()?.ok().map(|f| f.jpeg_bytes) };
    let mut now: Option<usize> = None;
    let mut told = Vec::new();
    for job in jobs {
        let mut spot: Option<[f32; 4]> = None;
        let mut before: Option<Vec<u8>> = None;
        let mut actions: Vec<Action> = Vec::new();
        match &job {
            Job::Color(c) | Job::Draw { color: Some(c), .. } | Job::Recolor { color: c, .. } => {
                let Some(a) = pick(*c) else {
                    answer(state, lang, "ما لقيت هذا اللون في الرسام.".into(), "I could not find that colour in Paint.".into()).await;
                    return false;
                };
                actions.push(a);
                now = Some(*c);
                *INK.lock().unwrap() = *c;
            }
            _ => {}
        }
        match job {
            Job::Color(_) => told.push("colour"),
            Job::Undo => {
                actions.push(Action::Hotkey { keys: vec!["ctrl".into(), "z".into()] });
                DRAWN.lock().unwrap().pop();
                told.push("undone");
            }
            Job::Clear => {
                actions.push(Action::Hotkey { keys: vec!["ctrl".into(), "a".into()] });
                actions.push(Action::Wait { ms: 250 });
                actions.push(Action::KeyPress { key: "delete".into() });
                DRAWN.lock().unwrap().clear();
                told.push("cleared");
            }
            Job::Draw { what, .. } => {
                // The model decides what it consists of, where and how big; the hand only follows it
                before = picture().await;
                let page = before.as_deref().and_then(paint::page).unwrap_or([200.0, 240.0, 600.0, 600.0]);
                let [x, y, w, h] = paint::area(page, crate::screen::screen_size());
                spot = Some([x, y, w, h]);
                let there: Vec<String> = DRAWN
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|d| {
                        let all: Vec<[f32; 2]> = d.2.iter().flatten().map(|p| [(p[0] as f32 - x) / w * paint::PAGE[0], (p[1] as f32 - y) / h * paint::PAGE[1]]).collect();
                        let [l, t, dw, dh] = paint::bounds(&all);
                        format!("{} {l:.0},{t:.0},{:.0},{:.0}", d.0, l + dw, t + dh)
                    })
                    .collect();
                // Told only where the old drawing is, it still drew the new one on top of it
                let all: Vec<[f32; 2]> = DRAWN.lock().unwrap().iter().flat_map(|d| d.2.iter().flatten().map(|p| [(p[0] as f32 - x) / w * paint::PAGE[0], 0.0])).collect();
                let mut there = there.join(" / ");
                if !all.is_empty() {
                    let [l, _, dw, _] = paint::bounds(&all);
                    let (from, to) = if l > paint::PAGE[0] - l - dw { (5.0, l - 5.0) } else { (l + dw + 5.0, paint::PAGE[0] - 5.0) };
                    if to - from > 30.0 {
                        there.push_str(&format!(". The free room is x {from:.0} to {to:.0}: put the whole drawing there"));
                    }
                }
                let mut ask = serde_json::json!({ "role": "user", "content": paint::question(&what, &there) });
                if let Some(seen) = before.as_deref().and_then(|b| paint::cut(b, [x, y, w, h])) {
                    ask["images"] = serde_json::json!([seen]);
                }
                let form = paint::form(&what);
                let think = |messages: serde_json::Value| {
                    let form = &form;
                    async move {
                        tokio::select! {
                            r = ask_mind(state, messages, Some(form)) => r.ok(),
                            _ = wait_cancelled(state, my_gen) => None,
                        }
                    }
                };
                let mut raw = think(serde_json::json!([ask.clone()])).await.unwrap_or_default();
                // It is told what went wrong and works it out again itself
                let wrong = paint::outside(&raw);
                if !wrong.is_empty() && !is_cancelled(state, my_gen) {
                    state.push_log("info", format!("🎨 طلع برا الصفحة ({wrong:.90})، أخليه يحسبها من جديد.")).await;
                    let again = format!("That leaves the page: {wrong}. Plan the whole drawing again, smaller or moved, so that every part is on the page.");
                    let talk = serde_json::json!([ask, { "role": "assistant", "content": raw.clone() }, { "role": "user", "content": again }]);
                    raw = think(talk).await.unwrap_or(raw);
                }
                if is_cancelled(state, my_gen) {
                    return false;
                }
                let Some((mut plan, parts)) = paint::read(&raw) else {
                    answer(state, lang, format!("ما عرفت كيف أرسم «{what}»."), format!("I could not work out how to draw \"{what}\".")).await;
                    return false;
                };
                paint::even(&what, &mut plan);
                state.push_log("info", format!("🎨 قررت أرسم «{what}» من: {}", parts.join("، "))).await;
                let on: Vec<Vec<[i32; 2]>> = plan
                    .iter()
                    .map(|l| l.iter().map(|p| [(x + p[0] * w).round() as i32, (y + p[1] * h).round() as i32]).collect())
                    .collect();
                actions.extend(brush.clone());
                actions.extend(lines(&on));
                DRAWN.lock().unwrap().push((what, now, on));
                told.push("drawn");
            }
            Job::Recolor { what, color } => {
                let old = {
                    let mut d = DRAWN.lock().unwrap();
                    let at = d.iter().rposition(|x| what.as_ref().is_none_or(|w| x.0.contains(w.as_str())));
                    at.map(|i| {
                        d[i].1 = Some(color);
                        d[i].2.clone()
                    })
                };
                // Nothing of that name: then only the colour was meant
                if let Some(old) = old {
                    actions.extend(brush.clone());
                    actions.extend(lines(&old));
                }
                told.push("recoloured");
            }
            Job::Remove(what) => {
                let old = {
                    let mut d = DRAWN.lock().unwrap();
                    d.iter().rposition(|x| x.0.contains(&what)).map(|i| d.remove(i))
                };
                let (Some(old), Some(white)) = (old, pick(WHITE)) else {
                    answer(state, lang, "ما رسمت شي بهذا الاسم.".into(), "I have not drawn anything of that name.".into()).await;
                    return false;
                };
                // Drawn over in white, so the rest of the picture stays
                actions.push(white);
                actions.extend(brush.clone());
                for _ in 0..2 {
                    actions.extend(lines(&old.2));
                }
                let ink = *INK.lock().unwrap();
                actions.extend(pick(now.unwrap_or(ink)));
                told.push("removed");
            }
        }
        if !run_act_boxed(state, my_gen, crate::brain::Run::Do(actions)).await || is_cancelled(state, my_gen) {
            return false;
        }
        // "Done" is only said when the lines are really there
        if let (Some(part), Some(before)) = (spot, before) {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let after = picture().await.unwrap_or_default();
            if paint::changed(&before, &after, part) < 40 {
                DRAWN.lock().unwrap().pop();
                answer(state, lang, "حاولت أرسم بس ما طلع شي على الصفحة.".into(), "I tried to draw, but nothing appeared on the page.".into()).await;
                return false;
            }
        }
        if crate::uia::front_program("mspaint").is_none() {
            answer(state, lang, "طلعت من الرسام، فوقفت.".into(), "Paint is no longer in front, so I stopped.".into()).await;
            return false;
        }
    }
    state.push_log("info", format!("🎨 {}", told.join(", "))).await;
    true
}

/// Buttons that agree to nothing. Any other is left to the user, whatever the model says.
pub(super) fn only_puts_away(name: &str) -> bool {
    let name = name.to_lowercase();
    matches!(
        name.trim(),
        "not now" | "skip" | "no thanks" | "no, thanks" | "maybe later" | "later" | "dismiss" | "stay signed out"
            | "ليس الآن" | "ليس الان" | "تخطي" | "لا شكرا" | "لا شكرًا" | "لا، شكرًا" | "لاحقا" | "لاحقًا"
    )
}

#[cfg(test)]
mod chain_tests {
    use super::*;

    #[test]
    fn sliders_go_where_the_words_say() {
        assert_eq!(slide_to("make the brush thicker", 0.1), Some(0.35));
        assert_eq!(slide_to("make it smaller", 0.1), Some(0.0));
        assert_eq!(slide_to("set the size to 60", 0.1), Some(0.6));
        assert_eq!(slide_to("click the size", 0.1), None);
    }

    #[test]
    fn the_first_program_opens_while_the_rest_is_thought_about() {
        let ahead = |g: &str| {
            let steps = plan(g);
            println!("{:?}", steps.iter().map(|s| (&s.text, s.repeats(), s.hold, s.game, crate::plan::opens_one_thing(&s.text))).collect::<Vec<_>>());
            starts_ahead(&steps)
        };
        assert!(ahead("open the browser and choose guest then open youtube and search for lost on you"));
        assert!(ahead("افتح المتصفح واختر كالضيف وبعدها افتح اليوتيوب وابحث عن lost on you"));
        assert!(ahead("open paint and draw a circle"));
        assert!(!ahead("open youtube and search for cats"));
        assert!(!ahead("open calculator"));
    }

    #[test]
    fn an_address_is_no_button() {
        for g in ["open example.com", "افتح example.com", "go to sub.site.org/page."] {
            assert!(names_address(g), "{g}");
        }
        for g in ["open the jobs page", "open it.", "set it to 3.5", "open the site. Then wait"] {
            assert!(!names_address(g), "{g}");
        }
    }

    #[test]
    fn a_shared_word_is_not_the_name() {
        assert!(says_name("click the students button", "Students"));
        assert!(!says_name("sign me in", "A new sign in the city"));
    }

    #[test]
    fn going_on_and_putting_away() {
        assert!(says_go_on("okay continue"));
        assert!(says_go_on("خلاص كمل"));
        assert!(!says_go_on("continue the video"));
        assert!(only_puts_away("Not now"));
        assert!(!only_puts_away("Accept all"));
    }
}
