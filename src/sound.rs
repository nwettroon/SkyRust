//! Names that were heard wrong: "Infidier", "Amphedia" and "in video" are all NVIDIA. No speech recognition knows
//! the programs of this PC, so what it wrote is compared by its sound with the names that exist here.

use crate::target::distance;

/// Sites people name like programs.
pub const SITES: &[&str] = &[
    "Gmail", "YouTube", "Google", "Discord", "Twitch", "Netflix", "WhatsApp", "Instagram", "TikTok", "Reddit", "Amazon", "Spotify", "Facebook", "GitHub",
];

/// Only small words around a name.
const EXTRA: &[&str] = &["the", "a", "an", "app", "application", "program", "up", "again", "please", "microsoft", "website", "site"];

fn plain(text: &str) -> Vec<String> {
    let all: Vec<String> = text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect();
    let kept: Vec<String> = all.iter().filter(|w| !EXTRA.contains(&w.as_str())).cloned().collect();
    if kept.is_empty() { all } else { kept }
}

/// The consonants alone, those that are easily mixed up as one: v, f and ph; d and t; m and n; b and p.
fn bones(word: &str) -> String {
    let word = word.replace("ph", "f").replace("ck", "k").replace("sh", "x").replace("ch", "x");
    let mut out = String::new();
    let mut before = ' ';
    for c in word.chars() {
        let same = c == before;
        before = c;
        let k = match c {
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'h' | 'w' => continue,
            _ if same => continue,
            'v' => 'f',
            'd' => 't',
            'm' => 'n',
            'p' => 'b',
            'c' | 'q' | 'g' => 'k',
            'z' => 's',
            c => c,
        };
        out.push(k);
    }
    out
}

fn alike(a: &str, b: &str) -> f32 {
    let share = |a: &str, b: &str| 1.0 - distance(a, b) as f32 / a.chars().count().max(b.chars().count()).max(1) as f32;
    let (x, y) = (bones(a), bones(b));
    // One consonant fits half the dictionary
    if x.chars().count() < 2 || y.chars().count() < 2 {
        return share(a, b) * 0.8;
    }
    0.65 * share(&x, &y) + 0.35 * share(a, b)
}

/// How much `heard` sounds like `name`, 0..1.
pub fn score(heard: &str, name: &str) -> f32 {
    let (h, n) = (plain(heard), plain(name));
    if h.is_empty() || n.is_empty() {
        return 0.0;
    }
    let whole = alike(&h.concat(), &n.concat());
    // "Photoshop" for "Adobe Photoshop 2025"
    let part = n.iter().filter(|w| n.len() > 1 && w.chars().count() >= 4).map(|w| alike(&h.concat(), w) * 0.95).fold(0.0, f32::max);
    whole.max(part)
}

/// Names used lately: when two sound alike, the one the user works with is meant.
static USED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn used(name: &str) {
    let mut u = USED.lock().unwrap();
    u.retain(|n| n != name);
    u.push(name.to_string());
    if u.len() > 8 {
        u.remove(0);
    }
}

/// The name that was meant, and whether that is sure enough to go ahead without asking.
pub fn best(heard: &str, names: &[String]) -> Option<(bool, String)> {
    let used = USED.lock().unwrap().clone();
    let rate = |n: &String| score(heard, n) + if used.contains(n) { 0.12 } else { 0.0 };
    let mut all: Vec<(f32, &String)> = names.iter().filter(|n| !n.to_lowercase().contains("overlay")).map(|n| (rate(n), n)).collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.len().cmp(&b.1.len())));
    let (top, name) = all.first().copied()?;
    // "NVIDIA Broadcast" is no rival of "NVIDIA App": it would have been said in full
    let mine = plain(name);
    let rival = all.iter().find(|(_, n)| !mine.iter().all(|w| plain(n).contains(w))).map_or(0.0, |r| r.0);
    (top >= 0.6).then(|| (top >= 0.83 && top - rival >= 0.1, name.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        ["NVIDIA App", "Steam", "Discord", "Google Chrome", "Paint", "Notepad", "Adobe Photoshop 2025", "Calculator", "Gmail", "YouTube", "Visual Studio Code", "Krita", "Settings", "Microsoft Edge"]
            .iter()
            .map(|n| n.to_string())
            .collect()
    }

    #[test]
    fn names_from_a_real_log() {
        for heard in ["Infidier", "Nifidia", "the Amphedia app", "Nefitia", "nivida", "in video app", "Nedia"] {
            assert_eq!(best(heard, &names()).map(|b| b.1).as_deref(), Some("NVIDIA App"), "{heard}");
        }
        let more: Vec<String> = names().into_iter().chain(["NVIDIA Broadcast", "NVIDIA Control Panel", "VLC media player"].map(String::from)).collect();
        assert_eq!(best("Nifidia", &more), Some((true, "NVIDIA App".into())));
        assert_eq!(best("GMIL", &names()), Some((true, "Gmail".into())));
        assert_eq!(best("nifidia", &names()), Some((true, "NVIDIA App".into())));
    }

    #[test]
    fn other_words_are_no_names() {
        for heard in ["city", "folder", "the file", "banana", "weather", "teacher"] {
            assert!(!best(heard, &names()).is_some_and(|b| b.0), "{heard}: {:?}", best(heard, &names()));
        }
    }
}