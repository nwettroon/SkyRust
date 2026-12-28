//! Choices made in the app window, kept in `settings.json` beside `config.toml` so the commented
//! config file is never rewritten. Whatever is set here wins over `config.toml`.

use crate::config::Config;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

const FILE: &str = "settings.json";
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub model: Option<String>,
    pub game_model: Option<String>,
    pub language: Option<String>,
    pub enable_tts: Option<bool>,
    pub enable_overlay: Option<bool>,
    pub enable_orb: Option<bool>,
    pub virtual_cursor: Option<bool>,
    pub always_listen: Option<bool>,
    pub desktop_res: Option<(u32, u32)>,
    pub game_res: Option<(u32, u32)>,
    /// The picture as a part of the screen, in percent; it comes before the fixed size.
    pub desktop_percent: Option<u8>,
    pub game_percent: Option<u8>,
    pub target_fps: Option<f32>,
    pub frames_per_step: Option<usize>,
    pub kv_cache_tokens: Option<u32>,
    pub use_memory: Option<bool>,
    pub live_alone: Option<bool>,
    /// LFM3-VL finds the place of a click for the live model.
    pub live_helper: Option<bool>,
    pub free_model: Option<bool>,
    pub direct_voice: Option<bool>,
    pub translate: Option<bool>,
    pub eyes: Option<u8>,
    pub rest_look: Option<bool>,
    /// A question before paying, before deleting and before sending.
    pub ask_pay: Option<bool>,
    pub ask_delete: Option<bool>,
    pub ask_send: Option<bool>,
    pub nemotron: Option<bool>,
    pub cohere: Option<bool>,
    /// Replies are spoken by Supertonic.
    pub supertonic: Option<bool>,
    /// "both", "ar" or "en"; without them `language` counts for both.
    pub hear_language: Option<String>,
    pub reply_language: Option<String>,
    pub game_bar: Option<bool>,
    /// Language of the window, "ar" or "en". Asked for at the first start.
    pub ui_language: Option<String>,
    /// The introduction was watched or skipped.
    pub intro_seen: Option<bool>,
}

impl Prefs {
    pub fn load() -> Self {
        crate::keep::load(FILE).unwrap_or_default()
    }

    pub fn apply(self, c: &mut Config) {
        fn set<T>(slot: &mut T, v: Option<T>) {
            if let Some(v) = v {
                *slot = v;
            }
        }
        set(&mut c.model, self.model);
        set(&mut c.game_model, self.game_model);
        set(&mut c.language, self.language);
        set(&mut c.enable_tts, self.enable_tts);
        set(&mut c.enable_overlay, self.enable_overlay);
        set(&mut c.enable_orb, self.enable_orb);
        set(&mut c.virtual_cursor, self.virtual_cursor);
        set(&mut c.always_listen, self.always_listen);
        set(&mut c.target_fps, self.target_fps);
        set(&mut c.frames_per_step, self.frames_per_step);
        set(&mut c.kv_cache_tokens, self.kv_cache_tokens);
        if let Some((w, h)) = self.desktop_res {
            (c.desktop_width, c.desktop_height) = (w, h);
        }
        if let Some((w, h)) = self.game_res {
            (c.game_width, c.game_height) = (w, h);
        }
    }
}

pub fn update(change: impl FnOnce(&mut Prefs)) {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut p = Prefs::load();
    change(&mut p);
    if let Ok(s) = serde_json::to_string_pretty(&p) {
        crate::keep::save_or_say(FILE, &s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_choices_override_config_only_where_set() {
        let p: Prefs = serde_json::from_str(r#"{"model":"a:1","desktop_res":[1600,900]}"#).unwrap();
        let mut c = Config::default();
        let game = c.game_model.clone();
        p.apply(&mut c);
        assert_eq!((c.model.as_str(), c.desktop_width, c.desktop_height), ("a:1", 1600, 900));
        assert_eq!(c.game_model, game);
    }
}
