//! Playing in a first-person 3D world. Small models cannot steer there, but they do find things in
//! a picture: the model only says where the target is, and the steering is worked out here.

use crate::input::{angle, place, Action, REACH};
use crate::intent::{parse_combo, words};
use crate::learn::core_words;

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    /// What to look for, in words the model knows.
    pub target: String,
    /// Mouse button and keys at the target; an empty button only walks there.
    pub mouse: String,
    pub keys: Vec<String>,
    pub ms: u64,
    /// Go on with the next one until stopped.
    pub many: bool,
    /// The target disappears when it is done (a broken tree, not an opened door).
    pub vanishes: bool,
}

const BREAK: &[&str] = &[
    "break", "cut", "chop", "mine", "dig", "destroy", "hit", "kill", "attack", "harvest", "collect", "gather", "اكسر", "كسر", "تكسر",
    "يكسر", "اقطع", "قطع", "احفر", "حفر", "اضرب", "اقتل", "هاجم", "اجمع", "دمر",
];
const PAGE: &[&str] = &[
    "search", "tab", "tabs", "page", "link", "scroll", "website", "site", "video", "browser", "chrome", "youtube", "google", "file", "folder",
    "back", "ابحث", "البحث", "بحث", "تبويب", "التبويب", "صفحه", "الصفحه", "رابط", "الرابط", "موقع", "الموقع", "فيديو", "الفيديو",
    "المتصفح", "كروم", "يوتيوب", "اليوتيوب", "قوقل", "ملف", "الملف", "مجلد", "المجلد",
];
const USE: &[&str] = &["use", "open", "talk", "افتح", "استخدم", "كلم"];
const GO: &[&str] = &["go", "walk", "run", "move", "approach", "follow", "روح", "امش", "امشي", "اركض", "قرب", "الحق", "اتبع"];
const SKIP: &[&str] = &[
    "the", "a", "an", "to", "and", "play", "game", "please", "in", "some", "any", "all", "keep", "breaking", "for", "me", "with", "at",
    "towards", "it", "then", "minecraft", "العب", "اللعبه", "لعبه", "ماينكرافت", "في", "الي", "علي", "لي", "كل", "عند", "من", "طيب", "هذي",
    "هذا", "جنب", "قدامك", "nearest", "closest", "اقرب", "same", "time", "stuck", "jump",
];
/// Small models know these far better in English.
const NAMES: &[(&str, &str)] = &[
    ("tree", "tree"),
    ("شجر", "tree"),
    ("خشب", "tree"),
    ("wood", "tree"),
    ("log", "tree"),
    ("حجر", "stone block"),
    ("تراب", "dirt block"),
    ("بقر", "cow"),
    ("خروف", "sheep"),
    ("خرفان", "sheep"),
    ("خنزير", "pig"),
    ("دجاج", "chicken"),
    ("زومبي", "zombie"),
    ("وحش", "monster"),
    ("وحوش", "monster"),
    ("حديد", "iron ore"),
    ("فحم", "coal ore"),
    ("باب", "door"),
    ("صندوق", "chest"),
    ("بيت", "house"),
    ("قري", "village"),
    ("ماء", "water"),
    ("مويه", "water"),
];

/// "Break the trees" → what to find and what to do there. A lesson decides the buttons, also for
/// things nobody built in. `None`: not a single thing to find, the model plays freely.
pub fn parse_job(goal: &str, lesson: Option<&str>) -> Option<Job> {
    let all: Vec<String> = words(goal).into_iter().map(|w| w.norm).collect();
    let taught = lesson.and_then(parse_combo);
    // Pages such as YouTube hide the pointer too: words of a page are no things in a world
    if taught.is_none() && all.iter().any(|w| PAGE.contains(&w.as_str())) {
        return None;
    }
    let find = |lists: &[&[&str]]| {
        all.iter().position(|w| {
            let w = w.strip_prefix('و').filter(|r| r.chars().count() > 3).unwrap_or(w);
            lists.iter().any(|l| l.contains(&w))
        })
    };
    // "Go and break the tree" is about breaking
    let kind = find(&[BREAK, USE]).or_else(|| find(&[GO]));
    let at = match kind {
        Some(i) => i,
        // "Milk the cow", taught before: the first word is what to do
        None if taught.is_some() && all.len() > 1 => 0,
        None => return None,
    };
    let verb = all[at].strip_prefix('و').filter(|r| r.chars().count() > 3).unwrap_or(&all[at]);
    let mut noun: Vec<&str> = Vec::new();
    for w in &all[at + 1..] {
        let number = w.chars().next().is_some_and(|c| c.is_numeric());
        if number || matches!(w.as_str(), "until" | "for" | "لمده" | "لين" | "ثم" | "then" | "second" | "seconds" | "minutes") {
            break;
        }
        if !SKIP.contains(&w.as_str()) && ![BREAK, USE, GO].iter().any(|l| l.contains(&w.as_str())) {
            noun.push(w);
        }
    }
    if noun.is_empty() || noun.len() > 4 {
        return None;
    }
    let said = noun.join(" ");
    let core = core_words(&said);
    let known = NAMES.iter().find(|(n, _)| core.iter().any(|c| c == n || (!n.is_ascii() && c.starts_with(n))));
    let target = known.map(|(_, en)| en.to_string()).unwrap_or(said);
    let plural = noun.iter().any(|w| (w.is_ascii() && w.ends_with('s') && !w.ends_with("ss")) || matches!(*w, "اشجار" | "الاشجار" | "شجر"));
    let many = plural || all.iter().any(|w| matches!(w.as_str(), "keep" | "all" | "كل" | "استمر" | "اجمع" | "collect" | "gather"));
    let breaks = BREAK.contains(&verb);
    let (mouse, keys, ms) = match taught {
        Some(Action::Combo { mouse, keys, ms, .. }) => (mouse, keys, ms.max(300)),
        _ if breaks => ("left".into(), Vec::new(), 3500),
        _ if USE.contains(&verb) => ("right".into(), Vec::new(), 250),
        _ => (String::new(), Vec::new(), 0),
    };
    Some(Job { target, vanishes: breaks && mouse == "left", mouse, keys, ms, many })
}

/// A tree is reached at its trunk; the leaves above it are far wider.
/// Worded as a click: on 12 full-screen test pictures LFM3 and both Qwen3-VL sizes then chose the
/// nearest tree every time (9, 8 and 12 before). Asked for "the one in the middle", LFM3 chose far
/// trees while standing at one.
pub fn question(target: &str) -> String {
    let what = if target == "tree" { "brown tree trunk" } else { target };
    format!(
        "Goal: click the largest {what}. bbox_2d is its box [x1,y1,x2,y2] {GRID}. \
         Answer in JSON: {{\"visible\":true,\"bbox_2d\":[X1,Y1,X2,Y2]}}"
    )
}

/// How positions are described; models that answer in pixels get another text here.
pub const GRID: &str = "on a 0..1000 grid (0,0 = top-left, 1000,1000 = bottom-right)";

pub fn answer_schema() -> serde_json::Value {
    let n = serde_json::json!({ "type": "integer", "minimum": 0, "maximum": 1000 });
    serde_json::json!({
        "type": "object",
        "properties": {
            "visible": { "type": "boolean" },
            "bbox_2d": { "type": "array", "items": n, "minItems": 4, "maxItems": 4 }
        },
        "required": ["visible", "bbox_2d"]
    })
}

/// `box_only`: LFM3 sometimes says "not visible" beside the right box, and gives the whole picture as
/// the box when there really is nothing.
pub fn read_answer(v: &serde_json::Value, box_only: bool) -> Option<[i32; 4]> {
    if !box_only && v["visible"] == serde_json::json!(false) {
        return None;
    }
    let b: Vec<i32> = v["bbox_2d"].as_array()?.iter().filter_map(|n| n.as_i64().map(|n| n as i32)).collect();
    let [x1, y1, x2, y2] = b[..] else { return None };
    let b = [x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)];
    // The whole picture is no answer
    ((b[2] - b[0]) > 3 && (b[3] - b[1]) > 3 && !((b[2] - b[0]) > 900 && (b[3] - b[1]) > 900)).then_some(b)
}

/// Where the camera may look, as a height in the picture. `pitch`: degrees below the horizon now.
/// Trees stand upright: looking down for one ended in a hole full of brown dirt.
pub fn keep_level(job: &Job, y: i32, pitch: f32, walking: bool) -> i32 {
    if job.target != "tree" {
        return y;
    }
    let wanted = if walking { 0.0 } else { pitch + angle(y, REACH.1) };
    place(wanted.clamp(-55.0, 28.0) - pitch, REACH.1)
}

/// Under water everything is dark blue. Measured in Minecraft: 54 to 67 % of the picture there,
/// 4 % at most on land beside the sea.
pub fn under_water(img: &image::RgbImage) -> bool {
    let (w, h) = img.dimensions();
    let (mut blue, mut all) = (0, 0);
    // Without the hand and the bars at the bottom
    for y in (h / 10..h * 7 / 10).step_by(12) {
        for x in (0..w).step_by(16) {
            let [r, g, b] = img.get_pixel(x, y).0.map(|c| c as u32);
            all += 1;
            blue += u32::from(b * 4 > r * 5 + 24 && b * 4 > g * 5 + 24 && b < 130);
        }
    }
    all > 0 && blue * 100 > all * 40
}

/// The very middle of the picture, coarsely: what the cross-hair points at.
fn middle(img: &image::RgbImage) -> Vec<[u32; 3]> {
    let (w, h) = img.dimensions();
    let (x0, y0, cw, ch) = (w * 47 / 100, h * 45 / 100, (w * 6 / 100).max(6) / 6, (h * 10 / 100).max(6) / 6);
    let mut out = Vec::new();
    for j in 0..6 {
        for i in 0..6 {
            let mut sum = [0u32; 3];
            for y in 0..ch {
                for x in 0..cw {
                    let p = img.get_pixel((x0 + i * cw + x).min(w - 1), (y0 + j * ch + y).min(h - 1)).0;
                    for c in 0..3 {
                        sum[c] += p[c] as u32;
                    }
                }
            }
            out.push(sum.map(|s| s / (cw * ch).max(1)));
        }
    }
    out
}

/// How much what is hit looks different after the work, in percent. The camera must not have turned in between.
pub fn hit_change(before: &image::RgbImage, after: &image::RgbImage) -> u32 {
    let (a, b) = (middle(before), middle(after));
    let sum: u32 = a.iter().zip(&b).map(|(x, y)| (0..3).map(|c| x[c].abs_diff(y[c])).sum::<u32>()).sum();
    sum * 100 / (a.len() as u32 * 3 * 255)
}

/// A broken block shows what was behind it; cracks and flying bits change far less.
pub const BROKE: u32 = 9;

/// Whether the box can be the thing: a trunk is never wider than half the picture.
pub fn plausible(job: &Job, b: [i32; 4]) -> bool {
    job.target != "tree" || b[2] - b[0] <= 520
}

#[derive(Debug, Clone, PartialEq)]
pub enum Move {
    /// Turn only: the target is far to the side.
    Turn { x: i32, y: i32 },
    Walk { x: i32, y: i32, ms: u64, jump: bool },
    /// Close enough: aim at it and do the job.
    Act { x: i32, y: i32 },
}

/// The next move towards a target at `b`. `blocked`: the last walk went nowhere.
pub fn next_move(job: &Job, b: [i32; 4], blocked: u32) -> Move {
    let (w, h) = (b[2] - b[0], b[3] - b[1]);
    let (x, y) = ((b[0] + b[2]) / 2, (b[1] + b[3]) / 2);
    let slim = job.target == "tree" || job.target == "door";
    // A block one metre wide covers about 400/distance of the picture; arms reach some 4 metres
    let reach = if job.mouse.is_empty() { 220 } else { 110 };
    let close = if slim { w >= reach } else { w >= reach + 30 || h >= 380 };
    let off = (x - 500).abs();
    if close || (blocked > 0 && off < 90 && w >= 60) {
        return Move::Act { x, y };
    }
    if off > 260 {
        return Move::Turn { x, y: 500 };
    }
    let metres = 400.0 / w.max(8) as f32;
    let ms = ((metres - 2.6) / 4.3 * 1000.0).clamp(250.0, 2200.0) as u64;
    Move::Walk { x, y: 500, ms, jump: blocked > 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_block_is_seen() {
        let bark = image::RgbImage::from_pixel(1280, 720, image::Rgb([100, 80, 50]));
        let mut cracks = bark.clone();
        for (x, _, p) in cracks.enumerate_pixels_mut() {
            if x % 9 == 0 {
                *p = image::Rgb([20, 20, 20]);
            }
        }
        let grass = image::RgbImage::from_pixel(1280, 720, image::Rgb([95, 150, 60]));
        let sky = image::RgbImage::from_pixel(1280, 720, image::Rgb([130, 170, 255]));
        assert!(hit_change(&bark, &bark) == 0 && hit_change(&bark, &cracks) < BROKE);
        assert!(hit_change(&bark, &grass) >= BROKE && hit_change(&bark, &sky) >= BROKE);
        assert_eq!(parse_job("when you are stuck try to jump and move at the same time", None), None);
    }

    #[test]
    fn water_is_told_from_sky_and_night() {
        let all = |c: [u8; 3]| under_water(&image::RgbImage::from_pixel(320, 180, image::Rgb(c)));
        assert!(all([14, 16, 40]) && all([12, 14, 36]));
        assert!(!all([130, 170, 255]) && !all([3, 3, 8]) && !all([45, 52, 55]));
    }

    #[test]
    fn the_camera_stays_off_the_ground_for_trees() {
        let tree = parse_job("break the tree", None).unwrap();
        // Level again for walking, whatever the last hit needed
        assert!(keep_level(&tree, 700, 20.0, true) < 260);
        assert_eq!(keep_level(&tree, 500, 0.0, false), 500);
        assert_eq!(keep_level(&tree, 1000, 28.0, false), 500);
        assert!(keep_level(&tree, 200, 0.0, false) <= 201);
        let stone = parse_job("dig the stone", None).unwrap();
        assert_eq!(keep_level(&stone, 1000, 60.0, false), 1000);
        assert!(!plausible(&tree, [420, 0, 1000, 999]) && plausible(&tree, [440, 0, 760, 999]) && plausible(&stone, [420, 0, 1000, 999]));
    }

    #[test]
    fn jobs_in_a_3d_world() {
        let j = |g: &str| parse_job(g, None).map(|j| (j.target, j.mouse, j.many));
        let is = |t: &str, m: &str, many: bool| Some((t.to_string(), m.to_string(), many));
        assert_eq!(j("play the game and break the trees for 45 seconds"), is("tree", "left", true));
        assert_eq!(j("اكسر شجرة"), is("tree", "left", false));
        assert_eq!(j("روح واكسر الشجرة"), is("tree", "left", false));
        assert_eq!(j("اقتل الزومبي"), is("zombie", "left", false));
        assert_eq!(j("go to the red house"), is("red house", "", false));
        for g in ["go to the search bar and search for cats", "go back", "روح للصفحة الثانية وافتح الرابط", "open the second video", "play the game"] {
            assert_eq!(j(g), None, "{g}");
        }
        assert_eq!(j("milk the cow"), None);
        let milk = parse_job("milk the cow", Some("hold right click for 1 second")).unwrap();
        assert_eq!((milk.target.as_str(), milk.mouse.as_str(), milk.ms), ("cow", "right", 1000));
    }

    #[test]
    fn steers_towards_the_target() {
        let job = parse_job("break a tree", None).unwrap();
        assert!(matches!(next_move(&job, [900, 400, 930, 600], 0), Move::Turn { x: 915, .. }));
        assert!(matches!(next_move(&job, [560, 400, 600, 600], 0), Move::Walk { x: 580, jump: false, .. }));
        assert!(matches!(next_move(&job, [440, 200, 560, 900], 0), Move::Act { .. }));
        assert!(matches!(next_move(&job, [470, 200, 540, 900], 1), Move::Act { .. }));
    }

    #[test]
    fn a_wrong_not_visible_does_not_hide_a_clear_box() {
        let v = |vis: bool, b: [i32; 4]| serde_json::json!({ "visible": vis, "bbox_2d": b });
        let clear = [775, 368, 826, 662];
        assert_eq!(read_answer(&v(false, clear), true), Some(clear));
        assert_eq!(read_answer(&v(false, clear), false), None);
        assert_eq!(read_answer(&v(true, clear), false), Some(clear));
        assert_eq!(read_answer(&v(false, [0, 0, 1000, 1000]), true), None);
        assert_eq!(read_answer(&v(false, [0, 0, 0, 0]), true), None);
        assert!(question("tree").contains(GRID));
    }
}
