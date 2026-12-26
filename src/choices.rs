//! Remembers which of several equal buttons the user picked, so the same question is asked once.

use crate::uia::UiItem;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

const FILE: &str = "choices.json";
const MAX: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Choice {
    page: String,
    want: String,
    name: String,
    url: String,
    /// Its place among the candidates, for buttons that differ in nothing else.
    at: usize,
}

static CHOICES: Mutex<Option<Vec<Choice>>> = Mutex::new(None);

/// Runs `f` on the saved choices; writes them when it says something changed.
fn with<T>(f: impl FnOnce(&mut Vec<Choice>) -> (T, bool)) -> T {
    let mut guard = CHOICES.lock().unwrap();
    let list = guard.get_or_insert_with(|| {
        std::fs::read_to_string(FILE).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    });
    let (out, changed) = f(list);
    if changed && !cfg!(test) {
        if let Ok(json) = serde_json::to_string_pretty(list) {
            let _ = std::fs::write(FILE, json);
        }
    }
    out
}

/// The window title without what changes by itself, like "(29) " for new messages.
pub fn page_key(title: &str) -> String {
    let t: String = title.chars().filter(|c| !matches!(*c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')).collect();
    let t = t.trim();
    let count = t.strip_prefix('(').and_then(|r| r.split_once(')')).filter(|(n, _)| n.trim_end_matches('+').parse::<u32>().is_ok());
    count.map_or(t, |(_, rest)| rest.trim()).to_lowercase()
}

pub fn learn(page: &str, want: &str, item: &UiItem, at: usize) {
    with(|list| {
        list.retain(|c| c.page != page || c.want != want);
        list.push(Choice { page: page.into(), want: want.into(), name: item.name.clone(), url: item.url.clone(), at });
        if list.len() > MAX {
            list.remove(0);
        }
        ((), true)
    })
}

pub fn forget(page: &str, want: &str) {
    with(|list| {
        let before = list.len();
        list.retain(|c| c.page != page || c.want != want);
        ((), list.len() != before)
    })
}

/// Which of these the user picked last time on this page.
pub fn known(page: &str, want: &str, items: &[UiItem]) -> Option<usize> {
    let c = with(|list| (list.iter().find(|c| c.page == page && c.want == want).cloned(), false))?;
    let same: Vec<usize> = (0..items.len()).filter(|i| items[*i].name == c.name && items[*i].url == c.url).collect();
    match same[..] {
        [one] => Some(one),
        _ => same.contains(&c.at).then_some(c.at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uia::ItemKind;

    #[test]
    fn a_choice_is_remembered_until_it_was_wrong() {
        let b = |url: &str, y| UiItem { name: "Students".into(), url: url.into(), kind: ItemKind::Link, rect: [0, y, 50, y + 20] };
        let page = page_key("(29) Student Information System - Google Chrome");
        assert_eq!(page, page_key("\u{202A}(3) Student Information System - Google Chrome\u{202C}"));
        assert_eq!(page_key("(SIS) x"), "(sis) x");
        let items = [b("https://a", 10), b("https://b", 90), b("https://c", 200)];
        assert_eq!(known(&page, "student", &items), None);
        learn(&page, "student", &items[2], 2);
        assert_eq!(known(&page, "student", &items), Some(2));
        // It moved, but it is the same link
        assert_eq!(known(&page, "student", &items[1..]), Some(1));
        assert_eq!(known(&page, "student", &items[..2]), None);
        assert_eq!(known("another page", "student", &items), None);
        forget(&page, "student");
        assert_eq!(known(&page, "student", &items), None);
    }
}
