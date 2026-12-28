//! Which models work in a way of their own, and what that way is. All of it only counts while such a model is the chosen
//! one. Every size was measured by itself, so a size that was not tried stays with our general form.

use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Own {
    Holo,
    /// GUI-Owl 1.5 4B. Of 22 whole tasks it did 10 in the general form and 18 in this one.
    Owl,
    /// Qwen 3.5 4B. Thinking first made it five times as slow, and worse.
    Qwen35,
    /// Qwen3-VL 4B Instruct. Of 14 whole tasks it did 6 and 7 in the general form and all of them in this one.
    Qwen3Vl,
}

pub fn of(model: &str) -> Option<Own> {
    let m = model.to_ascii_lowercase();
    if crate::holo::is(model) {
        Some(Own::Holo)
    } else if m.contains("gui-owl-1.5-4b") {
        Some(Own::Owl)
    } else if m.contains("qwen3.5:4b") || m.contains("qwen3.5-4b") {
        Some(Own::Qwen35)
    } else if (m.contains("qwen3-vl:4b") || m.contains("qwen3-vl-4b")) && m.contains("instruct") {
        Some(Own::Qwen3Vl)
    } else {
        None
    }
}

/// Whether to think before a step, in the order they are tried.
pub fn thinking(own: Own) -> &'static [bool] {
    if own == Own::Holo { &[true, false] } else { &[false] }
}

/// The form of a step. Without thinking first, the thought became so long that the step itself was cut off.
pub fn form(own: Own) -> Value {
    let mut form = crate::holo::form();
    if own != Own::Holo {
        form["properties"]["thought"]["maxLength"] = json!(260);
        form["properties"]["note"]["maxLength"] = json!(200);
    }
    form
}

/// Also finds a thing in the enlarged picture its own way. In the general form Owl called 24 of 49 things missing that
/// were there, and 3 in this one. Qwen 3.5 does well enough in the general form, and then notices when a thing is missing.
pub fn looks_closer(own: Own) -> bool {
    own != Own::Qwen35
}

/// Pointing as GUI-Owl's maker measures it, word for word. Qwen 3.5 knows the same tool. Both hit 75 of 100 this way.
pub const FIND: &str = include_str!("own_find.txt");

/// Pointing as Qwen3-VL was trained: 76 of 100 targets.
pub fn point_prompt(what: &str) -> String {
    format!(r#"Locate {what}. Output its center as JSON: {{"point_2d": [x, y]}}"#)
}

pub fn point_form() -> Value {
    let on_grid = json!({ "type": "integer", "minimum": 0, "maximum": 1000 });
    json!({ "type": "object", "properties": { "point_2d": { "type": "array", "items": on_grid, "minItems": 2, "maxItems": 2 } }, "required": ["point_2d"] })
}

pub fn point(answer: &str) -> Option<(i32, i32)> {
    let v: Value = serde_json::from_str(answer.trim()).ok()?;
    let at = |i: usize| v["point_2d"][i].as_i64().filter(|n| (0..=1000).contains(n)).map(|n| n as i32);
    Some((at(0)?, at(1)?))
}

/// The place in the answer to `FIND`. `None`: it says the thing is not there, or it says nothing useful.
pub fn place(answer: &str) -> Option<(i32, i32)> {
    let (from, to) = (answer.find('{')?, answer.rfind('}')?);
    let v: Value = serde_json::from_str(answer.get(from..=to)?).ok()?;
    let at = |i: usize| v["arguments"]["coordinate"][i].as_f64().filter(|n| (0.0..=1000.0).contains(n)).map(|n| n.round() as i32);
    if v["arguments"]["action"] == json!("terminate") {
        return None;
    }
    Some((at(0)?, at(1)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_measured_has_a_way_of_its_own() {
        assert_eq!(of("hf.co/mradermacher/Holo-3.1-4B-GGUF:Q4_K_M"), Some(Own::Holo));
        assert_eq!(of("hf.co/mradermacher/GUI-Owl-1.5-4B-Instruct-GGUF:Q4_K_M"), Some(Own::Owl));
        assert_eq!(of("qwen3.5:4b-q4_K_M"), Some(Own::Qwen35));
        assert_eq!(of("qwen3-vl:4b-instruct"), Some(Own::Qwen3Vl));
        for other in ["qwen3-vl:4b", "qwen3-vl:2b-instruct", "qwen3-vl:8b-instruct", "qwen3.5:9b-q4_K_M", "qwen3.5:2b-q8_0", "hf.co/mradermacher/GUI-Owl-1.5-8B-Instruct-GGUF:Q4_K_M", "gemma4:e4b-it-qat", "qwen3.5:14b"] {
            assert_eq!(of(other), None, "{other}");
        }
    }

    #[test]
    fn holo_keeps_its_form() {
        assert_eq!(form(Own::Holo), crate::holo::form());
        assert_eq!(form(Own::Owl)["properties"]["thought"]["maxLength"], json!(260));
    }

    #[test]
    fn a_place_is_read() {
        let say = |args: &str| format!("<tool_call>\n{{\"name\": \"computer_use\", \"arguments\": {args}}}\n</tool_call>");
        assert_eq!(place(&say(r#"{"action": "left_click", "coordinate": [940, 12]}"#)), Some((940, 12)));
        assert_eq!(place(&say(r#"{"action": "left_click", "coordinate": [1940, 12]}"#)), None);
        assert_eq!(place(&say(r#"{"action": "terminate", "status": "failure"}"#)), None);
        assert_eq!(place("I would click it"), None);
        assert_eq!(point(r#"{"point_2d": [940, 12]}"#), Some((940, 12)));
        assert!(point(r#"{"point_2d": [940]}"#).is_none() && point(r#"{"point_2d": [1940, 1]}"#).is_none());
        assert_eq!(point_prompt("the bin"), r#"Locate the bin. Output its center as JSON: {"point_2d": [x, y]}"#);
        assert!(FIND.contains("computer_use") && FIND.contains("infeasible") && !FIND.contains('\r'));
    }
}
