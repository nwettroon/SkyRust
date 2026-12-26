//! The Qwen2.5 family (UI-TARS, Qwen2.5-Omni) points in pixels of the picture it was given, while the
//! rest of the program uses a 0..1000 grid. Read as grid positions, nearly every click missed
//! (3 of 26 test targets for UI-TARS and 4 of 26 for Omni; 24 and 22 after converting).

pub type Size = (u32, u32);

pub fn answers_in_pixels(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    ["ui-tars", "uitars", "qwen2.5-omni", "qwen2.5-vl", "qwen2.5vl"].iter().any(|f| m.contains(f))
}

fn scale(v: f64, from: u32, to: u32) -> i64 {
    (v * to as f64 / from.max(1) as f64).round() as i64
}

/// The number at the start of `s` and its length.
fn number(s: &str) -> Option<(f64, usize)> {
    let n = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
    s[..n].parse().ok().map(|v| (v, n))
}

/// A model's answer with its positions moved onto the 0..1000 grid. Typed text stays untouched.
pub fn to_grid(raw: &str, size: Size) -> String {
    if raw.contains("_box=") {
        return boxes_to_grid(raw, size);
    }
    let axis = |odd: bool| if odd { size.1 } else { size.0 };
    let mut out = String::with_capacity(raw.len());
    let mut key = String::new();
    // For every open bracket: how many commas were seen in it, or None for an object
    let mut open: Vec<Option<usize>> = Vec::new();
    let mut after_colon = false;
    let mut i = 0;
    while let Some(c) = raw[i..].chars().next() {
        if c == '"' {
            let mut end = i + 1;
            let mut escaped = false;
            for ch in raw[i + 1..].chars() {
                end += ch.len_utf8();
                if ch == '"' && !escaped {
                    break;
                }
                escaped = ch == '\\' && !escaped;
            }
            if !after_colon {
                key = raw[i + 1..end].trim_end_matches('"').to_string();
            }
            after_colon = false;
            out.push_str(&raw[i..end]);
            i = end;
            continue;
        }
        if c.is_ascii_digit() {
            if let Some((v, n)) = number(&raw[i..]) {
                let from = match (after_colon, open.last()) {
                    (true, _) if matches!(key.as_str(), "x" | "x1" | "x2") => Some(size.0),
                    (true, _) if matches!(key.as_str(), "y" | "y1" | "y2") => Some(size.1),
                    (false, Some(Some(k))) => Some(axis(k % 2 == 1)),
                    _ => None,
                };
                match from {
                    Some(from) => out.push_str(&scale(v, from, 1000).clamp(0, 1000).to_string()),
                    None => out.push_str(&raw[i..i + n]),
                }
                after_colon = false;
                i += n;
                continue;
            }
        }
        match c {
            ':' => after_colon = true,
            '[' | '{' => {
                open.push((c == '[').then_some(0));
                after_colon = false;
            }
            ']' | '}' => {
                open.pop();
            }
            ',' => {
                if let Some(Some(k)) = open.last_mut() {
                    *k += 1;
                }
                after_colon = false;
            }
            _ => {}
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// UI-TARS: `click(start_box='(790,543)')`
fn boxes_to_grid(raw: &str, size: Size) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(p) = rest.find("_box=") {
        let at = p + "_box=".len();
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'));
        let start = quote.map_or(0, char::len_utf8);
        let end = rest[start..].find(|c| c == '\n' || Some(c) == quote).map_or(rest.len(), |e| start + e);
        out.push_str(&scaled(&rest[..end], |odd| (if odd { size.1 } else { size.0 }, 1000)));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Every number in `s`, x and y in turn, moved from one size to another.
fn scaled(s: &str, by: impl Fn(bool) -> (u32, u32)) -> String {
    let (mut out, mut i, mut odd) = (String::new(), 0, false);
    while let Some(c) = s[i..].chars().next() {
        if let Some((v, n)) = c.is_ascii_digit().then(|| number(&s[i..])).flatten() {
            let (from, to) = by(odd);
            out.push_str(&scale(v, from, to).to_string());
            odd = !odd;
            i += n;
        } else {
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// Positions such as "(927,237)" in text written for the model, in pixels of its picture.
pub fn to_pixels(text: &str, size: Size) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(p) = rest.find('(') {
        out.push_str(&rest[..=p]);
        rest = &rest[p + 1..];
        let end = rest.find(')').unwrap_or(rest.len());
        let inner = &rest[..end];
        let pair = inner.split(',').count() >= 2
            && inner.split(',').take(2).all(|n| n.trim().parse::<u32>().is_ok_and(|n| n <= 1000));
        if pair {
            out.push_str(&scaled(inner, |odd| (1000, if odd { size.1 } else { size.0 })));
        } else {
            out.push_str(inner);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The system prompt, describing pixels instead of the grid.
pub fn prompt(text: &str, (w, h): Size) -> String {
    text.replace(
        "Coordinates use a normalized 0..1000 grid (0,0 = top-left, 1000,1000 = bottom-right).",
        &format!("Coordinates are pixels of the screenshot, which is {w} wide and {h} high (0,0 = top-left, {w},{h} = bottom-right)."),
    )
    .replace("Coordinates are 0..1000.", &format!("Coordinates are pixels of the screenshot, which is {w} wide and {h} high."))
    .replace("\"x\":500,\"y\":500", &format!("\"x\":{},\"y\":{}", w / 2, h / 2))
}

/// The answer form with room for pixels: a limit of 1000 cut "1234" down to "123".
pub fn schema(mut v: serde_json::Value, size: Size) -> serde_json::Value {
    fn walk(v: &mut serde_json::Value, limit: u32, size: Size) {
        match v {
            serde_json::Value::Object(m) => {
                if m.get("maximum").and_then(|n| n.as_u64()) == Some(1000) {
                    m.insert("maximum".into(), limit.into());
                }
                for (k, v) in m.iter_mut() {
                    let limit = match k.as_str() {
                        "x" | "x1" | "x2" => size.0,
                        "y" | "y1" | "y2" => size.1,
                        _ => limit,
                    };
                    walk(v, limit, size);
                }
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(|v| walk(v, limit, size)),
            _ => {}
        }
    }
    walk(&mut v, size.0.max(size.1), size);
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    const S: Size = (1280, 720);

    #[test]
    fn answers_move_onto_the_grid() {
        for (raw, want) in [
            (r#"{"type":"click","x":1234, "y":360}"#, r#"{"type":"click","x":964, "y":500}"#),
            (r#"{"type":"type_text","text":"x: 640, (1,2)"},{"type":"wait","ms":640}"#, r#"{"type":"type_text","text":"x: 640, (1,2)"},{"type":"wait","ms":640}"#),
            (r#"{"points":[[640,360],[1280,720]],"delta":-4}"#, r#"{"points":[[500,500],[1000,1000]],"delta":-4}"#),
            (r#"{"visible":true,"bbox_2d":[0,72,640,720]}"#, r#"{"visible":true,"bbox_2d":[0,100,500,1000]}"#),
            ("Thought: at (790,543)\nAction: click(start_box='(790,543)')", "Thought: at (790,543)\nAction: click(start_box='(617,754)')"),
            (
                "Action: drag(start_box='<|box_start|>(0,0)<|box_end|>', end_box='<|box_start|>(1280,720)<|box_end|>')",
                "Action: drag(start_box='<|box_start|>(0,0)<|box_end|>', end_box='<|box_start|>(1000,1000)<|box_end|>')",
            ),
            (r#"{"text":"قال \"هلا\" 640","x":640"#, r#"{"text":"قال \"هلا\" 640","x":500"#),
        ] {
            assert_eq!(to_grid(raw, S), want);
        }
    }

    #[test]
    fn hints_and_form_use_pixels() {
        assert_eq!(to_pixels("Save (500,1000)\nReport (final) [file] (1000,500)\nscroll(-5)", S), "Save (640,720)\nReport (final) [file] (1280,360)\nscroll(-5)");
        let s = schema(crate::ollama::response_schema(crate::ollama::AgentMode::Desktop), S).to_string();
        assert!(s.contains("\"maximum\":1280") && s.contains("\"maximum\":720") && !s.contains("\"maximum\":1000"));
        let p = prompt(crate::ollama::build_system_prompt(crate::ollama::AgentMode::Desktop, crate::ollama::Language::En), S);
        assert!(p.contains("1280 wide and 720 high") && !p.contains("0..1000"), "{p}");
        let free = prompt(crate::ollama::free_text(crate::ollama::Language::En), S);
        assert!(free.contains("1280 wide and 720 high") && !free.contains("0..1000"), "{free}");
    }

    #[test]
    fn only_the_qwen25_family() {
        for m in ["hf.co/mradermacher/UI-TARS-1.5-7B-GGUF:Q4_K_M", "qwen2.5-omni-7b-q4"] {
            assert!(answers_in_pixels(m));
        }
        for m in ["qwen3-vl:4b-instruct", "lfm3-omni-2b-q8", "gemma4:e4b-it-qat", "ahmadwaqar/smolvlm2-agentic-gui:latest"] {
            assert!(!answers_in_pixels(m));
        }
    }
}
