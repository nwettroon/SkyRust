//! Commands with several jobs, and what became of each.

use super::*;

pub(super) type Rest = (Instant, String, Vec<crate::brain::Act>);
/// Number and words of a job.
pub(super) type Job = (usize, String);

/// Why a job of a long command is not done.
#[derive(Clone)]
pub(super) enum Trouble {
    /// Several things could be meant.
    Pick(Pick),
    /// Something of another name was found: the command as it would be then.
    Meant(String),
    /// The page wants the user: a sign-in, a robot check.
    Page,
    /// It did not work; what the program said about it.
    Wrong(String),
    /// Paying, deleting or sending: the last press waits for the user.
    Danger(crate::danger::Held),
}

/// A job that needs the user. It is asked about when everything that does not hang on it is done.
#[derive(Clone)]
pub(super) struct Later {
    pub(super) job: Job,
    pub(super) trouble: Trouble,
    /// The steps still to do in it.
    pub(super) rest: Option<Rest>,
    /// Jobs that make sense only after it.
    pub(super) then: Vec<Job>,
    pub(super) place: Option<Spot>,
    pub(super) asked: Instant,
}

/// The step a command of several stopped at, in words, and the ones after it.
pub(super) static STUCK: std::sync::Mutex<Option<(String, Rest)>> = std::sync::Mutex::new(None);

/// The step of a command of several that is being done.
pub(super) static AT_STEP: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// A step had a question ("is it this one?") and the answer was neither yes nor no, or was no: the step and the ones
/// after it are kept like one that did not work. "Click on Talk instead" was done, and the rest was forgotten.
pub(super) async fn asked_at(state: &Arc<AppState>) -> Option<Later> {
    if !REST.swap(false, Ordering::SeqCst) {
        return None;
    }
    let (at, whole, acts) = WAITING.lock().unwrap().take()?;
    let what = AT_STEP.lock().unwrap().clone();
    if at.elapsed() >= PICK_WAIT || what.is_empty() {
        return None;
    }
    LATER.lock().unwrap().clear();
    *BOARD.lock().unwrap() = vec![(whole.clone(), Stand::Todo)];
    *TEXTS.lock().unwrap() = vec![what.clone()];
    let why = state.inner.read().await.last_reply.clone();
    Some(Later { job: (1, what), trouble: Trouble::Wrong(why), rest: Some((at, whole, acts)), then: Vec::new(), place: None, asked: at })
}

/// Says which step did not work and why, and keeps what is left: the reason was lost behind "I stopped at step 2", and
/// an answer to it had nothing to go on with. `before`: what was said before this step.
pub(super) async fn stuck(state: &Arc<AppState>, my_gen: u64, goal: &str, acts: &[crate::brain::Act], i: usize, before: &str) {
    let n = acts.len();
    if n < 2 || is_cancelled(state, my_gen) {
        return;
    }
    let lang = state.language().await;
    let why = state.inner.read().await.last_reply.trim().to_string();
    let why = match lang {
        _ if !why.is_empty() && why != before.trim() => why,
        Language::Ar => "جربتها وما ضبطت.".to_string(),
        _ => "I tried it and it did not work.".to_string(),
    };
    let what = crate::brain::in_words(&acts[i], false);
    note_did(&format!("you stopped at step {} of {n} ({what}), because: {why}", i + 1));
    let ar = format!("وقفت عند الخطوة {} من {n}، {}: {why}", i + 1, crate::brain::in_words(&acts[i], true));
    let en = format!("I stopped at step {} of {n}, {what}: {why}", i + 1);
    let rest: Rest = (Instant::now(), goal.to_string(), acts[i + 1..].to_vec());
    if asks_later(state) {
        *STUCK.lock().unwrap() = Some((what, rest));
        return answer(state, lang, ar, en).await;
    }
    LATER.lock().unwrap().clear();
    *BOARD.lock().unwrap() = vec![(goal.to_string(), Stand::Todo)];
    *TEXTS.lock().unwrap() = vec![what.clone()];
    set_stand(state, 1, Stand::Asks).await;
    let place = tokio::task::spawn_blocking(place_now).await.ok().flatten();
    let rest = Some(rest).filter(|r| !r.2.is_empty());
    *CURRENT.lock().unwrap() = Some(Later { job: (1, what), trouble: Trouble::Wrong(why), rest, then: Vec::new(), place, asked: Instant::now() });
    let ar = format!("{ar} قل لي كيف أسويها، أو «جرب مرة ثانية»، أو «خلها».");
    answer(state, lang, ar, format!("{en} Tell me how to do it, or say try again, or skip it.")).await;
}

/// Whether the user's words are about the job that did not work. What is plain is not asked: the small models took
/// "it is a website, not a program" for something else.
pub(super) async fn belongs(state: &Arc<AppState>, my_gen: u64, job: &str, why: &str, said: &str) -> bool {
    if again_or_leave(said).is_some() {
        return true;
    }
    if let Some(plain) = crate::mend::speaks_of_it(said) {
        return plain;
    }
    // Another button instead of the one that is not there
    let clicks = |s: &str| crate::intent::words(s).first().is_some_and(|w| matches!(w.norm.as_str(), "click" | "press" | "tap" | "اضغط"));
    if clicks(job) && clicks(said) && !crate::plan::joined(said) {
        return true;
    }
    let form = serde_json::json!({ "type": "object", "properties": { "about": { "type": "string", "enum": ["that job", "something else"] } }, "required": ["about"] });
    let ask = format!(
        "A computer assistant got stuck in a job and told the user why. Does what the user says now belong to that job, or is it something else?\n\
         Examples:\n\
         Job: open the file budget | Problem: I found nothing called budget. | User: its name is money 2025 -> that job\n\
         Job: open the file budget | Problem: I found nothing called budget. | User: open the one in downloads -> that job\n\
         Job: open the file budget | Problem: I found nothing called budget. | User: open Netflix and play a movie -> something else\n\
         Job: click Send | Problem: There is no Send on the screen. | User: click the blue arrow instead -> that job\n\
         Job: click Send | Problem: There is no Send on the screen. | User: what time is it -> something else\n\
         Job: click Send | Problem: There is no Send on the screen. | User: turn the volume down -> something else\n\n\
         Now:\nJob: {job} | Problem: {why:.200} | User: {said} ->"
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r.ok(),
        _ = wait_cancelled(state, my_gen) => None,
    };
    let about = raw.and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()).and_then(|v| v["about"].as_str().map(|a| a == "that job"));
    let about = about.unwrap_or_else(|| !crate::intent::looks_like_command(said));
    state.push_log("info", format!("🧠 كلامك {} «{job}».", if about { "عن المشكلة في" } else { "أمر جديد، مو عن" })).await;
    about
}

/// The site a name stands for when no program and no open tab is called so. The model knows its address, the network
/// whether there is one: no list of sites.
pub(super) async fn site_called(state: &Arc<AppState>, my_gen: u64, name: &str) -> Option<String> {
    if name.trim().is_empty() || name.chars().count() > 40 {
        return None;
    }
    let form = serde_json::json!({ "type": "object", "properties": { "website": { "type": "boolean" }, "address": { "type": "string" } }, "required": ["website", "address"] });
    let ask = format!(
        "Somebody asked a computer assistant to open \"{name}\". Is that the name of a well-known website? If so, give its address, like example.com. \
         If not, or if you are not sure, website is false and address is empty."
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r.ok()?,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let host = crate::mend::host(v["address"].as_str().filter(|_| v["website"].as_bool() == Some(true))?)?;
    let found = tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host((host.as_str(), 443))).await;
    let there = found.is_ok_and(|r| r.is_ok_and(|mut l| l.next().is_some()));
    state.push_log("info", format!("🌐 «{name}» موقع: {host}{}", if there { "" } else { " (ما له وجود)" })).await;
    there.then_some(host)
}

/// Nothing here is called so, but there is a site of that name.
pub(super) async fn ask_site(state: &Arc<AppState>, name: &str, host: &str) {
    *MEANT.lock().unwrap() = Some((Instant::now(), format!("open https://{host}")));
    if asks_later(state) {
        return;
    }
    let ar = format!("ما لقيت «{name}» عندك. أفتح موقع {host}؟ قل نعم أو لا.");
    answer(state, state.language().await, ar, format!("I found no \"{name}\" here. Shall I open the site {host}? Say yes or no.")).await;
}

/// The tab to go to is not open: a site that is known is opened, for any other name there may be one to ask about.
pub(super) async fn open_instead(state: &Arc<AppState>, my_gen: u64, lang: Language, name: &str) -> Option<bool> {
    let Some(url) = crate::input::resolve_app_target(name).filter(|u| u.starts_with("https://")) else {
        let host = site_called(state, my_gen, name).await?;
        ask_site(state, name, &host).await;
        return Some(true);
    };
    if !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::OpenUrl { url }])).await {
        return Some(false);
    }
    let en = format!("{name} was not open, so I opened it.");
    note_did(&en);
    answer(state, lang, format!("ما كان «{name}» مفتوح، ففتحته."), en).await;
    Some(true)
}

pub(super) static LATER: std::sync::Mutex<VecDeque<Later>> = std::sync::Mutex::new(VecDeque::new());
/// The job whose question is open now.
pub(super) static CURRENT: std::sync::Mutex<Option<Later>> = std::sync::Mutex::new(None);
/// All jobs of the last long command and how each one stands.
pub(super) static BOARD: std::sync::Mutex<Vec<(String, Stand)>> = std::sync::Mutex::new(Vec::new());
/// The same jobs the way the model gets them.
pub(super) static TEXTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// The task that keeps its questions for the end.
pub(super) static KEEPS_QUESTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Stand {
    Todo,
    Doing,
    Done,
    /// Needs the user.
    Asks,
    /// Waits for another job.
    Waits,
    Left,
}

pub(super) async fn set_stand(state: &AppState, number: usize, stand: Stand) {
    let steps: Vec<PlanStep> = {
        let mut board = BOARD.lock().unwrap();
        if let Some(b) = number.checked_sub(1).and_then(|i| board.get_mut(i)) {
            b.1 = stand;
        }
        board
            .iter()
            .map(|(text, s)| {
                let (mark, status) = match s {
                    Stand::Todo => ("", "pending"),
                    Stand::Doing => ("", "in_progress"),
                    Stand::Done => ("", "done"),
                    Stand::Asks => ("❓ ", "pending"),
                    Stand::Waits => ("⏳ ", "pending"),
                    Stand::Left => ("⏭️ ", "done"),
                };
                PlanStep { title: format!("{mark}{text}"), status: status.to_string() }
            })
            .collect()
    };
    state.inner.write().await.plan_steps = steps;
}

pub(super) fn count_stand(stand: Stand) -> usize {
    BOARD.lock().unwrap().iter().filter(|b| b.1 == stand).count()
}

/// Before a press that cannot be taken back.
pub async fn ask_danger(state: &Arc<AppState>, held: &crate::danger::Held) {
    state.push_log("info", "✋ أحتاج موافقتك قبل ما أضغط.").await;
    let (ar, en) = (held.question(true), held.question(false));
    answer(state, state.language().await, ar, en).await;
}

/// The user said no, or nothing at all: the task ends there, so that it does not look for another way to the same thing.
pub async fn danger_refused(state: &Arc<AppState>, said: Option<bool>) {
    state.task_gen.fetch_add(1, Ordering::SeqCst);
    state.running_flag.store(false, Ordering::SeqCst);
    WAITING.lock().unwrap().take();
    REST.store(false, Ordering::SeqCst);
    let (ar, en) = match said {
        Some(false) => ("تمام، ما سويتها ووقفت.", "Okay, I did not do it and stopped."),
        Some(true) => ("تغيرت الشاشة وما عاد أشوف نفس الزر، فما ضغطت شي.", "The screen changed and I no longer see the same button, so I pressed nothing."),
        None => ("ما رديت علي، فما ضغطت شي ووقفت.", "You did not answer, so I pressed nothing and stopped."),
    };
    note_did("you asked before something that cannot be taken back, and did not do it");
    answer(state, state.language().await, ar.into(), en.into()).await;
}

/// The question before a press that waits for the user, in Arabic and English.
pub fn danger_question() -> Option<(String, String)> {
    if let (Some(ar), Some(en)) = (crate::danger::question(true), crate::danger::question(false)) {
        return Some((ar, en));
    }
    match &CURRENT.lock().unwrap().as_ref().filter(|c| c.asked.elapsed() < PICK_WAIT)?.trouble {
        Trouble::Danger(h) => Some((h.question(true), h.question(false))),
        _ => None,
    }
}

pub fn keeps_questions(state: &AppState) -> bool {
    asks_later(state)
}

pub(super) fn asks_later(state: &AppState) -> bool {
    let task = KEEPS_QUESTIONS.load(Ordering::SeqCst);
    task != 0 && task == state.task_gen.load(Ordering::SeqCst)
}

/// A question about the last step is open.
pub(super) fn has_question(state: &AppState) -> bool {
    state.pending_pick.lock().unwrap().is_some() || MEANT.lock().unwrap().is_some() || crate::danger::is_held()
}

/// A window, and in a browser the tab, to come back to.
#[derive(Clone)]
pub(super) struct Spot {
    pub(super) window: isize,
    pub(super) tab: Option<(usize, String)>,
}

pub(super) fn place_now() -> Option<Spot> {
    let window = front_window()?.0;
    let tab = crate::uia::front_browser().filter(|b| *b == window).and_then(|b| {
        let list = crate::tabs::list(b);
        let at = list.iter().position(|t| t.current)?;
        Some((at, crate::tabs::title(&list[at].item.name)))
    });
    Some(Spot { window, tab })
}

/// Of two tabs with the same title the one nearest to where it was: new ones open at the end.
pub(super) fn go_back_to(place: &Spot) -> bool {
    if !focus_window(place.window) {
        return false;
    }
    let Some((at, title)) = &place.tab else { return true };
    let list = crate::tabs::list(place.window);
    let same = list.iter().enumerate().filter(|(_, t)| crate::tabs::title(&t.item.name) == *title).min_by_key(|(i, _)| i.abs_diff(*at));
    // A page renames its tab while it loads: "(31) YouTube" became the name of the song
    same.map(|(_, t)| t).or_else(|| list.get(*at)).is_some_and(|t| t.current || crate::tabs::select(t))
}

/// What the user says about a job that did not work: `Some(true)` try it again, `Some(false)` leave it.
pub(super) fn again_or_leave(text: &str) -> Option<bool> {
    let w: Vec<String> = crate::intent::words(text).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| w.iter().any(|x| l.contains(&x.as_str()));
    if w.len() > 5 {
        return None;
    }
    if has(&["skip", "leave", "cancel", "forget", "nevermind", "خلها", "خليها", "اتركها", "اترك", "تجاوز", "تجاوزها", "الغاء", "الغها", "كنسل", "خلاص"]) {
        return Some(false);
    }
    if has(&["again", "retry", "ثانيه", "عيد", "عيدها", "اعد", "اعدها", "جرب", "جربها"]) {
        return Some(true);
    }
    crate::intent::yes_or_no(text)
}

/// Which of the jobs still to do make no sense before this one is done. The model decides, one job at a time: with
/// examples it was right for 29 of 30 pairs, asked about a whole list it let everything wait. Nothing is asked as
/// long as every job works.
pub(super) async fn hang_on(state: &Arc<AppState>, my_gen: u64, broken: &Job, open: &[Job]) -> Vec<usize> {
    const EXAMPLES: &str = "Examples:\n\
        A: open Word | B: write a letter | B needs A: yes (it writes in the program of A)\n\
        A: open Word | B: open Netflix and play a movie | B needs A: no\n\
        A: go to eBay | B: click on the cheapest one | B needs A: yes (it is on the page of A)\n\
        A: play a song | B: copy the invoice file to the documents | B needs A: no\n\
        A: go to eBay | B: open the music folder | B needs A: no\n\
        A: make a new folder | B: put the photos in it | B needs A: yes\n\
        A: play a song | B: turn off the sound | B needs A: no\n";
    let form = serde_json::json!({ "type": "object", "properties": { "needs": { "type": "string", "enum": ["yes", "no"] } }, "required": ["needs"] });
    let needs = |a: String, b: String| {
        let ask = format!("A computer assistant could not do job A. Does job B need what A opens, writes, finds or makes?\n{EXAMPLES}\nNow:\nA: {a} | B: {b} | B needs A:");
        let form = form.clone();
        async move {
            let messages = serde_json::json!([{ "role": "user", "content": ask }]);
            let raw = tokio::select! {
                r = ask_mind(state, messages, Some(&form)) => r.ok(),
                _ = wait_cancelled(state, my_gen) => None,
            };
            let said = raw.and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()).and_then(|v| v["needs"].as_str().map(|n| n == "yes"));
            // Without an answer the one that says "it" waits
            said.unwrap_or_else(|| crate::intent::words(&b).iter().any(|w| matches!(w.norm.as_str(), "it" | "them" | "there" | "فيه" | "فيها")))
        }
    };
    let mut waits: Vec<usize> = Vec::new();
    let mut before = broken.1.clone();
    for job in open {
        // What follows a waiting job may belong to that one
        if needs(before.clone(), job.1.clone()).await {
            waits.push(job.0);
            before = format!("{before} and {}", job.1);
        } else {
            // After a job of its own the next one leans on that one
            break;
        }
    }
    waits
}

/// The user said how a job should be done instead: "the one called Minecraft". Together they are one command.
pub(super) async fn put_right(state: &Arc<AppState>, my_gen: u64, job: &str, trouble: &str, said: &str) -> String {
    // The small models mix up an Arabic answer with an English job
    let english = in_english(state, said).await;
    let said = english.as_deref().unwrap_or(said);
    let ask = format!(
        "You turn what a user says into the next command for a computer assistant.\n\
         The job: open the file budget\nProblem: I found nothing called budget.\nThe user says: its name is money 2025\nCommand: open the file money 2025\n\n\
         The job: play the song Hello on YouTube\nProblem: It does not look finished.\nThe user says: the one by Adele\nCommand: play the song Hello by Adele on YouTube\n\n\
         The job: {job}\nProblem: {trouble}\nThe user says: {said}\n\
         Write the command in plain English like above, never as program code. Keep the parts of the job the user did not change."
    );
    let form = serde_json::json!({ "type": "object", "properties": { "command": { "type": "string" } }, "required": ["command"] });
    let messages = serde_json::json!([{ "role": "user", "content": ask }]);
    let raw = tokio::select! {
        r = ask_mind(state, messages, Some(&form)) => r.ok(),
        _ = wait_cancelled(state, my_gen) => None,
    };
    raw.and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok())
        .and_then(|v| v["command"].as_str().map(|c| c.trim().to_string()))
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| said.to_string())
}

/// English text of ours for a question in Arabic; as it is when that fails.
pub(super) async fn in_arabic(state: &Arc<AppState>, my_gen: u64, text: &str) -> String {
    let form = serde_json::json!({ "type": "object", "properties": { "arabic": { "type": "string" } }, "required": ["arabic"] });
    let messages = serde_json::json!([{ "role": "user", "content": format!("Translate into simple Arabic, one short sentence. Keep names as they are: {text}") }]);
    let raw = tokio::select! {
        r = ask_mind(state, messages, Some(&form)) => r.ok(),
        _ = wait_cancelled(state, my_gen) => None,
    };
    raw.and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok())
        .and_then(|v| v["arabic"].as_str().map(|c| c.trim().trim_end_matches('.').to_string()))
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| text.to_string())
}

/// The next job that needs the user: back to its page, then the question. When there is none the whole is done.
pub(super) async fn ask_next(state: &Arc<AppState>, my_gen: u64) {
    KEEPS_QUESTIONS.store(0, Ordering::SeqCst);
    let lang = state.language().await;
    let n = BOARD.lock().unwrap().len();
    let (done, left) = (count_stand(Stand::Done), count_stand(Stand::Left));
    let Some(mut next) = LATER.lock().unwrap().pop_front() else {
        if n == 1 {
            let (ar, en) = if left == 0 { ("تم، كملت الباقي.", "Done, I finished the rest.") } else { ("تمام، تركتها.", "Okay, I left it.") };
            answer(state, lang, ar.into(), en.into()).await;
        } else if left == 0 {
            answer(state, lang, format!("خلصت المهام كلها ({n})."), format!("All {n} jobs are done.")).await;
        } else {
            answer(state, lang, format!("خلصت. سويت {done} من {n} وتركت {left}."), format!("Finished. I did {done} of {n} and left out {left}.")).await;
        }
        return;
    };
    if let Some(place) = next.place.clone() {
        let back = tokio::task::spawn_blocking(move || go_back_to(&place)).await.unwrap_or(false);
        if !back {
            state.push_log("warn", format!("ما قدرت أرجع لصفحة المهمة {}.", next.job.0)).await;
        }
        settle(state, my_gen, Duration::from_secs(3)).await;
        if is_cancelled(state, my_gen) {
            return;
        }
    }
    // In the user's own words where they are known
    let name = BOARD.lock().unwrap().get(next.job.0.wrapping_sub(1)).map_or(String::new(), |b| b.0.clone());
    let name = if name.is_empty() { next.job.1.clone() } else { name };
    let name = if lang == Language::Ar && crate::ollama::script_of(&name) != Some(Language::Ar) { in_arabic(state, my_gen, &name).await } else { name };
    let (ar, en) = if n == 1 {
        (String::new(), String::new())
    } else {
        (format!("سويت {done} من {n}. باقي المهمة {}، {name}: ", next.job.0), format!("I did {done} of {n}. Left is job {}, {name}: ", next.job.0))
    };
    state.push_log("info", format!("❓ المهمة {}: {}", next.job.0, next.job.1)).await;
    next.asked = Instant::now();
    *CURRENT.lock().unwrap() = Some(next.clone());
    match next.trouble {
        Trouble::Pick(pick) => ask_pick_after(state, lang, pick, (&ar, &en)).await,
        Trouble::Meant(command) if command.starts_with("open https://") => {
            let host = command.trim_start_matches("open https://").to_string();
            *MEANT.lock().unwrap() = Some((Instant::now(), command));
            answer(state, lang, format!("{ar}ما لقيته عندك. أفتح موقع {host}؟ قل نعم أو لا."), format!("{en}I did not find it here. Shall I open the site {host}? Say yes or no.")).await;
        }
        Trouble::Meant(command) if is_agreed(&command) => {
            *MEANT.lock().unwrap() = Some((Instant::now(), command.clone()));
            let what = command.trim_end_matches(" (yes)");
            answer(state, lang, format!("{ar}أسويها؟ «{what}». قل نعم أو لا."), format!("{en}shall I really do this: {what}? Say yes or no.")).await;
        }
        Trouble::Meant(command) => {
            *MEANT.lock().unwrap() = Some((Instant::now(), command.clone()));
            answer(state, lang, format!("{ar}تقصد «{command}»؟ قل نعم أو لا."), format!("{en}do you mean \"{command}\"? Say yes or no.")).await;
        }
        Trouble::Danger(held) => answer(state, lang, format!("{ar}{}", held.question(true)), format!("{en}{}", held.question(false))).await,
        Trouble::Page => answer(state, lang, format!("{ar}فيه شي بالصفحة لازم تسويه أنت. خلصه وقل «كمل»."), format!("{en}something on the page is for you to do. Do it, then say continue.")).await,
        Trouble::Wrong(why) => {
            let why = match (why.is_empty(), lang) {
                (true, Language::Ar) => "ما ضبطت معي.".to_string(),
                (true, _) => "it did not work.".to_string(),
                _ => why,
            };
            answer(
                state,
                lang,
                format!("{ar}{why} قل لي كيف أسويها، أو «جرب مرة ثانية»، أو «خلها»."),
                format!("{en}{why} Tell me how to do it, or say try again, or skip it."),
            )
            .await;
        }
    }
}

/// The user answered. `retry` is the job as it should be done now; without it the answer itself was the missing step.
/// `leave`: not this one, nor what hangs on it.
pub(super) async fn resume(state: &Arc<AppState>, my_gen: u64, later: Later, retry: Option<String>, leave: bool) {
    let number = later.job.0;
    if leave {
        for n in std::iter::once(number).chain(later.then.iter().map(|t| t.0)) {
            set_stand(state, n, Stand::Left).await;
        }
        return ask_next(state, my_gen).await;
    }
    let mut works = true;
    if let Some(text) = retry {
        works = run_job(state, my_gen, (number, text), &[]).await;
    } else if let Trouble::Danger(held) = &later.trouble {
        // The one press that was put off
        let (st, held, speed) = (state.clone(), held.clone(), state.inner.read().await.cursor_speed);
        let name = held.label.clone();
        let pressed = tokio::task::spawn_blocking(move || {
            let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
            crate::danger::press(&held, &mut st.hand(), profile, &st.stop_flag)
        });
        works = pressed.await.unwrap_or(false);
        if works {
            state.push_log("step", format!("⚡ وافقت، فضغطت: {name}")).await;
        } else {
            answer(state, state.language().await, "تغيرت الشاشة وما عاد أشوف نفس الزر، فما ضغطت شي.".into(), "The screen changed and I no longer see the same button, so I pressed nothing.".into()).await;
            set_stand(state, number, Stand::Left).await;
            return ask_next(state, my_gen).await;
        }
    }
    if let (true, Some((_, whole, acts))) = (works && !is_cancelled(state, my_gen), later.rest.clone()) {
        KEEPS_QUESTIONS.store(my_gen, Ordering::SeqCst);
        settle(state, my_gen, Duration::from_secs(5)).await;
        clear_question(state).await;
        // What was left out or is done by now is not looked for on the screen
        let last = acts.last().map(|a| crate::brain::in_words(a, false));
        let job = match (&later.trouble, last) {
            (Trouble::Wrong(_), Some(last)) => (number, last),
            _ => later.job.clone(),
        };
        let ok = carry_out(state, my_gen, false, &whole, (0, String::new()), acts).await.unwrap_or(false);
        works = note_outcome(state, my_gen, &job, ok, &[]).await;
    }
    if is_cancelled(state, my_gen) {
        return;
    }
    if works {
        set_stand(state, number, Stand::Done).await;
        for t in &later.then {
            set_stand(state, t.0, Stand::Todo).await;
        }
        run_list(state, my_gen, later.then).await;
    } else if let Some(again) = LATER.lock().unwrap().iter_mut().rev().find(|l| l.job.0 == number) {
        again.then = later.then;
        // The answer did not help either: the steps after it are still to do
        if again.rest.is_none() {
            again.rest = later.rest;
        }
    }
    if !is_cancelled(state, my_gen) {
        ask_next(state, my_gen).await;
    }
}

pub(super) async fn clear_question(state: &AppState) {
    state.step_failed.store(false, Ordering::Relaxed);
    WAITING.lock().unwrap().take();
    STUCK.lock().unwrap().take();
    crate::danger::forget();
    MEANT.lock().unwrap().take();
    state.pending_pick.lock().unwrap().take();
    state.inner.write().await.last_reply.clear();
}

/// What the screen can prove. A copied file, the volume or a closed window is known without looking.
pub(super) fn shows_result(job: &str) -> bool {
    let w: Vec<String> = crate::intent::words(job).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| w.iter().any(|x| l.contains(&x.as_str()));
    has(&["open", "play", "search", "write", "type", "go", "launch", "show", "find", "click", "افتح", "شغل", "ابحث", "اكتب", "روح"])
        && !w.first().is_some_and(|f| ["close", "copy", "paste", "minimize", "mute", "delete", "wait", "سكر", "انسخ", "صغر", "احذف"].contains(&f.as_str()))
        && !has(&["volume", "الصوت", "copy", "انسخ"])
        && !is_question(job)
}

/// Looks at the screen after a job and names what of it is not done. Of 16 finished and unfinished jobs the
/// model judged all rightly; describing the screen first made it worse.
pub(super) async fn still_missing(state: &Arc<AppState>, my_gen: u64, job: &str) -> Option<String> {
    if !shows_result(job) {
        return None;
    }
    let started = Instant::now();
    // A playing video never stands still
    settle(state, my_gen, Duration::from_millis(2000)).await;
    // The page of results carries the search in its title: the model still said that it was not finished
    if crate::mend::search_shows(job, &foreground_title()) {
        state.push_log("info", "🔎 عنوان الصفحة يبين إن البحث صار.").await;
        return None;
    }
    let form = serde_json::json!({
        "type": "object",
        "properties": { "done": { "type": "boolean" }, "missing": { "type": "string" } },
        "required": ["done", "missing"]
    });
    let ask = |front: &str| {
        format!(
            "The picture shows the user's screen after an assistant did this job: \"{job}\"\n{front}Is every part of the job done? \
             A page of search results is not the opened page, and not a playing song or video. It does not matter whether a new tab was used. \
             missing: the part that is not done, else empty."
        )
    };
    // A page that is still loading gets a second look, a program that is still starting a third
    let opens = crate::intent::words(job).iter().any(|w| matches!(w.norm.as_str(), "open" | "launch" | "start" | "افتح" | "شغل"));
    let looks = if opens { 3 } else { 2 };
    for look in 0..looks {
        if look > 0 {
            pause(state, my_gen, Duration::from_millis(if opens { 2500 } else { 1500 })).await;
        }
        // With the name of the window it was right for 20 of 20 pictures, without it for 16
        let title = crate::tabs::title(&foreground_title());
        let front = if title.is_empty() { String::new() } else { format!("The window in front is \"{title:.120}\". Other windows behind it do not matter.\n") };
        let ask = ask(&front);
        let frame = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 80, false, false)).await.ok()?.ok()?;
        #[cfg(debug_assertions)]
        let _ = std::fs::write(format!("logs/check_{look}.b64"), &frame.base64);
        let messages = serde_json::json!([{ "role": "user", "content": ask, "images": [frame.base64] }]);
        let raw = tokio::select! {
            r = ask_mind(state, messages, Some(&form)) => r,
            _ = wait_cancelled(state, my_gen) => return None,
        };
        let read = raw.map_err(|e| e.to_string()).and_then(|r| serde_json::from_str::<serde_json::Value>(&r).map_err(|_| r));
        let v = match read {
            Ok(v) => v,
            Err(e) => {
                state.push_log("warn", format!("🔎 ما قدرت أفحص الشاشة: {e:.120}")).await;
                return None;
            }
        };
        #[cfg(debug_assertions)]
        if !v["done"].as_bool()? {
            let _ = std::fs::write(format!("logs/check_no_{look}.b64"), &frame.base64);
        }
        if v["done"].as_bool()? {
            state.push_log("info", format!("🔎 تأكدت من الشاشة إنها صارت ({}ms).", started.elapsed().as_millis())).await;
            return None;
        }
        if look + 1 == looks {
            let missing = v["missing"].as_str().unwrap_or("").trim().to_string();
            // It repeats the question when it cannot name the part
            let missing = if missing.contains("part that is not done") { String::new() } else { missing };
            state.push_log("info", format!("🔎 الشاشة ما تبين إنها كملت: {missing}")).await;
            return Some(if missing.is_empty() { job.to_string() } else { missing });
        }
    }
    None
}

/// How a job ended: done, or kept for later together with the jobs that hang on it.
pub(super) async fn note_outcome(state: &Arc<AppState>, my_gen: u64, job: &Job, ok: bool, open: &[Job]) -> bool {
    let ok = ok && !state.step_failed.load(Ordering::Relaxed);
    if is_cancelled(state, my_gen) {
        return false;
    }
    let pick = state.pending_pick.lock().unwrap().take();
    let meant = MEANT.lock().unwrap().take().map(|m| m.1);
    let rest = WAITING.lock().unwrap().take();
    let stopped = STUCK.lock().unwrap().take();
    let held = crate::danger::take_held();
    // The steps ran, but did they do what was asked?
    let missing = if ok && held.is_none() && pick.is_none() && meant.is_none() && rest.is_none() { still_missing(state, my_gen, &job.1).await } else { None };
    if is_cancelled(state, my_gen) {
        return false;
    }
    let trouble = match (pick, meant) {
        _ if held.is_some() => held.map_or(Trouble::Page, Trouble::Danger),
        (Some(p), _) => Trouble::Pick(p),
        (_, Some(m)) => Trouble::Meant(m),
        _ if rest.is_some() => Trouble::Page,
        _ if missing.is_some() => {
            let missing = missing.unwrap_or_default().trim_end_matches('.').to_string();
            let arabic = state.language().await == Language::Ar;
            // Naming the whole job again says nothing
            let same = missing.eq_ignore_ascii_case(job.1.trim_end_matches('.'));
            Trouble::Wrong(match (arabic, same) {
                (true, true) => "نفذتها بس ما أشوف إنها كملت.".into(),
                (false, true) => "I did the steps, but it does not look finished.".into(),
                (true, false) => format!("نفذتها بس ما أشوف إنها كملت. الناقص: {}.", in_arabic(state, my_gen, &missing).await),
                (false, false) => format!("I did the steps, but it does not look finished. Missing: {missing}."),
            })
        }
        _ if ok => {
            set_stand(state, job.0, Stand::Done).await;
            state.push_log("info", format!("✅ المهمة {} اكتملت.", job.0)).await;
            return true;
        }
        _ => Trouble::Wrong(state.inner.read().await.last_reply.clone()),
    };
    let place = tokio::task::spawn_blocking(place_now).await.ok().flatten();
    set_stand(state, job.0, Stand::Asks).await;
    let waits = hang_on(state, my_gen, job, open).await;
    let then: Vec<Job> = open.iter().filter(|o| waits.contains(&o.0)).cloned().collect();
    for t in &then {
        set_stand(state, t.0, Stand::Waits).await;
    }
    let with = if then.is_empty() { String::new() } else { format!(" تنتظرها: {}.", then.iter().map(|t| t.0.to_string()).collect::<Vec<_>>().join("، ")) };
    state.push_log("info", format!("⏸️ المهمة {} فيها مشكلة، أرجع لها في الآخر.{with}", job.0)).await;
    // Only the step it stopped at is asked about and done again, then the ones after it
    let (job, rest) = match (stopped, &trouble) {
        (Some((text, after)), Trouble::Wrong(_)) if !ok => ((job.0, text), Some(after).filter(|r| !r.2.is_empty())),
        _ => (job.clone(), rest),
    };
    LATER.lock().unwrap().push_back(Later { job, trouble, rest, then, place, asked: Instant::now() });
    false
}

/// One job, understood as if it had been said alone. `open`: the ones that come after it.
pub(super) async fn run_job(state: &Arc<AppState>, my_gen: u64, job: Job, open: &[Job]) -> bool {
    KEEPS_QUESTIONS.store(my_gen, Ordering::SeqCst);
    clear_question(state).await;
    set_stand(state, job.0, Stand::Doing).await;
    state.push_log("info", format!("📌 مهمة {}: {}", job.0, job.1)).await;
    // "Open the copy" leans on the job before it in the command, not on the one that happened to run last
    let before = {
        let mut texts = TEXTS.lock().unwrap();
        if let Some(t) = job.0.checked_sub(1).and_then(|i| texts.get_mut(i)) {
            *t = job.1.clone();
        }
        job.0.checked_sub(2).and_then(|i| texts.get(i).cloned())
    };
    *state.last_said.lock().unwrap() = before.map(|b| (Instant::now(), b, String::new()));
    let ok = Box::pin(run_goal(state, my_gen, AgentMode::Desktop, &job.1, None)).await;
    note_outcome(state, my_gen, &job, ok, open).await
}

/// One after the other. One with a problem does not hold up those that have nothing to do with it.
pub(super) async fn run_list(state: &Arc<AppState>, my_gen: u64, list: Vec<Job>) {
    for (i, job) in list.iter().enumerate() {
        if BOARD.lock().unwrap().get(job.0.wrapping_sub(1)).is_some_and(|b| b.1 == Stand::Waits) {
            continue;
        }
        let open: Vec<Job> = list[i + 1..].iter().filter(|o| BOARD.lock().unwrap().get(o.0.wrapping_sub(1)).is_some_and(|b| b.1 != Stand::Waits)).cloned().collect();
        run_job(state, my_gen, job.clone(), &open).await;
        if is_cancelled(state, my_gen) {
            return;
        }
        settle(state, my_gen, Duration::from_millis(1200)).await;
    }
}

/// The jobs of a long command: first all that can be done, then the ones with a problem, one question at a time.
/// `said`: the command as the user gave it, before it was translated.
pub(super) async fn run_jobs(state: &Arc<AppState>, my_gen: u64, said: &str, jobs: Vec<String>) -> bool {
    let own = crate::plan::jobs(said);
    let shown = if own.len() == jobs.len() { own } else { jobs.clone() };
    *TEXTS.lock().unwrap() = jobs.clone();
    state.push_log("info", format!("📋 الأمر فيه {} مهام، أسويها وحدة وحدة.", jobs.len())).await;
    LATER.lock().unwrap().clear();
    CURRENT.lock().unwrap().take();
    *BOARD.lock().unwrap() = shown.into_iter().map(|j| (j, Stand::Todo)).collect();
    run_list(state, my_gen, jobs.into_iter().enumerate().map(|(i, j)| (i + 1, j)).collect()).await;
    if is_cancelled(state, my_gen) {
        return false;
    }
    ask_next(state, my_gen).await;
    LATER.lock().unwrap().is_empty() && CURRENT.lock().unwrap().is_none()
}

pub(super) async fn run_goal(state: &Arc<AppState>, my_gen: u64, mode: AgentMode, goal: &str, audio: Option<Vec<u8>>) -> bool {
    if let Some(ok) = Box::pin(run_agreed(state, my_gen, goal)).await {
        return ok;
    }
    // In the words of the user: translated, "cancel the shutdown" closed the window in front
    if let Some((what, chore)) = chores_in_words(goal).filter(|_| audio.is_none() && mode != AgentMode::Ask) {
        return Box::pin(run_chore(state, my_gen, goal, what, Some(chore))).await;
    }
    // Before anything is translated: a message goes out in the words it was said in
    if audio.is_none() && mode == AgentMode::Desktop {
        if let Some(ok) = Box::pin(message_asked(state, my_gen, goal)).await {
            return ok;
        }
    }
    // "Okay, scroll down": only the command counts, unless the user taught exactly these words
    let known = state.use_memory.load(Ordering::Relaxed) && state.memory.read().await.lesson(goal).is_some();
    if !known && audio.is_none() && mode == AgentMode::Desktop && !asks_later(state) && in_english_wanted(state, goal) {
        let own = crate::plan::jobs(goal);
        if !own.is_empty() {
            let lines = tokio::select! {
                l = jobs_in_english(state, &own) => l,
                _ = wait_cancelled(state, my_gen) => return false,
            };
            if let Some(lines) = lines {
                return run_jobs(state, my_gen, goal, lines).await;
            }
        }
    }
    let english = if known || audio.is_some() {
        None
    } else {
        tokio::select! {
            t = in_english(state, goal) => t,
            _ = wait_cancelled(state, my_gen) => return false,
        }
    };
    let said = goal;
    let goal = english.as_deref().unwrap_or(goal);
    let known = known || english.is_some() && state.use_memory.load(Ordering::Relaxed) && state.memory.read().await.lesson(goal).is_some();
    let goal = if known { goal } else { crate::intent::strip_opening(goal) };
    // Game mode stays on after a game: "open YouTube in a new tab" is still work for the desktop
    let mode = if mode == AgentMode::Game && !known && crate::intent::leaves_game(goal) {
        state.push_log("info", "🖥️ هذا أمر لسطح المكتب، أنفذه خارج وضع الألعاب.").await;
        AgentMode::Desktop
    } else {
        mode
    };
    let spoken = audio.is_none() && !known;
    if spoken {
        begin_did(goal);
        if let Some(on) = crate::mend::game_only(goal) {
            *LOCKED.lock().unwrap() = front_window().map(|w| w.0).filter(|_| on);
            let (ar, en) = if on {
                ("تمام، ما أسوي شي برا اللعبة لين تقول «تقدر تطلع برا اللعبة».", "Okay, I do nothing outside the game until you say: you can leave the game.")
            } else {
                ("تمام، أقدر أشتغل برا اللعبة الحين.", "Okay, I can work outside the game again.")
            };
            answer(state, state.language().await, ar.into(), en.into()).await;
            return true;
        }
        if locked_game().is_some() {
            if crate::intent::leaves_game(goal) {
                say_locked(state).await;
                return false;
            }
            if let Some(w) = locked_game().filter(|w| !crate::uia::is_in_front(*w) && close_request(goal).is_none()) {
                let _ = tokio::task::spawn_blocking(move || focus_window(w)).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
        if let Some(ok) = told_where(state, my_gen, goal).await.filter(|_| mode != AgentMode::Game) {
            return ok;
        }
        if crate::mend::asks_learned(goal) {
            return tell_learned(state).await;
        }
        if mode == AgentMode::Desktop && crate::mend::numbers_on(goal) {
            return put_numbers(state).await;
        }
        if mode == AgentMode::Desktop && crate::mend::tries_again(goal) && !asks_later(state) {
            let last = state.last_click.lock().unwrap().take().filter(|l| l.at.elapsed() < Duration::from_secs(90));
            return match last {
                // The same button once more would do the same: all that could be meant are shown
                Some(last) => retry_click(state, my_gen, goal, last).await,
                None => run_again(state, my_gen, 1).await,
            };
        }
        if let Some(right) = put_name_right(state, goal).filter(|_| mode == AgentMode::Desktop) {
            state.push_log("info", format!("🧠 تصحيح منك، أعيدها: {right}")).await;
            return run_goal_boxed(state, my_gen, mode, &right).await;
        }
        // Help for the game that was played a moment ago
        let played = PLAYED.lock().unwrap().clone().filter(|p| p.0.elapsed() < Duration::from_secs(600)).map(|p| p.1);
        if let (Some(last), Some(h)) = (played.filter(|_| crate::input::mouse_is_captured() && !crate::uia::front_is_browser()), crate::mend::hint(goal)) {
            state.push_log("info", format!("🎮 تلميح منك: {}، وأكمل: {last}", h.keys.join("+"))).await;
            *HINT.lock().unwrap() = Some(h);
            return run_plan_boxed(state, my_gen, vec![Step { text: last, game: true, ..Default::default() }]).await;
        }
        if crate::mend::stays_there(goal) {
            let kept = SCROLLED.lock().unwrap().as_mut().filter(|l| l.at.elapsed() < Duration::from_secs(600)).map(|l| {
                l.at = Instant::now();
                l.point
            });
            if let Some((x, y)) = kept {
                run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::Move { x, y }])).await;
                answer(state, state.language().await, "تمام، الماوس باقي على هالقائمة.".into(), "Okay, the mouse stays on that list.".into()).await;
                return true;
            }
        }
    }
    if spoken && says_go_on(goal) {
        let waiting = WAITING.lock().unwrap().take().filter(|w| w.0.elapsed() < Duration::from_secs(600));
        if let Some((_, whole, acts)) = waiting {
            state.push_log("info", format!("▶️ أكمل الباقي ({} خطوات).", acts.len())).await;
            return carry_out(state, my_gen, false, &whole, (0, String::new()), acts).await.unwrap_or(false);
        }
        let open = !LATER.lock().unwrap().is_empty();
        if open {
            ask_next(state, my_gen).await;
            return true;
        }
    }
    if spoken && mode == AgentMode::Desktop && !asks_later(state) {
        let jobs = crate::plan::jobs(goal);
        if !jobs.is_empty() {
            return run_jobs(state, my_gen, said, jobs).await;
        }
    }
    if spoken {
        if let Some(ok) = learn_from(state, my_gen, goal, false).await {
            return ok;
        }
        if let Some(copy) = crate::files::parse(goal).filter(|_| mode != AgentMode::Game) {
            if let Some(ok) = copy_asked(state, my_gen, copy).await {
                return ok;
            }
        }
        if let Some((ar, en, path)) = crate::files::folder_to_open(goal).filter(|_| mode != AgentMode::Game) {
            return open_folder(state, (ar, en, path)).await;
        }
        let opens = crate::intent::words(goal).first().is_some_and(|w| matches!(w.norm.as_str(), "open" | "go" | "افتح"));
        if opens && mode != AgentMode::Game && near_folder(state, goal).await {
            return true;
        }
        let made = LAST_COPY.lock().unwrap().clone().filter(|c| mode != AgentMode::Game && opens_the_copy(goal) && c.0.elapsed() < Duration::from_secs(900) && c.1.exists());
        if let Some((_, path)) = made {
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
            state.push_log("step", format!("⚡ فتح الملف: {}", path.display())).await;
            let dry = std::env::var_os("SKYRUST_DRY_RUN").is_some();
            let ok = crate::only::may_leave() && (dry || std::process::Command::new("explorer.exe").arg(&path).spawn().is_ok());
            let (ar, en) = if ok { (format!("فتحت {name}."), format!("Opened {name}.")) } else { (format!("ما قدرت أفتح {name}."), format!("I could not open {name}.")) };
            answer(state, state.language().await, ar, en).await;
            return ok;
        }
        let paste = crate::files::parse_paste(goal).filter(|_| mode != AgentMode::Game);
        if let Some((place, file)) = paste.and_then(|p| Some((p, crate::files::copied()?))) {
            let (ok, ar, en) = put_copy(state, &file, place).await;
            answer(state, state.language().await, ar, en).await;
            return ok;
        }
    }
    if audio.is_none() && mode == AgentMode::Desktop && crate::ollama::is_free() {
        return run_free(state, my_gen, goal).await;
    }
    let whole = crate::intent::adds_open(goal).filter(|_| spoken && mode == AgentMode::Desktop);
    let goal = whole.as_deref().unwrap_or(goal);
    // "Which one?" after an answer about the screen: it was taken for small talk, and nothing was shown
    if let Some(looked) = looked_lately(state).filter(|_| spoken && mode != AgentMode::Game && crate::page::asks_which(goal)) {
        return run_which(state, my_gen, goal, Some(looked)).await;
    }
    let resolved = state.resolve_it(goal).filter(|_| spoken && mode != AgentMode::Game);
    if let Some(r) = &resolved {
        state.push_log("info", format!("🧠 «{goal}» تعني: {r}")).await;
    } else if spoken && mode == AgentMode::Desktop && matches!(crate::page::refers(goal), Some(crate::page::It::Press | crate::page::It::Mark)) {
        // Without knowing what, it used to press a key called "it" or just anything
        let lang = state.language().await;
        answer(state, lang, "وش تقصد بالضبط؟ قل لي اسمه.".into(), "Which one do you mean? Tell me its name.".into()).await;
        return !asks_later(state);
    }
    // A video named a moment ago: exactly that one, the model once opened its neighbour
    let clicks = resolved.as_deref().and_then(|r| r.strip_prefix("click "));
    if let Some(what) = clicks.filter(|w| w.contains(' ') && crate::page::button(w).is_none()) {
        if let Some(v) = song_on_page(what, false).await {
            return open_video(state, my_gen, &v).await;
        }
    }
    if let Some(what) = resolved.as_deref().and_then(|r| r.strip_prefix("where is ")) {
        if let Some(v) = song_on_page(what, false).await {
            crate::mark::show(crate::mark::Shape::Square, v.rect, 9000);
            let name: String = v.name.chars().take(60).collect();
            answer(state, state.language().await, format!("هنا: {name}"), format!("Here: {name}")).await;
            return true;
        }
    }
    let goal = resolved.as_deref().unwrap_or(goal);
    if let Some(what) = crate::page::subject(goal).filter(|_| spoken) {
        state.name_it(&what);
        let st = state.clone();
        tokio::spawn(async move {
            if song_on_page(&what, false).await.is_some() {
                *st.sure_name.lock().unwrap() = Some((Instant::now(), what));
            }
        });
    }
    // An answer to a question that is no longer open must not turn into clicks
    if crate::intent::bare_answer(goal) {
        let lang = state.language().await;
        if crate::intent::yes_or_no(goal) == Some(true) && spoken {
            if let Some(command) = own_offer(state, my_gen).await {
                state.push_log("info", format!("🧠 وافقت على اقتراحي: {command}")).await;
                return run_goal_boxed(state, my_gen, mode, &command).await;
            }
        }
        answer(state, lang, "تمام. وش تبغاني أسوي؟".into(), "Okay. What should I do?".into()).await;
        return true;
    }
    if audio.is_none() && mode == AgentMode::Desktop && crate::intent::wrong_click(goal) {
        let last = state.last_click.lock().unwrap().take().filter(|l| l.at.elapsed() < Duration::from_secs(90));
        if let Some(last) = last {
            return retry_click(state, my_gen, goal, last).await;
        }
    }
    let before = state.last_goal.lock().unwrap().clone();
    *EARLIER.lock().unwrap() = state.last_said.lock().unwrap().replace((Instant::now(), goal.to_string(), String::new()));
    if !spoken {
        begin_did(goal);
    }
    // "A new tab and search for Amazon": the tab was opened, the search went nowhere, and it was called done
    if let Some(s) = parse_search(goal).filter(|s| spoken && mode == AgentMode::Desktop && s.simple && s.new_tab && !s.youtube && !s.followup) {
        let search = vec![crate::brain::Act { what: "search_google".into(), text: s.query }];
        if let Some(ok) = carry_out(state, my_gen, false, goal, before.clone(), search).await {
            return ok;
        }
    }
    if spoken && mode == AgentMode::Desktop {
        // "I said all of them": the desktop was shown instead
        let closed = EARLIER.lock().unwrap().clone().filter(|e| e.0.elapsed() < Duration::from_secs(120)).and_then(|e| close_request(&e.1));
        if let Some(mut req) = closed.filter(|r| (r.folder || !r.names.is_empty()) && crate::context::says_all(goal)) {
            (req.many, req.all) = (true, true);
            return close_asked(state, my_gen, state.language().await, req).await;
        }
        let looks = crate::context::searches_that(goal);
        if (looks || crate::context::doubts(goal)) && can_search(state).await {
            if let Some(q) = last_question(state) {
                return look_up(state, my_gen, &q, &q, false).await;
            }
            if looks {
                answer(state, state.language().await, "وش تبغاني أبحث عنه؟".into(), "What should I search for?".into()).await;
                return true;
            }
        }
    }
    if audio.is_none() && mode != AgentMode::Ask {
        if let Some(ok) = run_words(state, my_gen, goal, None).await {
            return ok;
        }
    }
    if audio.is_none() && mode != AgentMode::Game {
        let last = SCROLLED.lock().unwrap().clone().filter(|l| l.at.elapsed() < SCROLL_KEPT);
        let order = crate::scroll::parse(goal).or_else(|| last.and_then(|l| crate::scroll::corrected(goal, &l.order)));
        if let Some(order) = order {
            return scroll_there(state, my_gen, goal, order).await;
        }
        if crate::intent::scroll_direction(goal).is_none() {
            *SCROLLED.lock().unwrap() = None;
        }
    }
    if let Some((query, selects)) = crate::intent::parse_line(goal).filter(|_| audio.is_none() && mode != AgentMode::Game) {
        if let Some(ok) = run_line(state, query, selects).await {
            return ok;
        }
    }
    if let Some((what, shape)) = crate::intent::parse_where(goal).filter(|_| audio.is_none() && mode != AgentMode::Game) {
        return run_where(state, my_gen, &what, shape).await;
    }
    if audio.is_some() || mode == AgentMode::Ask {
        return run_single_task(state, my_gen, mode, goal, audio, TaskCtx::default()).await;
    }
    if let Some(ok) = run_understood(state, my_gen, mode, goal, before).await {
        return ok;
    }
    let mut steps = plan(goal);
    // Standing in a 3D game, "break a tree" can only mean the game
    let taught = state.use_memory.load(Ordering::Relaxed) && state.memory.read().await.lesson(goal).is_some();
    let in_world = (taught || crate::world::parse_job(goal, None).is_some()) && crate::input::mouse_is_captured();
    if mode == AgentMode::Game && !taught && crate::intent::unknown_word(goal) && !crate::intent::starts_game(goal) {
        ask_to_teach(state, goal).await;
        return false;
    }
    // "Click Start" in a menu is one click, not a game to play
    let presses = crate::intent::words(goal).first().is_some_and(|w| matches!(w.norm.as_str(), "click" | "press" | "اضغط"));
    if mode == AgentMode::Game && presses && !crate::input::mouse_is_captured() && !is_long(&steps) {
        return run_single_task(state, my_gen, AgentMode::Desktop, goal, None, TaskCtx::default()).await;
    }
    if mode == AgentMode::Game || in_world {
        // The user chose game mode: everything is one game to play
        let total = steps.last().and_then(|s| s.total);
        steps = vec![Step { text: goal.to_string(), game: true, total, ..Default::default() }];
    }
    if !is_long(&steps) {
        // "In this YouTube tab, go to the search bar and search for X" was shortened to its one step
        let text = steps.first().map_or(goal, |s| s.text.as_str()).to_string();
        return run_single_task(state, my_gen, mode, &text, None, TaskCtx::default()).await;
    }
    run_plan(state, my_gen, steps).await
}

/// What the user taught, told from the memory itself.
pub(super) async fn tell_learned(state: &Arc<AppState>) -> bool {
    let known: Vec<(String, String)> = state.memory.read().await.items().iter().rev().filter_map(|i| Some((i.trigger.clone()?, i.how.clone()?))).collect();
    let list = known.iter().take(4).map(|(t, h)| format!("{t}: {}", h.trim_end_matches('.'))).collect::<Vec<_>>().join(". ");
    let (ar, en) = match known.len() {
        0 => ("للحين ما علمتني شي.".to_string(), "You have not taught me anything yet.".to_string()),
        n if n > 4 => (format!("متعلم {n} أشياء، وآخرها: {list}."), format!("I learned {n} things. The latest: {list}.")),
        n => (format!("متعلم {n}: {list}."), format!("I learned {n}: {list}.")),
    };
    answer(state, state.language().await, ar, en).await;
    true
}

/// Numbers on everything in the window that can be clicked, so that the user only says one.
pub(super) async fn put_numbers(state: &Arc<AppState>) -> bool {
    let lang = state.language().await;
    let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    let mut items: Vec<crate::uia::UiItem> = windows.first().map(|w| names_list(w, false).0.into_iter().cloned().collect()).unwrap_or_default();
    items.retain(|i| i.rect[2] > i.rect[0] + 8 && i.rect[3] > i.rect[1] + 8);
    // Link and picture of one thing get one number
    let mut kept: Vec<crate::uia::UiItem> = Vec::new();
    for i in items {
        if !kept.iter().any(|k| (k.rect[0] - i.rect[0]).abs() < 24 && (k.rect[1] - i.rect[1]).abs() < 24) {
            kept.push(i);
        }
    }
    kept.truncate(40);
    if kept.len() < 2 {
        answer(state, lang, "هذي النافذة ما تعطيني أسماء أزرارها، فما أقدر أرقمها.".into(), "This window does not tell me its buttons, so I can't number them.".into()).await;
        return false;
    }
    ask_pick(state, lang, Pick { items: kept, at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
    true
}

/// "No, it's not Ross, it's Lost on You": the last request with the right name.
pub(super) fn put_name_right(state: &AppState, goal: &str) -> Option<String> {
    let (old, right) = crate::mend::renamed(goal)?;
    let (_, asked, did) = state.last_said.lock().unwrap().clone().filter(|l| l.0.elapsed() < Duration::from_secs(180))?;
    if crate::intent::looks_like_command(&right) {
        return Some(right);
    }
    if crate::page::song(&asked).is_some() || did.starts_with("search_youtube") && plays(&asked) {
        return Some(format!("play the song {right} on YouTube"));
    }
    if let Some(s) = parse_search(&asked) {
        return Some(if s.youtube { format!("search YouTube for {right}") } else { format!("search Google for {right}") });
    }
    if did.starts_with("search_youtube") {
        return Some(format!("search YouTube for {right}"));
    }
    if did.starts_with("search_google") {
        return Some(format!("search Google for {right}"));
    }
    let old = old?.to_lowercase();
    let low = asked.to_lowercase();
    // By place in the small letters: Arabic and English keep their length
    let at = low.find(&old).filter(|_| low.len() == asked.len())?;
    Some(format!("{}{right}{}", asked.get(..at)?, asked.get(at + old.len()..)?))
}

/// The last answer offered something, and the user said yes: what that is, as a command.
pub(super) async fn own_offer(state: &Arc<AppState>, my_gen: u64) -> Option<String> {
    let (asked, reply) = state.talk.lock().unwrap().back().filter(|t| t.0.elapsed() < Duration::from_secs(90)).map(|t| (t.1.clone(), t.2.clone()))?;
    if !crate::mend::offers(&reply) {
        return None;
    }
    let form = serde_json::json!({ "type": "object", "properties": { "command": { "type": "string" } }, "required": ["command"] });
    let ask = format!(
        "The user said: \"{asked:.300}\"\nThe computer assistant answered: \"{reply:.500}\"\nThe user says yes to that offer. \
         Write what the assistant shall do now as one short plain command in English, like \"search Google for the weather in Riyadh\" or \"open Steam\". \
         Empty if nothing was offered that can be done on a computer."
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r.ok()?,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    Some(v["command"].as_str()?.trim().to_string()).filter(|c| !c.is_empty() && !crate::intent::bare_answer(c))
}
