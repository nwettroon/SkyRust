//! A second look at what the small model understood. It gets the subject right but sometimes the wrong
//! way round ("it is too dark" made the screen darker) or adds a step nobody asked for.

use crate::brain::Act;
use crate::intent::words;

fn act(what: &str, text: &str) -> Act {
    Act { what: what.into(), text: text.into() }
}

fn a_name(text: &str) -> Vec<String> {
    words(text).into_iter().map(|w| w.norm).filter(|w| !["the", "app", "program", "window"].contains(&w.as_str())).collect()
}

fn same_name(a: &[String], b: &str) -> bool {
    let b = a_name(b);
    let short = |n: &[String]| if n == ["taskmgr"] { vec!["task".to_string(), "manager".to_string()] } else { n.to_vec() };
    !a.is_empty() && short(a) == short(&b)
}

/// "Play some lofi music" -> "lofi music". `None` when something on the screen is meant, or more than one thing is asked for.
fn to_play(said: &str) -> Option<String> {
    let w = words(said);
    let small = |n: &str| matches!(n, "please" | "me" | "for" | "some" | "a" | "an" | "the" | "can" | "you" | "لي" | "لنا" | "شي" | "ممكن" | "من" | "فضلك");
    let at = w.iter().position(|x| !small(&x.norm))?;
    let rest = match (w[at].norm.as_str(), w.get(at + 1).map(|x| x.norm.as_str())) {
        ("put", Some("on")) => &w[at + 2..],
        ("play" | "شغل" | "شغلي" | "حط" | "سمعني", _) => &w[at + 1..],
        _ => return None,
    };
    let shown = |n: &str| {
        matches!(
            n,
            "first" | "second" | "third" | "fourth" | "last" | "next" | "this" | "that" | "it" | "video" | "game" | "and" | "then" | "in" | "on" | "اول" | "ثاني" | "ثالث" | "اخر" | "هذا" | "هذي"
                | "الفيديو" | "فيديو" | "المقطع" | "لعبه" | "اللعبه" | "و" | "ثم" | "علي" | "في" | "وضع"
        )
    };
    if rest.iter().any(|x| shown(&x.norm)) || crate::plan::parts(said).len() > 1 {
        return None;
    }
    let what: Vec<&str> = rest.iter().filter(|x| !small(&x.norm)).map(|x| x.orig.as_str()).collect();
    (!what.is_empty()).then(|| what.join(" "))
}

/// Changes the steps only where the user's own words leave no doubt.
pub fn settle(said: &str, acts: &mut Vec<Act>) {
    let t: Vec<String> = words(said).into_iter().map(|w| w.norm).collect();
    let has = |list: &[&str]| t.iter().any(|w| list.contains(&w.as_str()));
    let line = t.join(" ");
    let says = |list: &[&str]| list.iter().any(|p| format!(" {line} ").contains(&format!(" {p} ")));
    let negated = has(&["not", "don't", "dont", "لا", "مو", "مب", "بدون"]);

    let sound = has(&["sound", "volume", "loud", "quiet", "hear", "mute", "صوت", "الصوت", "صوته", "اسمع"]);
    let video = has(&["video", "clip", "song", "music", "youtube", "player", "الفيديو", "فيديو", "المقطع", "مقطع", "الاغنيه", "اغنيه", "اليوتيوب", "يوتيوب"]);

    // "Restart the pc in twenty minutes" became a reminder to do so
    let ends = has(&["restart", "reboot", "shutdown"]) || says(&["shut down", "switch off", "turn off", "power off"]) || has(&["طف", "طفي", "اطفي"]);
    const MACHINE: &[&str] = &["computer", "pc", "laptop", "device", "machine", "الجهاز", "جهازي", "الكمبيوتر", "اللابتوب"];
    let machine = has(MACHINE);
    // "Turn off the device" muted it. It is asked about before anything happens
    const ENDS: &[&str] = &["restart", "reboot", "shutdown", "shut", "down", "switch", "turn", "power", "off", "طف", "طفي", "اطفي", "the", "my", "this", "please", "now", "can", "you", "الحين", "لو", "سمحت"];
    if ends && machine && !negated && acts.len() == 1 && acts[0].what != "shut_down" && t.iter().all(|w| ENDS.contains(&w.as_str()) || MACHINE.contains(&w.as_str())) {
        *acts = vec![act("shut_down", if has(&["restart", "reboot"]) { "restart" } else { "off" })];
        return;
    }
    if ends && machine && !has(&["remind", "reminder", "tell", "ذكرني", "نبهني"]) {
        for a in acts.iter_mut().filter(|a| a.what == "timer") {
            let time = a.text.split('|').next().unwrap_or_default().trim().to_string();
            *a = act("shut_down", &format!("{} {time}", if has(&["restart", "reboot"]) { "restart" } else { "off" }));
        }
    }
    // "Get the task manager": a program is opened at once, without looking for it
    if let [a] = acts.as_mut_slice() {
        let low = a.text.to_lowercase();
        let name = low.strip_prefix("open ").or_else(|| low.strip_prefix("launch ")).map(|n| n.trim_start_matches("the ").to_string());
        let plain = |n: &String| n.split_whitespace().count() <= 2 && !n.split_whitespace().any(|w| ["this", "that", "menu", "settings", "file", "folder", "first", "last", "new", "tab"].contains(&w));
        if let (true, Some(n)) = (a.what == "task", name.filter(plain)) {
            *a = act("open_app", &n);
        }
        if a.what == "search_youtube" && a.text.to_lowercase().starts_with("another ") && has(&["another", "other", "different"]) && a.text.split_whitespace().count() <= 2 {
            *a = act("next_video", "");
        }
    }
    // Opening the page of the settings is not yet the change that was asked for
    if acts.iter().any(|a| a.what == "task") {
        acts.retain(|a| a.what != "settings");
    }
    let changes = ["change", "set", "turn", "make", "switch", "enable", "disable", "activate", "غير", "شغل", "فعل", "طفي", "طف", "خل", "خلي", "حط", "وقف", "عطل"].contains(&t.iter().map(|w| w.as_str()).find(|w| !["please", "can", "could", "you", "ممكن", "لو", "سمحت"].contains(w)).unwrap_or(""));
    let page = has(&["open", "show", "settings", "setting", "افتح", "وريني", "الاعدادات", "اعدادات"]);
    // "Make the text on this page bigger" turned the sound up
    let letters = has(&["text", "font", "letters", "writing", "الخط", "الكتابه", "النص"]) && !sound;
    if let [a] = acts.as_mut_slice() {
        if a.what == "settings" && changes && !page && a.text != "update" || letters && a.what.starts_with("pc_") {
            *a = act("task", said.trim());
        }
    }

    // Asked why, there is only something to say. "Why did you stop" went on playing, "why did you scroll" scrolled
    let first = t.iter().find(|w| !["okay", "ok", "uh", "um", "and", "but", "طيب", "و"].contains(&w.as_str())).map_or("", |w| w.as_str());
    let why = ["why", "ليش", "ليه"].contains(&first) && !has(&["don't", "dont"]);
    let talks = matches!(acts.as_slice(), [a] if ["talk", "screen", "look_up"].contains(&a.what.as_str()));
    if !talks && (why && has(&["you", "did", "سويت", "وقفت", "فتحت", "ضغطت", "قفلت", "سكرت"]) || crate::mend::complains(said)) {
        *acts = vec![act("talk", "")];
        return;
    }
    // "How do I split the screen" asks for words, and the windows were moved
    if ["how", "كيف"].contains(&first) && acts.iter().any(|a| ["arrange_windows", "arrange_icons", "move_icon"].contains(&a.what.as_str())) {
        *acts = vec![act("talk", "")];
        return;
    }
    // "What animals do you see in the video?" wants an answer first. It was marked, or clicked on
    if has(&["what", "describe", "read", "how", "وش", "ايش", "شنو", "اوصف", "اقرا", "كم"])
        && !has(&["mark", "point", "circle", "highlight", "show", "where", "حدد", "علم", "اشر", "وريني", "ورني", "وين", "فين"])
        && !crate::page::asks_which(said)
    {
        for a in acts.iter_mut().filter(|a| a.what == "point_out") {
            *a = act("screen", "");
        }
    }
    // "What is under the video The Pedestrian" opened it
    let looks_only = ["what", "which", "who", "how", "if", "وش", "ايش"].contains(&first) && !has(&["open", "click", "press", "play", "want", "افتح", "اضغط", "شغل", "ابغي", "ابي"]);
    // "What animals do you see in the video?" clicked on its title before it answered
    if looks_only && acts.iter().any(|a| a.what == "screen") {
        acts.retain(|a| a.what != "click");
    }
    if looks_only && !acts.is_empty() && acts.iter().all(|a| a.what == "click") {
        let seen = has(&["see", "under", "video", "screen", "title", "page", "button", "picture", "next", "تشوف", "الشاشه", "الفيديو", "تحت"]);
        *acts = vec![act(if seen { "screen" } else { "talk" }, "")];
        return;
    }
    // "Wait, wait. Do you see a world with a date" is that question
    if acts.len() > 1 && acts.iter().any(|a| a.what == "wait") && !t.iter().any(|w| crate::plan::number(w).is_some_and(|_| w != "a" && w != "an" && w != "one")) {
        acts.retain(|a| a.what != "wait");
        if acts.is_empty() {
            acts.push(act(if has(&["see", "تشوف"]) { "screen" } else { "talk" }, ""));
        }
    }
    // "Close the task manager" opened it first
    if let Some(i) = (0..acts.len()).find(|i| acts[*i].what == "open_app" && acts[i + 1..].iter().any(|b| b.what == "close_window" && same_name(&a_name(&acts[*i].text), &b.text))) {
        let name = a_name(&acts[i].text);
        let opened = t.iter().enumerate().any(|(p, w)| ["open", "launch", "start", "run", "افتح", "شغل"].contains(&w.as_str()) && t[p + 1..].iter().take(4).any(|x| name.contains(x)));
        if !opened {
            acts.remove(i);
        }
    }
    for a in acts.iter_mut().filter(|a| a.what == "click") {
        if let Some(k) = crate::mend::key_in(&a.text, said) {
            *a = act("press", &k);
        } else if ["close", "x", "the close button", "close button"].contains(&a.text.trim().to_lowercase().as_str())
            && has(&["close"]) && has(&["video", "page", "tab"]) && !has(&["button", "x"]) {
            // It was the cross of the whole browser
            *a = act("close_tab", "");
        }
    }

    // "And after that open YouTube" came as a search for nothing, which goes on with a video that is not there
    if has(&["open", "go", "visit", "افتح", "وافتح", "روح", "وروح"]) && !has(&["play", "start", "continue", "resume", "video", "شغل", "كمل", "فيديو", "الفيديو"]) {
        for a in acts.iter_mut().filter(|a| a.what == "search_youtube" && a.text.trim().is_empty()) {
            *a = act("open_site", "youtube.com");
        }
    }

    // Steps nobody asked for
    if acts.len() > 1 && acts[0].what.starts_with("bluetooth") && !sound {
        acts.retain(|a| !a.what.starts_with("pc_"));
    }
    if acts.len() == 2 && acts[0].what == "video_mute" && acts[1].what == "pc_unmute" {
        acts.pop();
    }

    // "Copy this" is the marked text; the address is only meant when it is named
    let link = has(&["link", "url", "address", "الرابط", "رابط", "لينك", "العنوان"]);
    let copies = has(&["copy", "انسخ", "انسخه", "انسخها"]) && !link;
    let pastes = has(&["paste", "الصق", "الصقه", "الصقها", "والصقه", "والصقها", "والصق"]);
    let shrinks = has(&["صغر", "صغرها", "وصغر", "نزل", "minimize"]) && has(&["الصفحه", "النافذه", "المتصفح", "البرنامج", "window", "page"]);
    for a in acts.iter_mut() {
        let empty = a.text.trim().is_empty() || ["paste", "it", "الصق"].contains(&a.text.trim());
        match a.what.as_str() {
            "copy_link" if copies => *a = act("press", "ctrl+c"),
            "type" if pastes && empty => *a = act("press", "ctrl+v"),
            "fullscreen" if shrinks && !has(&["full", "ملء"]) => *a = act("minimize", ""),
            _ => {}
        }
    }

    // The right subject, the wrong way
    let up = has(&["ارفع", "ارفعه", "ارفعها", "زود", "زوده", "raise", "louder", "increase"]) || says(&["turn up", "turn it up"]);
    let down = has(&["نزل", "نزله", "وطي", "وطيه", "خفض", "خفضه", "قصر", "اخفض", "lower", "quieter", "decrease", "reduce"]) || says(&["turn down", "turn it down"]);
    if up != down && !negated {
        for a in acts.iter_mut() {
            let right = match (a.what.as_str(), up) {
                ("video_quieter", true) => "video_louder",
                ("pc_quieter", true) => "pc_louder",
                ("darker", true) => "brighter",
                ("video_louder", false) => "video_quieter",
                ("pc_louder", false) => "pc_quieter",
                ("brighter", false) => "darker",
                _ => continue,
            };
            a.what = right.into();
        }
    }
    // "Go back ten seconds" left the page
    let time = has(&["second", "seconds", "minute", "minutes", "ثانيه", "ثواني", "ثوان", "دقيقه", "دقايق", "دقائق"]);
    for a in acts.iter_mut().filter(|_| time) {
        match a.what.as_str() {
            "back" => a.what = "skip_back".into(),
            "forward" => a.what = "skip_forward".into(),
            // "Skip five seconds" went back
            "skip_back" if has(&["skip", "forward", "ahead", "تخطي", "تخط", "قدم"]) && !has(&["back", "rewind", "رجع", "ارجع", "ورا"]) => a.what = "skip_forward".into(),
            _ => {}
        }
    }

    // "Make this window bigger" was clicked on, and in Arabic it became the light of the screen
    let window = has(&["window", "النافذه", "نافذه"]) && !has(&["windows", "all", "كل", "close", "open", "سكر", "افتح"]) && t.len() <= 6;
    let (small, big) = (has(&["minimize", "minimise", "smaller", "صغر", "صغرها"]), has(&["maximize", "maximise", "bigger", "larger", "كبر", "كبرها"]));
    if window && small != big && !negated && !acts.is_empty() {
        *acts = vec![act(if small { "minimize" } else { "maximize" }, "")];
        return;
    }
    // What is written or shown there can only be seen, not known
    let there = says(&["this message", "this error", "this page", "this text", "the button", "this button", "هذا الخطا", "هذي الرساله", "في الرساله", "هذا الزر", "لون الزر", "هذي الصفحه"]);
    if there && ["what", "which", "وش", "ايش", "شنو"].contains(&first) && matches!(acts.as_slice(), [a] if ["talk", "look_up"].contains(&a.what.as_str())) {
        *acts = vec![act("screen", "")];
        return;
    }

    // "Play" with the name of something to hear: it began to play a game, or opened a program nobody had named
    if let Some(what) = to_play(said) {
        let game = has(&["game", "games", "chess", "level", "لعبه", "اللعبه", "العاب", "لعبت"]);
        let named = |a: &Act| crate::intent::words(&a.text).iter().any(|w| t.contains(&w.norm) || t.iter().any(|x| x.trim_start_matches("ال") == w.norm));
        let made_up = match acts.as_slice() {
            [a, ..] if a.what == "play_game" => !game,
            // "Rain sounds" is not about the volume, "the sound" alone is
            [a] if a.what.starts_with("pc_") || a.what.starts_with("video_") => what.split_whitespace().count() > 1 && !has(&["volume", "loud", "louder", "quieter"]),
            [a, _, ..] if a.what == "open_app" => !named(a) || acts.len() > 1 && a.text.split_whitespace().count() > 1 && !line.contains(&a.text.to_lowercase()),
            _ => false,
        };
        if made_up {
            *acts = vec![act("search_youtube", &what)];
        }
    }

    // "Open Steam and start the first game" chooses from a list, it does not play for the user
    if acts.len() > 1 && has(&["first", "second", "third", "last", "اول", "ثاني", "ثالث", "اخر"]) {
        if let Some(last) = acts.last_mut().filter(|a| a.what == "play_game") {
            let which = t.iter().position(|w| ["first", "second", "third", "last", "اول", "ثاني", "ثالث", "اخر"].contains(&w.as_str())).unwrap_or(0);
            *last = act("click", &t[which..].join(" "));
        }
    }
    let [only] = acts.as_mut_slice() else { return };

    // "Take me to the front page of this site" can only be done on the page itself
    let here = says(&["this site", "this website", "this page", "this article", "this app", "this program", "this window", "the site", "the website", "this menu"])
        || (has(&["هذا", "هذي", "هذه", "ذا", "ذي", "بهذا", "بهذي"]) && has(&["الموقع", "موقع", "الصفحه", "صفحه", "المقال", "المقاله", "البرنامج", "التطبيق", "النافذه", "القائمه"]))
        || has(&["بالموقع", "هالموقع", "هالصفحه", "هالبرنامج", "الموقع", "here", "هنا"])
        || (has(&["open", "show", "افتح", "وريني"]) && has(&["article", "section", "menu", "مقال", "مقاله", "القائمه"]));
    let asks = crate::intent::is_question(said) || has(&["why", "how", "who", "what", "ليش", "كيف", "وش", "مين"]) && !has(&["want", "ابغي", "ابي", "show", "وريني"]);
    let elsewhere = has(&["search", "google", "ابحث", "قوقل", "جوجل", "دور"]);
    if here && t.len() > 3 && !asks && !elsewhere && ["talk", "search_google", "search_youtube", "open_site", "open_app", "switch_tab"].contains(&only.what.as_str()) {
        *only = act("click", said.trim());
        return;
    }

    let enter = says(&["log me in", "sign me in", "log in", "sign in", "sign me up", "سجل دخول", "سجل دخولي", "تسجيل الدخول"]);
    if enter && !asks && ["talk", "search_google", "open_site"].contains(&only.what.as_str()) && t.len() <= 5 {
        *only = act("click", said.trim());
        return;
    }

    if says(&["next page", "الصفحه التاليه", "للصفحه التاليه", "صفحه تاليه"]) && t.len() <= 9 && ["talk", "next_tab", "back", "click", "switch_tab", "scroll_down", "next_video"].contains(&only.what.as_str()) {
        *only = act("forward", "");
        return;
    }
    if has(&["main", "home", "homepage", "الرئيسيه"]) && has(&["youtube", "اليوتيوب", "يوتيوب"]) && !asks && ["switch_tab", "talk", "search_youtube", "back"].contains(&only.what.as_str()) {
        *only = act("open_site", "youtube.com");
        return;
    }

    let light = ["brighter", "darker", "screen", "talk", "pc_louder", "pc_quieter"].contains(&only.what.as_str());
    if light && !negated && !sound && !has(&["mode", "وضع", "video", "الفيديو"]) {
        let dark = says(&["too dark", "so dark", "very dark"]) || (has(&["مظلمه", "معتمه", "ظلام"]) && has(&["الشاشه", "شاشه", "اشوف"]));
        let bright = says(&["too bright", "so bright", "very bright"]) || has(&["blinding"]) || (has(&["ساطعه", "تعمي"]) && has(&["الشاشه", "شاشه"]));
        if dark != bright {
            *only = act(if dark { "brighter" } else { "darker" }, "");
            return;
        }
    }

    let what = only.what.as_str();
    let closed = says(&["just closed", "i closed", "closed by mistake"]) || has(&["سكرتها", "قفلتها", "سكرته", "قفلته", "تسكرت", "تقفلت"]);
    let returns = has(&["back", "reopen", "restore", "رجع", "ترجع", "رجعه", "رجعها", "ارجع", "رجعلي"]);
    let page = has(&["tab", "page", "التبويب", "تبويب", "الصفحه", "صفحه"]);
    let missed = has(&["فاتني", "missed"]) || says(&["رجع الفيديو", "رجع المقطع"]) || (says(&["رجع شوي", "ارجع شوي"]) && video);
    let full = says(&["ملء الشاشه", "full screen"]) || has(&["fullscreen"]);
    let new = if closed && returns && page {
        act("reopen_tab", "")
    } else if ["video_mute", "pc_mute"].contains(&what) && video && has(&["pause", "وقف", "اوقف", "وقفه", "وقفها"]) && !sound {
        act("pause", "")
    } else if ["skip_back", "back", "skip_forward"].contains(&what)
        && has(&["skip", "تخطي", "تخط"])
        && !returns
        && !has(&["second", "seconds", "minute", "ahead", "forward", "ثواني", "ثانيه", "دقيقه", "شوي", "intro", "المقدمه"])
    {
        act("next_video", "")
    } else if has(&["قدم", "قدمه"]) && video && !page {
        act("skip_forward", "")
    } else if ["back", "scroll_up", "talk", "pause", "play"].contains(&what) && missed && returns {
        act("skip_back", "")
    } else if says(&["قدام صفحه", "صفحه قدام", "الصفحه اللي بعدها", "page after this", "page after this one"]) {
        act("forward", "")
    } else if what != "video_unmute" && says(&["رجع الصوت", "رجع صوت الجهاز", "رجع صوت الكمبيوتر"]) {
        act("pc_unmute", "")
    } else if full && (has(&["exit", "leave", "اطلع", "اخرج"]) || says(&["get out"])) {
        act("press", "esc")
    } else if what == "open_app" && only.text.to_lowercase().contains("windows update") {
        act("settings", "update")
    } else if ["talk", "screen", "back"].contains(&what) && t.len() <= 4 && has(&["اطلع", "انزل", "نزل"]) && has(&["فوق", "تحت"]) {
        act(if has(&["فوق"]) { "scroll_up" } else { "scroll_down" }, "")
    } else if what == "new_tab" {
        // "Open gmail in another tab" opened an empty one
        let site = words(said).iter().find_map(|w| crate::input::resolve_app_target(&w.norm).filter(|s| s.starts_with("https://")));
        match site {
            Some(url) => act("open_site", &url),
            None => return,
        }
    } else {
        return;
    };
    *only = new;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(said: &str, got: &[(&str, &str)]) -> Vec<String> {
        let mut acts: Vec<Act> = got.iter().map(|(w, t)| act(w, t)).collect();
        settle(said, &mut acts);
        acts.into_iter().map(|a| a.what).collect()
    }

    #[test]
    fn what_shall_be_heard_is_no_game() {
        let after = |said: &str, steps: &[(&str, &str)]| {
            let mut a: Vec<Act> = steps.iter().map(|s| act(s.0, s.1)).collect();
            settle(said, &mut a);
            a.iter().map(|a| format!("{}:{}", a.what, a.text)).collect::<Vec<_>>().join(";")
        };
        assert_eq!(after("شغل لي سورة الكهف", &[("play_game", "سورة الكهف")]), "search_youtube:سورة الكهف");
        assert_eq!(after("play some lofi music", &[("open_app", "music player"), ("click", "lofi music")]), "search_youtube:lofi music");
        assert_eq!(after("شغل لي سورة الكهف", &[("open_app", "notepad"), ("type", "سورة الكهف"), ("press", "enter")]), "search_youtube:سورة الكهف");
        // A game, a program that was named, and things on the screen stay as they are
        assert_eq!(after("play a chess game for me", &[("play_game", "")]), "play_game:");
        assert_eq!(after("play the first video", &[("click", "the first video")]), "click:the first video");
        assert_eq!(after("شغل ديسكورد", &[("open_app", "discord")]), "open_app:discord");
        assert_eq!(after("go back ten seconds", &[("back", "")]), "skip_back:");
        assert_eq!(after("go back to the last page", &[("back", "")]), "back:");
        assert_eq!(after("شغل لي صوت مطر", &[("pc_louder", "40")]), "search_youtube:صوت مطر");
        assert_eq!(after("شغل الصوت", &[("pc_unmute", "")]), "pc_unmute:");
        assert_eq!((after("صغر النافذة", &[("darker", "")]), after("make this window bigger", &[("click", "the window"), ("click", "make it bigger")])), ("minimize:".into(), "maximize:".into()));
        assert_eq!(after("close all the windows", &[("close_window", "")]), "close_window:");
        assert_eq!((after("وش لون الزر", &[("talk", "")]), after("what does this error say", &[("talk", "")])), ("screen:".into(), "screen:".into()));
        assert_eq!(after("what is a button", &[("talk", "")]), "talk:");
    }

    #[test]
    fn a_change_is_more_than_a_page_of_settings() {
        assert_eq!(after("change the time zone to Dubai", &[("settings", "date")]), ["task"]);
        assert_eq!(after("شغل الوضع الليلي", &[("settings", "night light")]), ["task"]);
        assert_eq!(after("make the text bigger everywhere", &[("settings", "display"), ("task", "x")]), ["task"]);
        assert_eq!(after("open the sound settings", &[("settings", "sound")]), ["settings"]);
        assert_eq!((after("get me the paint", &[("task", "open the Paint")]), after("open the file menu", &[("task", "open the file menu")])), (vec!["open_app".to_string()], vec!["task".to_string()]));
        assert_eq!(after("I am tired of this one, play another", &[("search_youtube", "another video")]), ["next_video"]);
        assert_eq!(after("make the text on this page bigger", &[("pc_louder", "")]), ["task"]);
        assert_eq!(after("restart the pc in twenty minutes", &[("timer", "20 minutes | restart")]), ["shut_down"]);
        assert_eq!((after("Turn off the device", &[("pc_mute", "")]), after("turn off the sound of the device", &[("pc_mute", "")])), (vec!["shut_down".to_string()], vec!["pc_mute".to_string()]));
        assert_eq!(after("remind me to restart the pc in an hour", &[("timer", "1 hour | restart the pc")]), ["timer"]);
    }

    #[test]
    fn the_wrong_way_round() {
        assert_eq!(after("it is too dark, I can't see", &[("darker", "")]), ["brighter"]);
        assert_eq!(after("الشاشة مظلمة ما اشوف", &[("screen", "")]), ["brighter"]);
        assert_eq!(after("صوت المقطع واطي ارفعه", &[("video_quieter", "")]), ["video_louder"]);
        assert_eq!(after("لو سمحت وقف الاغنية", &[("video_mute", "")]), ["pause"]);
        assert_eq!(after("skip this video", &[("skip_back", "")]), ["next_video"]);
        assert_eq!(after("قدم الفيديو شوي", &[("video_louder", "")]), ["skip_forward"]);
        assert_eq!(after("فاتني الكلام رجع شوي", &[("back", "")]), ["skip_back"]);
        assert_eq!(after("يا ليت ترجع لي الصفحة اللي سكرتها", &[("back", "")]), ["reopen_tab"]);
        assert_eq!(after("open gmail in another tab", &[("new_tab", "")]), ["open_site"]);
    }

    #[test]
    fn what_the_page_offers_is_done_there() {
        assert_eq!(after("take me to the front page of this site", &[("search_google", "x")]), ["click"]);
        assert_eq!(after("I want to give money to support this site", &[("talk", "")]), ["click"]);
        assert_eq!(after("ودني للصفحة الرئيسية في هذا الموقع", &[("open_site", "x")]), ["click"]);
        assert_eq!(after("make an account here", &[("talk", "")]), ["click"]);
        assert_eq!(after("log me in", &[("talk", "")]), ["click"]);
        assert_eq!(after("open a random article", &[("search_google", "x")]), ["click"]);
        assert_eq!(after("what is this site about", &[("talk", "")]), ["talk"]);
        assert_eq!(after("I am here", &[("talk", "")]), ["talk"]);
        assert_eq!(after("search google for this site", &[("search_google", "x")]), ["search_google"]);
    }

    #[test]
    fn copied_text_and_smaller_windows() {
        assert_eq!(after("copy this, open notepad and paste it", &[("copy_link", ""), ("open_app", "notepad"), ("type", "")]), ["press", "open_app", "press"]);
        assert_eq!(after("copy the link", &[("copy_link", "")]), ["copy_link"]);
        assert_eq!(after("وقف الفيديو وصغر الصفحة", &[("pause", ""), ("fullscreen", "")]), ["pause", "minimize"]);
    }

    #[test]
    fn choosing_and_skipping() {
        assert_eq!(after("افتح ستيم وشغل اول لعبة", &[("open_app", "steam"), ("play_game", "")]), ["open_app", "click"]);
        assert_eq!(after("تخطى هذا المقطع", &[("skip_forward", "")]), ["next_video"]);
        assert_eq!(after("skip ten seconds", &[("skip_forward", "")]), ["skip_forward"]);
    }

    #[test]
    fn steps_nobody_asked_for() {
        assert_eq!(after("connect my headphones, switch the bluetooth on", &[("bluetooth_on", ""), ("pc_louder", "")]), ["bluetooth_on"]);
        assert_eq!(after("turn bluetooth on and raise the sound", &[("bluetooth_on", ""), ("pc_louder", "")]), ["bluetooth_on", "pc_louder"]);
        assert_eq!(after("mute the video but keep the computer sound", &[("video_mute", ""), ("pc_unmute", "")]), ["video_mute"]);
    }

    #[test]
    fn from_the_last_sessions() {
        assert_eq!(after("Why did you stop", &[("play", "continue")]), ["talk"]);
        assert_eq!(after("You did it not search for Amazon you just opened a new tab and uh did nothing", &[("close_tab", "")]), ["talk"]);
        assert_eq!(after("What if you don't have anything in your inventory", &[("click", "the inventory slot or button")]), ["talk"]);
        assert_eq!(after("If you don't have anything in your inventory", &[("click", "the inventory slot or button")]), ["talk"]);
        assert_eq!(after("what about the video that with the title the pedestrian what is under it", &[("click", "the video")]), ["screen"]);
        assert_eq!(after("close the task manager and open the downloads folder", &[("open_app", "task manager"), ("close_window", "task manager"), ("click", "downloads folder")]), ["close_window", "click"]);
        assert_eq!(after("open the task manager then close the task manager", &[("open_app", "task manager"), ("close_window", "task manager")]), ["open_app", "close_window"]);
        assert_eq!(after("Okay, try to open the inventory now", &[("click", "inventory button (E)")]), ["press"]);
        assert_eq!(after("Okay just to close this video I don't need it", &[("click", "close")]), ["close_tab"]);
        assert_eq!(after("go to the next page", &[("next_tab", "")]), ["forward"]);
        assert_eq!(after("ارجع للصفحة التالية", &[("back", "")]), ["forward"]);
        assert_eq!(after("Go to the main YouTube page", &[("switch_tab", "YouTube")]), ["open_site"]);
        assert_eq!(after("Tell me what 15 plus 20 is, and after that open YouTube", &[("talk", "35"), ("search_youtube", "")]), ["talk", "open_site"]);
        assert_eq!(after("Start the YouTube video", &[("search_youtube", "")]), ["search_youtube"]);
        assert_eq!(after("Okay, wait, wait, wait. Do you see a new world with the date on it", &[("wait", ""), ("wait", ""), ("wait", "")]), ["screen"]);
        assert_eq!(after("wait 5 seconds then scroll down", &[("wait", "5"), ("scroll_down", "")]), ["wait", "scroll_down"]);
    }

    #[test]
    fn right_answers_stay() {
        for (said, what) in [
            ("why did you close the tab", "talk"),
            ("turn on dark mode, it is too bright", "click"),
            ("mute the song", "video_mute"),
            ("go back", "back"),
            ("رجعني للصفحة", "back"),
            ("lower the volume", "pc_quieter"),
            ("raise the volume", "pc_louder"),
            ("open a new tab", "new_tab"),
            ("make the video full screen", "fullscreen"),
            ("go back to the last page", "back"),
            ("is the picture too dark in this photo", "click"),
        ] {
            assert_eq!(after(said, &[(what, "")]), [what], "{said}");
        }
    }
}
