mod aiming;
mod carrying;
mod chores;
mod closing;
mod direct;
mod drawing;
mod eyes;
mod jobs;
mod language;
mod learning;
mod messages;
mod obstacles;
mod opening;
mod pages;
mod picking;
mod plans;
mod pointing;
mod replay;
mod rounds;
mod state;
mod tabs_words;
mod talking;
mod task;
mod things;
mod understanding;
mod world;

use aiming::*;
use carrying::*;
use chores::*;
use closing::*;
pub use direct::*;
pub use drawing::*;
pub use eyes::*;
use jobs::*;
pub use jobs::{ask_danger, danger_question, danger_refused, keeps_questions};
use language::*;
use learning::*;
use messages::*;
use obstacles::*;
use opening::*;
use pages::*;
use picking::*;
use plans::*;
pub use pointing::*;
use replay::*;
pub use rounds::*;
use tabs_words::*;
use talking::*;
use task::*;
use things::*;
use understanding::*;
use world::*;

use crate::config::{auto, Config};
use crate::cursor::AiCursorHud;
use crate::guard::{unique_join, ExecReport, GuardedExecutor, RepeatGuard};
use crate::intent::{
    fast_command, parse_search, scroll_direction, title_shows_query, wants_repetition, FastPlan, VoiceDecision,
    VOICE_JOIN_WINDOW,
};
use crate::intent::{is_question, is_single_click, parse_type_into};
use crate::input::{
    is_mouse_in_failsafe_corner, Action, CursorSpeed, InputController, MotionProfile,
};
use crate::llama_rt::{
    is_llama_omni_installed, list_llama_omni_models, normalize_kv_cache_tokens,
    normalize_llama_voice, resolve_llama_model, LlamaModelOption, LlamaOmniClient,
    LlamaServerManager, llama_port,
};
use crate::logger::SessionLogger;
use crate::memory::{extract_explicit_memory, MemoryItem, MemoryStore};
use crate::ollama::{is_omni_video_model, AgentMode, Language, LoadedModelInfo, OllamaClient, Urgency};
use crate::overlay::OverlayHud;
use crate::screen::{
    capture_jpeg_with_grid, changed_percent, draw_click_marker, foreground_title, CapturedFrame,
    LiveFrameBuffer,
};
use crate::target::{describe_elements, find_target, missing_file, only_selects, parse_target, Found};
use crate::intent::{close_request, needs_plan, reported_commands};
use crate::intent::{find_in_place, text_to_type, Place};
use crate::plan::{described_video, is_long, names_video, opens_one_thing, plan, Step};
use crate::uia::{close_window, focus_window, front_folder, front_window, has_other_tabs, read_windows_within, window_to_close, ItemKind};
use crate::voice::{check_piper_ready, SttClient, TtsEngine, WhisperServerManager};
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub time: String,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Telemetry {
    pub capture_ms: u128,
    pub llm_ms: u128,
    pub action_ms: u128,
    pub stt_ms: u128,
    pub actual_fps: f32,
    pub steps_done: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DownloadState {
    pub active: bool,
    pub kind: String,
    pub target: String,
    pub percent: u8,
    pub message: String,
    pub error: Option<String>,
    /// Bytes: loaded, all together (0 = unknown), in a second
    pub done: u64,
    pub total: u64,
    pub speed: u64,
}

impl DownloadState {
    /// With what is really loaded by now.
    fn measured(mut self) -> Self {
        let now = crate::meter::now();
        if self.active && now.total > 0 {
            self.percent = (now.done * 100 / now.total).min(99) as u8;
            (self.done, self.total, self.speed) = (now.done.min(now.total), now.total, now.speed);
        }
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanStep {
    pub title: String,
    pub status: String, // "pending" | "in_progress" | "done"
}

#[derive(Debug, Clone, Serialize)]
pub struct QueuedTask {
    pub id: u64,
    pub text: String,
    pub mode: AgentMode,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusSnapshot {
    /// The one program it works on, empty for the whole computer.
    pub only: String,
    pub only_gone: bool,
    /// The open programs that can be chosen.
    pub programs: Vec<(isize, String)>,
    pub desktop_percent: u8,
    pub game_percent: u8,
    pub hear_language: String,
    pub reply_language: String,
    pub game_bar: bool,
    pub mode: AgentMode,
    pub mode_label: String,
    pub language: Language,
    pub running: bool,
    pub recording: bool,
    pub always_listen: bool,
    pub vad_hearing: bool,
    pub tts_enabled: bool,
    pub overlay_enabled: bool,
    pub orb_enabled: bool,
    pub virtual_cursor: bool,
    pub cursor_speed: CursorSpeed,
    pub target_fps: f32,
    pub frames_per_step: usize,
    pub kv_cache_tokens: u32,
    /// The most the chosen model can hold, 0 = not known.
    pub kv_limit: u32,
    /// A live model is on the card as well, and the size is kept small for it.
    pub kv_shared: bool,
    pub model: String,
    pub desktop_model: String,
    pub game_model: String,
    pub available_models: Vec<String>,
    /// Bytes on disk, same order as `available_models`.
    pub model_sizes: Vec<u64>,
    pub loaded_models: Vec<LoadedModelInfo>,
    pub plan_steps: Vec<PlanStep>,
    pub task_queue: Vec<QueuedTask>,
    pub memories: Vec<MemoryItem>,
    pub use_memory: bool,
    /// Ways that worked and are kept.
    pub ways: usize,
    /// Asks before paying, deleting, sending.
    pub asks: [bool; 3],
    /// The question that waits for a yes or no, in Arabic and English.
    pub question: Option<(String, String)>,
    /// A newer version that is out and has to be fetched by hand.
    pub newer: Option<String>,
    /// One that is downloaded and takes over when the program is closed.
    pub ready: Option<String>,
    /// What the version that was just installed brings.
    pub news: Option<crate::update::News>,
    pub live_alone: bool,
    pub live_helper: bool,
    pub free_model: bool,
    pub translate: bool,
    pub direct_voice: bool,
    pub eyes: u8,
    pub rest_look: bool,
    /// Same order as `available_models`: 0 not tried yet, 1 takes in the screen before the command, 2 does not,
    /// 3 not meant for it.
    pub early: Vec<u8>,
    /// English is heard by Nemotron, and whether its files are here.
    pub nemotron: bool,
    pub nemotron_ready: bool,
    /// Arabic and English are heard by Cohere, and whether its files are here.
    pub cohere: bool,
    pub cohere_ready: bool,
    /// Replies are spoken by Supertonic, and whether its files are here.
    pub supertonic: bool,
    pub supertonic_ready: bool,
    /// The running live model takes sound itself: only then is the choice shown.
    pub can_direct_voice: bool,
    pub desktop_res: [u32; 2],
    pub game_res: [u32; 2],
    pub active_res: [u32; 2],
    /// The card that could carry the model while it sits in the RAM, and whether turning it on was tried.
    pub card_unused: String,
    pub card_tried: bool,
    pub ollama_ok: bool,
    pub whisper_ok: bool,
    pub piper_ok: bool,
    pub llama_installed: bool,
    pub llama_ok: bool,
    pub llama_mode: bool,
    pub llama_model: String,
    pub llama_models: Vec<LlamaModelOption>,
    pub llama_tts_supported: bool,
    pub llama_voice: String,
    pub download: DownloadState,
    pub active_goal: String,
    pub last_reply: String,
    pub telemetry: Telemetry,
    pub logs: Vec<LogEntry>,
}

pub struct InnerState {
    pub mode: AgentMode,
    pub language: Language,
    pub model: String,
    pub user_override_model: bool,
    pub cursor_speed: CursorSpeed,
    pub target_fps: f32,
    pub frames_per_step: usize,
    pub kv_cache_tokens: u32,
    /// A model and the most tokens it can hold.
    pub model_limit: (String, u32),
    pub desktop_res: (u32, u32),
    pub game_res: (u32, u32),
    pub desktop_model: String,
    pub game_model: String,
    pub available_models: Vec<String>,
    pub model_sizes: Vec<u64>,
    pub loaded_models: Vec<LoadedModelInfo>,
    pub plan_steps: Vec<PlanStep>,
    pub task_queue: VecDeque<QueuedTask>,
    pub ollama_ok: bool,
    pub whisper_ok: bool,
    pub piper_ok: bool,
    pub llama_ok: bool,
    pub llama_model: String,
    pub llama_voice: String,
    pub download: DownloadState,
    pub active_goal: String,
    pub last_reply: String,
    pub telemetry: Telemetry,
    pub logs: VecDeque<LogEntry>,
    pub latest_jpeg: Vec<u8>,
    pub last_click: Option<(i32, i32)>,
}

pub struct AppState {
    pub config: Config,
    pub inner: RwLock<InnerState>,
    pub stop_flag: AtomicBool,
    pub running_flag: AtomicBool,
    pub recording_flag: AtomicBool,
    pub always_listen_flag: AtomicBool,
    pub vad_hearing_flag: AtomicBool,
    pub tts_flag: AtomicBool,
    pub llama_mode_flag: AtomicBool,
    /// The live model only writes down what is said; the normal model understands, looks and clicks.
    live_listens: AtomicBool,
    pub task_gen: std::sync::atomic::AtomicU64,
    pub next_queue_id: std::sync::atomic::AtomicU64,
    pub ollama: OllamaClient,
    pub llama_omni: LlamaOmniClient,
    pub stt: SttClient,
    pub tts: TtsEngine,
    pub overlay: OverlayHud,
    pub ai_cursor: AiCursorHud,
    pub live_vision: LiveFrameBuffer,
    pub memory: RwLock<MemoryStore>,
    pub file_log: SessionLogger,
    pub whisper_mgr: std::sync::Mutex<Option<WhisperServerManager>>,
    pub llama_mgr: std::sync::Mutex<Option<LlamaServerManager>>,
    pub voice_join: std::sync::Mutex<VoiceJoin>,
    /// Window that appeared for the last file we opened, for "close the file".
    pub opened_window: std::sync::atomic::AtomicIsize,
    /// `task_gen` of the running long task (steps, repetition or a game); 0 = none.
    pub long_gen: std::sync::atomic::AtomicU64,
    /// The last command ended without doing what was asked, so later steps make no sense.
    pub step_failed: AtomicBool,
    /// A question that is waiting for "yes" or "no": is it this one?
    pub pending_pick: std::sync::Mutex<Option<Pick>>,
    last_click: std::sync::Mutex<Option<LastClick>>,
    /// What was named last, for "press it".
    focus: std::sync::Mutex<Option<(Instant, String)>>,
    /// A name that really stood in a title on the page, to correct a later mis-hearing.
    sure_name: std::sync::Mutex<Option<(Instant, String)>>,
    /// The sentence before this one, whatever it was.
    last_said: std::sync::Mutex<Option<(Instant, String, String)>>,
    /// The tab gone to last, by its words: "the other one" is another with that name.
    last_tab: std::sync::Mutex<Option<(Instant, Vec<String>)>>,
    /// Program to uninstall, waiting for the user's yes.
    pending_uninstall: std::sync::Mutex<Option<(Instant, crate::system::Program)>>,
    /// Off: nothing learned is used, but it stays saved.
    pub use_memory: AtomicBool,
    /// The user wants the live model by itself, without a second model on the card.
    pub live_alone: AtomicBool,
    pub live_helper: AtomicBool,
    /// Spoken commands go to the live model as sound, without being written down first.
    pub direct_voice: AtomicBool,
    /// Arabic is turned into English before the model gets it.
    pub translate: AtomicBool,
    /// How the screen is read: `EYES_AUTO`, `EYES_NAMES` or `EYES_PICTURE`.
    pub eyes: std::sync::atomic::AtomicU8,
    pub rest_look: AtomicBool,
    /// English is heard by Nemotron instead of Whisper.
    pub nemotron: AtomicBool,
    /// Arabic and English are heard by Cohere instead of Whisper.
    pub cohere: AtomicBool,
    /// Size of the picture for the model in percent of the screen, 0 = the fixed size counts.
    desktop_percent: std::sync::atomic::AtomicU8,
    game_percent: std::sync::atomic::AtomicU8,
    /// Languages that are listened to and answered in: 0 = both, 1 = Arabic, 2 = English.
    hears: std::sync::atomic::AtomicU8,
    replies: std::sync::atomic::AtomicU8,
    /// The last command, which "no, you should press ..." corrects.
    /// The last real command and the task it started in: "again" and "no, you should ..." refer to it.
    last_goal: std::sync::Mutex<(u64, String)>,
    /// What was said lately while chatting: (when, user, answer).
    talk: std::sync::Mutex<VecDeque<(Instant, String, String)>>,
    /// Task that is carrying out a lesson, so a lesson never starts itself.
    lesson_gen: std::sync::atomic::AtomicU64,
    /// Generation counter incremented whenever models/voices/only-filter change.
    status_cache_gen: std::sync::atomic::AtomicU64,
    /// Cached open-programs + `only` window status (avoids EnumWindows/OpenProcess every 400ms).
    programs_cache: std::sync::Mutex<Option<(Instant, u64, String, bool, Vec<(isize, String)>)>>,
    /// Cached disk-based voice/omni model presence checks (avoids manifest/stat reads every 400ms).
    disk_cache: std::sync::Mutex<Option<(Instant, u64, DiskModelsSnapshot)>>,
}

#[derive(Debug, Clone)]
struct DiskModelsSnapshot {
    nemotron_ready: bool,
    cohere_ready: bool,
    supertonic_ready: bool,
    llama_installed: bool,
    llama_models: Vec<LlamaModelOption>,
}

static SHARED_STATE: std::sync::OnceLock<std::sync::Weak<AppState>> = std::sync::OnceLock::new();

pub fn register_shared_state(state: &Arc<AppState>) {
    let _ = SHARED_STATE.set(Arc::downgrade(state));
}

pub fn shared_state() -> Option<Arc<AppState>> {
    SHARED_STATE.get().and_then(std::sync::Weak::upgrade)
}

const PROGRAMS_CACHE_TTL: Duration = Duration::from_millis(2500);
const DISK_CACHE_TTL: Duration = Duration::from_millis(5000);

/// Things one of which the user means, pointed out one at a time.
#[derive(Clone)]
pub struct Pick {
    items: Vec<crate::uia::UiItem>,
    at: usize,
    /// Open the confirmed one; otherwise it was only a "where is it" question.
    open: bool,
    asked: Instant,
    /// The candidates are lines of text; the confirmed one gets selected.
    line: Option<crate::intent::LineQuery>,
    /// Page and name this choice is remembered for.
    want: Option<(String, String)>,
}

enum Reply {
    Yes,
    No,
    Take(usize),
    /// None of them.
    Cancel,
    /// An answer, but not one of the numbers.
    Unclear,
}

impl Pick {
    /// All of them are marked with numbers at once.
    fn numbered(&self) -> bool {
        self.open && self.line.is_none() && self.items.len() > 1 && self.items.iter().all(|i| i.rect != [0; 4])
    }

    fn reply(&self, text: &str) -> Option<Reply> {
        let said: Vec<String> = crate::intent::words(text).into_iter().map(|w| w.norm).collect();
        let none = matches!(said.join(" ").as_str(), "none" | "cancel" | "never mind" | "ولا واحد" | "ولا وحده" | "ولا شي" | "الغاء" | "خلاص")
            // "Not any of them" stopped the video
            || said.iter().any(|w| matches!(w.as_str(), "none" | "not" | "neither" | "no"))
                && said.iter().any(|w| matches!(w.as_str(), "them" | "these" | "those"))
                && said.iter().all(|w| matches!(w.as_str(), "none" | "not" | "neither" | "no" | "any" | "one" | "of" | "them" | "these" | "those" | "i" | "want" | "uh"));
        if none {
            return Some(Reply::Cancel);
        }
        let yes = crate::intent::yes_or_no(text);
        if !self.numbered() {
            return yes.map(|y| if y { Reply::Yes } else { Reply::No });
        }
        match crate::intent::pick_number(text) {
            Some(n) if n <= self.items.len() => Some(Reply::Take(n - 1)),
            Some(_) => Some(Reply::Unclear),
            None => yes.map(|y| if y { Reply::Unclear } else { Reply::No }),
        }
    }
}

/// The last thing that was clicked by name, in case it was the wrong one.
#[derive(Clone)]
struct LastClick {
    at: Instant,
    page: String,
    want: String,
}

const PICK_WAIT: Duration = Duration::from_secs(60);

/// Remembers recent speech so a sentence split by a pause can be put back together.
#[derive(Default)]
pub struct VoiceJoin {
    /// Unfinished words, and until when the rest may come.
    pending: Option<(String, Instant)>,
    /// The recording that is being written down was cut in the middle of the speech.
    cut: bool,
    previous: Option<(String, Instant)>,
    seq: u64,
}
