//! Whether a model can take in a picture before there is a question about it. Some keep it in the usual message, some
//! only when the picture has a message of its own, and that can cost accuracy. Models tried by hand are listed here;
//! any other one is tried once by the program itself, and the outcome is kept in `models.json`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Keeps {
    /// The picture is worked through again with every question.
    No,
    /// It stays, with picture and question in one message as always.
    Same,
    /// It stays if it comes in a message of its own.
    Apart,
}

/// For clicking by eye, and for choosing among the names of the buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fit {
    pub clicks: Keeps,
    pub names: Keeps,
}

const FILE: &str = "models.json";
static FOUND: Mutex<Option<HashMap<String, Fit>>> = Mutex::new(None);

fn found<T>(f: impl FnOnce(&mut HashMap<String, Fit>) -> T) -> T {
    let mut all = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    f(all.get_or_insert_with(|| crate::keep::load(FILE).unwrap_or_default()))
}

/// Measured on 16 requests, usual order against the picture first: Owl 4B 14 and 15, Holo 12 and 14, qwen3-vl 14 and 14,
/// but Owl 8B 12 and 9. Among named buttons the order made no difference.
fn tested(model: &str) -> Option<Fit> {
    let m = model.to_lowercase();
    let has = |names: &[&str]| names.iter().any(|n| m.contains(n));
    let fit = |clicks, names| Some(Fit { clicks, names });
    if has(&["gui-owl-1.5-8b"]) {
        fit(Keeps::No, Keeps::Apart)
    } else if has(&["gui-owl-1.5-4b"]) || crate::holo::is(&m) || m.starts_with("qwen3-vl:2b") || m.starts_with("qwen3-vl:4b") {
        fit(Keeps::Apart, Keeps::Apart)
    } else if crate::own::of(&m) == Some(crate::own::Own::Qwen35) {
        // Ollama works through the picture again every time, 440 ms, in whatever message it came
        fit(Keeps::No, Keeps::No)
    } else if has(&["ui-tars-1.5-7b", "smolvlm2-agentic-gui"]) {
        fit(Keeps::Same, Keeps::No)
    } else {
        None
    }
}

/// `None`: this model has not been tried yet.
pub fn known(model: &str) -> Option<Fit> {
    found(|all| all.get(&model.to_lowercase()).copied()).or_else(|| tested(model))
}

pub fn clicks(model: &str) -> Keeps {
    known(model).map_or(Keeps::No, |f| f.clicks)
}

pub fn names(model: &str) -> Keeps {
    known(model).map_or(Keeps::No, |f| f.names)
}

pub fn save(model: &str, fit: Fit) {
    found(|all| {
        all.insert(model.to_lowercase(), fit);
        if let Ok(s) = serde_json::to_string_pretty(all) {
            crate::keep::save_or_say(FILE, &s);
        }
    });
}

/// A made-up mail program, what is asked of it, and where that is (0..1000).
pub const TASKS: [(&str, [i32; 4]); 10] = [
    ("close this program", [965, 0, 1000, 56]),
    ("make the window go down to the taskbar", [894, 0, 930, 56]),
    ("save the attached menu on my computer", [703, 427, 779, 473]),
    ("tell Anna that I can come", [492, 527, 563, 576]),
    ("write a message to someone", [10, 72, 90, 118]),
    ("send this message on to another person", [165, 72, 233, 118]),
    ("look at the messages that I sent", [0, 203, 156, 245]),
    ("change the options of the program", [0, 935, 156, 985]),
    ("show the message about the electricity bill", [156, 463, 470, 568]),
    ("go to the next message", [934, 947, 988, 987]),
];

/// The made-up screen; every number gives a picture that is new to the model.
pub fn screen(number: u32) -> anyhow::Result<String> {
    use base64::Engine;
    let mut img = image::load_from_memory(include_bytes!("early.png"))?.to_rgb8();
    for y in 600..640 {
        for x in 0..60 {
            img.put_pixel(700 + (number * 7) % 300 + x, y, image::Rgb([(number * 37 % 200) as u8, 120, 140]));
        }
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::Cursor::new(&mut out), 88).encode_image(&img)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tried_models_are_known_and_others_are_not() {
        assert_eq!(clicks("hf.co/mradermacher/Holo-3.1-4B-GGUF:Q4_K_M"), Keeps::Apart);
        assert_eq!(clicks("hf.co/mradermacher/GUI-Owl-1.5-8B-Instruct-GGUF:Q4_K_M"), Keeps::No);
        assert_eq!(names("hf.co/mradermacher/GUI-Owl-1.5-8B-Instruct-GGUF:Q4_K_M"), Keeps::Apart);
        assert_eq!(clicks("hf.co/mradermacher/UI-TARS-1.5-7B-GGUF:Q4_K_M"), Keeps::Same);
        assert_eq!(known("qwen3.5:4b-q4_K_M"), Some(Fit { clicks: Keeps::No, names: Keeps::No }));
        assert_eq!(known("some-new-vl:8b"), None);
        assert_eq!(known("qwen3.5:9b-q4_K_M"), None);
    }

    #[test]
    fn every_test_picture_is_a_new_one() {
        assert_ne!(screen(1).unwrap(), screen(2).unwrap());
    }
}
