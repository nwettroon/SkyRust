use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_MEMORIES: usize = 1000;
const PROMPT_MEMORIES: usize = 15;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: u64,
    pub text: String,
    pub created_at: String,
    /// Set for a lesson: the command it is about, and how it is done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how: Option<String>,
    /// The program or game a skill belongs to, and the situation for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Where a program lies, told by the user; `trigger` is what they call it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct MemoryFile {
    next_id: u64,
    items: Vec<MemoryItem>,
}

/// Most of the words of a skill's name are in the request: "open the settings" has nothing to do with "open inventory".
fn shares(name: &str, goal: &str) -> bool {
    let (n, g) = (crate::learn::core_words(name), crate::learn::core_words(goal));
    let there = n.iter().filter(|w| g.contains(w)).count();
    !n.is_empty() && there * 3 >= n.len() * 2
}

/// Behind the name of what it learned without the user.
const ALONE: &str = " (تعلمها لحاله)";

/// What it wrote down alone with places in numbers sent every request for YouTube to one spot of the desktop.
fn stale(i: &MemoryItem) -> bool {
    i.text.contains(ALONE) && i.how.as_deref().is_some_and(crate::skill::by_position)
}

pub struct MemoryStore {
    path: PathBuf,
    next_id: u64,
    items: Vec<MemoryItem>,
}

impl MemoryStore {
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        if Path::new(&path).exists() {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(file) = serde_json::from_str::<MemoryFile>(&raw) {
                    let next = file
                        .next_id
                        .max(file.items.iter().map(|i| i.id).max().unwrap_or(0) + 1)
                        .max(1);
                    return Self {
                        path,
                        next_id: next,
                        items: file.items,
                    };
                }
            }
        }
        Self {
            path,
            next_id: 1,
            items: Vec::new(),
        }
    }

    fn save(&self) {
        let file = MemoryFile {
            next_id: self.next_id,
            items: self.items.clone(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&file) {
            let _ = std::fs::write(&self.path, json);
        }
    }

    pub fn add(&mut self, text: String) -> Option<MemoryItem> {
        let clean = text.trim().to_string();
        if clean.is_empty() {
            return None;
        }
        if let Some(existing) = self
            .items
            .iter()
            .find(|i| i.text.eq_ignore_ascii_case(&clean))
        {
            return Some(existing.clone());
        }
        let item = MemoryItem {
            id: self.next_id,
            text: clean,
            created_at: now_stamp(),
            trigger: None,
            how: None,
            place: None,
            when: None,
            path: None,
        };
        self.next_id += 1;
        self.items.push(item.clone());
        if self.items.len() > MAX_MEMORIES {
            let excess = self.items.len() - MAX_MEMORIES;
            self.items.drain(..excess);
        }
        self.save();
        Some(item)
    }

    /// Remembers how something is done; a newer lesson replaces the old one.
    pub fn teach(&mut self, trigger: &str, how: &str) {
        self.forget(trigger);
        let text = format!("{trigger}: {how}");
        if self.add(text.clone()).is_some() {
            if let Some(i) = self.items.iter_mut().find(|i| i.text == text) {
                (i.trigger, i.how) = (Some(trigger.to_string()), Some(how.to_string()));
            }
            self.save();
        }
    }

    /// Where a program lies. A new place takes the place of the old one.
    pub fn teach_place(&mut self, name: &str, path: &Path) {
        let old = self.place_of(name).map(|p| p.0);
        self.items.retain(|i| i.path.is_none() || i.trigger != old);
        let Some(id) = self.add(format!("{name}: {}", path.display())).map(|i| i.id) else { return };
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            (i.trigger, i.path) = (Some(name.to_string()), Some(path.to_path_buf()));
        }
        self.save();
    }

    /// The name it was kept under, and where the program is said to lie. The name may be heard a little differently.
    pub fn place_of(&self, name: &str) -> Option<(String, PathBuf)> {
        let kept = || self.items.iter().rev().filter_map(|i| Some((i.trigger.clone()?, i.path.clone()?)));
        kept().find(|(t, _)| t.eq_ignore_ascii_case(name.trim())).or_else(|| kept().find(|(t, _)| crate::sound::score(name, t) >= 0.85))
    }

    /// Whether this is already written down somewhere.
    pub fn knows(&self, text: &str) -> bool {
        let plain = |t: &str| crate::intent::words(t).into_iter().map(|w| w.norm).filter(|w| !w.chars().all(|c| c.is_ascii_digit())).collect::<Vec<_>>().join(" ");
        let t = plain(text);
        !t.is_empty() && self.items.iter().any(|i| plain(&i.text).contains(&t))
    }

    /// A skill with where and when it belongs. `alone`: found out without the user, so it never replaces a lesson.
    pub fn teach_skill(&mut self, s: &crate::skill::Skill, alone: bool) -> bool {
        let same = |t: &str| crate::learn::fit(t, &s.name) == 2 && crate::learn::fit(&s.name, t) == 2;
        if alone && self.items.iter().any(|i| i.trigger.as_deref().is_some_and(same)) {
            return false;
        }
        self.forget(&s.name);
        let about: Vec<&str> = [s.place.as_str(), s.when.as_str()].into_iter().filter(|x| !x.is_empty()).collect();
        let note = if alone { ALONE } else { "" };
        let text = if s.verbatim {
            s.how.clone()
        } else if about.is_empty() { format!("{}{note}: {}", s.name, s.how) } else { format!("{} [{}]{note}: {}", s.name, about.join(" — "), s.how) };
        let Some(id) = self.add(text).map(|i| i.id) else { return false };
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            (i.trigger, i.how) = (Some(s.name.clone()), Some(s.how.clone()));
            i.place = Some(if s.place.is_empty() { "anywhere".into() } else { s.place.clone() });
            i.when = Some(s.when.clone()).filter(|w| !w.is_empty());
        }
        self.save();
        true
    }

    pub fn forget(&mut self, trigger: &str) -> bool {
        use crate::learn::fit;
        let before = self.items.len();
        self.items.retain(|i| !i.trigger.as_ref().is_some_and(|t| fit(t, trigger) == 2 && fit(trigger, t) == 2));
        let changed = self.items.len() != before;
        if changed {
            self.save();
        }
        changed
    }

    /// The skills that have to do with this request, for the one who decides what to do. "Try to do it" means the newest.
    pub fn skills_for(&self, goal: &str) -> String {
        let taught = || self.items.iter().rev().filter(|i| i.trigger.is_some() && i.how.is_some() && !stale(i));
        let mut found: Vec<&MemoryItem> = taught().filter(|i| shares(i.trigger.as_deref().unwrap_or_default(), goal)).take(3).collect();
        let t: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
        if found.is_empty() && t.len() <= 6 && t.iter().any(|w| w == "do") && t.iter().any(|w| w == "it") {
            found.extend(taught().next());
        }
        found.iter().map(|i| format!("- {} = {}", i.trigger.as_deref().unwrap_or_default(), i.how.as_deref().unwrap_or_default())).collect::<Vec<_>>().join("\n")
    }

    /// How the user taught to do exactly this; the newest lesson wins.
    pub fn lesson(&self, goal: &str) -> Option<(String, String)> {
        self.items
            .iter()
            .rev()
            // A skill in sentences needs somebody who looks at the screen: the model gets it with the request
            .filter(|i| i.place.is_none())
            .filter_map(|i| Some((i.trigger.clone()?, i.how.clone()?)))
            .find(|(t, _)| crate::learn::fit(t, goal) == 2)
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.id != id);
        let changed = self.items.len() != before;
        if changed {
            self.save();
        }
        changed
    }

    pub fn clear(&mut self) {
        if !self.items.is_empty() {
            self.items.clear();
            self.save();
        }
    }

    pub fn items(&self) -> Vec<MemoryItem> {
        self.items.clone()
    }

    /// Only what matters for this command, so a large memory does not slow the model down.
    pub fn format_for_prompt(&self, goal: &str, game: bool) -> String {
        let mut lessons = 0;
        let mut facts = 0;
        let mut chosen: Vec<&MemoryItem> = self
            .items
            .iter()
            .rev()
            .filter(|i| !stale(i))
            .filter(|i| match &i.trigger {
                Some(t) => {
                    // One word in common is not enough: a lesson about YouTube went along with a search in a shop
                    let fits = game || crate::learn::fit(t, goal) == 2 || shares(t, goal);
                    lessons += fits as usize;
                    fits && lessons <= 6
                }
                None => {
                    facts += 1;
                    facts <= PROMPT_MEMORIES
                }
            })
            .collect();
        chosen.reverse();
        chosen
            .into_iter()
            .map(|i| match (&i.trigger, &i.how) {
                (Some(t), Some(h)) if i.place.is_some() => format!(
                    "- Skill \"{t}\" (where: {}{}): {h}",
                    i.place.as_deref().unwrap_or_default(),
                    i.when.as_ref().map(|w| format!("; when: {w}")).unwrap_or_default()
                ),
                (Some(t), Some(h)) => format!("- How to do \"{t}\": {h}"),
                _ => format!("- {}", i.text),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Detects explicit Arabic/English memory requests such as "تذكر أن متصفحي المفضل Chrome"
/// or "remember that my downloads are in D:\Downloads".
pub fn extract_explicit_memory(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let lower = trimmed.to_lowercase();

    const AR_PREFIXES: &[&str] = &[
        "تذكر أن ",
        "تذكر ان ",
        "تذكر: ",
        "تذكر ",
        "احفظ في الذاكرة أن ",
        "احفظ في الذاكرة ان ",
        "احفظ في الذاكرة ",
        "احفظ أن ",
        "احفظ ان ",
    ];
    for p in AR_PREFIXES {
        if let Some(rest) = trimmed.strip_prefix(p) {
            let fact = rest.trim();
            if !fact.is_empty() {
                return Some(fact.to_string());
            }
        }
    }

    const EN_PREFIXES: &[&str] = &["remember that ", "remember: ", "remember "];
    for p in EN_PREFIXES {
        if lower.starts_with(p) {
            let fact = trimmed[p.len()..].trim();
            if !fact.is_empty() {
                return Some(fact.to_string());
            }
        }
    }

    None
}

fn now_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let local = secs + 3 * 3600;
    let h = (local / 3600) % 24;
    let m = (local / 60) % 60;
    format!("{h:02}:{m:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_memory_store_crud() {
        let tmp = std::env::temp_dir().join(format!("skyrust_mem_test_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);

        let mut store = MemoryStore::load(&tmp);
        assert!(store.items().is_empty());

        let item1 = store.add("المتصفح المفضل Chrome".to_string()).unwrap();
        let dup = store.add("المتصفح المفضل Chrome".to_string()).unwrap();
        assert_eq!(item1.id, dup.id);
        assert_eq!(store.items().len(), 1);

        let _item2 = store.add("My project is in D:\\Code".to_string()).unwrap();
        assert_eq!(store.items().len(), 2);
        assert!(store.format_for_prompt("open it", false).contains("Chrome"));

        store.teach("تكسر شجرة", "اضغط w");
        store.teach("تكسر الشجرة", "اضغط كليك يسار");
        assert_eq!(MemoryStore::load(&tmp).lesson("اكسر شجرة").unwrap().1, "اضغط كليك يسار");
        assert!(!store.format_for_prompt("open it", false).contains("كليك"));
        assert!(store.format_for_prompt("play", true).contains("كليك"));
        assert!(store.forget("اكسر الشجرة") && store.lesson("اكسر شجرة").is_none());

        // Reload from disk to verify persistence
        let reloaded = MemoryStore::load(&tmp);
        assert_eq!(reloaded.items().len(), 2);

        assert!(store.remove(item1.id));
        assert_eq!(store.items().len(), 1);

        store.clear();
        assert!(store.items().is_empty());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn a_program_that_moved() {
        let tmp = std::env::temp_dir().join(format!("skyrust_place_test_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mut m = MemoryStore::load(&tmp);
        m.teach_place("AnyDesk", Path::new(r"D:\tools\AnyDesk.exe"));
        m.teach_place("Blender", Path::new(r"D:\art\blender.exe"));
        m.teach_place("anydesk", Path::new(r"D:\new\AnyDesk.exe"));
        let m = MemoryStore::load(&tmp);
        assert_eq!(m.items().len(), 2);
        assert_eq!(m.place_of("any desk").unwrap().1, Path::new(r"D:\new\AnyDesk.exe"));
        assert!(m.place_of("Photoshop").is_none() && m.lesson("anydesk").is_none());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn skills_know_where_and_when() {
        let tmp = std::env::temp_dir().join(format!("skyrust_skill_test_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mut m = MemoryStore::load(&tmp);
        let mut s = crate::skill::Skill { verbatim: false, told: Some(true), kind: "skill".into(), name: "place wood".into(), place: "Minecraft".into(), when: "building".into(), how: "1. Press 3. 2. Right click.".into(), question: String::new() };
        assert!(m.teach_skill(&s, false));
        let m2 = MemoryStore::load(&tmp);
        assert_eq!(m2.format_for_prompt("place some wood", false), "- Skill \"place wood\" (where: Minecraft; when: building): 1. Press 3. 2. Right click.");
        assert!(m2.format_for_prompt("open youtube", false).is_empty());
        // Not carried out blindly, and never replaced by something it found alone
        assert!(m2.lesson("place wood").is_none());
        assert_eq!(m2.skills_for("now place the wood here"), "- place wood = 1. Press 3. 2. Right click.");
        assert!(m2.skills_for("place an order").is_empty() && !m2.skills_for("Okay, try to do it").is_empty());
        s.how = "1. Something else.".into();
        assert!(!m.teach_skill(&s, true) && m.teach_skill(&s, false));
        assert_eq!(m.items().len(), 1);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn only_lessons_that_fit_go_along() {
        let tmp = std::env::temp_dir().join(format!("skyrust_fit_test_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mut m = MemoryStore::load(&tmp);
        let skill = |name: &str, how: &str| crate::skill::Skill { kind: "skill".into(), name: name.into(), place: "Browser".into(), how: how.into(), ..Default::default() };
        assert!(m.teach_skill(&skill("Open YouTube and recommend a video", "1. Double-click the icon at (18, 809)."), true));
        assert!(m.teach_skill(&skill("open the mail and read it", "1. Open the mail. 2. Read it."), false));
        for goal in ["use the search bar and search for it and show it to me", "open YouTube and recommend a video", "open the shop and buy it"] {
            assert_eq!(m.format_for_prompt(goal, false), "", "{goal}");
        }
        assert!(m.format_for_prompt("read the mail", false).contains("Read it"));
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn test_extract_explicit_memory() {
        assert_eq!(
            extract_explicit_memory("تذكر أن اسمي أحمد"),
            Some("اسمي أحمد".to_string())
        );
        assert_eq!(
            extract_explicit_memory("احفظ في الذاكرة ان المجلد في D"),
            Some("المجلد في D".to_string())
        );
        assert_eq!(
            extract_explicit_memory("Remember that I prefer dark mode"),
            Some("I prefer dark mode".to_string())
        );
        assert_eq!(extract_explicit_memory("افتح المتصفح"), None);
    }
}
