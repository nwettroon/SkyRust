//! What the model is told about its own last steps. "click(283,222) -> screen changed" said neither what was clicked nor
//! why: it clicked the same search box again instead of writing in it.

use crate::uia::{ItemKind, UiItem};

/// A named thing on the screen, with its place on the 0..1000 grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub name: String,
    pub field: bool,
    pub rect: [i32; 4],
}

#[allow(dead_code)]
pub fn spots(items: &[UiItem], (w, h): (i32, i32)) -> Vec<Spot> {
    spots_in(items, [0, 0, w, h])
}

pub fn spots_in(items: &[UiItem], mon: [i32; 4]) -> Vec<Spot> {
    let norm = |v: i32, m0: i32, m1: i32| ((v - m0) as f64 * 1000.0 / (m1 - m0).max(1) as f64).round() as i32;
    items
        .iter()
        .filter(|i| !i.name.trim().is_empty())
        .map(|i| Spot {
            name: i.name.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| *c != '"').take(40).collect(),
            field: i.kind == ItemKind::Field,
            rect: [
                norm(i.rect[0], mon[0], mon[2]),
                norm(i.rect[1], mon[1], mon[3]),
                norm(i.rect[2], mon[0], mon[2]),
                norm(i.rect[3], mon[1], mon[3]),
            ],
        })
        .collect()
}

/// The smallest thing at a place: a list is not what was clicked, but the line in it.
fn at(spots: &[Spot], x: i32, y: i32) -> Option<&Spot> {
    spots
        .iter()
        .filter(|s| (s.rect[0]..=s.rect[2]).contains(&x) && (s.rect[1]..=s.rect[3]).contains(&y))
        .min_by_key(|s| (s.rect[2] - s.rect[0]) as i64 * (s.rect[3] - s.rect[1]) as i64)
}

/// `click(283,222)` becomes `click(283,222) on "Search"`. The last one, when it is a field, is where typing goes now.
fn named(done: &str, spots: &[Spot]) -> (String, bool) {
    let (mut out, mut rest, mut in_field) = (String::new(), done, false);
    while let Some(p) = rest.find("click(") {
        let from = p + "click(".len();
        let Some(end) = rest[from..].find(')').map(|e| from + e) else { break };
        out.push_str(&rest[..=end]);
        let place = rest[from..end].split_once(',').and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)));
        rest = &rest[end + 1..];
        let spot = place.and_then(|(x, y)| at(spots, x, y));
        if let Some(s) = spot {
            out.push_str(&format!(" on \"{}\"", s.name));
        }
        in_field = spot.is_some_and(|s| s.field) && rest.trim().is_empty();
    }
    out.push_str(rest);
    (out, in_field)
}

/// One line about a step: what was done to what, what for, and what came of it.
pub fn line(step: usize, done: &str, why: &str, effect: &str, spots: &[Spot]) -> String {
    let (done, in_field) = named(done, spots);
    let why: String = why.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
    let why = if why.is_empty() { String::new() } else { format!(" (you thought: {why})") };
    // A blinking cursor is too little to see: it was told that nothing happened, and never wrote anything
    let effect = if in_field { " -> this text field has the cursor now, type_text writes into it" } else { effect };
    format!("Step {step}: {done}{effect}{why}")
}

/// What was said and really done before, for one who decides what to do now.
pub fn talk<'a>(turns: impl DoubleEndedIterator<Item = (&'a str, &'a str)>, last: usize) -> String {
    let mut lines: Vec<String> = turns
        .rev()
        .take(last)
        .map(|(user, me)| {
            let me = if me.trim().is_empty() { "(worked on the computer)" } else { me.trim() };
            format!("User: {user:.200}\nYou: {me:.300}")
        })
        .collect();
    lines.reverse();
    lines.join("\n")
}

/// A request together with the talk before it.
pub fn with_talk(said: &str, request: String) -> String {
    if said.is_empty() {
        return request;
    }
    format!(
        "(You two talked just before:\n{said}\nOnly if the new words point back to something in it, like \"the one you told me about\", \
         write its real name from there in \"text\". Otherwise forget it.)\n{request}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(name: &str, field: bool, rect: [i32; 4]) -> Spot {
        Spot { name: name.into(), field, rect }
    }

    #[test]
    fn a_step_says_what_and_why() {
        let s = [spot("Results", false, [0, 0, 1000, 1000]), spot("Search", true, [200, 200, 400, 240]), spot("Save", false, [500, 500, 600, 540])];
        assert_eq!(line(2, "click(550,520)", "It must be  saved", " -> screen changed", &s), "Step 2: click(550,520) on \"Save\" -> screen changed (you thought: It must be saved)");
        let typed = line(1, "click(283,222)", "", " -> NO visible change", &s);
        assert!(typed.starts_with("Step 1: click(283,222) on \"Search\" -> this text field") && !typed.contains("NO visible"), "{typed}");
        // Already written: the field is old news
        assert_eq!(line(1, "click(283,222), type(\"cats\"), key(enter)", "", " -> screen changed", &s), "Step 1: click(283,222) on \"Search\", type(\"cats\"), key(enter) -> screen changed");
        assert_eq!(line(3, "scroll(-5)", "", "", &[]), "Step 3: scroll(-5)");
        assert_eq!(line(3, "double_click(5,5)", "", "", &[]), "Step 3: double_click(5,5)");
    }

    #[test]
    fn the_talk_is_told_in_order() {
        let t = [("a", "1"), ("b", "2"), ("c", " ")];
        assert_eq!(talk(t.iter().copied(), 2), "User: b\nYou: 2\nUser: c\nYou: (worked on the computer)");
        assert_eq!(talk([].into_iter(), 2), "");
    }

    #[test]
    fn spots_on_negative_x_monitor_normalize_correctly() {
        let item = UiItem {
            name: "Save".into(),
            url: String::new(),
            kind: ItemKind::Control,
            rect: [-1440, 270, -480, 540],
        };
        let s = spots_in(&[item], [-1920, 0, 0, 1080]);
        assert_eq!(s[0].rect, [250, 250, 750, 500]);
    }
}
