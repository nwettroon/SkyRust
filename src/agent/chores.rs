//! Files, reminders and switching off: done by Windows itself, and asked about first when it cannot simply be undone.

use super::*;
use crate::chores::{self, Chore, Power, When};

/// Ends a command that waits for a yes, so that nobody says it by chance.
const AGREED: &str = " (yes)";

/// What was asked about: the words `MEANT` gives back after the user's yes, and what is done then.
#[derive(Clone)]
enum Sure {
    Trash(std::path::PathBuf),
    Rename(std::path::PathBuf, String),
    Zip(std::path::PathBuf),
    EmptyBin,
    Power(Power, Option<Duration>, Instant),
}

static ASKED: std::sync::Mutex<Vec<(String, Sure, Instant)>> = std::sync::Mutex::new(Vec::new());

struct Alarm {
    id: u64,
    power: Option<Power>,
}

static ALARMS: std::sync::Mutex<Vec<Alarm>> = std::sync::Mutex::new(Vec::new());

pub(super) fn is_agreed(command: &str) -> bool {
    command.ends_with(AGREED)
}

/// The question, and what a yes does. In a long command `MEANT` waits for the end like every other question.
async fn ask_sure(state: &Arc<AppState>, command: String, sure: Sure, ar: String, en: String) -> bool {
    let command = format!("{command}{AGREED}");
    {
        let mut asked = ASKED.lock().unwrap();
        asked.retain(|a| a.2.elapsed() < Duration::from_secs(600) && a.0 != command);
        asked.push((command.clone(), sure, Instant::now()));
    }
    *MEANT.lock().unwrap() = Some((Instant::now(), command));
    if !asks_later(state) {
        answer(state, state.language().await, ar, en).await;
    }
    true
}

/// The user said yes to a question from here. `None`: these words are something else.
pub(super) async fn run_agreed(state: &Arc<AppState>, my_gen: u64, goal: &str) -> Option<bool> {
    if !is_agreed(goal) {
        return None;
    }
    let sure = {
        let mut asked = ASKED.lock().unwrap();
        let at = asked.iter().position(|a| a.0 == goal)?;
        asked.remove(at).1
    };
    if !crate::only::may_leave() {
        say_only(state).await;
        return Some(false);
    }
    Some(match sure {
        Sure::Trash(p) => {
            let name = shown(&p);
            let done = tokio::task::spawn_blocking(move || chores::trash(&p)).await.is_ok_and(|r| r.is_ok());
            told(state, done, format!("نقلت «{name}» لسلة المحذوفات."), format!("I moved {name} to the recycle bin."), format!("ويندوز ما خلاني أحذف «{name}»."), format!("Windows did not let me delete {name}.")).await
        }
        Sure::Rename(p, to) => rename(state, p, to).await,
        Sure::Zip(p) => zip(state, my_gen, p).await,
        Sure::EmptyBin => {
            let done = tokio::task::spawn_blocking(chores::empty_bin).await.is_ok_and(|r| r.is_ok());
            told(state, done, "فضيت سلة المحذوفات.".into(), "The recycle bin is empty.".into(), "ما قدرت أفضي سلة المحذوفات.".into(), "I could not empty the recycle bin.".into()).await
        }
        Sure::Power(kind, after, asked) => power(state, kind, after.map(|d| d.saturating_sub(asked.elapsed()))).await,
    })
}

async fn told(state: &Arc<AppState>, ok: bool, ar: String, en: String, no_ar: String, no_en: String) -> bool {
    if !ok {
        state.step_failed.store(true, Ordering::Relaxed);
    }
    let (ar, en) = if ok { (ar, en) } else { (no_ar, no_en) };
    note_did(&en);
    answer(state, state.language().await, ar, en).await;
    ok
}

async fn failed(state: &Arc<AppState>, ar: String, en: String) -> bool {
    told(state, false, String::new(), String::new(), ar, en).await
}

fn shown(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

fn folder_of(p: &std::path::Path) -> String {
    p.parent().map(shown).unwrap_or_default()
}

/// The one file that is meant, and whether it is called exactly so. Says itself why there is none.
async fn the_file(state: &Arc<AppState>, name: &str, pictures: bool) -> Option<(std::path::PathBuf, bool)> {
    let want = name.to_string();
    let (found, sure) = tokio::task::spawn_blocking(move || {
        let mut all = chores::mine();
        all.retain(|p| !pictures || chores::is_picture(p));
        chores::named(&all, &want)
    })
    .await
    .unwrap_or_default();
    match found.as_slice() {
        [one] => Some((one.path.clone(), sure)),
        [] => {
            failed(state, format!("ما لقيت «{name}» في سطح المكتب والتنزيلات والمستندات والصور."), format!("I found nothing called \"{name}\" on the desktop, in downloads, documents or pictures.")).await;
            None
        }
        many => {
            let list = many.iter().take(4).map(|f| format!("{} ({})", f.name, folder_of(&f.path))).collect::<Vec<_>>().join(", ");
            failed(state, format!("لقيت {} بهالاسم: {list}. قل لي الاسم كامل.", many.len()), format!("I found {} with that name: {list}. Tell me the full name.", many.len())).await;
            None
        }
    }
}

async fn rename(state: &Arc<AppState>, from: std::path::PathBuf, to: String) -> bool {
    let old = shown(&from);
    match tokio::task::spawn_blocking(move || chores::rename(&from, &to)).await {
        Ok(Ok(p)) => told(state, true, format!("غيرت الاسم من «{old}» إلى «{}».", shown(&p)), format!("I renamed {old} to {}.", shown(&p)), String::new(), String::new()).await,
        _ => failed(state, format!("ما قدرت أغير اسم «{old}». يمكن فيه ملف بنفس الاسم أو هو مفتوح."), format!("I could not rename {old}. The name may be taken, or the file is open.")).await,
    }
}

async fn zip(state: &Arc<AppState>, my_gen: u64, from: std::path::PathBuf) -> bool {
    let name = shown(&from);
    state.push_log("step", format!("🗜️ أضغط: {}", from.display())).await;
    let st = state.clone();
    match tokio::task::spawn_blocking(move || chores::zip(&from, || is_cancelled(&st, my_gen))).await {
        Ok(Ok(p)) => told(state, true, format!("ضغطت «{name}» في «{}»، بنفس المكان.", shown(&p)), format!("I packed {name} into {}, in the same place.", shown(&p)), String::new(), String::new()).await,
        _ if is_cancelled(state, my_gen) => false,
        _ => failed(state, format!("ما قدرت أضغط «{name}»."), format!("I could not pack {name}.")).await,
    }
}

/// Speaks up when the time is over, whatever is being done then.
fn set_alarm(state: &Arc<AppState>, after: Duration, power: Option<Power>, about: String) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    ALARMS.lock().unwrap().push(Alarm { id, power });
    let state = state.clone();
    let there = move || ALARMS.lock().unwrap().iter().any(|a| a.id == id);
    tokio::spawn(async move {
        let last = Duration::from_secs(60);
        if power.is_some() && after > last * 2 {
            tokio::time::sleep(after - last).await;
            if !there() {
                return;
            }
            say_aloud(&state, "بعد دقيقة أطفي الجهاز أو أعيد تشغيله. إذا غيرت رأيك قل: الغ الإطفاء.".into(), "In one minute the computer goes off or restarts. If you changed your mind, say: cancel the shutdown.".into()).await;
            tokio::time::sleep(last).await;
        } else {
            tokio::time::sleep(after).await;
        }
        let mine = {
            let mut l = ALARMS.lock().unwrap();
            let at = l.iter().position(|a| a.id == id);
            at.map(|i| l.remove(i)).is_some()
        };
        if !mine {
            return;
        }
        if let Some(kind) = power {
            if !tokio::task::spawn_blocking(move || chores::power(kind)).await.is_ok_and(|r| r.is_ok()) {
                say_aloud(&state, "ويندوز ما خلاني أطفي الجهاز.".into(), "Windows did not let me switch the computer off.".into()).await;
            }
            return;
        }
        unsafe {
            let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(windows::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK);
        }
        let (ar, en) = if about.is_empty() { ("⏰ خلص الوقت.".to_string(), "⏰ Time is up.".to_string()) } else { (format!("⏰ تذكير: {about}"), format!("⏰ Reminder: {about}")) };
        say_aloud(&state, ar, en).await;
    });
}

/// Not `answer`: in a long command that would count as the reply to one of its steps.
async fn say_aloud(state: &Arc<AppState>, ar: String, en: String) {
    let lang = state.language().await;
    let text = if lang == Language::Ar { ar } else { en };
    state.push_log("info", text.clone()).await;
    state.present_reply(&text, lang).await;
}

/// What the words themselves say for sure: "cancel the reminder" while one runs, and a file to be packed.
pub(super) fn chores_in_words(goal: &str) -> Option<(&'static str, Chore)> {
    if let Some(name) = chores::packs(goal) {
        return Some(("zip_file", Chore::Zip(name)));
    }
    let l = ALARMS.lock().unwrap();
    match chores::cancels(goal)? {
        // Also when none is planned: said about anything else it makes no sense
        true => Some(("shut_down", Chore::PowerCancel)),
        false if l.iter().any(|a| a.power.is_none()) => Some(("timer_off", Chore::TimerOff)),
        _ => None,
    }
}

/// Takes back a planned shutdown. `true`: there was one.
pub(super) fn cancel_power() -> bool {
    let mut l = ALARMS.lock().unwrap();
    let before = l.len();
    l.retain(|a| a.power.is_none());
    l.len() != before
}

async fn power(state: &Arc<AppState>, kind: Power, after: Option<Duration>) -> bool {
    let (ar, en) = if kind == Power::Restart { ("أعيد تشغيل الجهاز", "restart the computer") } else { ("أطفي الجهاز", "switch the computer off") };
    let Some(after) = after else {
        note_did(&format!("you {en}"));
        let done = tokio::task::spawn_blocking(move || chores::power(kind)).await.is_ok_and(|r| r.is_ok());
        return told(state, done, format!("تمام، {ar} الحين."), format!("Okay, I {en} now."), "ويندوز ما خلاني.".into(), "Windows did not let me.".into()).await;
    };
    cancel_power();
    set_alarm(state, after, Some(kind), String::new());
    let clock = chores::clock_in(after);
    told(state, true, format!("تمام، {ar} الساعة {clock}. خل SkyRust مفتوح، وتقدر تقول: الغ الإطفاء."), format!("Okay, I will {en} at {clock}. Keep SkyRust open. You can say: cancel the shutdown."), String::new(), String::new()).await
}

pub(super) async fn run_chore(state: &Arc<AppState>, my_gen: u64, goal: &str, what: &str, chore: Option<Chore>) -> bool {
    let lang = state.language().await;
    let Some(mut chore) = chore else {
        let (ar, en) = match what {
            "new_folder" => ("وش اسم المجلد، ووين أحطه؟", "What shall the folder be called, and where?"),
            "rename_file" => ("أي ملف، ووش اسمه الجديد؟", "Which file, and what is its new name?"),
            "timer" => ("بعد كم، أو الساعة كم؟", "In how long, or at what time?"),
            "shut_down" => ("أقدر أطفي الجهاز أو أعيد تشغيله، الحين أو بعد وقت. قل لي وش ومتى.", "I can switch the computer off or restart it, now or later. Tell me which and when."),
            "set_wallpaper" => {
                crate::system::open_page("ms-settings:personalization-background");
                ("فتحت لك إعدادات الخلفية. أو قل لي اسم الصورة.", "I opened the background settings. Or tell me the name of the picture.")
            }
            _ => ("وش اسم الملف؟", "What is the file called?"),
        };
        return failed(state, ar.into(), en.into()).await;
    };
    if !matches!(chore, Chore::Disk(_) | Chore::Timer { .. } | Chore::TimerOff | Chore::PowerCancel) && !crate::only::may_leave() {
        say_only(state).await;
        return false;
    }
    // The time the user said counts, not the one the model made of it
    if crate::plan::parts(goal).len() < 2 {
        if let (Some(d), Chore::Timer { when, .. } | Chore::Power(_, Some(when))) = (chores::duration(goal), &mut chore) {
            *when = When::In(d);
        }
        // It forgot the time: then it would have been at once
        if let (Some(d), Chore::Power(_, at @ None)) = (chores::duration(goal), &mut chore) {
            *at = Some(When::In(d));
        }
    }
    state.push_log("step", format!("🧰 {chore:?}")).await;
    match chore {
        Chore::NewFolder { name, place } => {
            let dir = match place.clone() {
                None => crate::files::Place::Desktop.folder().map(|d| ("Desktop".to_string(), d)),
                Some(p) => tokio::task::spawn_blocking(move || crate::files::place_said(&p).or_else(|| crate::files::place_said(&format!("folder {p}")))).await.ok().flatten(),
            };
            let Some((at, dir)) = dir else {
                let place = place.unwrap_or_default();
                return failed(state, format!("ما عرفت وين «{place}»."), format!("I don't know where \"{place}\" is.")).await;
            };
            let n = name.clone();
            match tokio::task::spawn_blocking(move || chores::new_folder(&dir, &n)).await {
                Ok(Ok(_)) => told(state, true, format!("سويت مجلد «{name}» في {at}."), format!("I made the folder {name} in {at}."), String::new(), String::new()).await,
                _ => failed(state, format!("ما قدرت أسوي «{name}» في {at}. يمكن فيه واحد بنفس الاسم."), format!("I could not make {name} in {at}. There may be one with that name.")).await,
            }
        }
        Chore::Rename { from, to } => {
            let Some((path, sure)) = the_file(state, &from, false).await else { return false };
            if sure {
                return rename(state, path, to).await;
            }
            let name = shown(&path);
            let (ar, en) = (format!("تقصد «{name}»؟ أسميه «{to}»؟ قل نعم أو لا."), format!("Do you mean {name}? Shall I call it {to}? Say yes or no."));
            ask_sure(state, format!("rename the file {name} to {to}"), Sure::Rename(path, to), ar, en).await
        }
        Chore::Zip(name) => {
            let Some((path, sure)) = the_file(state, &name, false).await else { return false };
            if sure {
                return zip(state, my_gen, path).await;
            }
            let name = shown(&path);
            ask_sure(state, format!("zip the file {name}"), Sure::Zip(path), format!("تقصد «{name}»؟ قل نعم أو لا."), format!("Do you mean {name}? Say yes or no.")).await
        }
        Chore::Trash(name) => {
            let Some((path, _)) = the_file(state, &name, false).await else { return false };
            let (name, dir) = (shown(&path), folder_of(&path));
            let kind = if path.is_dir() { ("المجلد", "the folder") } else { ("الملف", "the file") };
            let (ar, en) = (format!("أنقل {} «{name}» من {dir} لسلة المحذوفات؟ قل نعم أو لا.", kind.0), format!("Move {} {name} in {dir} to the recycle bin? Say yes or no.", kind.1));
            ask_sure(state, format!("delete {} {name} in {dir}", kind.1), Sure::Trash(path), ar, en).await
        }
        Chore::EmptyBin => {
            let n = tokio::task::spawn_blocking(chores::in_bin).await.ok().flatten();
            if n == Some(0) {
                return told(state, true, "سلة المحذوفات فاضية أصلاً.".into(), "The recycle bin is empty already.".into(), String::new(), String::new()).await;
            }
            let (ar_n, en_n) = n.map_or((String::new(), String::new()), |n| (format!(" فيها {n}."), format!(" There are {n} things in it.")));
            ask_sure(state, "empty the recycle bin".into(), Sure::EmptyBin, format!("أفضي سلة المحذوفات؟{ar_n} ما ترجع بعدها. قل نعم أو لا."), format!("Empty the recycle bin?{en_n} They cannot be brought back. Say yes or no.")).await
        }
        Chore::Power(kind, at) => {
            let after = at.map(chores::until);
            let (ar, en) = if kind == Power::Restart { ("أعيد تشغيل الجهاز", "Restart the computer") } else { ("أطفي الجهاز", "Switch the computer off") };
            let (ar_t, en_t) = after.map_or(("الحين".to_string(), "now".to_string()), |d| { let c = chores::clock_in(d); (format!("الساعة {c}"), format!("at {c}")) });
            let ask_ar = format!("{ar} {ar_t}؟ احفظ شغلك أول، وما تقدر توصل له من بعيد وهو طافي. قل نعم أو لا.");
            let ask_en = format!("{en} {en_t}? Save your work first; it cannot be reached from afar while it is off. Say yes or no.");
            ask_sure(state, format!("{} {en_t}", en.to_lowercase()), Sure::Power(kind, after, Instant::now()), ask_ar, ask_en).await
        }
        Chore::PowerCancel => {
            let there = cancel_power();
            told(state, true, if there { "لغيت الإطفاء." } else { "ما فيه إطفاء مجدول عندي." }.into(), if there { "The shutdown is cancelled." } else { "I have no shutdown planned." }.into(), String::new(), String::new()).await
        }
        Chore::Timer { when, about } => {
            let after = chores::until(when);
            set_alarm(state, after, None, about);
            let clock = chores::clock_in(after);
            told(state, true, format!("تمام، بنبهك بعد {}، الساعة {clock}. خل SkyRust مفتوح.", chores::spoken(after, true)), format!("Okay, I will tell you in {}, at {clock}. Keep SkyRust open.", chores::spoken(after, false)), String::new(), String::new()).await
        }
        Chore::TimerOff => {
            let n = {
                let mut l = ALARMS.lock().unwrap();
                let before = l.len();
                l.retain(|a| a.power.is_some());
                before - l.len()
            };
            told(state, true, if n > 0 { "لغيت التنبيه." } else { "ما فيه تنبيه شغال." }.into(), if n > 0 { "The reminder is off." } else { "No reminder is running." }.into(), String::new(), String::new()).await
        }
        Chore::Disk(letter) => {
            let mut l = tokio::task::spawn_blocking(chores::drives).await.unwrap_or_default();
            if let Some(c) = letter.filter(|c| l.iter().any(|d| d.0 == *c)) {
                l.retain(|d| d.0 == c);
            }
            let ar = l.iter().map(|d| format!("القرص {}: باقي {} جيجا من {}", d.0, d.1, d.2)).collect::<Vec<_>>().join("، ");
            let en = l.iter().map(|d| format!("drive {} has {} of {} gigabytes free", d.0, d.1, d.2)).collect::<Vec<_>>().join(", ");
            answer(state, lang, format!("{ar}."), format!("{}.", en.replacen("drive", "Drive", 1))).await;
            true
        }
        Chore::Wallpaper(name) => {
            let Some((path, _)) = the_file(state, &name, true).await else { return false };
            let name = shown(&path);
            let done = tokio::task::spawn_blocking(move || chores::wallpaper(&path)).await.is_ok_and(|r| r.is_ok());
            told(state, done, format!("خليت «{name}» خلفية الشاشة."), format!("{name} is the wallpaper now."), format!("ما قدرت أحط «{name}» خلفية."), format!("I could not set {name} as the wallpaper.")).await
        }
        Chore::Screenshot => match tokio::task::spawn_blocking(chores::screenshot).await {
            Ok(Ok(p)) => told(state, true, format!("صورت الشاشة، والصورة في {} داخل مجلد الصور.", folder_of(&p)), format!("I took a screenshot. It is in the {} folder of your pictures.", folder_of(&p)), String::new(), String::new()).await,
            _ => failed(state, "ما قدرت أصور الشاشة.".into(), "I could not take a screenshot.".into()).await,
        },
    }
}
