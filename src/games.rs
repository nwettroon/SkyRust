//! Games inside a web page: where the game is on the page, how the page says it is played, and what
//! was learned about each game by playing it.

use crate::input::Action;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// Left, top, right, bottom in screen pixels.
pub type Rect = [i32; 4];

/// The part of the screen the pictures show while a game in a page is played. Around it are adverts
/// and other games: the model clicked those, and moving adverts looked like a reaction of the game.
static VIEW: Mutex<Option<Rect>> = Mutex::new(None);

pub fn view() -> Option<Rect> {
    *VIEW.lock().unwrap()
}

pub fn set_view(r: Option<Rect>) {
    *VIEW.lock().unwrap() = r;
}

/// Shows the whole screen again when the game ends, however it ends.
pub struct ViewGuard;
impl Drop for ViewGuard {
    fn drop(&mut self) {
        set_view(None);
        crate::ollama::set_game_heat(0);
    }
}

/// An embedded page: rectangle, id and name.
pub struct Frame {
    pub rect: Rect,
    pub label: String,
}

/// The game among the pages embedded in `page`.
pub fn game_frame(page: Rect, frames: &[Frame]) -> Option<Rect> {
    let area = |r: Rect| (r[2] - r[0]).max(0) as i64 * (r[3] - r[1]).max(0) as i64;
    frames
        .iter()
        .filter(|f| {
            let l = f.label.to_lowercase();
            !["ads", "advert", "إعلان", "safeframe", "consent", "captcha"].iter().any(|w| l.contains(w))
        })
        .map(|f| {
            let r = f.rect;
            [r[0].max(page[0]), r[1].max(page[1]), r[2].min(page[2]), r[3].min(page[3])]
        })
        .filter(|r| r[2] - r[0] >= 400 && r[3] - r[1] >= 280)
        // A frame as large as the page is the page itself
        .filter(|r| area(*r) * 100 < area(page) * 97)
        .max_by_key(|r| area(*r))
}

/// Whether `frame` is the game seen at `seen`, with a part of it outside a page it would fit in.
pub fn is_cut(frame: Rect, seen: Rect, page: Rect) -> bool {
    let shown = [frame[0].max(page[0]), frame[1].max(page[1]), frame[2].min(page[2]), frame[3].min(page[3])];
    shown == seen && frame[3] - frame[1] <= page[3] - page[1] && (frame[3] - frame[1]) - (seen[3] - seen[1]) > 20
}

/// A position in the picture of the game, moved to the whole active monitor (both 0..1000).
pub fn to_screen(act: &Action) -> Action {
    match view() {
        Some(v) => moved_in(act, v, crate::screen::active_monitor_rect()),
        None => act.clone(),
    }
}

#[cfg(test)]
fn moved(act: &Action, v: Rect, (sw, sh): (i32, i32)) -> Action {
    moved_in(act, v, [0, 0, sw, sh])
}

fn moved_in(act: &Action, v: Rect, mon: Rect) -> Action {
    let one = |p: i32, from: i32, to: i32, m0: i32, m1: i32| {
        // Stay a little inside, the edge already belongs to the page
        let px = from as f64 + (to - from) as f64 * p.clamp(4, 996) as f64 / 1000.0;
        ((px - m0 as f64) * 1000.0 / (m1 - m0).max(1) as f64).round() as i32
    };
    let x = |p: &i32| one(*p, v[0], v[2], mon[0], mon[2]);
    let y = |p: &i32| one(*p, v[1], v[3], mon[1], mon[3]);
    match act {
        Action::Click { x: a, y: b } => Action::Click { x: x(a), y: y(b) },
        Action::DoubleClick { x: a, y: b } => Action::DoubleClick { x: x(a), y: y(b) },
        Action::RightClick { x: a, y: b } => Action::RightClick { x: x(a), y: y(b) },
        Action::Move { x: a, y: b } => Action::Move { x: x(a), y: y(b) },
        Action::Drag { x1, y1, x2, y2 } => Action::Drag { x1: x(x1), y1: y(y1), x2: x(x2), y2: y(y2) },
        Action::DragPath { points } => Action::DragPath { points: points.iter().map(|p| [x(&p[0]), y(&p[1])]).collect() },
        Action::Scroll { delta, x: a, y: b } => {
            Action::Scroll { delta: *delta, x: Some(x(&a.unwrap_or(500))), y: Some(y(&b.unwrap_or(500))) }
        }
        _ => act.clone(),
    }
}

/// The part of a game's page that tells which keys or clicks play it.
pub fn how_to_play(text: &str) -> Option<String> {
    const WORDS: &[&str] = &[
        "arrow", "wasd", "press", "hold", "release", "space", "click", "tap", "drag", "jump", "steer", "mouse", "controls", "left", "right",
        "السهم", "الأسهم", "أسهم", "اضغط", "بالضغط", "انقر", "النقر", "حرر", "أفلت", "المسافة", "اسحب", "القفز", "الماوس", "الفأرة", "التحكم",
        "مفتاح", "يمين", "يسار",
    ];
    const SIZE: usize = 420;
    let t: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let lower: String = t.iter().collect::<String>().to_lowercase();
    // Lowercasing may change the length of rare letters; positions are only comparable without that
    let low: Vec<char> = lower.chars().collect();
    let low = if low.len() == t.len() { low } else { t.clone() };
    let mut hits: Vec<(usize, usize)> = Vec::new();
    for (k, w) in WORDS.iter().enumerate() {
        let w: Vec<char> = w.chars().collect();
        hits.extend(low.windows(w.len()).enumerate().filter(|(_, x)| *x == w.as_slice()).map(|(i, _)| (i, k)));
    }
    hits.sort();
    // The densest passage, counting each word once
    let score = |from: usize| {
        let mut seen: Vec<usize> = hits.iter().filter(|h| h.0 >= from && h.0 < from + SIZE).map(|h| h.1).collect();
        seen.sort();
        seen.dedup();
        seen.len()
    };
    let (best, start) = hits.iter().map(|h| (score(h.0), h.0)).max_by_key(|(s, at)| (*s, std::cmp::Reverse(*at)))?;
    if best < 3 {
        return None;
    }
    // Begin with the sentence the first word stands in
    let back = start.saturating_sub(90);
    let from = (back..start).rev().find(|i| matches!(t[*i], '.' | '!' | '?' | '؟')).map_or(if back == 0 { 0 } else { start - 20 }, |i| i + 1);
    let to = (from + SIZE).min(t.len());
    Some(t[from..to].iter().collect::<String>().trim().to_string())
}

/// "Drive Mad - Play Online | Poki - Google Chrome" -> "Drive Mad"
pub fn name_of(title: &str) -> String {
    let clean: String = title.chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}')).collect();
    clean.split([' ', '\u{a0}']).collect::<Vec<_>>().join(" ").split(" - ").next().unwrap_or("").split(" | ").next().unwrap_or("").trim().to_string()
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Game {
    /// What its page says about the controls.
    #[serde(default)]
    pub how: String,
    #[serde(default)]
    pub plays: u32,
    /// Mouse travel of a half turn in a 3D game, 0 while unknown.
    #[serde(default)]
    pub half_turn: u32,
    /// For every key: how often it was used and how often the picture changed.
    #[serde(default)]
    pub keys: BTreeMap<String, (u32, u32)>,
}

impl Game {
    pub fn record(&mut self, acts: &[Action], moved: bool) {
        // With several moves at once nobody knows which one did it
        let [act] = acts else { return };
        let k = match act {
            Action::KeyPress { key } | Action::KeyHold { key, .. } => key.trim().to_lowercase(),
            Action::Click { .. } => "click".to_string(),
            Action::Drag { .. } => "drag".to_string(),
            _ => return,
        };
        let e = self.keys.entry(k).or_default();
        e.0 += 1;
        e.1 += moved as u32;
    }

    /// What the model is told before every move.
    pub fn hint(&self) -> String {
        let mut out = String::new();
        if !self.how.is_empty() {
            out.push_str(&format!("HOW THIS GAME IS PLAYED (from its page, computer controls count): {}\n", self.how));
        }
        let list = |f: &dyn Fn(&(u32, u32)) -> bool| {
            self.keys.iter().filter(|(_, v)| f(v)).map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ")
        };
        let good = list(&|v| v.1 >= 3 && v.1 * 2 >= v.0);
        let dead = list(&|v| v.0 >= 4 && v.1 == 0);
        if !good.is_empty() {
            out.push_str(&format!("Learned by playing: these work: {good}.\n"));
        }
        if !dead.is_empty() {
            out.push_str(&format!("Learned by playing: these do nothing: {dead}.\n"));
        }
        out
    }
}

const FILE: &str = "games.json";

pub fn load(name: &str) -> Game {
    all().remove(name).unwrap_or_default()
}

fn all() -> BTreeMap<String, Game> {
    std::fs::read_to_string(PathBuf::from(FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save(name: &str, game: &Game) {
    if name.is_empty() {
        return;
    }
    let mut games = all();
    games.insert(name.to_string(), game.clone());
    if let Ok(t) = serde_json::to_string_pretty(&games) {
        let _ = std::fs::write(FILE, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(x: i32, y: i32, w: i32, h: i32, label: &str) -> Frame {
        Frame { rect: [x, y, x + w, y + h], label: label.into() }
    }

    #[test]
    fn the_game_is_found_between_adverts() {
        // Measured on poki.com
        let page = [0, 87, 2560, 1392];
        let frames = [
            f(0, 87, 2560, 1305, "RootWebArea Tic Tac Toe Ultimate"),
            f(922, 103, 1031, 580, "game-element Game"),
            f(895, 765, 729, 90, "google_ads_iframe إعلان"),
            f(300, 700, 1200, 600, "google_ads_iframe big"),
            f(-14105, -14235, 15729, 15000, "RootWebArea"),
        ];
        assert_eq!(game_frame(page, &frames[..4]), Some([922, 103, 1953, 683]));
        assert_eq!(game_frame(page, &frames[..1]), None);
        // Level Devil after the page moved up under it
        let page = [0, 100, 2000, 1300];
        assert!(is_cut([400, -40, 1431, 540], [400, 100, 1431, 540], page));
        assert!(!is_cut([400, 100, 1431, 680], [400, 100, 1431, 680], page));
        assert!(!is_cut([400, -40, 1431, 1500], [400, 100, 1431, 1300], page));
    }

    #[test]
    fn positions_move_from_the_game_to_the_screen() {
        let v = [922, 103, 1953, 683];
        let c = moved(&Action::Click { x: 500, y: 500 }, v, (2560, 1440));
        assert!(matches!(c, Action::Click { x: 562, y: 273 }), "{c:?}");
        assert!(matches!(moved(&Action::KeyPress { key: "up".into() }, v, (2560, 1440)), Action::KeyPress { .. }));
        // Same game window shifted onto a left-side negative-X monitor [-1920, 0, 0, 1080]
        let m2 = [-1920, 0, 0, 1080];
        let v2 = [-1420, 270, -500, 810];
        let c2 = moved_in(&Action::Click { x: 500, y: 500 }, v2, m2);
        assert!(matches!(c2, Action::Click { x: 500, y: 500 }), "{c2:?}");
    }

    #[test]
    fn controls_are_read_from_the_page() {
        let filler = "لعبة ممتعة صوت لها ملايين اللاعبين حول العالم. ".repeat(20);
        let t = format!("{filler}الكمبيوتر: السهم الأيمن / الأيسر: التحرك يميناً / يساراً السهم لأعلى: القفز المسافة: تفعيل اللوح. {filler}");
        let how = how_to_play(&t).unwrap();
        assert!(how.contains("السهم لأعلى: القفز") && how.chars().count() <= 420, "{how}");
        assert!(how_to_play("Drive the car with the arrow keys. Press space to jump, hold right to go.").unwrap().starts_with("Drive"));
        assert_eq!(how_to_play(&filler), None);
        assert_eq!(how_to_play(""), None);
    }

    #[test]
    fn games_are_remembered_by_name() {
        assert_eq!(name_of("\u{202b}Tic Tac Toe Ultimate - العب مجانًا! | Poki (بوكي) - Google Chrome\u{202c}"), "Tic Tac Toe Ultimate");
        let mut g = Game::default();
        for _ in 0..4 {
            g.record(&[Action::KeyPress { key: "Space".into() }], false);
            g.record(&[Action::KeyHold { key: "right".into(), ms: 300 }], true);
        }
        let h = g.hint();
        assert!(h.contains("work: right.") && h.contains("nothing: space."), "{h}");
    }
}
