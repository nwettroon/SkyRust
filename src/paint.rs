//! Drawing in Paint. The models only clicked on tools and typed "circle": here the colour is chosen by
//! its name, and the shape is drawn by dragging.

use crate::intent::words;

/// English and Arabic words for a colour, and what Paint calls it.
const COLORS: &[(&[&str], &[&str])] = &[
    (&["red", "احمر", "الاحمر", "حمرا", "حمراء"], &["red", "احمر"]),
    (&["blue", "ازرق", "الازرق", "زرقا", "زرقاء"], &["indigo", "blue", "نيلي", "ازرق"]),
    (&["green", "اخضر", "الاخضر", "خضرا", "خضراء"], &["green", "اخضر"]),
    (&["yellow", "اصفر", "الاصفر", "صفرا", "صفراء"], &["yellow", "اصفر"]),
    (&["orange", "برتقالي", "البرتقالي"], &["orange", "برتقالي"]),
    (&["purple", "violet", "بنفسجي", "البنفسجي", "ارجواني"], &["purple", "ارجواني"]),
    (&["pink", "وردي", "الوردي", "زهري"], &["rose", "pink", "وردي"]),
    (&["brown", "بني", "البني"], &["brown", "بني"]),
    (&["gray", "grey", "رمادي", "الرمادي"], &["gray 50%", "gray-50%", "gray", "رمادي"]),
    (&["black", "اسود", "الاسود", "سودا", "سوداء"], &["black", "اسود"]),
    (&["white", "ابيض", "الابيض"], &["white", "ابيض"]),
];

const SHAPES: &[(&str, &[&str])] = &[
    ("circle", &["circle", "دائره", "الدائره", "دايره", "الدايره", "ball"]),
    ("square", &["square", "box", "مربع", "المربع"]),
    ("rectangle", &["rectangle", "مستطيل", "المستطيل"]),
    ("triangle", &["triangle", "مثلث", "المثلث"]),
    ("line", &["line", "خط", "الخط"]),
    ("star", &["star", "نجمه", "النجمه"]),
    ("heart", &["heart", "قلب", "القلب"]),
];

pub type Strokes = Vec<Vec<[f32; 2]>>;

#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    Color(usize),
    Draw { what: String, color: Option<usize> },
    /// Something drawn before, in another colour. `None`: the last one.
    Recolor { what: Option<String>, color: usize },
    Remove(String),
    Undo,
    Clear,
}

fn color_of(w: &str) -> Option<usize> {
    COLORS.iter().position(|c| c.0.contains(&w))
}

fn shape_of(w: &str) -> Option<&'static str> {
    SHAPES.iter().find(|s| s.1.contains(&w)).map(|s| s.0)
}

/// Is this button of Paint the one for that colour?
pub fn is_color(name: &str, color: usize) -> bool {
    let name: Vec<String> = words(name).into_iter().map(|w| w.norm.trim_matches(|c: char| !c.is_alphanumeric()).to_string()).collect();
    COLORS[color].1.contains(&name.join(" ").as_str())
}

/// What a request said in front of Paint asks for. `None`: nothing about drawing.
pub fn parse(goal: &str) -> Option<Vec<Job>> {
    let mut jobs = Vec::new();
    for step in crate::plan::plan(goal) {
        if step.repeats() || step.wait.is_some() {
            return None;
        }
        let w: Vec<String> = words(&step.text).into_iter().map(|w| w.norm).collect();
        let has = |l: &[&str]| w.iter().any(|x| l.contains(&x.as_str()));
        let color = w.iter().find_map(|x| color_of(x));
        let shape = w.iter().find_map(|x| shape_of(x));
        if has(&["undo", "تراجع"]) || has(&["last", "اخر"]) && has(&["delete", "remove", "erase", "احذف", "امسح"]) {
            jobs.push(Job::Undo);
        } else if has(&["erase", "delete", "clear", "remove", "clean", "امسح", "احذف", "نظف", "امسحها", "امسحه", "احذفها", "احذفه", "شيل", "شيلها"]) {
            let all = [
                "erase", "delete", "clear", "remove", "clean", "wipe", "it", "all", "everything", "the", "page", "drawing", "drawings", "picture", "canvas",
                "board", "screen", "this", "that", "please", "whole", "now", "off", "from", "of", "in", "a", "امسح", "احذف", "نظف", "امسحها", "امسحه", "احذفها",
                "احذفه", "شيل", "شيلها", "كل", "كله", "كلها", "شي", "شيء", "الكل", "الصفحه", "الرسمه", "الرسم", "اللي", "رسمته", "رسمتها", "الحين",
            ];
            let left: Vec<&str> = w.iter().map(String::as_str).filter(|x| !all.contains(x) && color_of(x).is_none()).collect();
            let thing = shape.map(str::to_string).unwrap_or_else(|| left.join(" "));
            jobs.push(if thing.is_empty() { Job::Clear } else { Job::Remove(thing) });
        } else if let Some(at) = w.iter().position(|x| matches!(x.as_str(), "draw" | "sketch" | "paint" | "ارسم" | "ترسم" | "ارسملي")) {
            for part in w[at + 1..].split(|x| x == "and" || x == "و") {
                let color = part.iter().find_map(|x| color_of(x));
                let skip = ["a", "an", "the", "me", "in", "color", "colour", "please", "one", "now", "لي", "بلون", "باللون", "لون", "لونه", "لونها", "بال"];
                let what: Vec<&str> = part.iter().map(String::as_str).filter(|x| !skip.contains(x) && color_of(x).is_none()).collect();
                let named = part.iter().find_map(|x| shape_of(x)).map(str::to_string);
                let what = named.filter(|_| what.len() < 2).unwrap_or_else(|| what.join(" "));
                match (what.is_empty(), color) {
                    (false, _) => jobs.push(Job::Draw { what, color }),
                    (true, Some(c)) => jobs.push(Job::Color(c)),
                    _ => return None,
                }
            }
        } else if let Some(color) = color {
            let old = has(&["it", "its", "that", "لونها", "لونه", "خليها", "خله", "خلها"]) || shape.is_some();
            jobs.push(if old { Job::Recolor { what: shape.map(str::to_string), color } } else { Job::Color(color) });
        } else {
            return None;
        }
    }
    (!jobs.is_empty()).then_some(jobs)
}

/// The way the mouse goes with one tool, 0 to 1 in both directions of the box it is dragged over.
pub fn strokes(what: &str) -> Option<Strokes> {
    let turn = |n: usize, r: &dyn Fn(usize) -> f32| -> Vec<[f32; 2]> {
        (0..=n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                [0.5 + r(i) * a.cos(), 0.5 + r(i) * a.sin()]
            })
            .collect()
    };
    Some(match what {
        "oval" | "circle" => vec![turn(48, &|_| 0.5)],
        "square" => vec![vec![[0.05, 0.05], [0.95, 0.05], [0.95, 0.95], [0.05, 0.95], [0.05, 0.05]]],
        "rectangle" => vec![vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]]],
        "triangle" => vec![vec![[0.5, 0.0], [1.0, 1.0], [0.0, 1.0], [0.5, 0.0]]],
        "line" => vec![vec![[0.0, 0.0], [1.0, 1.0]]],
        "star" => vec![turn(10, &|i| if i % 2 == 0 { 0.5 } else { 0.2 })],
        "heart" => vec![(0..=48)
            .map(|i| {
                let t = i as f32 / 48.0 * std::f32::consts::TAU;
                let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
                [0.5 + t.sin().powi(3) * 0.48, 0.45 - y / 34.0]
            })
            .collect()],
        _ => return None,
    })
}

/// How many points differ clearly between two pictures inside a part of them (thousandths): was anything drawn?
pub fn changed(a: &[u8], b: &[u8], part: [f32; 4]) -> usize {
    let (Ok(a), Ok(b)) = (image::load_from_memory(a), image::load_from_memory(b)) else { return 0 };
    let (a, b) = (a.to_rgb8(), b.to_rgb8());
    let (w, h) = (a.width().min(b.width()) as f32 / 1000.0, a.height().min(b.height()) as f32 / 1000.0);
    let (x0, x1) = ((part[0] * w) as u32, ((part[0] + part[2]) * w) as u32);
    let (y0, y1) = ((part[1] * h) as u32, ((part[1] + part[3]) * h) as u32);
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|(x, y)| a.get_pixel(*x, *y).0.iter().zip(b.get_pixel(*x, *y).0).any(|(p, q)| p.abs_diff(q) > 60))
        .count()
}

/// The page the model plans on: 160 wide, 90 high.
pub const PAGE: [f32; 2] = [160.0, 90.0];

/// What the model is asked before something is drawn. It decides the parts, their tools, places and sizes.
pub fn question(what: &str, there: &str) -> String {
    let there = if there.is_empty() { String::new() } else { format!("Already on the page, keep clear of it: {there}\n") };
    format!(
        "You draw with the mouse in a paint program. The page is 160 wide and 90 high: x goes right from 0 to 160, y goes DOWN from 0 (top) to 90 (bottom).\n\
         Draw: {what}\n{there}The picture shows the page as it is now; its edges are the edges of the picture and nothing can be drawn outside them. \
         Look at it, then decide in \"whole\" how big the finished drawing will be and where it sits (x1,y1 top left, x2,y2 bottom right, inside the page with a small margin). \
         Then give its parts, all inside \"whole\". For each part choose a tool and drag it from corner x1,y1 (top left) to corner x2,y2 (bottom right); \
         a line runs from x1,y1 to x2,y2. A single shape (circle, square, line, star...) is only ONE part. Circles and squares are as wide as they are high. \
         Parts that belong together must touch: work out the numbers of each part from the parts before it. Use most of the height of the page unless a size is asked for. \
         Round things (heads, wheels, eyes, balls) are ovals, walls and boxes are rectangles, roofs and pointed ears are triangles.\n\
         Example, a snowman: big ball oval 55,45,105,89 / middle ball oval 62,20,98,48 (its bottom touches the big ball) / head oval 69,2,91,22 / \
         left eye oval 74,8,77,11 / right eye oval 83,8,86,11 / left arm line 62,32,40,22 / right arm line 98,32,120,22. \
         Everything is centred on x 80, and small parts lie inside the big part they belong to."
    )
}

/// "Draw a line" is one line: without a limit it planned eleven.
pub fn form(what: &str) -> serde_json::Value {
    let single = what.split_whitespace().take(3).any(|w| shape_of(w).is_some());
    let n = serde_json::json!({ "type": "integer" });
    // The size comes first: planning part by part it ran out of the page
    serde_json::json!({
        "type": "object",
        "properties": { "whole": {
            "type": "object",
            "properties": { "x1": n, "y1": n, "x2": n, "y2": n },
            "required": ["x1", "y1", "x2", "y2"]
        }, "parts": { "type": "array", "minItems": 1, "maxItems": if single { 1 } else { 12 }, "items": {
            "type": "object",
            "properties": {
                "part": { "type": "string", "maxLength": 30 },
                "tool": { "type": "string", "enum": ["oval", "rectangle", "triangle", "line", "star", "heart"] },
                "x1": n, "y1": n, "x2": n, "y2": n
            },
            "required": ["part", "tool", "x1", "y1", "x2", "y2"]
        } } },
        "required": ["whole", "parts"]
    })
}

/// Which parts of a plan leave the page, in words for the model that made it. Empty: all fits.
pub fn outside(answer: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(answer).unwrap_or_default();
    let mut bad = Vec::new();
    for p in v["parts"].as_array().into_iter().flatten() {
        for (k, max) in [("x1", PAGE[0]), ("y1", PAGE[1]), ("x2", PAGE[0]), ("y2", PAGE[1])] {
            if let Some(n) = p[k].as_f64().filter(|n| *n < 0.0 || *n > max as f64) {
                bad.push(format!("{}: {k} is {n}, allowed is 0 to {max}", p["part"].as_str().unwrap_or("a part")));
            }
        }
    }
    bad.join("; ")
}

/// That part of a picture of the screen (thousandths), for the model to look at.
pub fn cut(picture: &[u8], part: [f32; 4]) -> Option<String> {
    let img = image::load_from_memory(picture).ok()?;
    let (w, h) = (img.width() as f32 / 1000.0, img.height() as f32 / 1000.0);
    let page = img.crop_imm((part[0] * w) as u32, (part[1] * h) as u32, (part[2] * w) as u32, (part[3] * h) as u32);
    let mut page = page.resize(640, 360, image::imageops::FilterType::Triangle).to_rgb8();
    let (w, h) = page.dimensions();
    // A white page on nothing has no edges to see
    for (x, y, p) in page.enumerate_pixels_mut() {
        if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
            *p = image::Rgb([0, 0, 0]);
        }
    }
    let mut out = std::io::Cursor::new(Vec::new());
    page.write_to(&mut out, image::ImageFormat::Jpeg).ok()?;
    use base64::Engine;
    Some(base64::engine::general_purpose::STANDARD.encode(out.into_inner()))
}

/// A circle that came out a little wider than high is made round.
pub fn even(what: &str, plan: &mut Strokes) {
    if plan.len() != 1 || !["circle", "square", "ball"].iter().any(|s| what.contains(s)) {
        return;
    }
    let [x, y, w, h] = bounds(&plan[0]);
    let side = (w * PAGE[0]).min(h * PAGE[1]);
    let (nw, nh) = (side / PAGE[0], side / PAGE[1]);
    if side <= 0.0 {
        return;
    }
    for p in &mut plan[0] {
        *p = [x + (w - nw) / 2.0 + (p[0] - x) / w * nw, y + (h - nh) / 2.0 + (p[1] - y) / h * nh];
    }
}

/// Left, top, width, height.
pub fn bounds(line: &[[f32; 2]]) -> [f32; 4] {
    let (mut a, mut b) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in line {
        for i in 0..2 {
            a[i] = a[i].min(p[i]);
            b[i] = b[i].max(p[i]);
        }
    }
    [a[0], a[1], b[0] - a[0], b[1] - a[1]]
}

/// The plan of the model as ways of the mouse, 0 to 1 over the page, and what its parts are called.
pub fn read(answer: &str) -> Option<(Strokes, Vec<String>)> {
    let v: serde_json::Value = serde_json::from_str(answer).ok()?;
    let parts = v["parts"].as_array()?;
    let mut all = Strokes::new();
    let mut names = Vec::new();
    for p in parts {
        let at = |k: &str, max: f32| p[k].as_f64().map(|n| n as f32 / max);
        let (x1, y1, x2, y2) = (at("x1", PAGE[0])?, at("y1", PAGE[1])?, at("x2", PAGE[0])?, at("y2", PAGE[1])?);
        if (x1 - x2).abs() < 0.004 && (y1 - y2).abs() < 0.004 {
            continue;
        }
        names.push(p["part"].as_str().unwrap_or_default().to_string());
        for l in strokes(p["tool"].as_str()?)? {
            all.push(l.iter().map(|q| [x1 + q[0] * (x2 - x1), y1 + q[1] * (y2 - y1)]).collect());
        }
    }
    if all.is_empty() {
        return None;
    }
    // Still too big for the page after it was told so: the whole drawing smaller, not its parts cut off
    let [x, y, w, h] = bounds(&all.concat());
    if x < 0.0 || y < 0.0 || x + w > 1.0 || y + h > 1.0 {
        let k = (1.0 / w.max(1.0)).min(1.0 / h.max(1.0));
        let (dx, dy) = (x.min(1.0 - w * k).max(0.0), y.min(1.0 - h * k).max(0.0));
        for p in all.iter_mut().flatten() {
            *p = [dx + (p[0] - x) * k, dy + (p[1] - y) * k];
        }
    }
    Some((all, names))
}

/// The white page in a picture of the screen (thousandths): rows and columns that are white for a good part.
pub fn page(picture: &[u8]) -> Option<[f32; 4]> {
    let img = image::load_from_memory(picture).ok()?.to_rgb8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let (mut rows, mut cols) = (vec![0usize; h], vec![0usize; w]);
    for (x, y, p) in img.enumerate_pixels() {
        // The tool bar on top has white in it too
        if y as usize > h / 7 && p.0.iter().all(|c| *c > 250) {
            rows[y as usize] += 1;
            cols[x as usize] += 1;
        }
    }
    let span = |v: &[usize], least: usize| Some((v.iter().position(|n| *n > least)?, v.iter().rposition(|n| *n > least)?));
    let ((x0, x1), (y0, y1)) = (span(&cols, h / 6)?, span(&rows, w / 6)?);
    let (kx, ky) = (1000.0 / w as f32, 1000.0 / h as f32);
    Some([x0 as f32 * kx, y0 as f32 * ky, (x1 - x0) as f32 * kx, (y1 - y0) as f32 * ky])
}

/// The largest part of the page with the shape the model planned for, so that circles stay round.
pub fn area(page: [f32; 4], screen: (i32, i32)) -> [f32; 4] {
    let (sw, sh) = (screen.0.max(1) as f32 / 1000.0, screen.1.max(1) as f32 / 1000.0);
    let (w, h) = (page[2] * 0.94, page[3] * 0.94);
    let k = (w * sw / PAGE[0]).min(h * sh / PAGE[1]);
    let (w, h) = (PAGE[0] * k / sw, PAGE[1] * k / sh);
    [page[0] + (page[2] - w) / 2.0, page[1] + (page[3] - h) / 2.0, w, h]
}
#[cfg(test)]
mod tests {
    use super::*;

    fn draw(what: &str, color: Option<&str>) -> Job {
        Job::Draw { what: what.into(), color: color.and_then(color_of) }
    }

    #[test]
    fn requests_in_front_of_paint() {
        assert_eq!(parse("draw a circle"), Some(vec![draw("circle", None)]));
        assert_eq!(parse("delete it and draw a blue triangle"), Some(vec![Job::Clear, draw("triangle", Some("blue"))]));
        assert_eq!(parse("change the color to green and draw a line"), Some(vec![Job::Color(color_of("green").unwrap()), draw("line", None)]));
        assert_eq!(parse("draw a red circle and a blue square"), Some(vec![draw("circle", Some("red")), draw("square", Some("blue"))]));
        assert_eq!(parse("make the circle green"), Some(vec![Job::Recolor { what: Some("circle".into()), color: color_of("green").unwrap() }]));
        assert_eq!(parse("delete the square"), Some(vec![Job::Remove("square".into())]));
        assert_eq!(parse("erase the cat"), Some(vec![Job::Remove("cat".into())]));
        assert_eq!(parse("erase everything"), Some(vec![Job::Clear]));
        assert_eq!(parse("draw a small square on the left"), Some(vec![draw("small square on left", None)]));
        assert_eq!(parse("ارسم دائرة حمراء"), Some(vec![draw("circle", Some("red"))]));
        assert_eq!(parse("امسح كل شي"), Some(vec![Job::Clear]));
        assert_eq!(parse("draw a cat"), Some(vec![draw("cat", None)]));
        assert_eq!(parse("draw a spaceship"), Some(vec![draw("spaceship", None)]));
        assert_eq!(parse("scroll down"), None);
    }

    #[test]
    fn colours_of_paint_and_lines() {
        assert!(is_color("\u{200f}\u{200f}أحمر", color_of("red").unwrap()));
        assert!(!is_color("\u{200f}أحمر داكن", color_of("red").unwrap()));
        for (s, _) in SHAPES {
            assert!(strokes(s).unwrap().iter().all(|l| l.len() > 1 && l.len() <= 64), "{s}");
        }
        assert_eq!(strokes("spaceship"), None);
        let (l, n) = read(r#"{"parts":[{"part":"a","tool":"line","x1":0,"y1":0,"x2":160,"y2":45}]}"#).unwrap();
        assert_eq!((l, n), (vec![vec![[0.0, 0.0], [1.0, 0.5]]], vec!["a".to_string()]));
        let big = r#"{"parts":[{"part":"wall","tool":"rectangle","x1":40,"y1":90,"x2":120,"y2":180}]}"#;
        assert!(outside(big).contains("wall: y2 is 180"));
        let [_, y, _, h] = bounds(&read(big).unwrap().0[0]);
        assert!(y >= 0.0 && y + h <= 1.001);
        let (mut l, _) = read(r#"{"parts":[{"part":"c","tool":"oval","x1":40,"y1":10,"x2":120,"y2":80}]}"#).unwrap();
        even("red circle", &mut l);
        let [_, _, w, h] = bounds(&l[0]);
        assert!((w * PAGE[0] - 70.0).abs() < 0.5 && (h * PAGE[1] - 70.0).abs() < 0.5);
    }
}
