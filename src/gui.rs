//! Native window drawn entirely in Rust (iced, CPU renderer): no browser engine, and no graphics
//! memory taken from the models. It talks to the same local API the agent already exposes.
//! Every text stands here in Arabic and English, and the whole layout turns around with the language, see `say.rs`.

use crate::appwin::TITLE;
use crate::config::auto;
use crate::intro::{Have, Intro, Now, Part};
use crate::say::{english, is_arabic, shown, t};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    button, column, container, pick_list, progress_bar, scrollable, space, text,
    text_input, toggler, Column, Row,
};
use iced::{font, window, Background, Border, Color, Element, Font, Length, Size, Subscription, Task, Theme};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

pub(crate) const BG: Color = Color::from_rgb(0.043, 0.055, 0.082);
pub(crate) const PANEL: Color = Color::from_rgb(0.071, 0.086, 0.122);
pub(crate) const CARD: Color = Color::from_rgb(0.102, 0.122, 0.169);
pub(crate) const LINE: Color = Color::from_rgb(0.169, 0.200, 0.267);
pub(crate) const TEXT: Color = Color::from_rgb(0.925, 0.941, 0.969);
pub(crate) const MUTED: Color = Color::from_rgb(0.600, 0.651, 0.741);
pub(crate) const ACCENT: Color = Color::from_rgb(0.184, 0.435, 0.922);
/// The accent for small signs on a dark ground, and its ground where something is chosen.
pub(crate) const BRIGHT: Color = Color::from_rgb(0.435, 0.647, 1.0);
pub(crate) const SOFT: Color = Color::from_rgb(0.098, 0.157, 0.286);
pub(crate) const GOOD: Color = Color::from_rgb(0.243, 0.812, 0.573);
pub(crate) const WARN: Color = Color::from_rgb(0.957, 0.725, 0.329);
pub(crate) const DANGER: Color = Color::from_rgb(0.812, 0.239, 0.286);

const FONT: Font = Font::with_name("Segoe UI");
pub(crate) const BOLD: Font = Font { weight: font::Weight::Semibold, ..FONT };
/// Comes with Windows 10 and 11.
const ICONS: Font = Font::with_name("Segoe MDL2 Assets");

const I_CHAT: &str = "\u{E8BD}";
const I_MODEL: &str = "\u{E950}";
const I_SETTINGS: &str = "\u{E713}";
const I_LOG: &str = "\u{E81C}";
const I_SEND: &str = "\u{E724}";
pub(crate) const I_MIC: &str = "\u{E720}";
const I_STOP: &str = "\u{E71A}";
const I_DESKTOP: &str = "\u{E7F4}";
const I_GAME: &str = "\u{E7FC}";
const I_EYE: &str = "\u{E890}";
const I_STAR: &str = "\u{E735}";
pub(crate) const I_CHECK: &str = "\u{E73E}";
pub(crate) const I_DOWNLOAD: &str = "\u{E896}";
const I_AUTO: &str = "\u{E945}";

/// A text in Arabic and English.
type Both = (&'static str, &'static str);

fn say(b: Both) -> &'static str {
    t(b.0, b.1)
}

/// A model offered for download. `CATALOG` goes from the smartest to the weakest, by size and by what we saw here.
struct Offer {
    /// Ollama name, or "live:<id>" for a live model that comes with its own engine.
    id: &'static str,
    name: &'static str,
    /// In GB.
    size: &'static str,
    /// Memory of the graphics card it wants, in GB.
    card: &'static str,
    about: Both,
    /// What to know before downloading.
    note: Both,
}

const CATALOG: &[Offer] = &[
    Offer {
        id: "qwen3.5:9b-q4_K_M",
        name: "Qwen 3.5 9B (Q4)",
        size: "6.1",
        card: "10",
        about: ("الأكبر والأذكى في القائمة، للأسئلة والأوامر المعقدة", "The largest and smartest here, for hard questions and commands"),
        note: ("على كرت 8 جيجا ممكن جزء منه يروح للرام", "On an 8 GB card part of it may go to the RAM"),
    },
    Offer {
        id: "qwen3-vl:8b-instruct",
        name: "Qwen3-VL 8B Instruct",
        size: "5.8",
        card: "10",
        about: ("للأجهزة القوية، وأدق في النصوص الصغيرة", "For strong PCs, better at small text"),
        note: ("بطيء على كرت 8 جيجا", "Slow on an 8 GB card"),
    },
    Offer {
        id: "hf.co/mradermacher/GUI-Owl-1.5-8B-Instruct-GGUF:Q4_K_M",
        name: "GUI-Owl 1.5 8B (Q4)",
        size: "5.4",
        card: "10",
        about: ("الأكبر من موديلات Owl، متدرب على استخدام الكمبيوتر", "The largest Owl model, trained to use a computer"),
        note: ("على كرت 8 جيجا الخطوة تاخذ حوالي 12 ثانية", "A step takes about 12 seconds on an 8 GB card"),
    },
    Offer {
        id: "qwen3.5:4b-q8_0",
        name: "Qwen 3.5 4B (Q8)",
        size: "4.8",
        card: "8",
        about: ("أدق من نسخة Q4", "More exact than the Q4 version"),
        note: ("أبطأ من نسخة Q4 وياخذ ذاكرة أكثر", "Slower than Q4 and takes more memory"),
    },
    Offer {
        id: auto::MODEL,
        name: "Qwen3-VL 4B Instruct",
        size: "3.1",
        card: "6",
        about: ("لأغلب الأجهزة: سريع ودقيق", "Our choice for most PCs: fast and exact"),
        note: ("الأفضل في تجاربنا", "The best one when we tried them"),
    },
    Offer {
        id: "hf.co/mradermacher/GUI-Owl-1.5-4B-Instruct-GGUF:Q8_0",
        name: "GUI-Owl 1.5 4B (Q8)",
        size: "4.4",
        card: "8",
        about: ("متدرب على استخدام الكمبيوتر، أدق من نسخة Q4", "Trained to use a computer, more exact than the Q4 version"),
        note: ("أبطأ من نسخة Q4 وياخذ ذاكرة أكثر", "Slower than Q4 and takes more memory"),
    },
    Offer {
        id: "qwen3.5:4b-q4_K_M",
        name: "Qwen 3.5 4B (Q4)",
        size: "3.1",
        card: "6",
        about: ("وسط بين الذكاء والخفة", "Between smart and light"),
        note: ("دقته في الضغط ما انقاست للحين", "How well it clicks was not measured yet"),
    },
    Offer {
        id: "hf.co/mradermacher/GUI-Owl-1.5-4B-Instruct-GGUF:Q4_K_M",
        name: "GUI-Owl 1.5 4B (Q4)",
        size: "2.7",
        card: "6",
        about: ("متدرب على استخدام الكمبيوتر ويعرف شكل البرامج والمواقع", "Trained to use a computer, knows how programs and websites look"),
        note: ("في تجربتنا كان أبطأ وأقل دقة من Qwen3-VL 4B", "Slower and less exact than Qwen3-VL 4B when we tried it"),
    },
    Offer {
        id: "live:qwen2.5-omni-7b-q4",
        name: "Qwen2.5-Omni 7B",
        size: "5.8",
        card: "12",
        about: ("بث مباشر: يسمع صوتك بدون تحويله لنص ويفهم الفيديو", "Live: hears your voice without turning it into text, understands video"),
        note: ("بطيء على كرت 8 جيجا، حوالي 20 ثانية للخطوة", "Slow on an 8 GB card, about 20 seconds for a step"),
    },
    Offer {
        id: "qwen3.5:2b-q8_0",
        name: "Qwen 3.5 2B (Q8)",
        size: "2.5",
        card: "4",
        about: ("خفيف، وأدق من نسخة Q4", "Light, and more exact than the Q4 version"),
        note: ("أقل ذكاء من نسخ 4B", "Less smart than the 4B models"),
    },
    Offer {
        id: auto::SMALL_MODEL,
        name: "Qwen3-VL 2B Instruct",
        size: "1.8",
        card: "4",
        about: ("للأجهزة الضعيفة: أخف وأسرع", "For weaker PCs: lighter and faster"),
        note: ("أقل دقة من نسخة 4B", "Less exact than the 4B model"),
    },
    Offer {
        id: "qwen3.5:2b-q4_K_M",
        name: "Qwen 3.5 2B (Q4)",
        size: "1.8",
        card: "4",
        about: ("من أخف الموديلات", "One of the lightest models"),
        note: ("ما انجرب للحين", "Not tried yet"),
    },
];

/// The two we recommend, the usual one first.
pub(crate) const SUGGESTED: [&str; 2] = [auto::MODEL, auto::SMALL_MODEL];

/// What else is offered, in the order that was asked for.
fn offers(smart: bool) -> Vec<&'static Offer> {
    let mut l: Vec<&Offer> = CATALOG.iter().filter(|o| !SUGGESTED.contains(&o.id)).collect();
    if !smart {
        let size = |o: &Offer| o.size.parse::<f32>().unwrap_or(99.0);
        // The live one is heavier than its size: it also takes in the sound, with an engine of its own
        l.sort_by(|a, b| a.id.starts_with("live:").cmp(&b.id.starts_with("live:")).then(size(a).total_cmp(&size(b))));
    }
    l
}

/// Place in our recommendation: the suggested ones first, models we do not know last.
fn rank(id: &str) -> usize {
    SUGGESTED.iter().position(|s| *s == id).unwrap_or_else(|| {
        2 + CATALOG.iter().position(|o| o.id == id || o.id.strip_prefix("live:") == Some(id)).unwrap_or(CATALOG.len())
    })
}

fn is_installed(s: &Status, id: &str) -> bool {
    match id.strip_prefix("live:") {
        Some(live) => s.llama_models.iter().any(|m| m.id == live),
        None => s.available_models.iter().any(|m| m == id),
    }
}

/// Size of the picture for the model, in percent of the screen.
const PERCENTS: [u8; 10] = [20, 30, 40, 50, 60, 70, 75, 80, 90, 100];
const FPS: [u32; 7] = [1, 2, 5, 10, 15, 30, 60];
const FRAMES: [u32; 5] = [1, 2, 3, 4, 6];
const KV_CACHE: [(u32, Both); 8] = [
    (0, ("بدون", "Off")),
    (2048, ("2K", "2K")),
    (4096, ("4K", "4K")),
    (8192, ("8K", "8K")),
    (16384, ("16K", "16K")),
    (32768, ("32K", "32K")),
    (65536, ("64K", "64K")),
    (131_072, ("128K", "128K")),
];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Status {
    mode: String,
    hear_language: String,
    reply_language: String,
    game_bar: bool,
    running: bool,
    recording: bool,
    always_listen: bool,
    vad_hearing: bool,
    tts_enabled: bool,
    overlay_enabled: bool,
    orb_enabled: bool,
    virtual_cursor: bool,
    target_fps: f32,
    frames_per_step: u32,
    kv_cache_tokens: u32,
    kv_limit: u32,
    kv_shared: bool,
    /// Megabytes of the loaded model on the card and in all, when it does not fit there.
    kv_over: Option<(u64, u64)>,
    desktop_model: String,
    game_model: String,
    model: String,
    available_models: Vec<String>,
    model_sizes: Vec<u64>,
    desktop_res: [u32; 2],
    game_res: [u32; 2],
    desktop_percent: u8,
    game_percent: u8,
    card_unused: String,
    card_tried: bool,
    ollama_ok: bool,
    whisper_ok: bool,
    piper_ok: bool,
    llama_mode: bool,
    llama_model: String,
    llama_models: Vec<OmniModel>,
    download: Download,
    active_goal: String,
    last_reply: String,
    logs: Vec<LogLine>,
    memories: Vec<Memory>,
    use_memory: bool,
    ways: usize,
    asks: [bool; 3],
    question: Option<(String, String)>,
    newer: Option<String>,
    ready: Option<String>,
    news: Option<crate::update::News>,
    live_alone: bool,
    live_helper: bool,
    free_model: bool,
    translate: bool,
    direct_voice: bool,
    can_direct_voice: bool,
    eyes: u8,
    only: String,
    only_gone: bool,
    programs: Vec<(i64, String)>,
    rest_look: bool,
    early: Vec<u8>,
    nemotron: bool,
    nemotron_ready: bool,
    cohere: bool,
    cohere_ready: bool,
    supertonic: bool,
    supertonic_ready: bool,
}

impl From<crate::agent::StatusSnapshot> for Status {
    fn from(s: crate::agent::StatusSnapshot) -> Self {
        let mode = match s.mode {
            crate::ollama::AgentMode::Desktop => "desktop",
            crate::ollama::AgentMode::Game => "game",
            crate::ollama::AgentMode::Ask => "ask",
        }
        .to_string();
        Self {
            mode,
            hear_language: s.hear_language,
            reply_language: s.reply_language,
            game_bar: s.game_bar,
            running: s.running,
            recording: s.recording,
            always_listen: s.always_listen,
            vad_hearing: s.vad_hearing,
            tts_enabled: s.tts_enabled,
            overlay_enabled: s.overlay_enabled,
            orb_enabled: s.orb_enabled,
            virtual_cursor: s.virtual_cursor,
            target_fps: s.target_fps,
            frames_per_step: s.frames_per_step as u32,
            kv_cache_tokens: s.kv_cache_tokens,
            kv_limit: s.kv_limit,
            kv_shared: s.kv_shared,
            kv_over: s.loaded_models.iter().find(|m| m.name == s.model && !m.fits()).map(|m| (m.size_vram_mb, m.size_mb)),
            desktop_model: s.desktop_model,
            game_model: s.game_model,
            model: s.model,
            available_models: s.available_models,
            model_sizes: s.model_sizes,
            desktop_res: s.desktop_res,
            game_res: s.game_res,
            desktop_percent: s.desktop_percent,
            game_percent: s.game_percent,
            card_unused: s.card_unused,
            card_tried: s.card_tried,
            ollama_ok: s.ollama_ok,
            whisper_ok: s.whisper_ok,
            piper_ok: s.piper_ok,
            llama_mode: s.llama_mode,
            llama_model: s.llama_model,
            llama_models: s
                .llama_models
                .into_iter()
                .map(|m| OmniModel { id: m.id, label: m.label })
                .collect(),
            download: Download {
                active: s.download.active,
                target: s.download.target,
                percent: s.download.percent,
                message: s.download.message,
                error: s.download.error,
                done: s.download.done,
                total: s.download.total,
                speed: s.download.speed,
            },
            active_goal: s.active_goal,
            last_reply: s.last_reply,
            logs: s
                .logs
                .into_iter()
                .map(|l| LogLine { time: l.time, level: l.level, message: l.message })
                .collect(),
            memories: s
                .memories
                .into_iter()
                .map(|m| Memory { id: m.id, text: m.text })
                .collect(),
            use_memory: s.use_memory,
            ways: s.ways,
            asks: s.asks,
            question: s.question,
            newer: s.newer,
            ready: s.ready,
            news: s.news,
            live_alone: s.live_alone,
            live_helper: s.live_helper,
            free_model: s.free_model,
            translate: s.translate,
            direct_voice: s.direct_voice,
            can_direct_voice: s.can_direct_voice,
            eyes: s.eyes,
            only: s.only,
            only_gone: s.only_gone,
            programs: s
                .programs
                .into_iter()
                .map(|(h, n)| (h as i64, n))
                .collect(),
            rest_look: s.rest_look,
            early: s.early,
            nemotron: s.nemotron,
            nemotron_ready: s.nemotron_ready,
            cohere: s.cohere,
            cohere_ready: s.cohere_ready,
            supertonic: s.supertonic,
            supertonic_ready: s.supertonic_ready,
        }
    }
}

impl Status {
    /// Everything stands as the "automatic settings" button sets it.
    fn is_auto(&self) -> bool {
        self.desktop_percent == auto::DESKTOP_PERCENT
            && self.game_percent == auto::GAME_PERCENT
            && self.target_fps == auto::FPS
            && self.frames_per_step == auto::FRAMES as u32
            && self.kv_cache_tokens == auto::KV_CACHE
            && self.hear_language == "en"
            && self.reply_language == "en"
            && self.translate
            && self.tts_enabled
            && self.nemotron
            && !self.cohere
            && self.supertonic
            && self.auto_needs().is_empty()
    }

    /// Everything that a model needs to hear, to understand and to answer, in the order it is downloaded.
    fn parts(&self, model: &str) -> Vec<Part> {
        let mb = |id: &str| CATALOG.iter().find(|o| o.id == id).and_then(|o| o.size.parse::<f32>().ok()).map_or(0, |gb| (gb * 1024.0) as u32);
        let d = &self.download;
        let part = |name: &str, what: Both, mb: u32, target: &str, here: bool| Part {
            name: name.to_string(),
            what: say(what),
            mb,
            state: if here { Have::Here } else if d.active && d.target == target { Have::Coming(d.percent) } else { Have::Missing },
        };
        let label = if model == auto::MODEL { "Qwen3-VL 4B" } else { "Qwen3-VL 2B" };
        vec![
            part("Ollama", ("يشغّل الموديل على جهازك", "Runs the model on your PC"), 1740, "Ollama", self.ollama_ok),
            part(label, ("يفهم أوامرك ويشوف الشاشة", "Understands you and sees the screen"), mb(model), model, is_installed(self, model)),
            part("Whisper + Piper", ("ملفات الصوت الأساسية", "The basic voice files"), 265, "whisper+piper", self.whisper_ok && self.piper_ok),
            part("Nemotron", ("موديل الاستماع", "The model that listens"), 660, "Nemotron", self.nemotron_ready),
            part("Supertonic", ("صوت الرد", "The voice that answers"), 166, "Supertonic", self.supertonic_ready),
        ]
    }

    /// What the button downloads on this PC, with its size in MB.
    fn auto_needs(&self) -> Vec<(&'static str, u32)> {
        let mut l = Vec::new();
        if !(self.whisper_ok && self.piper_ok) {
            l.push(("Whisper + Piper", 265));
        }
        if !self.nemotron_ready {
            l.push(("Nemotron", 660));
        }
        if !self.supertonic_ready {
            l.push(("Supertonic", 166));
        }
        if self.available_models.is_empty() && !self.llama_mode {
            if !self.ollama_ok {
                l.push(("Ollama", 1700));
            }
            let small = crate::card::fitting_model() == auto::SMALL_MODEL;
            l.push(if small { ("Qwen3-VL 2B", 1800) } else { ("Qwen3-VL 4B", 3100) });
        }
        l
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Memory {
    id: u64,
    text: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct OmniModel {
    id: String,
    label: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Download {
    active: bool,
    target: String,
    percent: u8,
    message: String,
    error: Option<String>,
    done: u64,
    total: u64,
    speed: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct LogLine {
    time: String,
    level: String,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Page {
    Commands,
    Models,
    Settings,
    Logs,
}

/// The parts of the settings page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Tab {
    General,
    Voice,
    Screen,
    Memory,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Tick,
    SmartFirst(bool),
    Status(Result<Box<Status>, String>),
    Posted(Result<Value, String>),
    Go(Page),
    Tab(Tab),
    /// The language of the window: English, or Arabic.
    English(bool),
    /// The introduction moves on by one picture.
    Frame,
    Scene(usize),
    /// The model somebody wants at the first start; everything else comes with it.
    Choose(&'static str),
    /// From choosing the model on to the scenes.
    Scenes,
    /// Does the command of a scene for real.
    Try(usize),
    /// Watched or skipped, and where to go then.
    IntroEnd(Option<Page>),
    Intro,
    Input(String),
    ModelInput(String),
    MemoryInput(String),
    MemorySave,
    Send,
    Pull(String),
    UseOmni(String),
    Post(&'static str, Value),
    Close(window::Id),
    /// First press on a delete button: ask before really deleting.
    Confirm(Option<String>),
}

struct App {
    base: String,
    http: reqwest::Client,
    status: Status,
    connected: bool,
    fetching: bool,
    page: Page,
    tab: Tab,
    /// First start: nobody chose a language yet.
    welcome: bool,
    opened: std::time::Instant,
    /// Seconds since the window opened, for what moves on the first page.
    since: f32,
    intro: Option<Intro>,
    /// For the engine, as soon as it answers.
    speak_english: bool,
    input: String,
    model_input: String,
    /// The offered models from the smartest on, else from the lightest.
    smart_first: bool,
    memory_input: String,
    notice: String,
    closing: bool,
    confirm: Option<String>,
}

fn colors() -> Theme {
    let palette = iced::theme::Palette { background: BG, text: TEXT, primary: ACCENT, success: GOOD, warning: WARN, danger: DANGER };
    Theme::custom("SkyRust", palette)
}

pub fn run(port: u16, page: Option<&str>) -> iced::Result {
    let page = match page {
        Some("models") => Page::Models,
        Some("settings") => Page::Settings,
        Some("logs") => Page::Logs,
        _ => Page::Commands,
    };
    let crate::prefs::Prefs { ui_language: chosen, intro_seen, .. } = crate::prefs::Prefs::load();
    crate::say::set_english(chosen.as_deref() == Some("en"));
    let boot = move || {
        let mut app = App::new(port, page);
        app.welcome = chosen.is_none();
        app.intro = (chosen.is_some() && intro_seen != Some(true)).then(Intro::new);
        (app, Task::none())
    };

    iced::application(boot, App::update, App::view)
        .title(TITLE)
        .subscription(App::subscription)
        .theme(|_: &App| colors())
        .default_font(FONT)
        .window(window::Settings {
            size: Size::new(1040.0, 740.0),
            min_size: Some(Size::new(860.0, 560.0)),
            icon: icon(),
            exit_on_close_request: false,
            ..Default::default()
        })
        .run()
}

fn icon() -> Option<window::Icon> {
    let px = image::load_from_memory(include_bytes!("../assets/icon.png")).ok()?.to_rgba8();
    let (w, h) = px.dimensions();
    window::icon::from_rgba(px.into_raw(), w, h).ok()
}

impl App {
    fn new(port: u16, page: Page) -> App {
        App {
            base: format!("http://127.0.0.1:{port}"),
            http: reqwest::Client::builder().no_proxy().build().unwrap_or_default(),
            status: Status::default(),
            connected: false,
            fetching: false,
            page,
            tab: Tab::General,
            welcome: false,
            opened: std::time::Instant::now(),
            since: 0.0,
            intro: None,
            speak_english: false,
            // Lets a debug build show typed Arabic in a screenshot
            input: cfg!(debug_assertions)
                .then(|| std::env::var("SKYRUST_DEMO_INPUT").ok())
                .flatten()
                .unwrap_or_default(),
            model_input: String::new(),
            smart_first: false,
            memory_input: String::new(),
            notice: String::new(),
            closing: false,
            confirm: None,
        }
    }

    fn subscription(&self) -> Subscription<Msg> {
        let poll_ms = if !self.status.running
            && !self.status.download.active
            && self.intro.is_none()
            && !self.welcome
            && crate::appwin::is_minimized()
        {
            1500
        } else {
            400
        };
        let mut all = vec![
            iced::time::every(Duration::from_millis(poll_ms)).map(|_| Msg::Tick),
            window::close_requests().map(Msg::Close),
        ];
        // Only while something moves: the window draws nothing by itself otherwise
        if self.welcome || self.intro.is_some() && !self.status.running {
            all.push(iced::time::every(Duration::from_millis(16)).map(|_| Msg::Frame));
        }
        Subscription::batch(all)
    }

    fn post(&self, path: &'static str, body: Value) -> Task<Msg> {
        let (http, url) = (self.http.clone(), format!("{}{path}", self.base));
        Task::perform(post(http, url, body), Msg::Posted)
    }

    fn fetch(&mut self) -> Task<Msg> {
        if self.fetching {
            return Task::none();
        }
        self.fetching = true;
        // Fast path: when GUI and engine share the same process, read status straight from memory.
        if let Some(st) = crate::agent::shared_state() {
            return Task::perform(
                async move { Ok(Box::new(Status::from(st.status().await))) },
                Msg::Status,
            );
        }
        let req = self
            .http
            .get(format!("{}/api/status", self.base))
            .timeout(Duration::from_secs(5));
        Task::perform(
            async move {
                let r = req.send().await.map_err(|e| e.to_string())?;
                r.json::<Status>().await.map(Box::new).map_err(|e| e.to_string())
            },
            Msg::Status,
        )
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Tick => return self.fetch(),
            Msg::Status(res) => {
                self.fetching = false;
                self.connected = res.is_ok();
                if let Ok(s) = res {
                    self.status = *s;
                }
                if let Some(i) = self.intro.as_mut().filter(|_| self.status.download.active) {
                    i.quiet = std::time::Instant::now();
                }
                if self.connected && std::mem::take(&mut self.speak_english) {
                    return self.post("/api/language", json!({ "language": "en" }));
                }
            }
            Msg::Posted(res) => {
                self.notice = match res {
                    Ok(v) if v["ok"] == json!(false) => {
                        v["error"].as_str().unwrap_or(t("تعذر تنفيذ الطلب.", "That did not work.")).to_string()
                    }
                    Ok(_) => String::new(),
                    Err(e) => format!("{}: {e}", t("تعذر الاتصال بالمحرك", "The engine does not answer")),
                };
                return self.fetch();
            }
            Msg::Go(p) => {
                self.page = p;
                self.notice.clear();
            }
            Msg::Tab(p) => self.tab = p,
            Msg::Frame => {
                self.since = self.opened.elapsed().as_secs_f32();
                if let Some(i) = &mut self.intro {
                    i.frame();
                }
            }
            Msg::Scene(n) => {
                if let Some(i) = &mut self.intro {
                    i.alone = false;
                    i.go(n);
                }
            }
            Msg::Choose(model) => {
                if let Some(i) = &mut self.intro {
                    (i.chosen, i.quiet) = (Some(model), std::time::Instant::now());
                }
                self.notice.clear();
                return self.post("/api/auto", json!({ "model": model }));
            }
            Msg::Scenes => {
                if let Some(i) = &mut self.intro {
                    i.choosing = false;
                    i.go(0);
                }
            }
            Msg::Try(n) => {
                if let Some(i) = &mut self.intro {
                    (i.alone, i.tried) = (false, Some(n));
                }
                return self.post("/api/command", json!({ "text": crate::intro::command(n) }));
            }
            Msg::Intro => self.intro = Some(Intro { choosing: false, ..Intro::new() }),
            Msg::IntroEnd(page) => {
                self.intro = None;
                self.page = page.unwrap_or(Page::Commands);
                crate::prefs::update(|p| p.intro_seen = Some(true));
            }
            Msg::English(on) => {
                crate::say::set_english(on);
                let first = std::mem::take(&mut self.welcome);
                let mut untouched = false;
                crate::prefs::update(|p| {
                    untouched = p.language.is_none() && p.hear_language.is_none() && p.reply_language.is_none();
                    p.ui_language = Some(if on { "en" } else { "ar" }.into());
                });
                // Somebody new who reads English shall not be answered in Arabic
                self.speak_english = first && on && untouched;
                if first {
                    self.intro = Some(Intro::new());
                }
            }
            Msg::Input(s) => self.input = s,
            Msg::ModelInput(s) => self.model_input = s,
            Msg::SmartFirst(on) => self.smart_first = on,
            Msg::MemoryInput(s) => self.memory_input = s,
            Msg::MemorySave => {
                let t = std::mem::take(&mut self.memory_input);
                if !t.trim().is_empty() {
                    return self.post("/api/memory/add", json!({ "text": t }));
                }
            }
            Msg::Send => {
                let t = std::mem::take(&mut self.input);
                if !t.trim().is_empty() {
                    return self.post("/api/command", json!({ "text": t }));
                }
            }
            Msg::Pull(model) => {
                self.model_input.clear();
                return self.post("/api/models/pull", json!({ "model": model }));
            }
            Msg::UseOmni(id) => {
                let (http, base) = (self.http.clone(), self.base.clone());
                self.notice = t("جاري تشغيل البث المباشر، قد يأخذ نصف دقيقة...", "Starting live mode, this can take half a minute...").into();
                return Task::perform(
                    async move {
                        let v = post(http.clone(), format!("{base}/api/llama/model"), json!({ "model": id })).await?;
                        if v["ok"] == json!(false) {
                            return Ok(v);
                        }
                        post(http, format!("{base}/api/llama/toggle"), json!({ "enabled": true })).await
                    },
                    Msg::Posted,
                );
            }
            Msg::Confirm(what) => self.confirm = what,
            Msg::Post(path, body) => {
                self.confirm = None;
                return self.post(path, body);
            }
            Msg::Close(id) => {
                if self.closing {
                    return Task::none();
                }
                self.closing = true;
                // Normally the engine ends the process itself after freeing the models
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_secs(6));
                    crate::update::leave();
                });
                return Task::batch([
                    window::set_mode(id, window::Mode::Hidden),
                    self.post("/api/quit", json!({})),
                ]);
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Msg> {
        if self.welcome {
            return crate::intro::welcome(self.since);
        }
        if let Some(i) = &self.intro {
            let s = &self.status;
            let now = Now {
                connected: self.connected,
                has_model: !s.available_models.is_empty() || s.llama_mode,
                running: s.running,
                goal: &s.active_goal,
                reply: &s.last_reply,
                model: &s.model,
                parts: s.parts(i.chosen.unwrap_or(auto::MODEL)),
                here: SUGGESTED.map(|m| is_installed(s, m)),
                wrong: s.download.error.as_ref().filter(|_| !s.download.active).map_or(self.notice.as_str(), |_| s.download.message.as_str()),
            };
            return crate::intro::view(i, now);
        }
        let page = match self.page {
            Page::Commands => self.commands(),
            Page::Models => self.models(),
            Page::Settings => self.settings(),
            Page::Logs => self.logs(),
        };
        let mut body = Column::new().spacing(16).max_width(900);
        if !self.notice.is_empty() {
            body = body.push(banner(&shown(&clean(&self.notice)), WARN, None));
        }
        if let Some((ar, en)) = &self.status.question {
            let say = |text: &str| Msg::Post("/api/command", json!({ "text": text }));
            body = body.push(
                container(across(vec![
                    line(&shown(&clean(t(ar, en))), 15.0, WARN).into(),
                    solid(t("نعم", "Yes"), ACCENT, Some(say(t("نعم", "yes")))),
                    solid(t("لا", "No"), LINE, Some(say(t("لا", "no")))),
                ]))
                .padding([13, 18])
                .style(|_| filled(CARD, 12.0, true)),
            );
        }
        if let Some(n) = &self.status.news {
            body = body.push(news(n));
        }
        if let Some(v) = &self.status.ready {
            let text = format!("{} {v} {}", t("الإصدار", "Version"), t("جاهز، ويتركب لحاله إذا قفلت التطبيق.", "is ready and installs itself when you close SkyRust."));
            body = body.push(banner(&text, GOOD, Some((t("أعد التشغيل الآن", "Restart now"), Msg::Post("/api/update/restart", json!({}))))));
        }
        if let Some(v) = &self.status.newer {
            let text = format!("{} {v}", t("نزل إصدار جديد من SkyRust:", "A new version of SkyRust is out:"));
            body = body.push(banner(&text, GOOD, Some((t("افتح صفحة التحميل", "Open the download page"), Msg::Post("/api/update/open", json!({}))))));
        }
        let body = container(body.push(page)).padding([26, 30]).center_x(Length::Fill);
        let body = scrollable(body).height(Length::Fill).width(Length::Fill).style(bars);
        let mut sides: Vec<Element<'_, Msg>> = vec![self.sidebar(), body.into()];
        if !english() {
            sides.reverse();
        }
        Row::with_children(sides).height(Length::Fill).into()
    }

    fn sidebar(&self) -> Element<'_, Msg> {
        let s = &self.status;
        let nav = |sign, label, page| {
            let on = self.page == page;
            let label = txt(label, 15.0, if on { TEXT } else { MUTED });
            button(across(vec![glyph(sign, 16.0, if on { BRIGHT } else { MUTED }), if on { label.font(BOLD) } else { label }.into()]))
                .width(Length::Fill)
                .padding([11, 14])
                .style(move |_, st| flat(if on { SOFT } else { PANEL }, st))
                .on_press(Msg::Go(page))
        };
        let part = |label, ok: bool| tight(vec![dot(if ok { GOOD } else { LINE }), txt(label, 13.0, if ok { TEXT } else { MUTED }).into()]);
        let (state, color) = if !self.connected {
            (t("جاري التشغيل...", "Starting..."), WARN)
        } else if s.running {
            (t("ينفذ مهمة", "Working"), BRIGHT)
        } else {
            (t("جاهز", "Ready"), GOOD)
        };
        container(
            column![
                across(vec![logo(40.0), column![bold("SkyRust", 20.0), tight(vec![dot(color), txt(state, 13.0, color).into()])].spacing(1).align_x(start()).into()]),
                space::vertical().height(16),
                nav(I_CHAT, t("الأوامر", "Commands"), Page::Commands),
                nav(I_MODEL, t("الموديلات", "Models"), Page::Models),
                nav(I_SETTINGS, t("الإعدادات", "Settings"), Page::Settings),
                nav(I_LOG, t("السجل", "Log"), Page::Logs),
                space::vertical(),
                container(
                    column![
                        part("Ollama", s.ollama_ok),
                        part(t("سماع الصوت", "Hearing"), s.whisper_ok || s.llama_mode),
                        part(t("النطق", "Speaking"), s.piper_ok || s.llama_mode),
                        part(t("البث المباشر", "Live mode"), s.llama_mode),
                    ]
                    .spacing(7)
                    .width(Length::Fill)
                    .align_x(start())
                )
                .padding([12, 14])
                .style(|_| filled(BG, 10.0, false)),
            ]
            .spacing(5),
        )
        .padding([24, 16])
        .width(220)
        .height(Length::Fill)
        .style(|_| filled(PANEL, 0.0, false))
        .into()
    }

    fn commands(&self) -> Element<'_, Msg> {
        let s = &self.status;
        let choose = || Some((t("اختيار موديل", "Choose a model"), Msg::Go(Page::Models)));
        let mut col = Column::new().spacing(16).push(heading(t("وش تبغى أسوي؟", "What shall I do?")));
        if self.connected && !s.ollama_ok && !s.llama_mode {
            col = col.push(banner(
                t("ما فيه موديل يشتغل للحين. اختر واحد واضغط تحميل، والباقي يتثبت لحاله.", "No model is running yet. Choose one and press Download, the rest installs itself."),
                WARN,
                choose(),
            ));
        } else if self.connected && s.available_models.is_empty() && !s.llama_mode {
            col = col.push(banner(
                t("ما فيه موديل محمّل. حمّل واحد عشان يقدر يشوف الشاشة ويتحكم.", "There is no model yet. Download one so it can see the screen and act."),
                WARN,
                choose(),
            ));
        }
        if let Some(b) = self.card_banner() {
            col = col.push(b);
        }
        if self.connected && !s.whisper_ok && !s.llama_mode {
            col = col.push(banner(
                t("الأوامر الصوتية ما تشتغل للحين: ملفات الصوت غير جاهزة.", "Spoken commands do not work yet: the voice files are missing."),
                MUTED,
                Some((t("تجهيز الصوت", "Set up voice"), Msg::Post("/api/setup/voice", json!({})))),
            ));
        }
        if s.download.active || s.download.error.is_some() {
            col = col.push(self.download_card());
        }

        let input = text_input(t("اكتب الأمر هنا، مثل: افتح يوتيوب", "Type a command, like: open YouTube"), &self.input)
            .on_input(Msg::Input)
            .on_submit(Msg::Send)
            .align_x(start())
            .padding(14)
            .size(16)
            .style(field);
        let mic = if s.recording { t("إرسال التسجيل", "Send recording") } else { t("تكلم", "Speak") };
        let listen = if s.vad_hearing { t("الاستماع المستمر: أسمعك", "Always listening: I hear you") } else { t("الاستماع المستمر", "Always listen") };
        col = col.push(card(
            column![
                across(vec![input.into(), signed(I_SEND, t("إرسال", "Send"), ACCENT, Some(Msg::Send))]),
                across(vec![
                    signed(I_MIC, mic, if s.recording { DANGER } else { CARD }, Some(Msg::Post("/api/ptt/toggle", json!({})))),
                    tight(vec![
                        toggle(s.always_listen, Msg::Post("/api/voice/always-listen", json!({ "enabled": !s.always_listen }))),
                        txt(listen, 14.0, TEXT).into(),
                    ]),
                    space::horizontal().into(),
                    signed(I_STOP, t("إيقاف فوري", "Stop now"), DANGER, s.running.then(|| Msg::Post("/api/stop", json!({})))),
                ]),
            ]
            .spacing(14),
        ));

        if !s.active_goal.is_empty() {
            let mut talk = Column::new().spacing(10).push(bubble(t("أمرك", "You"), &s.active_goal, SOFT));
            if !s.last_reply.is_empty() {
                talk = talk.push(bubble("SkyRust", &s.last_reply, CARD));
            }
            col = col.push(card(talk));
        }

        let mode = |sign, label, about, id: &'static str| {
            let on = s.mode == id;
            button(
                column![
                    tight(vec![glyph(sign, 17.0, if on { BRIGHT } else { MUTED }), bold(label, 15.0).into()]),
                    txt(about, 12.5, MUTED),
                ]
                .spacing(6)
                .width(Length::Fill)
                .align_x(start()),
            )
            .width(Length::Fill)
            .height(84)
            .padding([13, 15])
            .style(move |_, st| edged(flat(if on { SOFT } else { PANEL }, st), if on { ACCENT } else { LINE }))
            .on_press(Msg::Post("/api/mode", json!({ "mode": id, "best": true })))
            .into()
        };
        col = col
            .push(across(vec![
                mode(I_DESKTOP, t("سطح المكتب", "Desktop"), t("يضغط ويكتب في البرامج والمواقع", "Clicks and types in programs and websites"), "desktop"),
                mode(I_GAME, t("ألعاب", "Games"), t("للألعاب ثلاثية الأبعاد مثل ماينكرافت", "For 3D games like Minecraft"), "game"),
                mode(I_EYE, t("أسئلة فقط", "Questions only"), t("يجاوبك عن الشاشة بدون ما يضغط شي", "Answers about the screen, clicks nothing"), "ask"),
            ]))
            .push(small(t(
                "اختيار سطح المكتب أو الألعاب يرجّع الموديل المقترح وإعدادات الصورة التلقائية.",
                "Choosing Desktop or Games goes back to the suggested model and the automatic picture settings.",
            )))
            .push(group(None, vec![
                self.works_on(),
                option(
                    t("قائمة الأوامر الجاهزة", "Ready-made commands"),
                    if s.free_model {
                        t("مطفية: الموديل يفكر لحاله. أبطأ، وغلطه أكثر.", "Off: the model decides everything by itself. Slower, with more mistakes.")
                    } else {
                        t("شغالة: الأوامر المعروفة تتنفذ على طول. طفّها إذا تبغى تختبر الموديل لحاله.", "On: known commands are done at once. Turn it off to try the model alone.")
                    },
                    toggle(!s.free_model, Msg::Post("/api/free", json!({}))),
                ),
            ]));

        let using = if s.llama_mode { &s.llama_model } else { &s.model };
        let key = |k, what| tight(vec![container(txt(k, 12.0, TEXT)).padding([2, 8]).style(|_| filled(CARD, 5.0, true)).into(), txt(what, 13.0, MUTED).into()]);
        col.push(across(vec![
            key("F8", t("اضغط وتكلم", "hold and speak")),
            key("F9", t("إيقاف", "stop")),
            key("F10", t("تبديل الوضع", "change mode")),
            space::horizontal().into(),
            txt(&format!("{}: {}", t("الموديل", "Model"), short_name(using)), 13.0, MUTED).into(),
        ]))
        .push(small(t("النافذة تنزل لشريط المهام وقت التنفيذ عشان ما تغطي الشاشة.", "The window goes down to the taskbar while it works, so it does not cover the screen.")))
        .into()
    }

    /// The whole computer or one open program, like sharing a screen.
    fn works_on(&self) -> Element<'_, Msg> {
        let all = t("الجهاز كامل", "The whole computer");
        let s = &self.status;
        let names: Vec<String> = std::iter::once(all.to_string()).chain(s.programs.iter().map(|p| p.1.clone())).collect();
        let programs = s.programs.clone();
        let list = picker(names, if s.only.is_empty() { all.to_string() } else { s.only.clone() }, move |picked| {
            let window = programs.iter().find(|p| p.1 == picked).map_or(0, |p| p.0);
            Msg::Post("/api/only", json!({ "window": window }))
        });
        let about = if s.only_gone {
            t("هذا التطبيق مقفل. اختر غيره أو «الجهاز كامل».", "This program is closed. Choose another one or the whole computer.")
        } else if s.only.is_empty() {
            t("يشوف الشاشة كلها ويستخدم كل البرامج. تقدر تختار برنامج واحد من المفتوحة.", "Sees the whole screen and uses every program. You can choose one that is open.")
        } else {
            t("يشوف هذا البرنامج بس ويشتغل فيه، والباقي ما يلمسه.", "Sees and uses this program only, and leaves the rest alone.")
        };
        option_colored(t("يشتغل على", "Works on"), about, if s.only_gone { WARN } else { MUTED }, list)
    }

    /// A delete button that needs a second press on another button.
    fn delete(&self, label: &str, key: String, path: &'static str, body: Value) -> Vec<Element<'_, Msg>> {
        if self.confirm.as_deref() == Some(key.as_str()) {
            vec![
                solid(t("متأكد؟ احذف", "Sure? Delete"), DANGER, Some(Msg::Post(path, body))),
                solid(t("تراجع", "Back"), LINE, Some(Msg::Confirm(None))),
            ]
        } else {
            vec![solid(label, LINE, Some(Msg::Confirm(Some(key))))]
        }
    }

    /// The model sits in the RAM although this PC has a graphics card.
    fn card_banner(&self) -> Option<Element<'_, Msg>> {
        let s = &self.status;
        if !self.connected || s.card_unused.is_empty() || s.llama_mode {
            return None;
        }
        let card = &s.card_unused;
        let (text, action) = if s.card_tried {
            let text = if english() {
                format!("The model still runs on the processor and RAM. Update the driver of the graphics card ({card}) and Ollama, then restart the computer.")
            } else {
                format!("الموديل لسا على المعالج والرام. حدّث تعريف كرت الشاشة ({card}) وحدّث Ollama، وبعدها أعد تشغيل الجهاز.")
            };
            (text, None)
        } else {
            let text = if english() {
                format!("The model runs on the processor and RAM instead of the graphics card ({card}), so it is slow. This restarts Ollama to use the card.")
            } else {
                format!("الموديل يشتغل على المعالج والرام بدل كرت الشاشة ({card})، عشان كذا بطيء. الزر يعيد تشغيل Ollama ويخليه يستخدم الكرت.")
            };
            (text, Some((t("شغّله على الكرت", "Run it on the card"), Msg::Post("/api/ollama/card", json!({})))))
        };
        Some(banner(&text, WARN, action))
    }

    /// Its size, and what it wants from the graphics card.
    fn facts(o: &Offer) -> String {
        if english() {
            format!("{} GB  •  {} GB graphics card", o.size, o.card)
        } else {
            format!("{} جيجا  •  كرت شاشة {} جيجا", o.size, o.card)
        }
    }

    fn suggested(&self, o: &'static Offer) -> Element<'_, Msg> {
        let s = &self.status;
        let badge = container(tight(vec![glyph(I_STAR, 11.0, BRIGHT), txt(t("مقترح", "Suggested"), 12.0, BRIGHT).into()]))
            .padding([3, 10])
            .style(|_| filled(SOFT, 20.0, false));
        let end: Element<'_, Msg> = if s.download.active && s.download.target == o.id {
            self.progress()
        } else if is_installed(s, o.id) {
            container(tight(vec![glyph(I_CHECK, 13.0, GOOD), txt(t("محمّل على جهازك", "On your computer"), 14.0, GOOD).into()])).padding([9, 0]).into()
        } else {
            signed(I_DOWNLOAD, t("تحميل", "Download"), ACCENT, (self.connected && !s.download.active).then(|| Msg::Pull(o.id.to_string())))
        };
        container(
            column![
                badge,
                bold(o.name, 17.0),
                txt(&Self::facts(o), 13.0, MUTED),
                txt(say(o.about), 14.0, TEXT),
                txt(say(o.note), 12.5, MUTED),
                space::vertical().height(2),
                end,
            ]
            .spacing(7)
            .width(Length::Fill)
            .align_x(start()),
        )
        .padding(18)
        .width(Length::Fill)
        .style(|_| container::Style { border: Border { color: ACCENT, width: 1.0, radius: 14.0.into() }, ..filled(PANEL, 14.0, true) })
        .into()
    }

    fn models(&self) -> Element<'_, Msg> {
        let s = &self.status;
        let busy = s.download.active;
        let mut col = Column::new().spacing(16).push(heading(t("الموديلات", "Models")));
        if let Some(b) = self.card_banner() {
            col = col.push(b);
        }
        if self.connected && !s.ollama_ok {
            col = col.push(card(
                column![
                    line(t("محرك Ollama غير شغال", "Ollama is not running"), 16.0, WARN),
                    small(t(
                        "هو اللي يشغل الموديلات على جهازك. اضغط تحميل على أي موديل تحت، وإذا كان ناقص يتثبت لحاله (1.7 جيجا مرة واحدة).",
                        "It runs the models on your computer. Press Download on any model below: if Ollama is missing it is installed first (1.7 GB, once).",
                    )),
                    across(vec![
                        solid(t("تشغيل", "Start"), ACCENT, Some(Msg::Post("/api/ollama/retry", json!({})))),
                        solid(t("تثبيت Ollama", "Install Ollama"), LINE, (!busy).then(|| Msg::Post("/api/setup/ollama", json!({})))),
                    ]),
                ]
                .spacing(10),
            ));
        }
        if busy && !SUGGESTED.contains(&s.download.target.as_str()) || s.download.error.is_some() {
            col = col.push(self.download_card());
        }
        col = col.push(across(SUGGESTED.iter().filter_map(|id| CATALOG.iter().find(|o| o.id == *id)).map(|o| self.suggested(o)).collect()));

        let mut mine = Column::new().spacing(8).push(title(t("المحمّلة على جهازك", "On your computer")));
        if s.available_models.is_empty() && s.llama_models.is_empty() {
            mine = mine.push(small(t("ما فيه موديلات للحين.", "No models yet.")));
        }
        let mut order: Vec<(usize, &String)> = s.available_models.iter().enumerate().collect();
        order.sort_by_key(|(_, m)| rank(m));
        for (i, m) in order {
            let size = s.model_sizes.get(i).map(|b| amount(*b)).unwrap_or_default();
            let assign = |label, role: &'static str, on: bool| (label, on, Msg::Post("/api/model/assign", json!({ "model": m, "role": role })));
            let mut buttons = vec![segments(vec![
                assign(t("سطح المكتب", "Desktop"), "desktop", !s.llama_mode && *m == s.desktop_model),
                assign(t("الألعاب", "Games"), "game", !s.llama_mode && *m == s.game_model),
            ])];
            buttons.extend(self.delete(t("حذف", "Delete"), m.clone(), "/api/models/delete", json!({ "model": m })));
            let mark = match s.early.get(i) {
                Some(1) => Some((GOOD, t("يحلل الشاشة قبل أمرك", "Looks at the screen before your command"))),
                Some(2) => Some((BRIGHT, t("يحلل الشاشة بعد أمرك", "Looks at the screen after your command"))),
                Some(0) => Some((MUTED, t("ينفحص أول ما تختاره", "Checked when you choose it"))),
                _ => None,
            };
            mine = mine.push(item_marked(short_name(m), size, mark, buttons));
        }
        if s.llama_models.iter().any(|m| m.id.starts_with("lfm3")) {
            mine = mine.push(option(
                t("تشغيل LFM لحاله", "Run LFM alone"),
                t("ياخذ ذاكرة أقل بكثير، لكنه يفهم الأوامر أقل. تغييره يعيد تشغيل البث.", "Takes far less memory, but understands commands less well. Restarts live mode."),
                toggle(s.live_alone, Msg::Post("/api/llama/alone", json!({}))),
            ));
            if (s.live_alone || s.direct_voice) && s.available_models.iter().any(|m| m.to_lowercase().contains("lfm3-vl")) {
                mine = mine.push(option(
                    t("LFM3-VL يساعده في الضغط", "LFM3-VL helps it to click"),
                    t("موديل ثاني يحدد مكان الضغط على الشاشة، وياخذ 1.5 جيجا من الكرت. طفه عشان يشتغل LFM3-Omni لحاله، لكن ضغطه يصير أقل دقة.", "A second model that finds the place to click; it takes 1.5 GB of the graphics card. Switch it off to run LFM3-Omni entirely alone, but its clicks are less exact."),
                    toggle(s.live_helper, Msg::Post("/api/llama/helper", json!({}))),
                ));
            }
        }
        for m in &s.llama_models {
            let on = s.llama_mode && m.id == s.llama_model;
            let mut buttons = vec![choice(
                if on { t("إيقاف البث", "Stop live mode") } else { t("تشغيل البث", "Start live mode") },
                on,
                if on {
                    Msg::Post("/api/llama/toggle", json!({ "enabled": false }))
                } else {
                    Msg::UseOmni(m.id.clone())
                },
            )];
            // The other live models belong to Ollama and are deleted in its list above
            if m.id.starts_with("lfm3") {
                let id = format!("live:{}", m.id);
                buttons.extend(self.delete(t("حذف", "Delete"), id.clone(), "/api/models/delete", json!({ "model": id })));
            }
            mine = mine.push(item(clean(&m.label), t("بث مباشر: يسمع صوتك بدون تحويله لنص", "Live: hears your voice without turning it into text").into(), buttons));
        }
        col = col.push(card(mine));

        // A missing Ollama is installed first by the same press
        let can_pull = self.connected && !busy;
        let smart = self.smart_first;
        let mut shop = Column::new().spacing(8).push(across(vec![
            title(t("موديلات ثانية", "More models")),
            segments(vec![(t("الأخف أول", "Lightest first"), !smart, Msg::SmartFirst(false)), (t("الأذكى أول", "Smartest first"), smart, Msg::SmartFirst(true))]),
        ]));
        for o in offers(smart).into_iter().filter(|o| !is_installed(s, o.id)) {
            let about = Column::new()
                .spacing(3)
                .width(Length::Fill)
                .push(line(o.name, 15.0, TEXT))
                .push(line(&Self::facts(o), 12.5, MUTED))
                .push(line(say(o.about), 13.0, TEXT))
                .push(line(say(o.note), 12.5, WARN));
            let entry = if busy && s.download.target == o.id {
                about.push(self.progress()).into()
            } else {
                across(vec![about.into(), signed(I_DOWNLOAD, t("تحميل", "Download"), LINE, can_pull.then(|| Msg::Pull(o.id.to_string())))])
            };
            shop = shop.push(container(entry).padding([12, 16]).style(|_| filled(CARD, 10.0, false)));
        }
        let custom = self.model_input.trim();
        let pull = (can_pull && !custom.is_empty()).then(|| Msg::Pull(custom.to_string()));
        shop = shop
            .push(small(t("أو اكتب اسم أي موديل يدعم الصور من ollama.com", "Or type the name of any model from ollama.com that can see pictures")))
            .push(across(vec![
                text_input("qwen3-vl:4b-instruct", &self.model_input)
                    .on_input(Msg::ModelInput)
                    .on_submit_maybe(pull.clone())
                    .padding(11)
                    .size(15)
                    .style(field)
                    .into(),
                signed(I_DOWNLOAD, t("تحميل", "Download"), LINE, pull),
            ]));
        col.push(card(shop)).into()
    }

    fn download_card(&self) -> Element<'_, Msg> {
        let d = &self.status.download;
        let color = if d.error.is_some() { WARN } else { TEXT };
        let mut c = Column::new().spacing(8).push(line(&shown(&clean(&d.message)), 15.0, color));
        if d.active {
            c = c.push(small(&short_name(&d.target))).push(self.progress());
        }
        card(c)
    }

    /// The bar with "42%", how much of it is here, how fast and how long still.
    fn progress(&self) -> Element<'_, Msg> {
        let d = &self.status.download;
        let mut c = Column::new().spacing(6).push(across(vec![
            bold(&format!("{}%", d.percent), 17.0).into(),
            container(progress_bar(0.0..=100.0, d.percent as f32).girth(8)).width(Length::Fill).into(),
        ]));
        if d.total > 0 {
            let of = t("من", "of");
            let mut says = format!("{} {of} {}", amount(d.done), amount(d.total));
            if d.speed > 0 && d.done < d.total {
                let (speed, rest) = (amount(d.speed), left((d.total - d.done) / d.speed));
                says += &if english() { format!("  •  {speed}/s  •  {rest} left") } else { format!("  •  {speed} في الثانية  •  باقي {rest}") };
            }
            c = c.push(small(&says));
        }
        c.into()
    }

    /// One press for all the settings we suggest.
    fn auto_card(&self) -> Element<'_, Msg> {
        let s = &self.status;
        let done = s.is_auto();
        let needs = s.auto_needs();
        let mut about = Column::new().spacing(4).width(Length::Fill).push(title(t("الإعدادات التلقائية", "Automatic settings")))
            .push(small(t("ضغطة وحدة تضبط الصورة والسرعة والصوت.", "One press sets the picture, the speed and the voice.")))
            .push(small(t("الصوت: يسمع ويرد بالإنجليزي، ويترجم العربي.", "Voice: hears and answers in English, translates Arabic.")));
        if self.connected && !needs.is_empty() && !s.download.active {
            let names: Vec<&str> = needs.iter().map(|n| n.0).collect();
            let size = amount(needs.iter().map(|n| n.1 as u64).sum::<u64>() << 20);
            let text = if english() {
                format!("Downloads what is missing ({size}): {}", names.join(", "))
            } else {
                format!("ويحمّل الناقص ({size}): {}", names.join("، "))
            };
            about = about.push(line(&text, 13.0, WARN));
        }
        let end = if done {
            tight(vec![glyph(I_CHECK, 13.0, GOOD), txt(t("مضبوطة", "Set"), 14.0, GOOD).into()])
        } else {
            signed(I_AUTO, t("اضبطها لي", "Set them for me"), ACCENT, (self.connected && !s.download.active).then(|| Msg::Post("/api/auto", json!({}))))
        };
        container(across(vec![about.into(), end]))
            .padding(18)
            .width(Length::Fill)
            .style(|_| filled(SOFT, 14.0, false))
            .into()
    }

    fn settings(&self) -> Element<'_, Msg> {
        let s = &self.status;
        let mut col = Column::new().spacing(16).push(heading(t("الإعدادات", "Settings"))).push(self.auto_card());
        if s.download.active || s.download.error.is_some() {
            col = col.push(self.download_card());
        }
        let tab = |label, tab| (label, self.tab == tab, Msg::Tab(tab));
        let tabs = segments(vec![
            tab(t("عام", "General"), Tab::General),
            tab(t("الصوت", "Voice"), Tab::Voice),
            tab(t("الشاشة والسرعة", "Screen and speed"), Tab::Screen),
            tab(t("الذاكرة", "Memory"), Tab::Memory),
        ]);
        let part = match self.tab {
            Tab::General => self.general(),
            Tab::Voice => self.voice(),
            Tab::Screen => self.screen(),
            Tab::Memory => self.memory(),
        };
        col.push(across(vec![tabs])).push(part).into()
    }

    fn general(&self) -> Element<'_, Msg> {
        let s = &self.status;
        let switch = |on, path: &'static str| toggle(on, Msg::Post(path, json!({})));
        let asks = |i: usize, what: &'static str| toggle(s.asks[i], Msg::Post("/api/ask-danger", json!({ "what": what })));
        let first = group(None, vec![
            option(
                t("لغة التطبيق", "App language"),
                t("لغة الأزرار والنصوص. لغة السماع والرد من صفحة الصوت.", "The language of buttons and texts. What it hears and answers is set under Voice."),
                segments(vec![("العربية", !english(), Msg::English(false)), ("English", english(), Msg::English(true))]),
            ),
            option(
                t("الرد كنص عائم", "Floating text"),
                t("يظهر الرد فوق أي برنامج.", "Shows the reply above any program."),
                switch(s.overlay_enabled, "/api/overlay/toggle"),
            ),
            option(
                t("شريط عائم صغير", "Small floating bar"),
                t("يظهر أعلى الشاشة لما تصغّر النافذة.", "Appears at the top of the screen when the window is minimised."),
                switch(s.orb_enabled, "/api/orb/toggle"),
            ),
            option(
                t("الشريط فوق ماينكرافت", "Bar above Minecraft"),
                t("يحول اللعبة من ملء الشاشة إلى نافذة بدون حدود.", "Turns the game from full screen into a window without borders."),
                switch(s.game_bar, "/api/game-bar"),
            ),
            option(
                t("مؤشر ثاني مستقل", "Second pointer"),
                t("يضغط بمؤشره الخاص ويترك لك الماوس.", "Clicks with a pointer of its own and leaves you the mouse."),
                switch(s.virtual_cursor, "/api/cursor/toggle"),
            ),
            option(
                t("المقدمة", "Introduction"),
                t("تجارب متحركة للأوامر اللي يقدر يسويها.", "Moving examples of what it can do."),
                solid(t("عرضها", "Show it"), LINE, Some(Msg::Intro)),
            ),
        ]);
        let approve = group(Some(t("متى يطلب موافقتك", "When it asks you first")), vec![
            option(
                t("قبل الدفع والشراء", "Before paying and buying"),
                t("تجاوب بزر الشريط أو بالصوت: نعم أو لا.", "Answer on the bar or by voice: yes or no."),
                asks(0, "pay"),
            ),
            option(t("قبل الحذف", "Before deleting"), t("ملفات ورسايل وبرامج، وأي زر حذف.", "Files, messages, programs, and any delete button."), asks(1, "delete")),
            option(
                t("قبل الإرسال والنشر", "Before sending and posting"),
                t("إذا طفيته يرسل على طول. ويسألك بس إذا ما تأكد إن المحادثة هي الصح.", "When off, it sends at once. It still asks when it is not sure that the chat is the right one."),
                asks(2, "send"),
            ),
        ]);
        column![first, approve].spacing(16).into()
    }

    fn voice(&self) -> Element<'_, Msg> {
        let s = &self.status;
        let langs = |now: &str, path: &'static str| {
            let one = |label, id: &'static str| (label, now == id, Msg::Post(path, json!({ "who": id })));
            segments(vec![one(t("الاثنين", "Both"), "both"), one(t("عربي", "Arabic"), "ar"), one(t("إنجليزي", "English"), "en")])
        };
        let english_only = s.hear_language == "en";
        let now = if s.cohere { "cohere" } else if s.nemotron && english_only { "nemotron" } else { "whisper" };
        let with_size = |name: &'static str, ready: bool, size: Both| if ready { name.to_string() } else { format!("{name} ({})", say(size)) };
        let (nemotron, cohere, supertonic) = (
            with_size("Nemotron", s.nemotron_ready, ("660 ميجا", "660 MB")),
            with_size("Cohere", s.cohere_ready, ("1.6 جيجا", "1.6 GB")),
            with_size("Supertonic", s.supertonic_ready, ("166 ميجا", "166 MB")),
        );
        let ears = |label, who: &'static str| (label, now == who, Msg::Post("/api/ears", json!({ "who": who })));
        let mut who = vec![ears("Whisper", "whisper")];
        if english_only {
            who.push(ears(nemotron.as_str(), "nemotron"));
        }
        who.push(ears(cohere.as_str(), "cohere"));
        let mut hears = vec![
            option(
                t("لغة السماع", "It listens for"),
                if english_only {
                    t("لو تكلمت عربي ما راح يفهمك.", "It will not understand Arabic speech.")
                } else {
                    t("للعربي الأفضل تختار Cohere تحت.", "For Arabic, Cohere below is the best choice.")
                },
                langs(&s.hear_language, "/api/language/hear"),
            ),
            option(
                t("مين يسمعك", "Who listens"),
                match now {
                    "nemotron" => t("إنجليزي بس، والأسرع. ياخذ 700 ميجا من الرام.", "English only, and the fastest. Takes 700 MB of RAM."),
                    "cohere" => t("يفهم العربي واللهجات. ياخذ حوالي 2 جيجا من الرام.", "Understands Arabic and its dialects. Takes about 2 GB of RAM."),
                    _ => t("الأساسي، يفهم اللغتين.", "The standard one, understands both languages."),
                },
                segments(who),
            ),
            option(
                t("ترجم كلامي العربي للإنجليزي", "Translate my Arabic into English"),
                t("الموديل يوصله الإنجليزي بس. تزيد جزء من الثانية.", "The model gets English only. Adds part of a second."),
                toggle(s.translate, Msg::Post("/api/translate", json!({}))),
            ),
        ];
        if s.can_direct_voice {
            hears.push(option(
                t("صوت مباشر بدون تحويل لنص", "Direct voice, without text"),
                t("موديل البث يسمع وينفذ لحاله. فهمه للأوامر أقل.", "The live model hears and acts by itself. It understands commands less well."),
                toggle(s.direct_voice, Msg::Post("/api/voice/direct", json!({}))),
            ));
        }
        let speaks = |label, on: bool| (label, on == s.supertonic, Msg::Post("/api/voice/supertonic", json!({ "on": on })));
        let answers = vec![
            option(t("الرد بالصوت", "Spoken replies"), "", toggle(s.tts_enabled, Msg::Post("/api/tts/toggle", json!({})))),
            option(t("لغة الرد", "It answers in"), "", langs(&s.reply_language, "/api/language/reply")),
            option(
                t("صوت الرد", "Voice"),
                t("Supertonic عربي وإنجليزي، ويشتغل على المعالج.", "Supertonic speaks Arabic and English and runs on the processor."),
                segments(vec![speaks(t("العادي", "Standard"), false), speaks(supertonic.as_str(), true)]),
            ),
        ];
        let mut col = Column::new().spacing(16);
        if self.connected && !(s.whisper_ok && s.piper_ok) && !s.download.active {
            col = col.push(banner(
                t("ملفات الصوت غير جاهزة على هذا الجهاز (265 ميجا).", "The voice files are not on this computer yet (265 MB)."),
                WARN,
                Some((t("تحميل", "Download"), Msg::Post("/api/setup/voice", json!({})))),
            ));
        }
        col.push(group(Some(t("السماع", "Listening")), hears)).push(group(Some(t("الرد", "Replies")), answers)).into()
    }

    fn screen(&self) -> Element<'_, Msg> {
        let s = &self.status;
        let res = |target: &'static str, percent: u8, cur: [u32; 2]| {
            let (sw, sh) = crate::screen::screen_size();
            let label = move |p: u8| format!("{p}%   {} × {}", (sw * p as i32 + 50) / 100, (sh * p as i32 + 50) / 100);
            picker(
                PERCENTS.map(label).to_vec(),
                // Somebody who chose a fixed size before keeps it until they pick a percentage
                if percent > 0 { label(percent) } else { format!("{} × {}", cur[0], cur[1]) },
                move |picked| {
                    let p = PERCENTS.into_iter().find(|p| label(*p) == picked).unwrap_or(50);
                    Msg::Post("/api/resolution", json!({ "percent": p, "target": target }))
                },
            )
        };
        let fps = FPS.map(|f| {
            let body = json!({ "target_fps": f, "frames_per_step": s.frames_per_step.max(1) });
            (f.to_string(), s.target_fps.round() as u32 == f, Msg::Post("/api/fps", body))
        });
        let frames = FRAMES.map(|n| {
            let body = json!({ "target_fps": s.target_fps, "frames_per_step": n });
            (n.to_string(), s.frames_per_step == n, Msg::Post("/api/fps", body))
        });
        let kv = KV_CACHE.map(|(n, label)| (say(label), s.kv_cache_tokens == n, Msg::Post("/api/kv-cache", json!({ "tokens": n }))));
        let eyes = |label, id: u8| (label, s.eyes == id, Msg::Post("/api/eyes", json!({ "eyes": id })));
        let about = [
            t("ياخذ أسماء الأزرار من ويندوز مع الصورة. هذا الأفضل.", "Takes the names of buttons from Windows, with the picture. The best choice."),
            t("بدون صورة عند الضغط: أسرع، بس ما يلقى الشي اللي ما له اسم.", "Clicks without a picture: faster, but misses things without a name."),
            t("الموديل يقرر من الصورة وين يضغط. أبطأ، وقراءته للعربي ضعيفة.", "The model finds the place in the picture. Slower, and weak at reading Arabic."),
        ];
        column![
            group(Some(t("الصورة والسرعة", "Picture and speed")), vec![
                option(
                    t("صورة سطح المكتب", "Desktop picture"),
                    t("نسبة من شاشتك. أعلى يعني أدق في الأزرار الصغيرة وأبطأ.", "Part of your screen. More is better with small buttons, and slower."),
                    res("desktop", s.desktop_percent, s.desktop_res),
                ),
                option(
                    t("صورة الألعاب", "Game picture"),
                    t("فوق 1920×1080 ما تزيد، لأن Ollama يصغرها بنفسه.", "Above 1920×1080 nothing is gained, Ollama makes it smaller itself."),
                    res("game", s.game_percent, s.game_res),
                ),
                option(
                    t("سرعة تصوير الشاشة", "Screen pictures"),
                    t("كم إطار في الثانية.", "How many in a second."),
                    segments(fps.iter().map(|f| (f.0.as_str(), f.1, f.2.clone())).collect()),
                ),
                option(
                    t("عدد الصور في كل قرار", "Pictures for one decision"),
                    t("أكثر يعني يلاحظ الحركة، لكن القرار أبطأ.", "More shows it movement, but every decision takes longer."),
                    segments(frames.iter().map(|f| (f.0.as_str(), f.1, f.2.clone())).collect()),
                ),
                self.kv_option(segments(kv.to_vec())),
            ]),
            group(Some(t("أثناء التنفيذ", "While it works")), vec![
                option(
                    t("كيف يقرأ الشاشة", "How it reads the screen"),
                    about[(s.eyes as usize).min(2)],
                    segments(vec![eyes(t("تلقائي", "Automatic"), 0), eyes(t("أسماء ويندوز", "Names only"), 1), eyes(t("الصورة فقط", "Picture only"), 2)]),
                ),
                option(
                    t("حلل الشاشة وأنا ساكت", "Look at the screen while I am quiet"),
                    t("تكون جاهزة قبل أمرك. ما يشتغل مع الألعاب، ويستهلك الكرت أكثر شوي.", "Ready before your command. Not in games, and uses the card a little more."),
                    toggle(s.rest_look, Msg::Post("/api/rest-look", json!({}))),
                ),
            ]),
        ]
        .spacing(16)
        .into()
    }

    /// The size of the memory of the model, with a word when the chosen one does not suit the card or the model.
    fn kv_option<'a>(&self, choices: Element<'a, Msg>) -> Element<'a, Msg> {
        let s = &self.status;
        let gb = |mb: u64| mb as f32 / 1024.0;
        let k = s.kv_cache_tokens / 1024;
        let (about, color) = if let Some((on, all)) = s.kv_over.filter(|_| k >= 8) {
            (
                format!("{} {:.1} {} {:.1} {}", t("ما كفاه الكرت:", "Too large for the card:"), gb(on), t("من", "of"), gb(all), t("جيجا بس عليه، فبيصير أبطأ. اختر أصغر.", "GB are on it, so it gets slower. Take a smaller one.")),
                WARN,
            )
        } else if s.kv_limit > 0 && s.kv_cache_tokens > s.kv_limit {
            (format!("{} {}K{}", t("موديلك أقصاه", "Your model takes at most"), s.kv_limit / 1024, t("، والزيادة ما تنفع.", ", more does nothing.")), WARN)
        } else if s.kv_shared {
            (t("الموديل المباشر معه على الكرت، فياخذ 4K بس عشان يكفي الاثنين.", "The live model is on the card too, so only 4K are used to fit both.").to_string(), WARN)
        } else if k > 16 {
            (t("أكبر من اللي يحتاجه عادة (8K). ياخذ ذاكرة أكثر وما يخليه أسرع ولا أذكى.", "More than it usually needs (8K). It takes more memory and makes it neither faster nor smarter.").to_string(), WARN)
        } else {
            (t("ذاكرة الموديل أثناء العمل. أكبر ياخذ من ذاكرة الكرت. الأفضل 8K.", "The model's memory while it works. More takes memory of the graphics card. 8K is best.").to_string(), MUTED)
        };
        option_colored(t("حجم KV كاش", "KV cache"), &about, color, choices)
    }

    fn memory(&self) -> Element<'_, Msg> {
        let s = &self.status;
        let mut list = Column::new()
            .spacing(10)
            .push(small(t("علّمه بالكلام بأي طريقة، أو اكتب هنا أي شي تبيه يتذكره:", "Teach it by talking, or write here what it shall remember:")))
            .push(across(vec![
                text_input(t("مثال: افتح الروابط في تبويب جديد", "Example: open links in a new tab"), &self.memory_input)
                    .on_input(Msg::MemoryInput)
                    .on_submit(Msg::MemorySave)
                    .padding(12)
                    .size(14)
                    .align_x(start())
                    .style(field)
                    .width(Length::Fill)
                    .into(),
                solid(t("حفظ", "Save"), ACCENT, (!self.memory_input.trim().is_empty()).then_some(Msg::MemorySave)),
            ]));
        for m in s.memories.iter().rev().take(30) {
            let key = format!("memory:{}", m.id);
            list = list.push(item(m.text.clone(), String::new(), self.delete(t("حذف", "Delete"), key, "/api/memory/delete", json!({ "id": m.id }))));
        }
        if s.memories.is_empty() {
            list = list.push(small(t("ما تعلم شي للحين.", "It has learned nothing yet.")));
        } else {
            list = list.push(across(self.delete(t("حذف الذاكرة كلها", "Delete the whole memory"), "memory:all".into(), "/api/memory/clear", json!({}))));
        }
        column![
            group(None, vec![option(
                t("استخدام الذاكرة", "Use the memory"),
                t("إذا وقفتها ما يستخدم اللي تعلمه، وكل شي يبقى محفوظ.", "When off, it does not use what it learned. Everything is kept."),
                toggle(s.use_memory, Msg::Post("/api/memory/toggle", json!({}))),
            )]),
            card(list),
            group(None, vec![option(
                &format!("{} {}", t("الطرق المحفوظة:", "Kept ways:"), s.ways),
                t("إذا نجح أمر يحفظ خطواته، والمرة الجاية يسويه أسرع ويتأكد عند كل ضغطة. إذا تغير شي يوقف الطريق ويفكر من جديد.", "When a command works, its steps are kept and the next time is faster, with a look at every press. When something changed, it stops and thinks again."),
                tight(if s.ways > 0 { self.delete(t("مسح الطرق", "Clear the ways"), "ways:all".into(), "/api/ways/clear", json!({})) } else { Vec::new() }),
            )]),
        ]
        .spacing(16)
        .into()
    }

    fn logs(&self) -> Element<'_, Msg> {
        let mut list = Column::new().spacing(8);
        for l in self.status.logs.iter().rev() {
            let color = match l.level.as_str() {
                "error" => Color::from_rgb(1.0, 0.45, 0.48),
                "warn" => WARN,
                "user" => BRIGHT,
                "ai" => GOOD,
                _ => TEXT,
            };
            list = list.push(across(vec![
                txt(&l.time, 12.0, MUTED).width(62).into(),
                line(&shown(&clean(&l.message)), 13.5, color).into(),
            ]));
        }
        if self.status.logs.is_empty() {
            list = list.push(small(t("ما فيه شي للحين.", "Nothing yet.")));
        }
        column![
            across(vec![
                heading(t("السجل", "Log")),
                solid(t("فتح ملف السجل", "Open the log file"), LINE, Some(Msg::Post("/api/logs/open", json!({})))),
            ]),
            card(list),
        ]
        .spacing(16)
        .into()
    }
}

async fn post(http: reqwest::Client, url: String, body: Value) -> Result<Value, String> {
    let r = http.post(url).json(&body).send().await.map_err(|e| e.to_string())?;
    r.json().await.map_err(|e| e.to_string())
}

// ---------- drawing helpers ----------

/// The side where reading begins.
pub(crate) fn start() -> Horizontal {
    if english() {
        Horizontal::Left
    } else {
        Horizontal::Right
    }
}

/// Arabic letters only join correctly with advanced shaping. Never set `align_x` on a text: iced
/// 0.14 then misplaces single Arabic lines, so containers do the alignment instead.
pub(crate) fn txt<'a>(s: &str, size: f32, color: Color) -> text::Text<'a> {
    let mut s = clean(s);
    if is_arabic(&s) {
        // Arabic lines read right to left even when they start with a number or a Latin name
        s.insert(0, '\u{200F}');
    }
    text(s).size(size).color(color).shaping(text::Shaping::Advanced)
}

pub(crate) fn bold<'a>(s: &str, size: f32) -> text::Text<'a> {
    txt(s, size, TEXT).font(BOLD)
}

pub(crate) fn glyph<'a>(sign: &'static str, size: f32, color: Color) -> Element<'a, Msg> {
    text(sign).size(size).color(color).font(ICONS).into()
}

pub(crate) fn dot<'a>(color: Color) -> Element<'a, Msg> {
    container(text("")).width(8).height(8).style(move |_| filled(color, 4.0, false)).into()
}

/// The sign of the app: the same as the icon of the window.
pub(crate) fn logo<'a>(size: f32) -> Element<'a, Msg> {
    container(glyph("\u{E945}", size * 0.5, Color::WHITE))
        .center(size)
        .style(move |_| filled(ACCENT, size * 0.26, false))
        .into()
}

/// Full-width line that begins where reading begins.
fn line<'a>(s: &str, size: f32, color: Color) -> container::Container<'a, Msg> {
    container(txt(s, size, color)).width(Length::Fill).align_x(start())
}

pub(crate) fn small<'a>(s: &str) -> container::Container<'a, Msg> {
    line(s, 13.0, MUTED)
}

fn heading<'a>(s: &str) -> Element<'a, Msg> {
    container(bold(s, 25.0)).width(Length::Fill).align_x(start()).into()
}

fn title<'a>(s: &str) -> Element<'a, Msg> {
    container(bold(s, 16.0)).width(Length::Fill).align_x(start()).into()
}

/// Full-width row whose first item stands where reading begins.
pub(crate) fn across(mut items: Vec<Element<'_, Msg>>) -> Element<'_, Msg> {
    if !english() {
        items.reverse();
    }
    container(Row::with_children(items).spacing(12).align_y(Vertical::Center)).width(Length::Fill).align_x(start()).into()
}

/// The same, only as wide as its items.
pub(crate) fn tight(mut items: Vec<Element<'_, Msg>>) -> Element<'_, Msg> {
    if !english() {
        items.reverse();
    }
    Row::with_children(items).spacing(9).align_y(Vertical::Center).into()
}

pub(crate) fn filled(color: Color, radius: f32, border: bool) -> container::Style {
    container::Style {
        background: Some(Background::Color(color)),
        text_color: Some(TEXT),
        border: Border {
            color: LINE,
            width: if border { 1.0 } else { 0.0 },
            radius: radius.into(),
        },
        ..Default::default()
    }
}

fn card<'a>(content: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    container(content)
        .padding(18)
        .width(Length::Fill)
        .style(|_| filled(PANEL, 14.0, true))
        .into()
}

/// Options below each other in one card, with a fine line between them.
fn group<'a>(name: Option<&str>, options: Vec<Element<'a, Msg>>) -> Element<'a, Msg> {
    let mut col = Column::new().spacing(13);
    if let Some(n) = name {
        col = col.push(title(n));
    }
    for (i, o) in options.into_iter().enumerate() {
        if i > 0 {
            col = col.push(container(text("")).width(Length::Fill).height(1).style(|_| filled(CARD, 0.0, false)));
        }
        col = col.push(o);
    }
    card(col)
}

/// What it is, what it does, and at the other end its switch or choices.
fn option<'a>(name: &str, about: &str, control: Element<'a, Msg>) -> Element<'a, Msg> {
    option_colored(name, about, MUTED, control)
}

fn option_colored<'a>(name: &str, about: &str, color: Color, control: Element<'a, Msg>) -> Element<'a, Msg> {
    let mut says = Column::new().spacing(3).width(Length::Fill).push(line(name, 14.5, TEXT));
    if !about.is_empty() {
        says = says.push(line(about, 12.5, color));
    }
    across(vec![says.into(), control])
}

fn bubble<'a>(who: &str, said: &str, color: Color) -> Element<'a, Msg> {
    container(column![line(who, 12.0, MUTED), line(said, 15.5, TEXT)].spacing(3))
        .padding([11, 15])
        .style(move |_| filled(color, 12.0, false))
        .into()
}

fn flat(color: Color, st: button::Status) -> button::Style {
    let shade = match st {
        button::Status::Hovered => 1.18,
        button::Status::Pressed => 0.9,
        _ => 1.0,
    };
    let faded = matches!(st, button::Status::Disabled);
    let up = |v: f32| (v * shade).min(1.0);
    button::Style {
        background: Some(Background::Color(Color {
            r: up(color.r),
            g: up(color.g),
            b: up(color.b),
            a: if faded { 0.35 } else { 1.0 },
        })),
        text_color: TEXT,
        border: Border {
            radius: 9.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn edged(style: button::Style, color: Color) -> button::Style {
    button::Style { border: Border { color, width: 1.0, radius: 12.0.into() }, ..style }
}

pub(crate) fn solid<'a>(label: &str, color: Color, msg: Option<Msg>) -> Element<'a, Msg> {
    let label_color = if msg.is_some() { TEXT } else { MUTED };
    button(txt(label, 14.0, label_color))
        .padding([9, 16])
        .style(move |_, st| flat(color, st))
        .on_press_maybe(msg)
        .into()
}

/// A button with a sign before its name.
pub(crate) fn signed<'a>(sign: &'static str, label: &str, color: Color, msg: Option<Msg>) -> Element<'a, Msg> {
    let label_color = if msg.is_some() { TEXT } else { MUTED };
    button(tight(vec![glyph(sign, 14.0, label_color), txt(label, 14.0, label_color).into()]))
        .padding([10, 16])
        .style(move |_, st| flat(color, st))
        .on_press_maybe(msg)
        .into()
}

/// Button that stays highlighted while it is the active option.
fn choice<'a>(label: &str, on: bool, msg: Msg) -> Element<'a, Msg> {
    solid(label, if on { ACCENT } else { LINE }, Some(msg))
}

/// Several options of which one counts, joined in one bar.
fn segments<'a>(options: Vec<(&str, bool, Msg)>) -> Element<'a, Msg> {
    let mut parts: Vec<Element<'a, Msg>> = options
        .into_iter()
        .map(|(label, on, msg)| {
            button(txt(label, 13.5, if on { TEXT } else { MUTED }))
                .padding([7, 13])
                .style(move |_, st| flat(if on { ACCENT } else { BG }, st))
                .on_press(msg)
                .into()
        })
        .collect();
    if !english() {
        parts.reverse();
    }
    container(Row::with_children(parts).spacing(2)).padding(3).style(|_| filled(BG, 11.0, true)).into()
}

fn toggle<'a>(on: bool, msg: Msg) -> Element<'a, Msg> {
    toggler(on)
        .on_toggle(move |_| msg.clone())
        .size(23)
        .style(|theme, st| {
            let on = matches!(st, toggler::Status::Active { is_toggled: true } | toggler::Status::Hovered { is_toggled: true });
            toggler::Style {
                background: Background::Color(if on { ACCENT } else { LINE }),
                foreground: Background::Color(if on { Color::WHITE } else { MUTED }),
                ..toggler::default(theme, st)
            }
        })
        .into()
}

fn picker<'a>(names: Vec<String>, now: String, picked: impl Fn(String) -> Msg + 'a) -> Element<'a, Msg> {
    pick_list(names, Some(now), picked)
        .text_shaping(text::Shaping::Advanced)
        .text_size(14)
        .padding([8, 13])
        .style(|_, st| pick_list::Style {
            text_color: TEXT,
            placeholder_color: MUTED,
            handle_color: MUTED,
            background: Background::Color(CARD),
            border: Border { color: if matches!(st, pick_list::Status::Active) { LINE } else { ACCENT }, width: 1.0, radius: 9.0.into() },
        })
        .menu_style(|_| iced::overlay::menu::Style {
            background: Background::Color(CARD),
            border: Border { color: LINE, width: 1.0, radius: 9.0.into() },
            text_color: TEXT,
            selected_text_color: TEXT,
            selected_background: Background::Color(ACCENT),
            shadow: Default::default(),
        })
        .into()
}

fn item<'a>(name: String, about: String, actions: Vec<Element<'a, Msg>>) -> Element<'a, Msg> {
    item_marked(name, about, None, actions)
}

/// With a coloured dot and what it says.
fn item_marked<'a>(name: String, about: String, mark: Option<(Color, &str)>, actions: Vec<Element<'a, Msg>>) -> Element<'a, Msg> {
    let mut lines = Column::new().spacing(3).width(Length::Fill).push(line(&name, 15.0, TEXT));
    let mut facts: Vec<Element<'a, Msg>> = Vec::new();
    if !about.is_empty() {
        facts.push(txt(&about, 12.5, MUTED).into());
    }
    if let Some((color, says)) = mark {
        facts.push(dot(color));
        facts.push(txt(says, 12.5, MUTED).into());
    }
    if !facts.is_empty() {
        lines = lines.push(across(vec![tight(facts)]));
    }
    let mut parts: Vec<Element<'a, Msg>> = vec![lines.into()];
    parts.extend(actions);
    container(across(parts))
        .padding([11, 16])
        .style(|_| filled(CARD, 10.0, false))
        .into()
}

/// What the new version brings, until it is read.
fn news<'a>(n: &crate::update::News) -> Element<'a, Msg> {
    let head = format!("{} {}", t("تحدث SkyRust إلى الإصدار", "SkyRust was updated to version"), n.version);
    let mut col = Column::new().spacing(9).push(across(vec![
        container(bold(&head, 17.0)).width(Length::Fill).align_x(start()).into(),
        solid(t("تمام", "Got it"), ACCENT, Some(Msg::Post("/api/update/seen", json!({})))),
    ]));
    for l in if english() { &n.en } else { &n.ar } {
        col = col.push(match l.strip_prefix("# ") {
            Some(h) => line(h, 14.0, GOOD),
            None => line(&if english() { format!("•  {l}") } else { format!("\u{200F}•  {l}") }, 14.0, TEXT),
        });
    }
    card(col)
}

fn banner<'a>(msg: &str, color: Color, action: Option<(&str, Msg)>) -> Element<'a, Msg> {
    let mut parts: Vec<Element<'a, Msg>> = vec![line(msg, 14.0, color).into()];
    if let Some((label, m)) = action {
        parts.push(solid(label, ACCENT, Some(m)));
    }
    container(across(parts))
        .padding([13, 18])
        .style(|_| filled(CARD, 12.0, true))
        .into()
}

fn field(theme: &Theme, st: text_input::Status) -> text_input::Style {
    let focused = matches!(st, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(BG),
        border: Border {
            color: if focused { ACCENT } else { LINE },
            width: 1.0,
            radius: 10.0.into(),
        },
        placeholder: MUTED,
        value: TEXT,
        ..text_input::default(theme, st)
    }
}

fn bars(theme: &Theme, st: scrollable::Status) -> scrollable::Style {
    let mut style = scrollable::default(theme, st);
    style.vertical_rail.background = None;
    if matches!(st, scrollable::Status::Active { .. }) {
        style.vertical_rail.scroller.background = Background::Color(LINE);
    }
    style
}

/// Log lines carry emoji that the app font cannot draw.
pub fn clean(s: &str) -> String {
    let kept: String = s
        .chars()
        .filter(|c| {
            let u = *c as u32;
            !(u >= 0x1F000 || u == 0xFE0F || u == 0x200D || u == 0x20E3)
                && !((0x2190..0x2C00).contains(&u) && *c != '●')
        })
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "hf.co/someone/Name-GGUF:Q4" -> "Name-GGUF:Q4"
fn short_name(id: &str) -> String {
    id.rsplit('/').next().unwrap_or(id).to_string()
}

/// "850 ميجا". In Arabic words: "GB" and "MB" change places with the numbers around them in an Arabic line.
pub(crate) fn amount(bytes: u64) -> String {
    if bytes < 1 << 20 {
        format!("{} {}", bytes >> 10, t("كيلو", "KB"))
    } else if bytes < 1 << 30 {
        format!("{} {}", bytes >> 20, t("ميجا", "MB"))
    } else {
        format!("{:.1} {}", bytes as f64 / (1u64 << 30) as f64, t("جيجا", "GB"))
    }
}

fn left(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{} {}", seconds.max(1), t("ثانية", "s")),
        60..=3599 => format!("{} {}", seconds.div_ceil(60), t("دقيقة", "min")),
        _ if english() => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
        _ => format!("{} ساعة و{} دقيقة", seconds / 3600, seconds % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which requests a click on this text sends. Arabic texts carry a mark for the direction.
    fn click(app: &App, label: &str) -> Vec<Msg> {
        let label = if is_arabic(label) { format!("\u{200F}{label}") } else { label.to_string() };
        let mut ui = iced_test::Simulator::with_size(Default::default(), Size::new(1040.0, 2600.0), app.view());
        if ui.click(label.as_str()).is_err() {
            return Vec::new();
        }
        ui.into_messages().collect()
    }

    fn posts(app: &App, label: &str) -> Option<(&'static str, Value)> {
        click(app, label).into_iter().find_map(|m| match m {
            Msg::Post(path, body) => Some((path, body)),
            _ => None,
        })
    }

    #[test]
    fn display_text_is_clean() {
        assert_eq!(clean("✅ اكتملت المهمة."), "اكتملت المهمة.");
        assert_eq!(clean("🖱️ تم → [click(1,2)]"), "تم [click(1,2)]");
        assert_eq!(short_name("hf.co/a/UI-TARS:Q4"), "UI-TARS:Q4");
        assert_eq!((amount(891_289_600), amount(3_340_000_000), amount(2048)), ("850 ميجا".into(), "3.1 جيجا".into(), "2 كيلو".into()));
        assert_eq!((left(20), left(61), left(7300)), ("20 ثانية".into(), "2 دقيقة".into(), "2 ساعة و1 دقيقة".into()));
        crate::say::set_english(true);
        assert_eq!((amount(3_340_000_000), left(61), left(7300)), ("3.1 GB".into(), "2 min".into(), "2 h 1 min".into()));
        assert!(icon().is_some());
    }

    #[test]
    fn the_suggested_models_come_first() {
        assert_eq!((rank("qwen3-vl:4b-instruct"), rank("qwen3-vl:2b-instruct")), (0, 1));
        assert!(rank("qwen3.5:9b-q4_K_M") < rank("qwen2.5-omni-7b-q4") && rank("qwen2.5-omni-7b-q4") < rank("something else"));
        let light = offers(false);
        let gb = |o: &Offer| o.size.parse::<f32>().unwrap();
        assert!(light.len() + 2 == CATALOG.len() && light[..light.len() - 1].windows(2).all(|p| gb(p[0]) <= gb(p[1])));
        assert_eq!(offers(true)[0].id, "qwen3.5:9b-q4_K_M");
        let mut app = App::new(1, Page::Models);
        app.connected = true;
        // Without Ollama too: the same press installs it
        app.status.ollama_ok = false;
        let pulled = |app: &App| click(app, "تحميل").into_iter().find_map(|m| match m {
            Msg::Pull(id) => Some(id),
            _ => None,
        });
        // The first download button on the page, in Arabic the one on the left of the two cards
        assert!(SUGGESTED.contains(&pulled(&app).unwrap().as_str()));
        app.status.available_models = SUGGESTED.map(String::from).to_vec();
        assert_eq!(pulled(&app).as_deref(), Some(offers(false)[0].id));
    }

    #[test]
    fn an_unused_card_is_offered() {
        let mut app = App::new(1, Page::Commands);
        app.connected = true;
        let path = |app: &App| posts(app, "شغّله على الكرت").map(|p| p.0);
        assert_eq!(path(&app), None);
        app.status.card_unused = "Intel(R) Iris(R) Xe Graphics".into();
        assert_eq!(path(&app), Some("/api/ollama/card"));
        app.status.card_tried = true;
        assert_eq!(path(&app), None);
    }

    #[test]
    fn the_language_is_asked_first() {
        let mut app = App::new(1, Page::Commands);
        (app.welcome, app.since) = (true, 9.0);
        let chosen = |label| click(&app, label).into_iter().find_map(|m| match m {
            Msg::English(on) => Some(on),
            _ => None,
        });
        assert_eq!((chosen("English"), chosen("العربية"), posts(&app, "إرسال")), (Some(true), Some(false), None));
    }

    /// Everything on every page, in the English window.
    #[test]
    fn no_arabic_is_left_in_english() {
        crate::say::set_english(true);
        for o in CATALOG {
            assert!(!is_arabic(o.name) && !is_arabic(say(o.about)) && !is_arabic(say(o.note)) && !is_arabic(&App::facts(o)), "{}", o.id);
        }
        // Behind every Arabic text in the code its English one has to follow; `format!` texts have an `if english()`
        let source = include_str!("gui.rs").split("mod tests").next().unwrap().to_string() + include_str!("intro.rs").split("/// The first page, in both").next().unwrap();
        let code: String = source.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        let parts: Vec<&str> = code.split('"').collect();
        for (i, text) in parts.iter().enumerate().filter(|(i, s)| i % 2 == 1 && is_arabic(s)) {
            let pair = parts[i + 1].trim() == "," && parts.get(i + 2).is_some_and(|en| !is_arabic(en));
            let known = parts[i - 1].ends_with("format!(") || parts[i - 1].ends_with("join(") || parts[i - 1].ends_with("txt(") || *text == "العربية";
            assert!(pair || known, "{text}");
        }
    }

    #[test]
    fn one_press_sets_everything() {
        let mut app = App::new(1, Page::Settings);
        app.connected = true;
        let s = &mut app.status;
        (s.whisper_ok, s.piper_ok, s.ollama_ok, s.nemotron_ready) = (true, true, true, true);
        s.available_models = vec!["qwen3.5:4b-q8_0".into()];
        assert_eq!(s.auto_needs(), [("Supertonic", 166)]);
        assert_eq!(posts(&app, "اضبطها لي"), Some(("/api/auto", json!({}))));
        let s = &mut app.status;
        (s.desktop_percent, s.game_percent, s.target_fps, s.frames_per_step, s.kv_cache_tokens) = (75, 60, 5.0, 1, 8192);
        (s.hear_language, s.reply_language) = ("en".into(), "en".into());
        (s.translate, s.tts_enabled, s.nemotron, s.supertonic, s.supertonic_ready) = (true, true, true, true, true);
        assert!(s.is_auto() && posts(&app, "اضبطها لي").is_none());
    }

    #[test]
    fn a_new_user_chooses_one_of_two_models_first() {
        let mut app = App::new(1, Page::Commands);
        (app.connected, app.intro) = (true, Some(Intro { at: 3.0, ..Intro::new() }));
        let chosen = |app: &App, label: &str| click(app, label).into_iter().find_map(|m| match m {
            Msg::Choose(m) => Some(m),
            _ => None,
        });
        assert_eq!((chosen(&app, "Qwen3-VL 4B"), chosen(&app, "Qwen3-VL 2B")), (Some(auto::MODEL), Some(auto::SMALL_MODEL)));
        // Everything that is needed comes with it, and what is here is not counted
        assert_eq!(app.status.parts(auto::SMALL_MODEL).iter().map(|p| p.mb).sum::<u32>(), 1740 + 1843 + 265 + 660 + 166);
        let _ = app.update(Msg::Choose(auto::MODEL));
        assert!(app.intro.as_ref().unwrap().chosen == Some(auto::MODEL) && chosen(&app, "Qwen3-VL 4B").is_none());
        app.status.nemotron_ready = true;
        assert!(app.status.parts(auto::MODEL)[3].state == Have::Here);
        let _ = app.update(Msg::Scenes);
        assert!(!app.intro.as_ref().unwrap().choosing);
    }

    /// Pictures of the pages without opening a window. `SKYRUST_PICTURES`: a folder with `status.json`, as `/api/status` answers.
    #[test]
    #[ignore]
    fn pictures_of_the_pages() {
        let dir = std::path::PathBuf::from(std::env::var("SKYRUST_PICTURES").unwrap());
        let status: Status = serde_json::from_slice(&std::fs::read(dir.join("status.json")).unwrap()).unwrap();
        let pages = [
            ("welcome", Page::Commands, Tab::General, 740.0),
            ("commands", Page::Commands, Tab::General, 900.0),
            ("models", Page::Models, Tab::General, 1500.0),
            ("general", Page::Settings, Tab::General, 1300.0),
            ("voice", Page::Settings, Tab::Voice, 860.0),
            ("screen", Page::Settings, Tab::Screen, 960.0),
            ("memory", Page::Settings, Tab::Memory, 740.0),
            ("logs", Page::Logs, Tab::General, 740.0),
        ];
        for en in [false, true] {
            crate::say::set_english(en);
            for (name, page, tab, height) in pages {
                for width in [1040.0, 860.0] {
                    let mut app = App::new(1, page);
                    (app.connected, app.welcome, app.since, app.tab, app.status) = (true, name == "welcome", 9.0, tab, status.clone());
                    let look = iced::Settings { default_font: FONT, ..Default::default() };
                    let mut ui = iced_test::Simulator::with_size(look, Size::new(width, height), app.view());
                    let to = dir.join(format!("{name}-{}-{width}", if en { "en" } else { "ar" }));
                    ui.snapshot(&colors()).unwrap().matches_image(to).unwrap();
                }
            }
        }
    }

    /// The introduction at several moments, and how long one frame of it takes.
    #[test]
    #[ignore]
    fn pictures_of_the_intro() {
        let dir = std::path::PathBuf::from(std::env::var("SKYRUST_PICTURES").unwrap());
        // "0:1.5,0:1.7": only these moments of these scenes, for a moving picture
        if let Ok(list) = std::env::var("SKYRUST_MOMENTS") {
            crate::say::set_english(true);
            for (n, m) in list.split(',').enumerate() {
                let (scene, at) = m.split_once(':').unwrap();
                let mut app = App::new(1, Page::Commands);
                app.connected = true;
                app.status.available_models = vec!["m".into()];
                app.intro = Some(Intro { scene: scene.parse().unwrap(), at: at.parse().unwrap(), choosing: false, ..Intro::new() });
                let look = iced::Settings { default_font: FONT, ..Default::default() };
                let mut ui = iced_test::Simulator::with_size(look, Size::new(860.0, 560.0), app.view());
                ui.snapshot(&colors()).unwrap().matches_image(dir.join(format!("moment-{n:03}"))).unwrap();
            }
            return;
        }
        for en in [false, true] {
            crate::say::set_english(en);
            for scene in 0..=crate::intro::SCENES {
                let (mut worst, mut sum, mut n) = (0f32, 0f32, 0f32);
                for at in [1.0, 2.2, 3.1, 4.2, 5.55, 6.3] {
                    let mut app = App::new(1, Page::Commands);
                    app.connected = true;
                    app.status.available_models = vec!["m".into()];
                    let mut i = Intro::new();
                    (i.scene, i.at, i.choosing) = (scene, at, false);
                    app.intro = Some(i);
                    let look = iced::Settings { default_font: FONT, ..Default::default() };
                    let mut ui = iced_test::Simulator::with_size(look, Size::new(860.0, 560.0), app.view());
                    let shot = ui.snapshot(&colors()).unwrap();
                    let began = std::time::Instant::now();
                    let _ = ui.snapshot(&colors()).unwrap();
                    let ms = began.elapsed().as_secs_f32() * 1000.0;
                    (worst, sum, n) = (worst.max(ms), sum + ms, n + 1.0);
                    shot.matches_image(dir.join(format!("intro-{}-{scene}-{at}", if en { "en" } else { "ar" }))).unwrap();
                }
                println!("scene {scene} en={en}: frame {:.1} ms, worst {worst:.1}", sum / n);
            }
        }
    }

    /// The page before the scenes: nothing here yet, on its way, nearly done, and stopped.
    #[test]
    #[ignore]
    fn pictures_of_the_setup() {
        let dir = std::path::PathBuf::from(std::env::var("SKYRUST_PICTURES").unwrap());
        for en in [false, true] {
            crate::say::set_english(en);
            for (name, chosen, target, percent) in [("new", None, "", 0), ("loading", Some(auto::MODEL), auto::MODEL, 42), ("late", Some(auto::MODEL), "Nemotron", 70), ("wrong", Some(auto::SMALL_MODEL), "", 0)] {
                let mut app = App::new(1, Page::Commands);
                app.connected = true;
                let late = name == "late";
                (app.status.ollama_ok, app.status.whisper_ok, app.status.piper_ok) = (name != "new", late, late);
                app.status.available_models = if late { vec![auto::MODEL.into()] } else { Vec::new() };
                app.status.download = Download { active: percent > 0, target: target.into(), percent, message: "فشل تحميل qwen3-vl:2b-instruct: timeout".into(), error: (name == "wrong").then(String::new), done: 1_300_000_000, total: 3_300_000_000, speed: 21_000_000 };
                app.intro = Some(Intro { chosen, at: 3.0, ..Intro::new() });
                let look = iced::Settings { default_font: FONT, ..Default::default() };
                let mut ui = iced_test::Simulator::with_size(look, Size::new(860.0, 560.0), app.view());
                ui.snapshot(&colors()).unwrap().matches_image(dir.join(format!("setup-{}-{name}", if en { "en" } else { "ar" }))).unwrap();
            }
        }
    }

    /// How long one frame of every page takes, small and as large as a full 2560 × 1440 screen.
    #[test]
    #[ignore]
    fn time_of_a_frame() {
        for (label, w, h) in [("980x700", 490.0, 350.0), ("2560x1440", 1280.0, 720.0)] {
            for (name, page) in [("commands", Page::Commands), ("models", Page::Models), ("settings", Page::Settings)] {
                let mut app = App::new(1, page);
                app.connected = true;
                let look = iced::Settings { default_font: FONT, ..Default::default() };
                let t = std::time::Instant::now();
                let mut ui = iced_test::Simulator::with_size(look, Size::new(w, h), app.view());
                let built = t.elapsed().as_secs_f32() * 1000.0;
                let mut ms: Vec<f32> = (0..15)
                    .map(|_| {
                        let t = std::time::Instant::now();
                        let _ = ui.snapshot(&colors()).unwrap();
                        t.elapsed().as_secs_f32() * 1000.0
                    })
                    .collect();
                ms.sort_by(f32::total_cmp);
                println!("{label} {name}: page {built:.1} ms, frame {:.1} ms (worst {:.1})", ms[7], ms[14]);
            }
        }
    }

    #[test]
    fn frame_rate_buttons_can_be_clicked() {
        for en in [false, true] {
            crate::say::set_english(en);
            let mut app = App::new(1, Page::Settings);
            app.tab = Tab::Screen;
            app.status.target_fps = 2.0;
            app.status.frames_per_step = 1;
            assert_eq!(posts(&app, "30"), Some(("/api/fps", json!({ "target_fps": 30, "frames_per_step": 1 }))));
            assert_eq!(posts(&app, "16K"), Some(("/api/kv-cache", json!({ "tokens": 16384 }))));
            assert_eq!(posts(&app, "128K"), Some(("/api/kv-cache", json!({ "tokens": 131_072 }))));
            assert_eq!(posts(&app, "4"), Some(("/api/fps", json!({ "target_fps": 2.0, "frames_per_step": 4 }))));
        }
    }

    #[test]
    fn delete_buttons_ask_before_they_delete() {
        let mut app = App::new(1, Page::Models);
        let buttons = |app: &App, key: &str| app.delete("x", key.to_string(), "/api/models/delete", json!({})).len();
        assert_eq!(buttons(&app, "a"), 1);
        // The first press only opens "sure?" and "back", and only for that one item
        let _ = app.update(Msg::Confirm(Some("a".into())));
        assert_eq!((buttons(&app, "a"), buttons(&app, "b")), (2, 1));
        let _ = app.update(Msg::Confirm(None));
        assert_eq!(buttons(&app, "a"), 1);
    }

    #[test]
    fn status_snapshot_converts_in_memory() {
        let state = crate::agent::AppState::new(crate::config::Config::default());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let snap = rt.block_on(state.status());
        let expected_model = snap.model.clone();
        let expected_fps = snap.target_fps;
        let expected_res = snap.desktop_res;
        let gui_status = Status::from(snap);
        assert_eq!(gui_status.mode, "desktop");
        assert_eq!(gui_status.model, expected_model);
        assert_eq!(gui_status.target_fps, expected_fps);
        assert_eq!(gui_status.desktop_res, expected_res);
    }
}
