//! Ways that worked: what the model pressed for a command, by the names of the buttons and not by their places. The same
//! command goes the same way again without thinking about every step, and only as long as everything looks as it did.

use crate::input::Action;
use crate::intent::words;
use crate::uia::{ItemKind, UiItem};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FILE: &str = "ways.json";
const MOST: usize = 200;
/// Longer ones change too much from one day to the next.
const LONGEST: usize = 12;
/// So often it may go wrong before it is forgotten.
const PATIENCE: u8 = 2;

/// Where something was pressed: the program, and in a browser the site.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub program: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site: String,
}

/// The thing that was pressed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Thing {
    pub name: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub place: Place,
    /// For a click: what it goes to. The place in `act` is never used again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<Thing>,
    pub act: Action,
    /// Names that came up afterwards, for the last press of a look at the screen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub then: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Way {
    /// All words of the command: "send it to Omar" is not "send it to Ahmed".
    pub goal: String,
    pub steps: Vec<Step>,
    #[serde(default)]
    pub used: u32,
    #[serde(default)]
    pub failed: u8,
}

static WAYS: Mutex<Option<Vec<Way>>> = Mutex::new(None);
/// The way that was gone or written down last: the user's next words may say that it was wrong.
static LAST: Mutex<Option<(Instant, String, Place)>> = Mutex::new(None);

/// Runs `f` on the list; saves it when it says that something changed.
fn with<T>(f: impl FnOnce(&mut Vec<Way>) -> (T, bool)) -> T {
    let mut all = WAYS.lock().unwrap_or_else(|e| e.into_inner());
    let list = all.get_or_insert_with(|| if cfg!(test) { Vec::new() } else { crate::keep::load(FILE).unwrap_or_default() });
    let (out, changed) = f(list);
    if changed && !cfg!(test) {
        if let Ok(json) = serde_json::to_string_pretty(list) {
            crate::keep::save_or_say(FILE, &json);
        }
    }
    out
}

fn key(goal: &str) -> String {
    words(crate::intent::strip_opening(goal)).into_iter().map(|w| w.norm).collect::<Vec<_>>().join(" ")
}

/// Commands that mean something else each time, or want an answer.
fn changes(goal: &str) -> bool {
    const OTHER: &[&str] = &[
        "it", "this", "that", "these", "those", "them", "here", "there", "one", "ones", "again", "same", "other", "another", "next", "previous", "back", "last", "latest", "newest", "new", "first", "second", "third",
        "random", "any", "some", "something", "today", "tomorrow", "now", "tell", "what", "which", "who", "how", "why", "read", "check", "find", "look", "see", "him", "her", "هذا", "هذي", "هذه", "ذا", "ذي", "هنا", "هناك",
        "اللي", "الثاني", "الثانيه", "ثاني", "ثانيه", "غيره", "غيرها", "نفس", "نفسه", "نفسها", "التالي", "السابق", "ارجع", "اخر", "الاخير", "الاخيره", "احدث", "جديد", "جديده", "الجديد", "اول", "الاول", "الاولي", "الثالث",
        "عشوائي", "اي", "شي", "شيء", "اليوم", "بكره", "الحين", "قل", "قلي", "وش", "ايش", "كم", "مين", "كيف", "ليش", "اقرا", "شف", "شوف", "تاكد", "دور", "له", "لها", "وحده", "واحد",
    ];
    let t: Vec<String> = words(goal).into_iter().map(|w| w.norm).collect();
    t.is_empty() || crate::intent::is_question(goal) || crate::intent::wants_repetition(goal) || t.iter().any(|w| OTHER.contains(&w.as_str()))
}

pub fn kind_name(k: ItemKind) -> &'static str {
    match k {
        ItemKind::File => "file",
        ItemKind::Link => "link",
        ItemKind::Slider => "slider",
        ItemKind::Field => "field",
        ItemKind::Control => "button",
    }
}

/// A name without what counts by itself: "Inbox (12)" is "inbox".
fn plain(name: &str) -> String {
    name.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric())).filter(|w| !w.is_empty() && !w.chars().all(|c| c.is_ascii_digit())).collect::<Vec<_>>().join(" ").to_lowercase()
}

impl Thing {
    fn of(i: &UiItem) -> Self {
        Thing { name: i.name.chars().take(120).collect(), kind: kind_name(i.kind).into(), url: i.url.clone() }
    }

    fn is(&self, i: &UiItem) -> bool {
        kind_name(i.kind) == self.kind && !plain(&self.name).is_empty() && plain(&i.name.chars().take(120).collect::<String>()) == plain(&self.name)
    }

    /// The one thing on the screen that this is. `None` also when there are several and nobody knows which.
    pub fn find<'a>(&self, items: &'a [UiItem]) -> Option<&'a UiItem> {
        let all: Vec<&UiItem> = items.iter().filter(|i| self.is(i)).collect();
        match all.as_slice() {
            [one] => Some(one),
            // The picture and the title of one link
            [first, rest @ ..] if !first.url.is_empty() && rest.iter().all(|i| i.url == first.url) => Some(first),
            several => {
                let mut same = several.iter().filter(|i| !self.url.is_empty() && i.url == self.url);
                same.next().filter(|_| same.next().is_none()).copied()
            }
        }
    }
}

/// The smallest thing at a place of the screen.
fn at(items: &[UiItem], (x, y): (i32, i32)) -> Option<&UiItem> {
    let inside = items.iter().filter(|i| (i.rect[0]..i.rect[2]).contains(&x) && (i.rect[1]..i.rect[3]).contains(&y));
    inside.min_by_key(|i| (i.rect[2] - i.rect[0]) as i64 * (i.rect[3] - i.rect[1]) as i64)
}

/// Whether what came up afterwards is there: a third of the names is enough, a page is never quite the same.
pub fn came(then: &[String], items: &[UiItem]) -> bool {
    let there = then.iter().filter(|n| items.iter().any(|i| plain(&i.name) == **n)).count();
    then.is_empty() || there * 3 >= then.len()
}

/// Writes down what is done for a command, look by look.
#[derive(Default, Debug)]
pub struct Notes {
    steps: Vec<Step>,
    /// The screen the next presses are decided on.
    place: Place,
    items: Vec<UiItem>,
    /// Presses since then, and whether the names afterwards are still to come.
    fresh: bool,
    /// Something was done that cannot be told by names.
    lost: bool,
}

impl Notes {
    /// Nothing of this is kept: the old way may still be the better one.
    pub fn not_kept() -> Self {
        Notes { lost: true, ..Default::default() }
    }

    /// The steps of a known way that were gone already, before the model went on by itself.
    pub fn after(steps: Vec<Step>) -> Self {
        Notes { steps, ..Default::default() }
    }

    /// The screen as it is now, before anything is pressed.
    pub fn sees(&mut self, place: Place, items: &[UiItem]) {
        if std::mem::take(&mut self.fresh) {
            let was: Vec<String> = self.items.iter().map(|i| plain(&i.name)).collect();
            let mut new: Vec<String> = Vec::new();
            for n in items.iter().map(|i| plain(&i.name)) {
                if n.chars().count() >= 2 && n.chars().count() <= 60 && !was.contains(&n) && !new.contains(&n) {
                    new.push(n);
                }
            }
            new.truncate(12);
            if let Some(s) = self.steps.last_mut() {
                s.then = new;
            }
        }
        (self.place, self.items) = (place, items.to_vec());
    }

    /// What was pressed, and whether anything came of it. Presses that did nothing are left out of the way.
    pub fn did(&mut self, acts: &[Action], changed: bool) {
        if !changed || self.lost {
            return;
        }
        for act in acts {
            let on = match act {
                Action::Wait { .. } | Action::Move { .. } => continue,
                Action::Click { x, y } | Action::DoubleClick { x, y } => {
                    let there = at(&self.items, crate::screen::norm_to_px(*x, *y)).map(Thing::of);
                    // Where it has no name, or a name that two have, the place alone would be a guess
                    let Some(t) = there.filter(|t| t.find(&self.items).is_some()) else {
                        self.lost = true;
                        return;
                    };
                    Some(t)
                }
                Action::TypeText { .. } | Action::KeyPress { .. } | Action::Hotkey { .. } | Action::OpenApp { .. } | Action::OpenUrl { .. } => None,
                _ => {
                    self.lost = true;
                    return;
                }
            };
            self.steps.push(Step { place: self.place.clone(), on, act: act.clone(), then: Vec::new() });
            self.fresh = true;
        }
    }

    /// It said that it was done, but something that was asked for is there and was never pressed.
    pub fn unfinished(&self, goal: &str) -> bool {
        let said: Vec<String> = words(goal).into_iter().map(|w| w.norm).collect();
        self.items.iter().filter(|i| !self.steps.iter().filter_map(|s| s.on.as_ref()).any(|t| t.is(i))).any(|i| {
            let n: Vec<String> = words(&i.name).into_iter().map(|w| w.norm).collect();
            !n.is_empty() && n.iter().all(|w| w.chars().count() > 2 && said.contains(w))
        })
    }

    /// The way, when it is one that can be gone again.
    pub fn way(&self, goal: &str) -> Option<Way> {
        let fits = !self.lost && !changes(goal) && !self.steps.is_empty() && self.steps.len() <= LONGEST;
        let known = self.steps.iter().all(|s| !s.place.program.is_empty());
        let said = words(goal).into_iter().map(|w| w.norm).collect::<Vec<_>>();
        // A headline or a video that was there that day, and not what the command is about
        let of_the_day = |t: &Thing| {
            let n: Vec<String> = words(&t.name).into_iter().map(|w| w.norm).collect();
            n.len() > 5 && n.iter().filter(|w| said.contains(w)).count() * 2 < n.len()
        };
        let lasting = !self.steps.iter().filter_map(|s| s.on.as_ref()).any(of_the_day);
        (fits && known && lasting).then(|| Way { goal: key(goal), steps: self.steps.clone(), used: 0, failed: 0 })
    }
}

/// The way for exactly this command from this place.
pub fn known(goal: &str, place: &Place) -> Option<Way> {
    let k = key(goal);
    with(|all| (all.iter().find(|w| w.goal == k && w.steps[0].place == *place).cloned(), false))
}

/// Whether there is a way for this command from anywhere: only then is it worth looking where we are.
pub fn has(goal: &str) -> bool {
    let k = key(goal);
    with(|all| (all.iter().any(|w| w.goal == k), false))
}

/// A way that worked takes the place of the old one.
pub fn learn(way: Way) -> bool {
    let place = way.steps[0].place.clone();
    *LAST.lock().unwrap() = Some((Instant::now(), way.goal.clone(), place.clone()));
    with(|all| {
        if all.iter().any(|w| w.goal == way.goal && w.steps == way.steps) {
            return (false, false);
        }
        all.retain(|w| w.goal != way.goal || w.steps[0].place != place);
        all.push(way);
        if all.len() > MOST {
            // The one used least, of those the oldest
            let worst = (0..all.len() - 1).min_by_key(|i| all[*i].used).unwrap_or(0);
            all.remove(worst);
        }
        (true, true)
    })
}

pub fn worked(way: &Way) {
    *LAST.lock().unwrap() = Some((Instant::now(), way.goal.clone(), way.steps[0].place.clone()));
    with(|all| {
        if let Some(w) = all.iter_mut().find(|w| w.goal == way.goal && w.steps == way.steps) {
            (w.used, w.failed) = (w.used + 1, 0);
        }
        ((), true)
    })
}

/// True when that was once too often and it is forgotten.
pub fn went_wrong(way: &Way) -> bool {
    with(|all| {
        if let Some(w) = all.iter_mut().find(|w| w.goal == way.goal && w.steps == way.steps) {
            w.failed += 1;
        }
        let before = all.len();
        all.retain(|w| w.failed < PATIENCE);
        (all.len() != before, true)
    })
}

/// The user is not happy with what was just done, or says the same again at once: it is not a way that works.
pub fn doubt(goal: &str, complains: bool) -> bool {
    let last = LAST.lock().unwrap().take();
    let Some((_, k, place)) = last.filter(|l| l.0.elapsed() < Duration::from_secs(if complains { 90 } else { 6 }) && (complains || l.1 == key(goal))) else { return false };
    with(|all| {
        let before = all.len();
        all.retain(|w| w.goal != k || w.steps[0].place != place);
        (all.len() != before, all.len() != before)
    })
}

pub fn count() -> usize {
    with(|all| (all.len(), false))
}

pub fn clear() {
    with(|all| {
        all.clear();
        ((), true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, kind: ItemKind, x: i32) -> UiItem {
        UiItem { name: name.into(), url: String::new(), kind, rect: [x, 100, x + 80, 130] }
    }

    fn click(x: i32) -> Action {
        // The middle of the thing, on the grid of the actions
        let (x, y) = crate::screen::px_to_norm(x + 40, 115);
        Action::Click { x, y }
    }

    fn place(p: &str) -> Place {
        Place { program: p.into(), site: String::new() }
    }

    #[test]
    fn a_way_is_kept_by_names() {
        let _one = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        clear();
        let mut n = Notes::default();
        let first = [item("Tools", ItemKind::Control, 100), item("Help", ItemKind::Control, 300)];
        let second = [item("Tools", ItemKind::Control, 100), item("Options", ItemKind::Control, 300), item("Themes (3)", ItemKind::Control, 500)];
        n.sees(place("editor"), &first);
        // Nothing came of it: no part of the way
        n.did(&[click(300)], false);
        n.did(&[click(100)], true);
        n.sees(place("editor"), &second);
        n.did(&[click(500)], true);
        n.sees(place("editor"), &[item("Dark", ItemKind::Control, 100)]);
        let way = n.way("change the theme of the editor").unwrap();
        assert_eq!(way.steps.iter().filter_map(|s| s.on.as_ref()).map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Tools", "Themes (3)"]);
        assert_eq!((way.steps[0].then.clone(), way.steps[1].then.clone()), (vec!["options".to_string(), "themes".into()], vec!["dark".to_string()]));
        assert!(learn(way.clone()) && !learn(way.clone()));
        // Stopped half way: what was asked for is there and was not pressed
        assert!(n.unfinished("open the dark theme") && !n.unfinished("change the theme of the editor"));
        // Only this command, from this program
        assert!(known("change the theme of the editor", &place("editor")).is_some() && known("Okay, change the theme of the editor.", &place("editor")).is_some());
        assert!(known("change the theme of the browser", &place("editor")).is_none() && known("change the theme of the editor", &place("browser")).is_none());
        // Moved and counted on, it is still the same button
        let later = [item("Themes (7)", ItemKind::Control, 900)];
        assert_eq!(way.steps[1].on.as_ref().unwrap().find(&later).unwrap().rect[0], 900);
        // Two of them, or another kind of thing: nobody knows
        assert!(way.steps[1].on.as_ref().unwrap().find(&[later[0].clone(), later[0].clone()]).is_none());
        assert!(way.steps[1].on.as_ref().unwrap().find(&[item("Themes", ItemKind::Link, 9)]).is_none());
        // Twice wrong and it is gone
        assert!(!went_wrong(&way));
        worked(&way);
        assert!(!went_wrong(&way) && went_wrong(&way) && count() == 0);
        learn(way.clone());
        assert!(!doubt("something else", false) && count() == 1);
        learn(way);
        assert!(doubt("no, that was wrong", true) && count() == 0);
    }

    static ALONE: Mutex<()> = Mutex::new(());

    #[test]
    fn what_changes_is_not_kept() {
        for goal in ["open the latest video", "click it", "what is on the page", "افتح آخر فيديو", "اضغط هذا", "play a random song", "tell me the price"] {
            assert!(changes(goal), "{goal}");
        }
        for goal in ["send Ahmed the file report", "أرسل لأحمد التقرير", "turn on dark mode in the editor", "set the brush colour to green from the tools menu"] {
            assert!(!changes(goal), "{goal}");
        }
        assert_ne!(key("أرسل لأحمد التقرير"), key("أرسل لمحمد التقرير"));
        let mut n = Notes::default();
        let video = item("Ten funny cats that fell from the sofa", ItemKind::Link, 100);
        n.sees(place("browser"), &[video]);
        n.did(&[click(100)], true);
        assert!(n.way("open a video about animals").is_none() && n.way("open ten funny cats from the sofa").is_some());
        // Without a name there is only the place
        let mut n = Notes::default();
        n.sees(place("game"), &[]);
        n.did(&[click(100)], true);
        assert!(n.way("turn on dark mode").is_none());
    }

    #[test]
    fn what_came_up_is_compared() {
        let then = ["dark".to_string(), "light".into(), "colours".into()];
        assert!(came(&then, &[item("Dark", ItemKind::Control, 0)]) && came(&[], &[]) && !came(&then, &[item("Sign in", ItemKind::Control, 0)]));
    }
}