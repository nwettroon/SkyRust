//! Repeat protection for Desktop mode.
//!
//! Small vision models often re-issue the action they just performed. The guard remembers what
//! was executed in the current task and whether the screen reacted, and `GuardedExecutor` drops
//! repeats before they ever reach the mouse or keyboard.

use crate::input::{Action, InputController, MotionProfile};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Two clicks closer than this (on the 0..1000 grid) count as the same target.
const SAME_SPOT: i32 = 12;

/// Keys that people legitimately press several times in a row.
const REPEATABLE_KEYS: &[&str] = &[
    "tab", "up", "down", "left", "right", "arrowup", "arrowdown", "arrowleft", "arrowright",
    "backspace", "bs", "delete", "del", "pageup", "pgup", "pagedown", "pgdn",
];

struct Record {
    action: Action,
    count: u32,
    last_step: usize,
    /// Whether the screen changed after the last time it ran (`None` = not measured yet).
    effect: Option<bool>,
}

#[derive(Default)]
pub struct RepeatGuard {
    enabled: bool,
    allow_repeats: bool,
    step: usize,
    last_exec_step: usize,
    records: Vec<Record>,
}

fn near(ax: i32, ay: i32, bx: i32, by: i32) -> bool {
    (ax - bx).abs() <= SAME_SPOT && (ay - by).abs() <= SAME_SPOT
}

fn same_action(a: &Action, b: &Action) -> bool {
    use Action::*;
    match (a, b) {
        (Click { x, y }, Click { x: u, y: v })
        | (DoubleClick { x, y }, DoubleClick { x: u, y: v })
        | (RightClick { x, y }, RightClick { x: u, y: v }) => near(*x, *y, *u, *v),
        (
            Drag { x1, y1, x2, y2 },
            Drag {
                x1: a1,
                y1: b1,
                x2: a2,
                y2: b2,
            },
        ) => near(*x1, *y1, *a1, *b1) && near(*x2, *y2, *a2, *b2),
        (DragPath { points: p }, DragPath { points: q }) => p == q,
        (TypeText { text: t }, TypeText { text: u }) => t.trim().eq_ignore_ascii_case(u.trim()),
        (KeyPress { key: k }, KeyPress { key: j }) => k.trim().eq_ignore_ascii_case(j.trim()),
        (Hotkey { keys: k }, Hotkey { keys: j }) => {
            k.len() == j.len() && k.iter().zip(j).all(|(m, n)| m.eq_ignore_ascii_case(n))
        }
        (OpenUrl { url: u }, OpenUrl { url: v }) => u == v,
        (OpenApp { app: u }, OpenApp { app: v }) => u.eq_ignore_ascii_case(v),
        _ => false,
    }
}

/// Actions that never count as progress nor as a repeat.
fn is_neutral(a: &Action) -> bool {
    matches!(
        a,
        Action::Wait { .. } | Action::Move { .. } | Action::MouseMoveRel { .. }
    )
}

impl RepeatGuard {
    pub fn new(enabled: bool, allow_repeats: bool) -> Self {
        Self {
            enabled,
            allow_repeats,
            ..Default::default()
        }
    }

    pub fn begin_step(&mut self, step: usize) {
        self.step = step;
    }

    pub fn is_repeat(&self, act: &Action) -> bool {
        if !self.enabled || self.allow_repeats {
            return false;
        }
        match act {
            Action::Scroll { .. }
            | Action::KeyHold { .. }
            | Action::Combo { .. }
            | Action::KeyDown { .. }
            | Action::KeyUp { .. } => return false,
            Action::KeyPress { key } if REPEATABLE_KEYS.contains(&key.trim().to_ascii_lowercase().as_str()) => {
                return false
            }
            _ => {}
        }
        let Some(rec) = self.records.iter().find(|r| same_action(&r.action, act)) else {
            return false;
        };
        match act {
            // Launching twice only creates duplicate windows/tabs.
            Action::OpenUrl { .. } | Action::OpenApp { .. } => true,
            // Text may be lost when the field was not focused yet: allow exactly one retry.
            Action::TypeText { .. } => rec.effect != Some(false) || rec.count >= 2,
            // Pressing enter again is fine after something else happened in between.
            Action::KeyPress { .. } => rec.last_step >= self.last_exec_step,
            _ => rec.last_step >= self.last_exec_step || rec.count >= 2 || rec.effect == Some(false),
        }
    }

    pub fn record(&mut self, act: &Action) {
        if is_neutral(act) {
            return;
        }
        self.last_exec_step = self.step;
        let step = self.step;
        if let Some(r) = self
            .records
            .iter_mut()
            .find(|r| same_action(&r.action, act))
        {
            r.count += 1;
            r.last_step = step;
            r.effect = None;
        } else {
            self.records.push(Record {
                action: act.clone(),
                count: 1,
                last_step: step,
                effect: None,
            });
        }
    }

    /// Stores whether the screen reacted to the actions executed in the current step.
    pub fn set_effect(&mut self, changed: bool) {
        let step = self.step;
        for r in self.records.iter_mut().filter(|r| r.last_step == step) {
            r.effect = Some(changed);
        }
    }

    /// Whether the most recently executed step visibly changed the screen.
    pub fn last_step_had_effect(&self) -> bool {
        self.records
            .iter()
            .any(|r| r.last_step == self.last_exec_step && r.effect == Some(true))
    }

    /// This place was clicked before in this task.
    pub fn tried_click(&self, x: i32, y: i32) -> bool {
        self.records.iter().any(|r| matches!(r.action, Action::Click { x: a, y: b } | Action::DoubleClick { x: a, y: b } if near(a, b, x, y)))
    }

    pub fn has_typed(&self) -> bool {
        self.records
            .iter()
            .any(|r| matches!(r.action, Action::TypeText { .. }))
    }
}

/// What one model response should really do, decided action by action so it also works while the
/// response is still streaming in. A repeated action is held back: it only runs if something new
/// follows it (re-clicking a search box before finally typing is fine), otherwise it is dropped.
#[derive(Default)]
struct Deferral {
    held: Vec<Action>,
}

impl Deferral {
    fn feed(&mut self, guard: &RepeatGuard, act: &Action, dropped: &mut Vec<String>) -> Vec<Action> {
        if guard.is_repeat(act) {
            self.held.push(act.clone());
            return Vec::new();
        }
        if is_neutral(act) && !self.held.is_empty() {
            self.held.push(act.clone());
            return Vec::new();
        }
        let mut run = Vec::new();
        for h in self.held.drain(..) {
            // Only pointer moves/clicks are safe to redo; never retype text or resend shortcuts.
            if is_neutral(&h) || matches!(h, Action::Click { .. }) {
                run.push(h);
            } else {
                dropped.push(h.summary());
            }
        }
        run.push(act.clone());
        run
    }
}

#[derive(Default)]
pub struct ExecReport {
    pub last_click: Option<(i32, i32)>,
    pub summaries: Vec<String>,
    /// The same as they were really pressed.
    pub ran: Vec<Action>,
    pub dropped: Vec<String>,
    /// The searched text was typed and Enter was pressed afterwards in this same step.
    pub submitted_search: bool,
    /// Name of the file, folder or desktop icon that was opened.
    pub opened_file: Option<String>,
    /// The model tried to type the search text without focusing any field first.
    pub unfocused_typing: bool,
}

/// Puts a guessed place right before it is clicked. `None`: no need to look. `Some(None)`: looked and not found.
pub type Aim = Box<dyn Fn(i32, i32) -> Option<Option<(i32, i32)>> + Send>;

/// So many looks in a row without finding anything, and no more are taken until something changes.
const VAIN_LOOKS: u32 = 2;

pub struct GuardedExecutor {
    pub controller: InputController,
    pub aim: Option<Aim>,
    /// Guessed places and what they became: the same guess again is the same click.
    aimed: Vec<((i32, i32), (i32, i32))>,
    vain: u32,
    pub guard: RepeatGuard,
    search_query: Option<String>,
    deferral: Deferral,
    typed_search: bool,
    /// +1 when the user asked to scroll up, -1 for down.
    scroll_sign: Option<i32>,
    refused_typing: bool,
    prev: Option<Action>,
    report: ExecReport,
    /// Turn clicks on files and desktop icons into the double click that opens them.
    pub open_files: bool,
    /// The game ignored WASD, so those keys are sent as arrows (or the other way round).
    pub other_move_keys: bool,
    /// The key a game step ended with, and whether this step chose one again.
    steering: Option<String>,
    steered_now: bool,
    /// Places in a game where a click just did nothing.
    pub dead_spots: Vec<(i32, i32)>,
    /// Videos on the page while a button is wanted: a click on one is a wrong guess.
    pub avoid: Vec<[i32; 4]>,
    pub avoided: bool,
    /// The game's window: nothing is pressed while another one is in front.
    pub only_window: Option<isize>,
    /// Clicks already turned into a double click: position the model gave, action used, file name.
    /// Needed because the window that opened may now cover the same spot.
    files: Vec<(i32, i32, Action, String)>,
}

/// Small models confuse the sign of `delta`; the direction the user said always wins.
fn fix_scroll(act: &Action, sign: Option<i32>) -> Action {
    match (act, sign) {
        (Action::Scroll { delta, x, y }, Some(s)) => Action::Scroll {
            delta: delta.abs() * s,
            x: *x,
            y: *y,
        },
        _ => act.clone(),
    }
}

fn is_search_text(text: &str, query: &str) -> bool {
    text.trim().to_lowercase() == query.trim().to_lowercase()
}

fn other_move_key(key: &str) -> Option<&'static str> {
    Some(match key.trim().to_lowercase().as_str() {
        "w" => "up",
        "a" => "left",
        "s" => "down",
        "d" => "right",
        "up" | "arrowup" => "w",
        "left" | "arrowleft" => "a",
        "down" | "arrowdown" => "s",
        "right" | "arrowright" => "d",
        _ => return None,
    })
}

/// Whether the action steers with WASD or the arrow keys.
pub fn is_move_key(act: &Action) -> bool {
    matches!(act, Action::KeyPress { key } | Action::KeyHold { key, .. } | Action::KeyDown { key }
        if other_move_key(key).is_some())
}

fn with_other_move_keys(act: &Action) -> Action {
    let swap = |k: &String| other_move_key(k).map(str::to_string).unwrap_or_else(|| k.clone());
    match act {
        Action::KeyPress { key } => Action::KeyPress { key: swap(key) },
        Action::KeyHold { key, ms } => Action::KeyHold { key: swap(key), ms: *ms },
        Action::KeyDown { key } => Action::KeyDown { key: swap(key) },
        Action::KeyUp { key } => Action::KeyUp { key: swap(key) },
        _ => act.clone(),
    }
}

impl GuardedExecutor {
    pub fn new(
        controller: InputController,
        guard: RepeatGuard,
        search_query: Option<String>,
        scroll_sign: Option<i32>,
    ) -> Self {
        Self {
            controller,
            aim: None,
            aimed: Vec::new(),
            vain: 0,
            guard,
            search_query,
            deferral: Deferral::default(),
            typed_search: false,
            scroll_sign,
            refused_typing: false,
            prev: None,
            report: ExecReport::default(),
            open_files: false,
            other_move_keys: false,
            steering: None,
            steered_now: false,
            dead_spots: Vec::new(),
            avoid: Vec::new(),
            avoided: false,
            only_window: None,
            files: Vec::new(),
        }
    }

    /// Models often send one click, or a point just beside the icon, for "open this file".
    fn resolve_file(&mut self, act: &Action) -> Action {
        let (x, y, double) = match act {
            Action::Click { x, y } => (*x, *y, false),
            Action::DoubleClick { x, y } => (*x, *y, true),
            _ => return act.clone(),
        };
        if !self.open_files {
            return act.clone();
        }
        if let Some(f) = self.files.iter().find(|f| near(f.0, f.1, x, y)) {
            return f.2.clone();
        }
        let Some((item, hit)) = crate::uia::file_at(x, y) else {
            return act.clone();
        };
        let (cx, cy) = if hit { (x, y) } else { item.center_norm() };
        if !double || !hit {
            tracing::info!("click({x},{y}) -> double_click({cx},{cy}) on {}", item.name);
        }
        let fixed = Action::DoubleClick { x: cx, y: cy };
        self.files.push((x, y, fixed.clone(), item.name));
        fixed
    }

    /// The place of a click as the closer look gives it. Files have their place from Windows.
    fn take_aim(&mut self, act: Action) -> Action {
        let Some(aim) = &self.aim else { return act };
        let (Action::Click { x, y } | Action::DoubleClick { x, y } | Action::RightClick { x, y }) = act else { return act };
        if self.files.iter().any(|f| same_action(&f.2, &act)) {
            return act;
        }
        let known = self.aimed.iter().find(|a| near(a.0 .0, a.0 .1, x, y)).map(|a| a.1);
        let (nx, ny) = match known {
            Some(p) => p,
            None if self.vain >= VAIN_LOOKS => return act,
            None => match aim(x, y) {
                None => return act,
                Some(None) => {
                    self.vain += 1;
                    self.aimed.push(((x, y), (x, y)));
                    return act;
                }
                Some(Some(p)) => {
                    self.vain = 0;
                    self.aimed.push(((x, y), p));
                    p
                }
            },
        };
        match act {
            Action::Click { .. } => Action::Click { x: nx, y: ny },
            Action::DoubleClick { .. } => Action::DoubleClick { x: nx, y: ny },
            _ => Action::RightClick { x: nx, y: ny },
        }
    }

    /// The screen is another one now: what was aimed at there says nothing about this one.
    pub fn forget_aims(&mut self) {
        self.aimed.clear();
        self.vain = 0;
    }

    pub fn feed(&mut self, act: &Action, profile: MotionProfile, stop: &AtomicBool) {
        let swapped = self.other_move_keys.then(|| with_other_move_keys(act));
        let act = swapped.as_ref().unwrap_or(act);
        if self.report.unfocused_typing {
            return;
        }
        // Without a focused field, letters would trigger page shortcuts (YouTube: m, f, k...).
        // Refuse once so the model clicks the search box; if it insists, trust it.
        if let (Action::TypeText { text }, Some(q), None, false) =
            (act, &self.search_query, &self.prev, self.refused_typing)
        {
            if self.guard.enabled && self.deferral.held.is_empty() && is_search_text(text, q) {
                self.refused_typing = true;
                self.report.unfocused_typing = true;
                return;
            }
        }
        let act = self.resolve_file(&fix_scroll(act, self.scroll_sign));
        let act = &self.take_aim(act);
        let run = self
            .deferral
            .feed(&self.guard, act, &mut self.report.dropped);
        for a in run {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            self.run_one(&a, profile, stop);
        }
    }

    /// Ends the step: anything still held back was a pure repeat.
    pub fn finish_step(&mut self) -> ExecReport {
        for h in self.deferral.held.drain(..) {
            if !is_neutral(&h) {
                self.report.dropped.push(h.summary());
            }
        }
        self.typed_search = false;
        if self.steering.is_some() && !self.steered_now {
            self.steering = None;
            self.controller.release_all_keys();
        }
        self.steered_now = false;
        std::mem::take(&mut self.report)
    }

    /// Things a model does by accident that would cost the user an open window.
    fn is_harmful(&self, act: &Action) -> bool {
        if !self.guard.enabled {
            // Playing a game: nothing may close it or switch away from it
            return match act {
                Action::Hotkey { keys } => {
                    let has = |k: &str| keys.iter().any(|x| x.trim().eq_ignore_ascii_case(k));
                    has("win") || (has("alt") && (has("f4") || has("tab"))) || (has("ctrl") && has("w"))
                }
                Action::KeyPress { key } => key.trim().eq_ignore_ascii_case("win"),
                Action::Combo { keys, .. } => {
                    let has = |k: &str| keys.iter().any(|x| x.trim().eq_ignore_ascii_case(k));
                    // Running with Ctrl would close the tab of a game in the browser
                    has("win") || has("alt") || (has("ctrl") && has("w") && crate::uia::front_is_browser())
                }
                Action::OpenUrl { .. } | Action::OpenApp { .. } => true,
                _ => false,
            };
        }
        match act {
            Action::Click { x, y } | Action::DoubleClick { x, y } => crate::uia::is_forbidden_click(*x, *y),
            Action::Hotkey { keys } => {
                let has = |k: &str| keys.iter().any(|x| x.trim().eq_ignore_ascii_case(k));
                has("alt") && has("f4")
            }
            _ => false,
        }
    }

    fn run_one(&mut self, act: &Action, profile: MotionProfile, stop: &AtomicBool) {
        if self.only_window.is_some_and(|w| !crate::uia::is_in_front(w)) {
            self.controller.release_all_keys();
            return;
        }
        if let Action::Click { x, y } | Action::DoubleClick { x, y } = act {
            let (sw, sh) = crate::screen::screen_size();
            let (px, py) = (x * sw / 1000, y * sh / 1000);
            if self.avoid.iter().any(|r| px >= r[0] && px < r[2] && py >= r[1] && py < r[3]) {
                self.avoided = true;
                self.report.dropped.push(act.summary());
                return;
            }
        }
        if self.is_harmful(act) {
            tracing::warn!("blocked {}: it would close or press the wrong window", act.summary());
            self.report.dropped.push(act.summary());
            return;
        }
        let is_enter = matches!(act, Action::KeyPress { key }
            if matches!(key.trim().to_ascii_lowercase().as_str(), "enter" | "return"));
        if self.guard.enabled {
            // Give the target app a moment to take focus / register text between batched actions.
            let gap = match (&self.prev, act) {
                (Some(Action::Click { .. } | Action::DoubleClick { .. }), Action::TypeText { .. }) => 170,
                (Some(Action::Hotkey { .. }), Action::TypeText { .. }) => 120,
                (Some(Action::TypeText { .. }), Action::KeyPress { .. }) => 90,
                _ => 0,
            };
            std::thread::sleep(Duration::from_millis(gap));
            if let (Action::TypeText { text }, Some(q)) = (act, &self.search_query) {
                if is_search_text(text, q) {
                    // Replace old text in the search box instead of appending to it.
                    if matches!(self.prev, Some(Action::Click { .. })) {
                        let select_all = Action::Hotkey {
                            keys: vec!["ctrl".into(), "a".into()],
                        };
                        self.controller.execute(&select_all, profile, stop);
                    }
                    self.typed_search = true;
                }
            }
        }
        if let Action::Click { x, y } | Action::DoubleClick { x, y } = act {
            if self.dead_spots.iter().any(|d| (d.0 - x).abs() <= 25 && (d.1 - y).abs() <= 25) {
                self.report.dropped.push(act.summary());
                return;
            }
        }
        let mut run = crate::games::to_screen(act);
        if let (Action::KeyHold { key, ms }, false) = (act, self.guard.enabled) {
            // The same key twice in a row: keep it down while the model thinks. A car that got gas for
            // 0.3 s out of every 1.7 s rolled back down the hill.
            if self.steering.as_deref() == Some(key.as_str()) {
                run = Action::Combo { x: 500, y: 500, keys: vec![key.clone()], mouse: "none".into(), ms: (*ms).max(600) };
            } else {
                self.controller.release_all_keys();
                self.steering = Some(key.clone());
            }
            self.steered_now = true;
        }
        if let Some(p) = self.controller.execute(&run, profile, stop) {
            self.report.last_click = Some(match act {
                Action::Click { x, y } | Action::DoubleClick { x, y } | Action::RightClick { x, y } => (*x, *y),
                _ => p,
            });
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if is_enter && self.typed_search {
            self.report.submitted_search = true;
        }
        if let Action::DoubleClick { .. } = act {
            let file = self.files.iter().find(|f| same_action(&f.2, act));
            self.report.opened_file = file.map(|f| f.3.clone());
        }
        self.guard.record(act);
        self.report.summaries.push(act.summary());
        self.report.ran.push(act.clone());
        if !is_neutral(act) {
            self.prev = Some(act.clone());
        }
    }
}

/// Drops model-made duplicates inside one batch, used only for logging-free checks in tests.
#[cfg(test)]
fn simulate(guard: &mut RepeatGuard, step: usize, batch: &[Action]) -> (Vec<String>, Vec<String>) {
    guard.begin_step(step);
    let mut d = Deferral::default();
    let mut dropped = Vec::new();
    let mut ran = Vec::new();
    for a in batch {
        for r in d.feed(guard, a, &mut dropped) {
            guard.record(&r);
            ran.push(r.summary());
        }
    }
    dropped.extend(d.held.iter().map(|a| a.summary()));
    (ran, dropped)
}

/// Unique labels of dropped actions, for log lines and the warning sent to the model.
pub fn unique_join(items: &[String]) -> String {
    let mut seen = HashSet::new();
    items
        .iter()
        .filter(|s| seen.insert(s.as_str()))
        .cloned()
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(x: i32, y: i32) -> Action {
        Action::Click { x, y }
    }
    fn typ(t: &str) -> Action {
        Action::TypeText { text: t.into() }
    }
    fn key(k: &str) -> Action {
        Action::KeyPress { key: k.into() }
    }

    #[test]
    fn steering_keys_can_be_swapped() {
        let hold = |k: &str| Action::KeyHold { key: k.into(), ms: 300 };
        assert_eq!(with_other_move_keys(&hold("W")).summary(), hold("up").summary());
        assert_eq!(with_other_move_keys(&hold("left")).summary(), hold("a").summary());
        assert_eq!(with_other_move_keys(&hold("space")).summary(), hold("space").summary());
        assert!(is_move_key(&hold("d")) && !is_move_key(&hold("space")));
    }

    #[test]
    fn new_tab_click_loop_from_log_runs_once() {
        // Real failure: click(705,12) was sent 13 times after "open a new YouTube tab".
        let mut g = RepeatGuard::new(true, false);
        let mut total = 0;
        for step in 1..=12 {
            let (ran, _) = simulate(&mut g, step, &[click(705, 12)]);
            if !ran.is_empty() {
                g.set_effect(true);
            }
            total += ran.len();
        }
        assert_eq!(total, 1);
    }

    #[test]
    fn click_then_click_type_enter_is_allowed() {
        let mut g = RepeatGuard::new(true, false);
        simulate(&mut g, 1, &[click(398, 75)]);
        g.set_effect(true);
        let (ran, dropped) = simulate(&mut g, 2, &[click(396, 75), typ("grant"), key("enter")]);
        assert_eq!(ran, ["click(396,75)", "type(\"grant\")", "key(enter)"]);
        assert!(dropped.is_empty());
        g.set_effect(true);
        // Repeating the whole search is dropped completely
        let (ran, dropped) = simulate(&mut g, 3, &[click(398, 75), typ("grant"), key("enter")]);
        assert!(ran.is_empty());
        assert_eq!(dropped.len(), 3);
    }

    #[test]
    fn typed_text_is_not_duplicated_when_enter_follows() {
        let mut g = RepeatGuard::new(true, false);
        simulate(&mut g, 1, &[click(398, 75), typ("grant")]);
        g.set_effect(true);
        let (ran, _) = simulate(&mut g, 2, &[typ("grant"), key("enter")]);
        assert_eq!(ran, ["key(enter)"]);
    }

    #[test]
    fn search_text_needs_a_focused_field_once() {
        let mut e = GuardedExecutor::new(
            InputController::new(),
            RepeatGuard::new(true, false),
            Some("grant".into()),
            None,
        );
        // stop=true: nothing may reach the real keyboard during tests
        let stop = AtomicBool::new(true);
        let p = MotionProfile {
            is_game: false,
            urgency: crate::ollama::Urgency::Normal,
            speed: crate::input::CursorSpeed::Normal,
            is_precision: false,
        };
        e.feed(&typ("grant"), p, &stop);
        e.feed(&key("enter"), p, &stop);
        let r = e.finish_step();
        assert!(r.unfocused_typing && r.summaries.is_empty());
        e.feed(&typ("grant"), p, &stop);
        assert!(!e.finish_step().unfocused_typing);
    }

    #[test]
    fn click_on_an_opened_file_is_the_same_double_click() {
        let mut e = GuardedExecutor::new(
            InputController::new(),
            RepeatGuard::new(true, false),
            None,
            None,
        );
        e.open_files = true;
        let open = Action::DoubleClick { x: 630, y: 478 };
        e.files.push((630, 490, open.clone(), "V".into()));
        e.guard.begin_step(1);
        e.guard.record(&open);
        e.guard.set_effect(true);
        e.guard.begin_step(2);
        // Same click again after the folder opened: blocked, not sent into the new window
        let again = e.resolve_file(&click(630, 490));
        assert_eq!(again.summary(), "double_click(630,478)");
        assert!(e.guard.is_repeat(&again));
    }

    #[test]
    fn a_guess_is_aimed_once_and_blocked_when_repeated() {
        let mut e = GuardedExecutor::new(InputController::new(), RepeatGuard::new(true, false), None, None);
        let looks = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let n = looks.clone();
        e.aim = Some(Box::new(move |x, y| {
            (x > 100).then(|| {
                n.fetch_add(1, Ordering::Relaxed);
                (x < 900).then_some((x + 30, y))
            })
        }));
        assert_eq!(e.take_aim(click(400, 400)).summary(), "click(430,400)");
        assert_eq!(e.take_aim(click(403, 398)).summary(), "click(430,400)");
        assert_eq!(looks.load(Ordering::Relaxed), 1);
        assert_eq!(e.take_aim(click(50, 50)).summary(), "click(50,50)");
        assert_eq!(e.take_aim(key("enter")).summary(), "key(enter)");
        for x in [920, 940, 960, 980] {
            e.take_aim(click(x, 100));
        }
        assert_eq!(looks.load(Ordering::Relaxed), 3);
        e.guard.begin_step(1);
        e.guard.record(&click(430, 400));
        assert!(e.guard.tried_click(431, 399) && !e.guard.tried_click(400, 400));
        e.files.push((600, 600, Action::DoubleClick { x: 610, y: 600 }, "V".into()));
        assert_eq!(e.take_aim(Action::DoubleClick { x: 610, y: 600 }).summary(), "double_click(610,600)");
    }

    #[test]
    fn scroll_follows_the_spoken_direction() {
        let wrong = Action::Scroll { delta: 4, x: None, y: None };
        assert_eq!(fix_scroll(&wrong, Some(-1)).summary(), "scroll(-4)");
        assert_eq!(fix_scroll(&wrong, None).summary(), "scroll(4)");
    }

    #[test]
    fn lost_text_gets_one_retry() {
        let mut g = RepeatGuard::new(true, false);
        for (step, expected) in [(1, 1), (2, 1), (3, 0)] {
            let (ran, _) = simulate(&mut g, step, &[typ("hello")]);
            assert_eq!(ran.len(), expected, "step {step}");
            g.set_effect(false);
        }
    }

    #[test]
    fn alternating_clicks_are_bounded_and_scroll_is_free() {
        let mut g = RepeatGuard::new(true, false);
        let mut total = 0;
        for step in 1..=10 {
            let x = if step % 2 == 0 { 605 } else { 705 };
            let (ran, _) = simulate(&mut g, step, &[click(x, 12)]);
            if !ran.is_empty() {
                g.set_effect(true);
            }
            total += ran.len();
        }
        assert_eq!(total, 4);
        let scroll = Action::Scroll { delta: -4, x: None, y: None };
        for step in 11..=15 {
            assert_eq!(simulate(&mut g, step, &[scroll.clone()]).0.len(), 1);
        }
    }

    #[test]
    fn explicit_repetition_and_game_mode_are_untouched() {
        for mut g in [RepeatGuard::new(true, true), RepeatGuard::new(false, false)] {
            for step in 1..=5 {
                assert_eq!(simulate(&mut g, step, &[click(10, 10)]).0.len(), 1);
            }
        }
    }
}
