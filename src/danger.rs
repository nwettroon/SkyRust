//! Asking before something that cannot be taken back: paying, deleting and sending. Whoever presses, the model, an exact
//! command or a remembered way, it goes through here, and the question comes every time.

use crate::input::Action;
use crate::intent::words;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pay,
    Delete,
    Send,
}

/// A press that waits for the user's word.
#[derive(Debug, Clone)]
pub struct Held {
    pub action: Action,
    pub kind: Kind,
    /// What stands on the button, or whom it goes to.
    pub label: String,
    pub window: isize,
    pub title: String,
}

/// Whether it asks before paying, deleting and sending. Off only by the user's own choice in the settings.
static ASKS: [AtomicBool; 3] = [AtomicBool::new(true), AtomicBool::new(true), AtomicBool::new(true)];

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Pay, Kind::Delete, Kind::Send];

    pub fn named(name: &str) -> Option<Kind> {
        ["pay", "delete", "send"].iter().position(|n| *n == name).map(|i| Kind::ALL[i])
    }

    pub fn asks(self) -> bool {
        ASKS[self as usize].load(Relaxed)
    }

    pub fn set_asks(self, on: bool) {
        ASKS[self as usize].store(on, Relaxed);
    }
}

/// How long a question stays open.
const PATIENCE: Duration = Duration::from_secs(120);

struct Open {
    held: Held,
    reply: Option<bool>,
}
static OPEN: Mutex<Option<Open>> = Mutex::new(None);
/// In a command with several jobs the question comes at the end; until then nothing more is pressed for this job.
static HELD: Mutex<Option<Held>> = Mutex::new(None);
/// What the user has just agreed to. "Are you sure?" of the program itself is part of it.
static AGREED: Mutex<Option<(Instant, Kind)>> = Mutex::new(None);
/// The next Enter sends something to somebody: known without looking.
static NEXT: Mutex<Option<(Instant, Kind, String)>> = Mutex::new(None);
/// The button the user has just asked for, when it is one of the three.
static SAID: Mutex<Option<(Kind, String)>> = Mutex::new(None);
/// Typed last, for a line in a command window.
static TYPED: Mutex<String> = Mutex::new(String::new());

fn lock<T>(m: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a button with these words does. `strict`: it may be a headline or a file, so the words must say just that.
pub fn kind_of(label: &str, strict: bool) -> Option<Kind> {
    let t: Vec<String> = words(label).into_iter().map(|w| w.norm).collect();
    if t.is_empty() || t.len() > if strict { 3 } else { 6 } {
        return None;
    }
    let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.as_str()));
    // A list of what was bought, or a page about it, is only looked at
    if has(&["history", "settings", "options", "later", "help", "about", "how", "undo", "cancel", "don't", "dont", "not", "never", "undelete", "restore", "سجل", "خيارات", "اعدادات", "لاحقا", "تراجع", "الغ", "لا", "عدم", "استرجاع", "كيف"])
    {
        return None;
    }
    let sure = ["confirm", "yes", "complete", "place", "submit", "تاكيد", "نعم", "اتمام", "اكمال", "اكد", "تنفيذ"];
    let from = usize::from(t.len() > 1 && sure.contains(&t[0].as_str()));
    let (first, next) = (t[from].as_str(), t.get(from + 1).map(String::as_str));
    let end = t.len() - from == 1;
    let pay = match first {
        "pay" | "buy" | "purchase" | "donate" | "checkout" => first != "checkout" || from == 1,
        "payment" | "order" | "transfer" | "طلب" | "الطلب" | "الدفع" | "الشراء" | "التحويل" => from == 1,
        "your" => from == 1 && next == Some("order"),
        "ادفع" | "اشتر" | "اشتري" | "شراء" | "دفع" | "تبرع" | "حول" => true,
        _ => false,
    };
    if pay {
        return Some(Kind::Pay);
    }
    let delete = match first {
        "delete" | "erase" | "uninstall" | "احذف" | "حذف" | "امسح" | "مسح" => true,
        "permanently" | "نهائيا" => next.is_some_and(|n| ["delete", "remove", "erase", "حذف"].contains(&n)),
        "empty" | "افراغ" | "تفريغ" => has(&["trash", "bin", "recycle", "السله", "سله", "المحذوفات"]),
        "deletion" | "الحذف" => from == 1,
        "الغاء" => next == Some("التثبيت"),
        "ازاله" => next == Some("التثبيت") || has(&["نهائيا"]),
        _ => false,
    };
    if delete {
        return Some(Kind::Delete);
    }
    let send = match first {
        "send" | "ارسل" | "ارسال" => !matches!(next, Some("to" | "feedback" | "الي" | "الى" | "ملاحظات")),
        "post" | "publish" | "tweet" | "نشر" | "انشر" | "غرد" => end || matches!(next, Some("now" | "all" | "reply" | "الان")),
        _ => false,
    };
    send.then_some(Kind::Send)
}

/// "Yes" and "OK" mean what the window asks.
fn only_agrees(label: &str) -> bool {
    let t: Vec<String> = words(label).into_iter().map(|w| w.norm).collect();
    matches!(t.iter().map(String::as_str).collect::<Vec<_>>().as_slice(), ["yes" | "ok" | "okay" | "confirm" | "continue" | "نعم" | "موافق" | "تاكيد" | "متابعه"])
}

/// A box where Enter sends what stands in it.
fn sends_from(field: &str) -> bool {
    let t: Vec<String> = words(field).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| t.iter().any(|w| l.contains(&w.as_str()));
    has(&["message", "reply", "رساله", "الرساله", "رد"]) && !has(&["search", "find", "بحث", "ابحث", "subject", "الموضوع"])
}

/// A line for a command window that takes something away.
fn deletes_line(line: &str) -> bool {
    line.split(['|', ';', '&']).any(|part| {
        let part = part.trim().to_lowercase();
        let first = part.split_whitespace().next().unwrap_or("");
        matches!(first, "del" | "erase" | "rm" | "rmdir" | "rd" | "remove-item" | "ri" | "format" | "clear-recyclebin" | "diskpart" | "clear-disk" | "format-volume")
            || part.starts_with("reg delete")
            || part.starts_with("git push --force")
    })
}

fn is_key(key: &str, names: &[&str]) -> bool {
    names.iter().any(|n| key.trim().eq_ignore_ascii_case(n))
}

/// What this press would do, when that is one of the three. Blocking.
pub fn look(action: &Action) -> Option<Held> {
    let (window, title) = crate::uia::front_window().unwrap_or_default();
    let held = |kind, label: String| Some(Held { action: action.clone(), kind, label: label.trim().chars().take(60).collect(), window, title: title.clone() });
    match action {
        Action::Click { x, y } | Action::DoubleClick { x, y } => {
            // A game or a drawing is one thing with the name of its window
            let named = crate::uia::under(*x, *y);
            let bare = named.as_ref().map_or(true, |u| u.surface || !u.field && u.name.trim().is_empty());
            let under = if bare {
                let read = crate::reader::word_at(*x, *y).filter(|u| kind_of(&u.name, true).is_some());
                // Fancy letters are misread, but the user has just named the button
                if let (None, Some((kind, name))) = (&read, lock(&SAID).clone()) {
                    return held(kind, name);
                }
                read
            } else {
                named
            }?;
            if only_agrees(&under.name) {
                return kind_of(&title, false).and_then(|k| held(k, format!("{}: {}", title, under.name)));
            }
            held(kind_of(&under.name, !under.button)?, under.name)
        }
        Action::TypeText { text } => {
            *lock(&TYPED) = text.clone();
            (text.contains('\n') && crate::uia::is_console(window) && text.lines().any(deletes_line)).then(|| held(Kind::Delete, text.clone()))?
        }
        Action::KeyPress { key } if is_key(key, &["enter", "return", "space"]) => {
            let enter = !is_key(key, &["space"]);
            if let Some((_, kind, whom)) = lock(&NEXT).take_if(|_| enter).filter(|n| n.0.elapsed() < Duration::from_secs(20)) {
                return held(kind, whom);
            }
            if enter && crate::uia::is_console(window) {
                let line = std::mem::take(&mut *lock(&TYPED));
                return deletes_line(&line).then(|| held(Kind::Delete, line))?;
            }
            let on = crate::uia::focused()?;
            if on.field {
                return (enter && sends_from(&on.name)).then(|| held(Kind::Send, on.name))?;
            }
            if only_agrees(&on.name) {
                return kind_of(&title, false).and_then(|k| held(k, title.clone()));
            }
            held(kind_of(&on.name, !on.button)?, on.name)
        }
        Action::Hotkey { keys } => {
            let has = |k: &str| keys.iter().any(|x| is_key(x, &[k]));
            if has("ctrl") && (has("enter") || has("return")) {
                let on = crate::uia::focused()?;
                return sends_from(&on.name).then(|| held(Kind::Send, on.name))?;
            }
            let deletes = has("shift") && (has("delete") || has("del")) || has("ctrl") && has("d");
            deletes.then(deleted_file).flatten().and_then(|name| held(Kind::Delete, name))
        }
        Action::KeyPress { key } if is_key(key, &["delete", "del"]) => held(Kind::Delete, deleted_file()?),
        _ => None,
    }
}

/// The marked file, when the key would delete one and no letter in a text.
fn deleted_file() -> Option<String> {
    let on = crate::uia::focused()?;
    (!on.field && crate::uia::front_is_shell()).then_some(on.name)
}

/// "Click Delete save": what such a command wants pressed.
fn said_button(goal: &str) -> Option<(Kind, String)> {
    if !crate::intent::is_single_click(goal) {
        return None;
    }
    let small = ["click", "press", "tap", "on", "the", "button", "please", "now", "اضغط", "انقر", "اكبس", "علي", "على", "زر", "الزر", "الحين", "طيب"];
    let t = words(goal);
    let from = t.iter().position(|w| !small.contains(&w.norm.as_str()))?;
    let name = t[from..].iter().map(|w| w.orig.as_str()).collect::<Vec<_>>().join(" ");
    Some((kind_of(&name, false)?, name))
}

/// The job that is being done now.
pub fn job(goal: &str) {
    *lock(&SAID) = said_button(goal);
}

/// The next Enter sends this to somebody.
pub fn next_sends(whom: &str) {
    *lock(&NEXT) = Some((Instant::now(), Kind::Send, whom.to_string()));
}

/// The user has just said yes to this, in another question.
pub fn agreed_to(kind: Kind) {
    *lock(&AGREED) = Some((Instant::now(), kind));
}

/// Whether something was put off until its question is asked.
pub fn is_held() -> bool {
    lock(&HELD).is_some()
}

pub fn take_held() -> Option<Held> {
    lock(&HELD).take()
}

/// Nothing is asked any more, and nothing agreed to.
pub fn forget() {
    lock(&HELD).take();
    lock(&AGREED).take();
    lock(&NEXT).take();
}

/// A question is open that a plain yes or no answers.
pub fn is_open() -> bool {
    lock(&OPEN).as_ref().is_some_and(|o| o.reply.is_none())
}

/// The question that is open, for the window of the app.
pub fn question(arabic: bool) -> Option<String> {
    lock(&OPEN).as_ref().filter(|o| o.reply.is_none()).map(|o| o.held.question(arabic))
}

/// Yes or no to such a question. Only plain words count: a sound from a video must not buy anything.
pub fn yes_or_no(text: &str) -> Option<bool> {
    let t: Vec<String> = words(text).into_iter().map(|w| w.norm).collect();
    if t.is_empty() || t.len() > 4 {
        return None;
    }
    let no = ["no", "nope", "don't", "dont", "cancel", "stop", "لا", "الغ", "الغي", "الغها", "وقف", "خلها", "خله", "ما", "مابي", "بلاش", "nah"];
    let yes = [
        "yes", "yeah", "yep", "sure", "ok", "okay", "confirm", "نعم", "ايه", "اي", "اوكي", "اوك", "يب", "كمل", "سوها", "ايوه", "ايوا", "تمام", "اكيد", "موافق", "ارسلها", "ارسله", "احذفها", "احذفه", "ادفعها",
    ];
    let small = ["it", "please", "now", "do", "that", "thanks", "الحين", "طيب", "سوه", "the", "go", "ahead"];
    let is = |l: &[&str], w: &String| l.contains(&w.as_str());
    // The button's own words, heard from its own voice, are no yes; "send it" is
    if ["send it", "delete it", "buy it", "do it", "go ahead"].contains(&t.join(" ").trim_start_matches("yes ").trim_end_matches(" please")) {
        return Some(true);
    }
    if t.iter().any(|w| is(&no, w)) {
        return (!t.iter().any(|w| is(&yes, w))).then_some(false);
    }
    (t.iter().any(|w| is(&yes, w)) && t.iter().all(|w| is(&yes, w) || is(&small, w))).then_some(true)
}

/// The user's answer to the open question. False: none is open.
pub fn reply(yes: bool) -> bool {
    match lock(&OPEN).as_mut() {
        Some(o) if o.reply.is_none() => {
            o.reply = Some(yes);
            true
        }
        _ => false,
    }
}

impl Held {
    pub fn question(&self, arabic: bool) -> String {
        let seen = |t: String| t.chars().filter(|c| !matches!(*c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')).collect::<String>();
        let (what, place) = (seen(self.label.clone()), seen(crate::agent::short_title(&self.title).to_string()));
        match (self.kind, arabic) {
            (Kind::Pay, true) => format!("هذي دفع فلوس: «{what}» في «{place}». تبيني أكمل؟"),
            (Kind::Delete, true) => format!("هذا حذف: «{what}» في «{place}». تبيني أكمل؟"),
            (Kind::Send, true) => format!("هذا إرسال: «{what}» في «{place}». تبيني أكمل؟"),
            (Kind::Pay, _) => format!("This spends money: \"{what}\" in \"{place}\". Shall I do it?"),
            (Kind::Delete, _) => format!("This deletes: \"{what}\" in \"{place}\". Shall I do it?"),
            (Kind::Send, _) => format!("This sends: \"{what}\" in \"{place}\". Shall I do it?"),
        }
    }

    /// Back in front of the same button: the user answered in another window. Blocking.
    fn there_again(&self) -> bool {
        let there = || crate::uia::front_window().is_some_and(|w| w.0 == self.window);
        if !there() {
            crate::appwin::step_aside();
            crate::uia::focus_window(self.window);
            std::thread::sleep(Duration::from_millis(400));
        }
        // Enter was told whom it sends to, there is no button to compare
        there() && (matches!(self.action, Action::KeyPress { .. } | Action::Hotkey { .. } | Action::TypeText { .. }) || look(&self.action).is_some_and(|h| h.kind == self.kind && h.label == self.label))
    }
}

/// Whether this may be pressed now. Waits for the user when it is one of the three. Blocking.
pub fn may(action: &Action, stop: &AtomicBool) -> bool {
    if is_held() {
        return matches!(action, Action::Wait { .. });
    }
    if !Kind::ALL.iter().any(|k| k.asks()) {
        return true;
    }
    let Some(held) = look(action).filter(|h| h.kind.asks()) else { return true };
    // The second "are you sure" of the same thing
    if lock(&AGREED).take_if(|a| a.1 == held.kind).is_some_and(|a| a.0.elapsed() < Duration::from_secs(20)) {
        return true;
    }
    let Some(state) = crate::agent::shared_state() else { return cfg!(test) };
    if crate::agent::keeps_questions(&state) {
        *lock(&HELD) = Some(held);
        return false;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return false };
    let task = state.task_gen.load(std::sync::atomic::Ordering::SeqCst);
    *lock(&OPEN) = Some(Open { held: held.clone(), reply: None });
    rt.block_on(crate::agent::ask_danger(&state, &held));
    let (asked, mut answer) = (Instant::now(), None);
    while answer.is_none() && asked.elapsed() < PATIENCE {
        if stop.load(Relaxed) || state.task_gen.load(std::sync::atomic::Ordering::SeqCst) != task {
            lock(&OPEN).take();
            return false;
        }
        std::thread::sleep(Duration::from_millis(60));
        answer = lock(&OPEN).as_ref().and_then(|o| o.reply);
    }
    lock(&OPEN).take();
    let there = answer == Some(true) && held.there_again();
    if there {
        agreed_to(held.kind);
    } else {
        rt.block_on(crate::agent::danger_refused(&state, answer));
    }
    there
}

/// Presses what was put off, now that the user agreed. Blocking.
pub fn press(held: &Held, hand: &mut crate::input::InputController, profile: crate::input::MotionProfile, stop: &AtomicBool) -> bool {
    if !held.there_again() {
        return false;
    }
    agreed_to(held.kind);
    hand.execute(&held.action, profile, stop);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dangerous_buttons_are_known() {
        for (label, kind) in [
            ("Place your order", Kind::Pay), ("Buy now", Kind::Pay), ("Pay $20.00", Kind::Pay), ("Confirm purchase", Kind::Pay), ("Purchase for myself", Kind::Pay), ("ادفع الآن", Kind::Pay),
            ("إتمام الشراء", Kind::Pay), ("تأكيد الطلب", Kind::Pay), ("Delete", Kind::Delete), ("Delete forever", Kind::Delete), ("Permanently delete", Kind::Delete), ("Empty Recycle Bin", Kind::Delete),
            ("Uninstall", Kind::Delete), ("حذف", Kind::Delete), ("إفراغ سلة المحذوفات", Kind::Delete), ("إلغاء التثبيت", Kind::Delete), ("Send", Kind::Send), ("Send now", Kind::Send), ("Post", Kind::Send),
            ("إرسال", Kind::Send), ("نشر", Kind::Send),
        ] {
            assert_eq!(kind_of(label, false), Some(kind), "{label}");
        }
    }

    #[test]
    fn harmless_buttons_are_left_alone() {
        for label in [
            "Purchase history", "Order history", "Add to cart", "Subscribe", "Like", "Sent", "Deleted items", "Send to", "Send feedback", "Undo delete", "Cancel", "Post a photo of your cat here", "Posts", "Checkout",
            "Payment methods", "Orders", "Format", "Remove from queue", "Don't delete", "سلة المحذوفات", "الطلبات", "الرسائل المرسلة", "إلغاء", "لا تحذف", "Save", "حفظ", "Order by price", "",
        ] {
            assert_eq!(kind_of(label, false), None, "{label}");
        }
        // A video or a file that only begins like a button
        assert_eq!((kind_of("Delete these five apps right now", true), kind_of("Send", true)), (None, Some(Kind::Send)));
    }

    #[test]
    fn the_command_names_the_button() {
        assert_eq!(said_button("click Delete save").map(|s| s.0), Some(Kind::Delete));
        assert_eq!(said_button("اضغط على زر شراء").map(|s| s.0), Some(Kind::Pay));
        assert!(said_button("click Options").is_none() && said_button("delete the old text").is_none());
    }

    #[test]
    fn boxes_and_lines() {
        assert!(sends_from("Message @nova") && sends_from("Type a message") && sends_from("اكتب رسالة"));
        assert!(!sends_from("Search messages") && !sends_from("Search") && !sends_from("Address and search bar"));
        assert!(deletes_line("rm -rf build") && deletes_line("cd x; Remove-Item a.txt") && !deletes_line("dir") && !deletes_line("echo delete"));
        assert!(only_agrees("Yes") && only_agrees("نعم") && !only_agrees("Yes, delete it"));
    }

    #[test]
    fn each_kind_has_its_own_switch() {
        assert_eq!(["pay", "delete", "send", "x"].map(Kind::named), [Some(Kind::Pay), Some(Kind::Delete), Some(Kind::Send), None]);
        Kind::Send.set_asks(false);
        assert!(Kind::Pay.asks() && Kind::Delete.asks() && !Kind::Send.asks());
        Kind::Send.set_asks(true);
    }

    #[test]
    fn only_a_plain_word_agrees() {
        for t in ["yes", "Yes, please.", "نعم", "ايه ارسلها", "send it", "تمام"] {
            assert_eq!(yes_or_no(t), Some(true), "{t}");
        }
        for t in ["no", "لا", "لا لا الغها", "no don't", "لا تكمل", "ما ابغى"] {
            assert_eq!(yes_or_no(t), Some(false), "{t}");
        }
        for t in ["yes or no", "نعم أو لا", "send", "delete", "حذف", "open YouTube", "yes I think this video is good", "هذا", ""] {
            assert_eq!(yes_or_no(t), None, "{t}");
        }
    }
}
