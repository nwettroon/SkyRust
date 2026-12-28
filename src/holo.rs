//! What the Holo models are asked, in the words they were trained on. Only used while such a model is the chosen one:
//! nothing here may change what any other model is sent.

use crate::input::Action;
use crate::ollama::ModelResponse;
use serde_json::{json, Value};

/// Holo 3 and later. The older ones have other rules: they count in pixels.
pub fn is(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    ["holo-3", "holo3", "holo-4", "holo4"].iter().any(|f| m.contains(f))
}

/// Finding one thing, word for word as its maker gives it. On 100 targets it hit 76 this way, and 56 with our general form.
pub fn find_prompt(what: &str) -> String {
    format!(
        "Localize an element on the GUI image according to the provided target and output a click position.\n \
         * You must output a valid JSON following the format: {}\n Your target is:\n{what}",
        r#"{"properties":{"x":{"description":"X coordinate as integer in [0, 1000]","maximum":1000,"minimum":0,"title":"X","type":"integer"},"y":{"description":"Y coordinate as integer in [0, 1000]","maximum":1000,"minimum":0,"title":"Y","type":"integer"}},"required":["x","y"],"title":"VisualLocalizerOutput","type":"object"}"#
    )
}

pub fn find_form() -> Value {
    let on_grid = json!({ "type": "integer", "minimum": 0, "maximum": 1000 });
    json!({ "type": "object", "properties": { "x": on_grid, "y": on_grid }, "required": ["x", "y"] })
}

pub fn place(answer: &str) -> Option<(i32, i32)> {
    let v: Value = serde_json::from_str(answer.trim()).ok()?;
    let on_grid = |k: &str| v[k].as_i64().filter(|n| (0..=1000).contains(n)).map(|n| n as i32);
    Some((on_grid("x")?, on_grid("y")?))
}

/// Asked before pointing. Of 32 things that were not there it then pressed something for 9, and missed 2 of 49 that were.
pub fn see_prompt(what: &str) -> String {
    format!(r#"Is this on the screen: {what}? Answer with JSON only: {{"visible": true or false}}"#)
}

pub fn see_form() -> Value {
    json!({ "type": "object", "properties": { "visible": { "type": "boolean" } }, "required": ["visible"] })
}

/// Only a clear no counts.
pub fn not_there(answer: &str) -> bool {
    serde_json::from_str::<Value>(answer.trim()).is_ok_and(|v| v["visible"] == json!(false))
}

/// What a task begins with. Our own rules, in the layout its maker trained it on.
pub fn system(arabic: bool) -> String {
    let reply = if arabic { "\n- Write the content of answer in short, plain Arabic." } else { "" };
    format!(
        r#"You control the user's Windows computer. You see its screen and use its mouse and keyboard through tools, one tool call at a time. Do exactly what the user asked and nothing else. Look at every new screenshot to see whether the last step worked.
- click, double_click, right_click: at an element. double_click opens files and desktop icons.
- write: clicks a text field and types into it, all in one. clear=true replaces what stands there already.
- hotkey: a key or keys together, for example ["enter"] or ["ctrl","a"]. ctrl+l is the address bar of a browser, ctrl+t a new tab, ctrl+w closes the tab, alt+left goes back, alt+f4 closes a window.
- drag: pulls something from one place to another.
- open_app starts a program by its name, open_url opens a web address.
- scroll: when what you need is not visible.
- answer: only when the screenshot shows that the whole task is done, or when it cannot be done. Then say why.{reply}
- Never turn off Wi-Fi or the network, never type passwords, and leave "I am not a robot" checks to the user.
- {}
<output_format>
Answer with JSON only, following this schema:
{}
</output_format>"#,
        crate::ollama::NO_ORDERS,
        form()
    )
}

/// One step. Ollama sorts the fields by name, so these names are in the right order when sorted: with "tool_name" behind
/// "element" the model was forced into a click before it could choose to write.
pub fn form() -> Value {
    let at = |axis: &str| json!({ "description": format!("{axis} coordinate as integer in [0, 1000]"), "type": "integer", "minimum": 0, "maximum": 1000 });
    let text = |d: &str| json!({ "type": "string", "description": d });
    let element = text("Detailed description of the target UI element: its label, position and neighbours");
    let tool = |name: &str, fields: Value| {
        let mut properties = json!({ "a_tool_name": { "type": "string", "enum": [name] } });
        for (k, v) in fields.as_object().into_iter().flatten() {
            properties[k] = v.clone();
        }
        let required: Vec<&String> = properties.as_object().into_iter().flat_map(|p| p.keys()).collect();
        json!({ "type": "object", "required": required, "properties": properties })
    };
    let press = |name: &str| tool(name, json!({ "element": element, "x": at("X"), "y": at("Y") }));
    json!({
        "type": "object",
        "properties": {
            "note": text("Facts from the screen that are needed later, else empty"),
            "thought": text("Whether the last step worked, and the next step. One short sentence"),
            "tool_call": { "anyOf": [
                press("click"),
                press("double_click"),
                press("right_click"),
                tool("write", json!({
                    "clear": { "type": "boolean", "description": "true replaces what stands in the field, false adds to it" },
                    "content": text("Text to type"),
                    "element": text("The text field to write into: its label, position and neighbours"),
                    "press_enter": { "type": "boolean" },
                    "x": at("X"),
                    "y": at("Y")
                })),
                tool("hotkey", json!({ "keys": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 4 } })),
                tool("scroll", json!({ "direction": { "type": "string", "enum": ["up", "down"] }, "x": at("X"), "y": at("Y") })),
                tool("drag", json!({ "x1": at("X"), "x2": at("X"), "y1": at("Y"), "y2": at("Y") })),
                tool("open_app", json!({ "app": text("Name of the program") })),
                tool("open_url", json!({ "url": text("The web address") })),
                tool("wait", json!({ "seconds": { "type": "integer", "minimum": 1, "maximum": 5 } })),
                tool("answer", json!({ "content": text("What was done, once the task is completely done") }))
            ] }
        },
        "required": ["note", "thought", "tool_call"]
    })
}

/// A step as the program carries it out, and what the click is for: that finds the thing again in the enlarged picture.
pub fn read(answer: &str) -> Option<(ModelResponse, String)> {
    let (from, to) = (answer.find('{')?, answer.rfind('}')?);
    let v: Value = serde_json::from_str(answer.get(from..=to)?).ok()?;
    let call = &v["tool_call"];
    let num = |k: &str| call[k].as_i64().map(|n| n.clamp(0, 1000) as i32);
    let text = |k: &str| call[k].as_str().unwrap_or_default().trim().to_string();
    let name = call["a_tool_name"].as_str().or_else(|| call["tool_name"].as_str())?;
    let (mut speak, mut done) = (String::new(), false);
    let actions = match name {
        "click" => vec![Action::Click { x: num("x")?, y: num("y")? }],
        "double_click" => vec![Action::DoubleClick { x: num("x")?, y: num("y")? }],
        "right_click" => vec![Action::RightClick { x: num("x")?, y: num("y")? }],
        "write" => {
            let mut all = vec![Action::Click { x: num("x")?, y: num("y")? }];
            if call["clear"].as_bool() == Some(true) {
                // Only the line with the cursor. Ctrl+A would take a whole document with it
                let hold = |key: &str| Action::KeyHold { key: key.into(), ms: 20 };
                all.extend([hold("end"), Action::KeyDown { key: "shift".into() }, hold("home"), Action::KeyUp { key: "shift".into() }]);
            }
            all.push(Action::TypeText { text: call["content"].as_str()?.to_string() });
            if call["press_enter"].as_bool() == Some(true) {
                all.push(Action::KeyPress { key: "enter".into() });
            }
            all
        }
        "hotkey" => {
            let keys: Vec<String> = call["keys"].as_array()?.iter().filter_map(|k| k.as_str()).map(|k| k.trim().to_lowercase()).filter(|k| !k.is_empty()).collect();
            match keys.as_slice() {
                [] => return None,
                [one] => vec![Action::KeyPress { key: one.clone() }],
                _ => vec![Action::Hotkey { keys }],
            }
        }
        "scroll" => vec![Action::Scroll { delta: if text("direction") == "up" { 5 } else { -5 }, x: num("x"), y: num("y") }],
        "drag" => vec![Action::Drag { x1: num("x1")?, y1: num("y1")?, x2: num("x2")?, y2: num("y2")? }],
        "open_app" => vec![Action::OpenApp { app: text("app") }],
        "open_url" => vec![Action::OpenUrl { url: text("url") }],
        "wait" => vec![Action::Wait { ms: call["seconds"].as_u64().unwrap_or(1).clamp(1, 5) * 1000 }],
        "answer" => {
            (speak, done) = (text("content"), true);
            Vec::new()
        }
        _ => return None,
    };
    let said = |k: &str| v[k].as_str().unwrap_or_default().trim().to_string();
    let (note, mut thought) = (said("note"), said("thought"));
    // The program keeps the thoughts, and these facts are needed in later steps
    if !note.is_empty() && !thought.contains(&note) {
        thought = format!("{note}. {thought}");
    }
    Some((ModelResponse { thought, speak, done, actions, urgency: Default::default(), step_done: false, remember: String::new(), raw_json: String::new() }, text("element")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_holo_is_asked_in_holos_way() {
        assert!(is("hf.co/mradermacher/Holo-3.1-4B-GGUF:Q4_K_M") && is("holo3.1:4b"));
        for other in ["qwen3-vl:4b-instruct", "gemma4:e4b-it-qat", "hf.co/x/GUI-Owl-1.5-4B:Q8_0", "ui-tars-1.5-7b", "lfm3-vl", "holo1.5-7b", "hologram:3b"] {
            assert!(!is(other), "{other}");
        }
    }

    #[test]
    fn a_place_is_read() {
        assert_eq!(place(r#"{"x": 940, "y": 12}"#), Some((940, 12)));
        assert_eq!(place(r#"{"x": 1940, "y": 12}"#), None);
        assert_eq!(place("I would click it"), None);
        assert!(not_there(r#"{"visible": false}"#) && !not_there(r#"{"visible": true}"#) && !not_there("no idea"));
        assert!(find_prompt("the save button").ends_with("Your target is:\nthe save button"));
    }

    #[test]
    fn the_tool_is_chosen_before_anything_else() {
        let f = form();
        for tool in f["properties"]["tool_call"]["anyOf"].as_array().unwrap() {
            let names: Vec<&String> = tool["properties"].as_object().unwrap().keys().collect();
            assert!(names.iter().all(|n| *n == "a_tool_name" || n.as_str() > "a_tool_name"), "{names:?}");
        }
        assert!(system(false).contains("a_tool_name") && !system(false).contains("Arabic") && system(true).contains("Arabic"));
    }

    #[test]
    fn a_step_is_read() {
        let (r, what) = read(r#"{"note":"","thought":"The dialog is open","tool_call":{"a_tool_name":"write","clear":false,"content":"Gym ","element":"Name field","press_enter":true,"x":400,"y":265}}"#).unwrap();
        assert_eq!((r.actions.len(), what.as_str(), r.done), (3, "Name field", false));
        assert!(matches!(&r.actions[1], Action::TypeText { text } if text == "Gym "));
        // Replacing takes the line, never the whole document
        let (r, _) = read(r#"{"note":"","thought":"","tool_call":{"a_tool_name":"write","clear":true,"content":"x","element":"","press_enter":false,"x":1,"y":2}}"#).unwrap();
        assert!(r.actions.len() == 6 && !r.actions.iter().any(|a| matches!(a, Action::Hotkey { .. })));
        let (r, _) = read(r#"{"note":"rent 655","thought":"All done","tool_call":{"a_tool_name":"answer","content":"Saved."}}"#).unwrap();
        assert!(r.done && r.actions.is_empty() && r.speak == "Saved." && r.thought == "rent 655. All done");
        assert!(read(r#"{"note":"","thought":"x","tool_call":{"a_tool_name":"scroll","direction":"down","x":5,"y":5}}"#).is_some_and(|r| matches!(r.0.actions[0], Action::Scroll { delta: -5, .. })));
        assert!(read(r#"{"note":"","thought":"cut o"#).is_none() && read("").is_none());
    }

    /// Writes down what is sent, for trying it on made-up pages outside of the program: `SKYRUST_HOLO` is the file.
    #[test]
    #[ignore]
    fn write_down_what_is_sent() {
        std::fs::write(std::env::var("SKYRUST_HOLO").unwrap(), json!({ "system": system(false), "form": form() }).to_string()).unwrap();
    }
}