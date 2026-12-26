//! The order in which a model fills in a form. We put the thought before the action, but for some models Ollama sorts
//! the fields by their names: "actions" then came before "thought", and because "text" comes before "type" the model
//! could not even begin to type something. Such a model gets names that are in the right order when they are sorted.
//! Which models these are is seen from their answers, so it also works for a model nobody has tried before.

use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

const FILE: &str = "forms.json";
static SORTED: Mutex<Option<BTreeSet<String>>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut BTreeSet<String>) -> T) -> T {
    let mut all = SORTED.lock().unwrap_or_else(|e| e.into_inner());
    f(all.get_or_insert_with(|| std::fs::read_to_string(FILE).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()))
}

/// Whether the fields come sorted for this model.
pub fn is_sorted(model: &str) -> bool {
    with(|all| all.contains(&model.to_lowercase()))
}

pub fn note_sorted(model: &str) {
    with(|all| {
        if all.insert(model.to_lowercase()) {
            if let Ok(s) = serde_json::to_string_pretty(all) {
                if let Err(e) = std::fs::write(FILE, s) {
                    tracing::warn!("could not save {FILE}: {e}");
                }
            }
        }
    });
}

/// The names of the fields of every object in the form, in the order they were written down.
fn objects(form: &Value, out: &mut Vec<Vec<String>>) {
    match form {
        Value::Object(m) => {
            if let Some(Value::Object(p)) = m.get("properties") {
                out.push(p.keys().cloned().collect());
                p.values().for_each(|v| objects(v, out));
            }
            m.iter().filter(|(k, _)| *k != "properties").for_each(|(_, v)| objects(v, out));
        }
        Value::Array(a) => a.iter().for_each(|v| objects(v, out)),
        _ => {}
    }
}

/// The answer began with the field that is first by name, not with the one that stands first in the form.
pub fn came_sorted(form: &Value, answer: &str) -> bool {
    let Some(fields) = form["properties"].as_object() else { return false };
    let first = answer.split('"').nth(1).unwrap_or_default();
    fields.keys().next().is_some_and(|k| k != first) && fields.keys().min().is_some_and(|k| k == first)
}

/// New names for the fields that would come at the wrong place. Empty: sorting changes nothing.
fn names(form: &Value) -> HashMap<String, String> {
    let mut all = Vec::new();
    objects(form, &mut all);
    let new = |map: &HashMap<String, String>, n: &String| map.get(n).unwrap_or(n).clone();
    let fine = |map: &HashMap<String, String>| all.iter().all(|o| o.windows(2).all(|p| new(map, &p[0]) < new(map, &p[1])));
    let mut map = HashMap::new();
    if fine(&map) {
        return map;
    }
    // How many fields have to come before each one, over all objects together
    let mut rank: HashMap<&String, usize> = HashMap::new();
    for _ in 0..26 {
        for p in all.iter().flat_map(|o| o.windows(2)) {
            let after = rank.get(&p[0]).copied().unwrap_or(0) + 1;
            let r = rank.entry(&p[1]).or_insert(0);
            *r = (*r).max(after);
        }
    }
    let mut each: Vec<&String> = all.iter().flatten().collect::<BTreeSet<_>>().into_iter().collect();
    each.sort_by_key(|n| std::cmp::Reverse(rank.get(n).copied().unwrap_or(0)));
    for n in &each {
        let r = rank.get(n).copied().unwrap_or(0);
        if r >= 26 {
            return HashMap::new(); // two objects want opposite orders
        }
        map.insert(n.to_string(), format!("{}_{n}", (b'a' + r as u8) as char));
    }
    // A name stays as it is wherever that does no harm
    for n in each {
        let marked = map.remove(n);
        if let Some(m) = marked.filter(|_| !fine(&map)) {
            map.insert(n.clone(), m);
        }
    }
    map
}

fn renamed(form: &Value, map: &HashMap<String, String>) -> Value {
    let new = |n: &str| map.get(n).cloned().unwrap_or_else(|| n.to_string());
    match form {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| {
                    let v = match (k.as_str(), v) {
                        ("properties", Value::Object(p)) => Value::Object(p.iter().map(|(n, v)| (new(n), renamed(v, map))).collect()),
                        ("required", Value::Array(r)) => r.iter().map(|n| Value::String(new(n.as_str().unwrap_or_default()))).collect(),
                        _ => renamed(v, map),
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        Value::Array(a) => a.iter().map(|v| renamed(v, map)).collect(),
        v => v.clone(),
    }
}

/// The instructions with the new names of the fields. `everywhere`: also where no colon follows, not for what a user said.
fn told(text: &str, map: &HashMap<String, String>, everywhere: bool) -> String {
    let mut text = text.to_string();
    for (old, new) in map {
        let end = if everywhere { "" } else { ":" };
        text = text.replace(&format!("\"{old}\"{end}"), &format!("\"{new}\"{end}"));
    }
    text
}

/// Instructions for this form, word for word as `prepare` sends them.
pub fn instructions(text: &str, form: &Value) -> String {
    told(text, &names(form), true)
}

/// Gives a request with a form the names that stay in order.
pub fn prepare(body: &mut Value) {
    let map = names(&body["format"]);
    if map.is_empty() {
        return;
    }
    body["format"] = renamed(&body["format"], &map);
    for m in body["messages"].as_array_mut().into_iter().flatten() {
        let system = m["role"] == "system";
        if let Some(text) = m["content"].as_str().map(|t| told(t, &map, system)) {
            m["content"] = Value::String(text);
        }
    }
}

/// The answer with the usual names again. What stands in the texts is left alone, and an answer that was cut off is fine.
pub fn back(answer: &str) -> String {
    let mut out = String::with_capacity(answer.len());
    let mut rest = answer;
    while let Some(start) = rest.find('"') {
        out.push_str(&rest[..=start]);
        rest = &rest[start + 1..];
        let mut escaped = false;
        let end = rest.char_indices().find(|(_, c)| {
            let ends = *c == '"' && !escaped;
            escaped = *c == '\\' && !escaped;
            ends
        });
        let Some((end, _)) = end else { break };
        let (text, after) = (&rest[..end], &rest[end..]);
        let marked = after[1..].trim_start().starts_with(':') && text.len() > 2 && text.as_bytes()[0].is_ascii_lowercase() && text.as_bytes()[1] == b'_';
        out.push_str(if marked { &text[2..] } else { text });
        out.push('"');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ollama::{build_system_prompt, response_schema, AgentMode, Language};
    use serde_json::json;

    fn forms() -> Vec<Value> {
        vec![
            response_schema(AgentMode::Desktop),
            response_schema(AgentMode::Game),
            crate::skill::schema(),
            crate::paint::form("a house with a garden"),
            crate::world::answer_schema(),
            json!({ "type": "object", "properties": { "seen": { "type": "string" }, "fits": { "type": "boolean" } }, "required": ["seen", "fits"] }),
        ]
    }

    #[test]
    fn sorted_names_keep_the_order() {
        for form in forms() {
            let map = names(&form);
            assert!(!map.is_empty());
            let (mut old, mut new) = (Vec::new(), Vec::new());
            objects(&form, &mut old);
            objects(&renamed(&form, &map), &mut new);
            for (old, new) in old.iter().zip(&new) {
                let mut sorted = new.clone();
                sorted.sort();
                assert_eq!(*new, sorted);
                let again: Vec<String> = new.iter().map(|n| back(&format!("\"{n}\":")).trim_matches(['"', ':']).to_string()).collect();
                assert_eq!(*old, again);
            }
        }
        // Nothing to do where the names are in order already
        assert!(names(&crate::brain::schema()).is_empty());
    }

    #[test]
    fn only_the_names_change() {
        let map = names(&response_schema(AgentMode::Desktop));
        for kept in ["text", "key", "x", "y", "delta", "url"] {
            assert!(!map.contains_key(kept), "{kept}");
        }
        let prompt = instructions(build_system_prompt(AgentMode::Desktop, Language::En), &response_schema(AgentMode::Desktop));
        assert!(prompt.contains(r#"{"a_type":"type_text","text":"text"}"#) && !prompt.contains("\"thought\""), "{prompt}");
        assert_eq!(back(r#"{"a_thought":"say \"b_x\": c","g_actions":[{"a_type":"type_text","text":"a_b"}, {"a_type":"cl"#), r#"{"thought":"say \"b_x\": c","actions":[{"type":"type_text","text":"a_b"}, {"type":"cl"#);
        assert_eq!(back(r#"{"step_done":true,"text":"قال \"هلا\""}"#), r#"{"step_done":true,"text":"قال \"هلا\""}"#);
    }

    #[test]
    fn sorted_answers_are_noticed() {
        let form = response_schema(AgentMode::Desktop);
        assert!(came_sorted(&form, r#"{"actions": [{"type":"click"#));
        assert!(!came_sorted(&form, r#"{"thought":"I see","done":false"#) && !came_sorted(&form, ""));
        assert!(!came_sorted(&crate::brain::schema(), r#"{"steps":[]}"#) && !came_sorted(&json!("json"), r#"{"actions":[]}"#));
    }

    #[test]
    fn a_request_gets_the_new_names() {
        let mut body = json!({
            "format": response_schema(AgentMode::Desktop),
            "messages": [{ "role": "system", "content": "Give \"thought\" and \"actions\"." }, { "role": "user", "content": "write \"done\" there" }]
        });
        prepare(&mut body);
        assert_eq!(body["messages"][0]["content"], "Give \"a_thought\" and \"g_actions\".");
        assert_eq!(body["messages"][1]["content"], "write \"done\" there");
        assert!(body["format"]["required"].as_array().unwrap().contains(&json!("a_thought")));
    }
}
