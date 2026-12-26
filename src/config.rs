use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub ollama_url: String,
    pub model: String,
    pub game_model: String,
    pub web_port: u16,
    pub whisper_port: u16,
    pub whisper_bin: String,
    pub whisper_model: String,
    pub whisper_threads: usize,
    pub piper_bin: String,
    pub piper_model: String,
    pub desktop_width: u32,
    pub desktop_height: u32,
    pub desktop_jpeg_quality: u8,
    pub desktop_step_delay_ms: u64,
    pub game_width: u32,
    pub game_height: u32,
    pub game_jpeg_quality: u8,
    pub game_step_delay_ms: u64,
    pub language: String,
    pub always_listen: bool,
    pub vad_threshold: f32,
    pub vad_silence_ms: u64,
    pub fast_commands: bool,
    pub enable_tts: bool,
    pub enable_overlay: bool,
    pub enable_orb: bool,
    pub overlay_duration_ms: u64,
    pub virtual_cursor: bool,
    pub cursor_speed: String,
    pub target_fps: f32,
    pub frames_per_step: usize,
    pub kv_cache_tokens: u32,
    pub llama_port: u16,
    pub enable_failsafe_corner: bool,
    pub max_steps_per_task: usize,
}

/// The settings we suggest, set by the "automatic settings" button and the mode buttons.
pub mod auto {
    /// Pictures as a part of the screen, in percent, so they fit every screen.
    pub const DESKTOP_PERCENT: u8 = 75;
    pub const GAME_PERCENT: u8 = 60;
    pub const FPS: f32 = 5.0;
    pub const FRAMES: usize = 1;
    pub const KV_CACHE: u32 = 8192;
    pub const MODEL: &str = "qwen3-vl:4b-instruct";
    pub const SMALL_MODEL: &str = "qwen3-vl:2b-instruct";
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ollama_url: "http://127.0.0.1:11434".to_string(),
            model: "qwen3-vl:4b-instruct".to_string(),
            game_model: "qwen3-vl:2b-instruct".to_string(),
            web_port: 7860,
            whisper_port: 8178,
            whisper_bin: "runtime/whisper/whisper-server.exe".to_string(),
            whisper_model: "runtime/whisper/ggml-small-q5_1.bin".to_string(),
            whisper_threads: 8,
            piper_bin: "runtime/piper/piper.exe".to_string(),
            piper_model: "runtime/piper/ar_JO-kareem-medium.onnx".to_string(),
            desktop_width: 1280,
            desktop_height: 720,
            desktop_jpeg_quality: 85,
            desktop_step_delay_ms: 200,
            game_width: 960,
            game_height: 540,
            game_jpeg_quality: 65,
            game_step_delay_ms: 30,
            language: "ar".to_string(),
            always_listen: false,
            vad_threshold: 0.018,
            vad_silence_ms: 1000,
            fast_commands: true,
            enable_tts: true,
            enable_overlay: true,
            enable_orb: true,
            overlay_duration_ms: 8000,
            virtual_cursor: true,
            cursor_speed: "normal".to_string(),
            target_fps: 2.0,
            frames_per_step: 1,
            kv_cache_tokens: crate::llama_rt::DEFAULT_KV_CACHE_TOKENS,
            llama_port: 8081,
            enable_failsafe_corner: true,
            max_steps_per_task: 40,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let mut cfg = Self::load_file();
        crate::prefs::Prefs::load().apply(&mut cfg);
        cfg
    }

    fn load_file() -> Self {
        let candidates = ["config.toml"];
        for p in candidates {
            if Path::new(p).exists() {
                if let Ok(content) = std::fs::read_to_string(p) {
                    match toml::from_str::<Config>(&content) {
                        Ok(cfg) => return cfg,
                        Err(e) => {
                            eprintln!("⚠️ خطأ في قراءة config.toml: {e}. سيتم استخدام الإعدادات الافتراضية.");
                        }
                    }
                }
            }
        }
        Self::default()
    }
}
