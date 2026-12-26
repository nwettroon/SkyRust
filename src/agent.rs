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
    pub live_alone: bool,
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
    pending: Option<(String, Instant)>,
    previous: Option<(String, Instant)>,
    seq: u64,
}

impl AppState {
    pub fn new(config: Config) -> Arc<Self> {
        let ollama = OllamaClient::new(config.ollama_url.clone());
        let llama_omni = LlamaOmniClient::new(llama_port());
        let stt = SttClient::new(config.whisper_port);
        let tts = TtsEngine::new(config.piper_bin.clone(), config.piper_model.clone());
        let overlay = OverlayHud::new(config.enable_overlay);
        let ai_cursor = AiCursorHud::new(config.virtual_cursor);
        let live_vision = LiveFrameBuffer::new();
        let file_log = SessionLogger::new("logs/latest.log");
        let cursor_speed = CursorSpeed::from_str_lossy(&config.cursor_speed);
        let target_fps = config.target_fps.clamp(0.2, 60.0);
        let frames_per_step = config.frames_per_step.clamp(1, 6);
        let kv_cache_tokens = normalize_kv_cache_tokens(config.kv_cache_tokens);
        let enable_tts = config.enable_tts;
        let model = config.model.clone();
        let (desktop_model, game_model) = (config.model.clone(), config.game_model.clone());
        let language = Language::from_str_lossy(&config.language);
        let desktop_res = (config.desktop_width, config.desktop_height);
        let game_res = (config.game_width, config.game_height);

        let mut logs = VecDeque::with_capacity(80);
        logs.push_back(LogEntry {
            time: now_hms(),
            level: "info".into(),
            message: "تم تشغيل SkyRust بنجاح — جاهز للأوامر الصوتية والنصية.".into(),
        });

        Arc::new(Self {
            config,
            inner: RwLock::new(InnerState {
                mode: AgentMode::Desktop,
                language,
                model,
                user_override_model: false,
                cursor_speed,
                target_fps,
                frames_per_step,
                kv_cache_tokens,
                desktop_res,
                game_res,
                desktop_model,
                game_model,
                available_models: Vec::new(),
                model_sizes: Vec::new(),
                loaded_models: Vec::new(),
                plan_steps: Vec::new(),
                task_queue: VecDeque::new(),
                ollama_ok: false,
                whisper_ok: false,
                piper_ok: false,
                llama_ok: false,
                llama_model: list_llama_omni_models()
                    .into_iter()
                    .next()
                    .map(|m| m.id)
                    .unwrap_or_else(|| "lfm3-omni-2b-q8".to_string()),
                llama_voice: "male".to_string(),
                download: DownloadState::default(),
                active_goal: String::new(),
                last_reply: String::new(),
                telemetry: Telemetry {
                    capture_ms: 0,
                    llm_ms: 0,
                    action_ms: 0,
                    stt_ms: 0,
                    actual_fps: 0.0,
                    steps_done: 0,
                },
                logs,
                latest_jpeg: Vec::new(),
                last_click: None,
            }),
            stop_flag: AtomicBool::new(false),
            running_flag: AtomicBool::new(false),
            recording_flag: AtomicBool::new(false),
            always_listen_flag: AtomicBool::new(false),
            vad_hearing_flag: AtomicBool::new(false),
            tts_flag: AtomicBool::new(enable_tts),
            llama_mode_flag: AtomicBool::new(false),
            live_listens: AtomicBool::new(false),
            task_gen: std::sync::atomic::AtomicU64::new(0),
            next_queue_id: std::sync::atomic::AtomicU64::new(1),
            ollama,
            llama_omni,
            stt,
            tts,
            overlay,
            ai_cursor,
            live_vision,
            memory: RwLock::new(MemoryStore::load("memory.json")),
            file_log,
            whisper_mgr: std::sync::Mutex::new(None),
            llama_mgr: std::sync::Mutex::new(None),
            opened_window: std::sync::atomic::AtomicIsize::new(0),
            long_gen: std::sync::atomic::AtomicU64::new(0),
            step_failed: AtomicBool::new(false),
            pending_pick: std::sync::Mutex::new(None),
            last_click: std::sync::Mutex::new(None),
            focus: std::sync::Mutex::new(None),
            last_said: std::sync::Mutex::new(None),
            sure_name: std::sync::Mutex::new(None),
            last_tab: std::sync::Mutex::new(None),
            pending_uninstall: std::sync::Mutex::new(None),
            use_memory: AtomicBool::new(crate::prefs::Prefs::load().use_memory.unwrap_or(true)),
            live_alone: AtomicBool::new({
                let p = crate::prefs::Prefs::load();
                crate::ollama::FREE.store(p.free_model.unwrap_or(false), Ordering::Relaxed);
                p.live_alone.unwrap_or(false)
            }),
            direct_voice: AtomicBool::new(crate::prefs::Prefs::load().direct_voice.unwrap_or(false)),
            translate: AtomicBool::new(crate::prefs::Prefs::load().translate.unwrap_or(true)),
            rest_look: AtomicBool::new(crate::prefs::Prefs::load().rest_look.unwrap_or(true)),
            eyes: std::sync::atomic::AtomicU8::new(crate::prefs::Prefs::load().eyes.unwrap_or(EYES_AUTO)),
            nemotron: AtomicBool::new(crate::prefs::Prefs::load().nemotron.unwrap_or(false)),
            cohere: AtomicBool::new(crate::prefs::Prefs::load().cohere.unwrap_or(false)),
            desktop_percent: std::sync::atomic::AtomicU8::new(crate::prefs::Prefs::load().desktop_percent.unwrap_or(0).min(100)),
            game_percent: std::sync::atomic::AtomicU8::new(crate::prefs::Prefs::load().game_percent.unwrap_or(0).min(100)),
            hears: std::sync::atomic::AtomicU8::new(Language::choice(&crate::prefs::Prefs::load().hear_language.unwrap_or(language.code().into()))),
            replies: std::sync::atomic::AtomicU8::new({
                let p = crate::prefs::Prefs::load();
                crate::borderless::ON.store(p.game_bar.unwrap_or(true), Ordering::Relaxed);
                Language::choice(&p.reply_language.unwrap_or(language.code().into()))
            }),
            last_goal: std::sync::Mutex::new((0, String::new())),
            talk: std::sync::Mutex::new(VecDeque::new()),
            lesson_gen: std::sync::atomic::AtomicU64::new(0),
            status_cache_gen: std::sync::atomic::AtomicU64::new(1),
            programs_cache: std::sync::Mutex::new(None),
            disk_cache: std::sync::Mutex::new(None),
            voice_join: std::sync::Mutex::new(VoiceJoin::default()),
        })
    }

    /// Starts a spoken command, first waiting for the rest of it when it is clearly unfinished
    /// ("search for" ... "Minecraft").
    pub async fn start_voice_command(self: &Arc<Self>, text: String) {
        let (decision, seq) = {
            let mut vj = self.voice_join.lock().unwrap();
            let fresh = |v: Option<(String, Instant)>| {
                v.filter(|(_, at)| at.elapsed() <= VOICE_JOIN_WINDOW)
                    .map(|(t, _)| t)
            };
            let pending = fresh(vj.pending.take());
            let previous = fresh(vj.previous.take());
            let d = crate::intent::join_voice(pending.as_deref(), previous.as_deref(), &text);
            match &d {
                VoiceDecision::Run(t) => vj.previous = Some((t.clone(), Instant::now())),
                VoiceDecision::Hold(t) => vj.pending = Some((t.clone(), Instant::now())),
            }
            vj.seq += 1;
            (d, vj.seq)
        };
        let held = match decision {
            VoiceDecision::Run(full) => {
                if full != text.trim() {
                    self.push_log("info", format!("🧩 تم دمج الأمر الصوتي: {full}"))
                        .await;
                }
                self.start_task(full, None).await;
                return;
            }
            VoiceDecision::Hold(t) => t,
        };
        self.push_log("info", format!("⏳ الأمر ناقص، أنتظر تكملته: {held}"))
            .await;
        let st = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(VOICE_JOIN_WINDOW).await;
            // Still speaking, or something newer was heard: this fragment is handled elsewhere
            if st.vad_hearing_flag.load(Ordering::Relaxed) || st.recording_flag.load(Ordering::Relaxed)
            {
                return;
            }
            {
                let mut vj = st.voice_join.lock().unwrap();
                if vj.seq != seq || vj.pending.take().is_none() {
                    return;
                }
            }
            let lang = st.language().await;
            let ask = match lang {
                Language::Ar => format!("ما وصلني باقي الأمر بعد «{held}». أعد الأمر كاملاً."),
                Language::En => format!("I only heard \"{held}\". Please say the full command."),
            };
            st.push_log("warn", ask.clone()).await;
            st.present_reply(&ask, lang).await;
        });
    }

    pub fn forget_voice_fragments(&self) {
        let mut vj = self.voice_join.lock().unwrap();
        vj.pending = None;
        vj.previous = None;
    }

    pub async fn push_log(&self, level: &str, message: impl Into<String>) {
        let msg = message.into();
        tracing::info!("[{level}] {msg}");
        if level == "step" || msg.starts_with("🎯") || msg.contains("المقصود رقم") {
            note_did(msg.split_once(": ").map_or(msg.as_str(), |m| m.1));
        }
        self.file_log.log(&level.to_ascii_uppercase(), &msg);
        let mut guard = self.inner.write().await;
        if guard.logs.len() >= 60 {
            guard.logs.pop_front();
        }
        guard.logs.push_back(LogEntry {
            time: now_hms(),
            level: level.to_string(),
            message: msg,
        });
    }

    pub async fn language(&self) -> Language {
        self.inner.read().await.language
    }

    pub async fn set_language(&self, lang: Language) {
        {
            let mut guard = self.inner.write().await;
            guard.language = lang;
        }
        self.hears.store(Language::choice(lang.code()), Ordering::Relaxed);
        self.replies.store(Language::choice(lang.code()), Ordering::Relaxed);
        let msg = match lang {
            Language::Ar => "تم تحويل اللغة إلى العربية (استماع + ردود)",
            Language::En => "Switched language to English (listen + replies)",
        };
        self.push_log("info", format!("🌐 {msg}")).await;
        self.overlay.show_message("SkyRust", msg, lang.is_rtl(), 3000);
    }

    /// "both", "ar" or "en".
    pub fn hear_language(&self) -> &'static str {
        Language::choice_name(self.hears.load(Ordering::Relaxed))
    }

    /// Whisper finds out by itself which of several languages it hears.
    pub fn whisper_language(&self) -> &'static str {
        match self.hear_language() {
            "both" => "auto",
            one => one,
        }
    }

    pub async fn set_hear_language(self: &Arc<Self>, who: &str) {
        let c = Language::choice(who);
        self.hears.store(c, Ordering::Relaxed);
        crate::prefs::update(|p| p.hear_language = Some(Language::choice_name(c).into()));
        self.push_log("info", ["👂 أسمع عربي وإنجليزي مع بعض.", "👂 أسمع عربي فقط.", "👂 أسمع إنجليزي فقط."][c as usize]).await;
        self.follow_ears().await;
    }

    pub async fn set_reply_language(&self, who: &str) {
        let c = Language::choice(who);
        self.replies.store(c, Ordering::Relaxed);
        crate::prefs::update(|p| p.reply_language = Some(Language::choice_name(c).into()));
        if c > 0 {
            self.inner.write().await.language = if c == 1 { Language::Ar } else { Language::En };
        }
        self.push_log("info", ["💬 أرد بنفس اللغة اللي تكلمني فيها.", "💬 أرد بالعربي فقط.", "💬 أرد بالإنجليزي فقط."][c as usize]).await;
    }

    /// With both chosen, the answer comes in the language that was just spoken.
    async fn follow_language(&self, said: &str) {
        if self.replies.load(Ordering::Relaxed) == 0 {
            if let Some(l) = crate::ollama::script_of(said) {
                self.inner.write().await.language = l;
            }
        }
    }

    /// Something the user wrote into the memory. "When I say X, press Y" becomes a lesson that is carried out.
    pub async fn write_memory(&self, text: String) -> Option<MemoryItem> {
        let text = text.trim().to_string();
        if let Some((on, how)) = crate::learn::parse_lesson(&text, "").filter(|l| crate::intent::parse_combo(&l.1).is_some()) {
            let mut m = self.memory.write().await;
            m.teach(&on, &how);
            return m.items().last().cloned();
        }
        self.add_memory(text).await
    }

    /// Moves its own pointer when the user chose that, never the user's.
    fn hand(&self) -> InputController {
        InputController::with_cursor(self.ai_cursor.clone(), self.ai_cursor.is_enabled())
    }

    pub async fn present_reply(&self, text: &str, lang: Language) {
        if let Some(e) = crate::voice::trouble() {
            self.push_log("warn", format!("🔇 آخر رد ما انقرأ بالصوت: {e}")).await;
        }
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        self.overlay
            .show_message("SkyRust", clean, lang.is_rtl(), reading_ms(clean, self.config.overlay_duration_ms));
        if self.tts_flag.load(Ordering::Relaxed) {
            let (voice, llama_model) = {
                let guard = self.inner.read().await;
                (guard.llama_voice.clone(), guard.llama_model.clone())
            };
            let use_llama = self.llama_mode_flag.load(Ordering::Relaxed)
                && active_llama_tts_supported(&llama_model);
            if !self.tts.finish(clean) {
                self.tts.speak_with_engine(clean, lang, use_llama, &voice);
            }
        }
    }

    /// The next answer is shown and spoken while the model writes it.
    fn reply_aloud(self: &Arc<Self>) {
        // The live model has its own way, and in a long command the questions come at the end
        if self.llama_mode_flag.load(Ordering::Relaxed) || asks_later(self) {
            crate::voice::watch(None);
            return;
        }
        let speaks = self.tts_flag.load(Ordering::Relaxed) && crate::supertonic::chosen();
        let st = self.clone();
        crate::voice::watch(Some(crate::voice::Aloud::new(speaks.then(|| self.tts.clone()), move |text| {
            let rtl = crate::ollama::script_of(text) == Some(Language::Ar);
            st.overlay.show_message("SkyRust", text, rtl, 8000);
            if let Ok(mut inner) = st.inner.try_write() {
                inner.last_reply = text.to_string();
            }
        })));
    }

    pub async fn speak_if_enabled(&self, text: &str) {
        let lang = self.language().await;
        if self.tts_flag.load(Ordering::Relaxed) && !text.trim().is_empty() {
            let (voice, llama_model) = {
                let guard = self.inner.read().await;
                (guard.llama_voice.clone(), guard.llama_model.clone())
            };
            let use_llama = self.llama_mode_flag.load(Ordering::Relaxed)
                && active_llama_tts_supported(&llama_model);
            self.tts.speak_with_engine(text, lang, use_llama, &voice);
        }
    }

    pub async fn set_llama_voice(&self, voice: &str) -> &'static str {
        let v = normalize_llama_voice(voice);
        let (lang, llama_model) = {
            let mut guard = self.inner.write().await;
            guard.llama_voice = v.to_string();
            (guard.language, guard.llama_model.clone())
        };
        let label = if v == "female" { "أنثى" } else { "ذكر" };
        self.push_log("info", format!("🎙️ تم تغيير صوت LFM3-Omni إلى: {label}"))
            .await;
        if self.llama_mode_flag.load(Ordering::Relaxed)
            && self.tts_flag.load(Ordering::Relaxed)
            && active_llama_tts_supported(&llama_model)
        {
            let sample = match lang {
                Language::Ar => "مرحباً، هذا صوتي الجديد.",
                Language::En => "Hello, this is my new voice.",
            };
            self.tts.speak_with_engine(sample, lang, true, v);
        }
        v
    }

    pub async fn emergency_stop(&self, reason: &str) {
        self.tts.interrupt();
        self.stop_flag.store(true, Ordering::SeqCst);
        self.task_gen.fetch_add(1, Ordering::SeqCst);
        self.running_flag.store(false, Ordering::SeqCst);
        // Everything that was still to come goes too: the queue, steps waiting for "continue", open questions
        self.forget_voice_fragments();
        WAITING.lock().unwrap().take();
        self.pending_pick.lock().unwrap().take();
        self.pending_uninstall.lock().unwrap().take();
        MEANT.lock().unwrap().take();
        LATER.lock().unwrap().clear();
        CURRENT.lock().unwrap().take();
        self.inner.write().await.task_queue.clear();
        let lang = self.language().await;
        note_did(&format!("you stopped, because of this: {reason}"));
        let msg = format!("🛑 إيقاف فوري: {reason}");
        self.push_log("warn", msg.clone()).await;
        self.overlay
            .show_message("SkyRust", &msg, lang.is_rtl(), 2800);
    }

    /// Whether "yes" or "no" would be an answer right now.
    pub fn is_asking(&self) -> bool {
        self.pending_pick.lock().unwrap().as_ref().is_some_and(|p| p.asked.elapsed() < PICK_WAIT)
            || self.pending_uninstall.lock().unwrap().as_ref().is_some_and(|p| p.0.elapsed() < PICK_WAIT)
            || MEANT.lock().unwrap().as_ref().is_some_and(|p| p.0.elapsed() < PICK_WAIT)
            || self.asks_how()
    }

    /// A job of a long command did not work and the user was just asked what to do about it.
    fn asks_how(&self) -> bool {
        CURRENT.lock().unwrap().as_ref().is_some_and(|c| matches!(c.trouble, Trouble::Wrong(_)) && c.asked.elapsed() < PICK_WAIT)
    }

    /// Whether this text answers the question that is open right now.
    pub fn is_answer(&self, text: &str) -> bool {
        let picks = self.pending_pick.lock().unwrap().as_ref().is_some_and(|p| p.asked.elapsed() < PICK_WAIT && p.reply(text).is_some());
        picks || (self.is_asking() && crate::intent::yes_or_no(text).is_some()) || (self.asks_how() && again_or_leave(text).is_some())
    }

    fn note_click(&self, goal: &str) {
        if let Some(want) = crate::target::wanted(goal) {
            let page = crate::choices::page_key(&foreground_title());
            self.name_it(&want);
            *self.last_click.lock().unwrap() = Some(LastClick { at: Instant::now(), page, want });
        }
    }

    fn name_it(&self, what: &str) {
        *self.focus.lock().unwrap() = Some((Instant::now(), what.to_string()));
    }

    /// "Press it" -> "click the dislike button", when something was named shortly before.
    fn resolve_it(&self, goal: &str) -> Option<String> {
        use crate::page::It;
        let it = crate::page::refers(goal)?;
        let (at, what) = self.focus.lock().unwrap().clone()?;
        let link = ["link", "url", "رابط"].iter().any(|l| what.to_lowercase().contains(l));
        let fresh = Duration::from_secs(if it == It::Open { 90 } else { 180 });
        (at.elapsed() < fresh).then_some(())?;
        match it {
            It::Copy => link.then(|| "copy the link".to_string()),
            It::Mark => Some(format!("where is {what}")),
            _ => Some(format!("click {what}")),
        }
    }

    /// A command with several steps, a repeated one or a game is running.
    pub fn long_task_running(&self) -> bool {
        self.running_flag.load(Ordering::Relaxed)
            && self.long_gen.load(Ordering::SeqCst) == self.task_gen.load(Ordering::SeqCst)
    }

    /// Something was heard during a long task: only a clear order may end it.
    pub async fn hear_during_long_task(self: &Arc<Self>, text: String) {
        let text = text.trim().to_string();
        if crate::intent::stops_long_task(&text) {
            self.push_log("user", format!("🗣️ {text}")).await;
            self.emergency_stop(&format!("أمر صوتي: {text}")).await;
        } else if let Some(h) = crate::mend::hint(&text).filter(|_| crate::input::mouse_is_captured() && PLAYED.lock().unwrap().as_ref().is_some_and(|p| p.0.elapsed() < Duration::from_secs(20))) {
            // Help for the one who plays, no command that ends the game
            self.push_log("user", format!("🗣️ {text}")).await;
            self.push_log("info", format!("🎮 تلميح منك: {}", h.keys.join("+"))).await;
            *HINT.lock().unwrap() = Some(h);
        } else if crate::intent::looks_like_command(&text) {
            self.push_log("user", format!("🗣️ {text}")).await;
            self.start_voice_command(text).await;
        } else if !text.is_empty() {
            self.push_log("info", format!("👂 سمعت «{text}» وكملت المهمة. قل «وقف» إذا تبي توقفها.")).await;
        }
    }

    /// A sound was heard: the assistant stops talking and listens. A cough or the video itself used to end the
    /// task as well; now only words do, a new command or "stop".
    pub fn barge_in(&self) {
        self.tts.hold();
    }

    /// Off: ready commands run at once. On: the model alone decides, with the mouse and the keyboard.
    pub async fn set_free(&self, on: bool) {
        crate::ollama::FREE.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.free_model = Some(on));
        let msg = if on { "🧪 قائمة الأوامر مطفية: الموديل يفكر ويتحكم لحاله." } else { "📋 قائمة الأوامر شغالة." };
        self.push_log("info", msg).await;
    }

    pub async fn set_rest_look(&self, on: bool) {
        self.rest_look.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.rest_look = Some(on));
        let msg = if on { "👁️ أحلل الشاشة وأنت ساكت، فتكون جاهزة قبل أمرك." } else { "👁️ ما أحلل الشاشة إلا لما تبدأ تتكلم." };
        self.push_log("info", msg).await;
    }

    pub async fn set_translate(&self, on: bool) {
        self.translate.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.translate = Some(on));
        let msg = if on { "🌐 كلامك العربي يتترجم للإنجليزي قبل ما يوصل للموديل." } else { "🌐 الترجمة مطفية: الموديل يوصله كلامك بالعربي." };
        self.push_log("info", msg).await;
    }

    pub async fn cycle_mode(self: &Arc<Self>) -> AgentMode {
        let (new_mode, lang, active_model) = {
            let mut guard = self.inner.write().await;
            guard.mode = guard.mode.next();
            self.apply_mode_model(&mut guard);
            guard.latest_jpeg.clear();
            (guard.mode, guard.language, guard.model.clone())
        };
        self.spawn_auto_unload(active_model);
        let label = new_mode.label_ar();
        let text = format!("تم التبديل إلى {label}");
        self.push_log("info", text.clone()).await;
        self.overlay
            .show_message("SkyRust", &text, lang.is_rtl(), 2500);
        self.speak_if_enabled(&text).await;
        new_mode
    }

    pub async fn set_mode(self: &Arc<Self>, mode: AgentMode) {
        let active_model = {
            let mut guard = self.inner.write().await;
            guard.mode = mode;
            self.apply_mode_model(&mut guard);
            guard.latest_jpeg.clear();
            guard.model.clone()
        };
        self.spawn_auto_unload(active_model.clone());
        self.push_log(
            "info",
            format!("الوضع الحالي: {} (الموديل: {active_model})", mode.label_ar()),
        )
        .await;
    }

    fn spawn_auto_unload(self: &Arc<Self>, keep_model: String) {
        let st = self.clone();
        tokio::spawn(async move {
            if let Ok(n) = st.ollama.unload_all_except(Some(&keep_model)).await {
                if n > 0 {
                    st.push_log("info", format!("🧹 تم تفريغ {n} موديل غير مستخدم لتوفير VRAM والرام."))
                        .await;
                    st.refresh_health().await;
                }
            }
        });
    }

    pub async fn unload_all_models(&self) -> usize {
        let n = self.ollama.unload_all_except(None).await.unwrap_or(0);
        self.refresh_health().await;
        self.push_log(
            "info",
            format!("🧹 تم تفريغ جميع الموديلات من كرت الشاشة والرام ({n})."),
        )
        .await;
        n
    }

    pub async fn add_memory(&self, text: String) -> Option<MemoryItem> {
        let item = self.memory.write().await.add(text);
        if let Some(ref it) = item {
            self.push_log("info", format!("🧠 تم الحفظ في الذاكرة: {}", it.text))
                .await;
        }
        item
    }

    pub async fn set_use_memory(&self, on: bool) {
        self.use_memory.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.use_memory = Some(on));
        self.push_log("info", if on { "🧠 الذاكرة شغالة." } else { "🧠 الذاكرة موقوفة مؤقتًا، وكل شي فيها محفوظ." }).await;
    }

    pub async fn set_supertonic(&self, on: bool) {
        crate::prefs::update(|p| p.supertonic = Some(on));
        self.push_log("info", if on { "🔊 الرد بصوت Supertonic. يجهز خلال ثواني." } else { "🔊 رجع الرد بالصوت العادي." }).await;
        self.follow_voice().await;
    }

    pub fn invalidate_status_cache(&self) {
        self.status_cache_gen.fetch_add(1, Ordering::Relaxed);
    }

    fn cached_programs_status(&self) -> (String, bool, Vec<(isize, String)>) {
        let gen = self.status_cache_gen.load(Ordering::Relaxed);
        {
            let guard = self.programs_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((at, cgen, ref only, gone, ref list)) = *guard {
                if cgen == gen && at.elapsed() < PROGRAMS_CACHE_TTL {
                    return (only.clone(), gone, list.clone());
                }
            }
        }
        let all = crate::uia::programs();
        let (only_name, only_gone) = crate::only::status_from(&all);
        let only_short = if only_name.is_empty() {
            String::new()
        } else {
            short_title(&only_name)
        };
        let list = named_once(all);
        *self.programs_cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((
            Instant::now(),
            gen,
            only_short.clone(),
            only_gone,
            list.clone(),
        ));
        (only_short, only_gone, list)
    }

    fn cached_disk_status(&self) -> DiskModelsSnapshot {
        let gen = self.status_cache_gen.load(Ordering::Relaxed);
        {
            let guard = self.disk_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((at, cgen, ref snap)) = *guard {
                if cgen == gen && at.elapsed() < DISK_CACHE_TTL {
                    return snap.clone();
                }
            }
        }
        let llama_models = list_llama_omni_models();
        let snap = DiskModelsSnapshot {
            nemotron_ready: crate::nemotron::installed(),
            cohere_ready: crate::cohere::installed(),
            supertonic_ready: crate::supertonic::installed(),
            llama_installed: !llama_models.is_empty(),
            llama_models,
        };
        *self.disk_cache.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((Instant::now(), gen, snap.clone()));
        snap
    }

    /// Supertonic runs only while it is chosen. A live model speaks itself, so it does not start with one.
    pub async fn follow_voice(&self) {
        self.invalidate_status_cache();
        let on = crate::prefs::Prefs::load().supertonic.unwrap_or(false) && crate::supertonic::installed();
        crate::supertonic::choose(on);
        if !on {
            let _ = tokio::task::spawn_blocking(crate::supertonic::stop).await;
        } else if self.tts_flag.load(Ordering::Relaxed) && !self.llama_mode_flag.load(Ordering::Relaxed) {
            match tokio::task::spawn_blocking(crate::supertonic::start).await.unwrap_or_else(|e| Err(e.into())) {
                Ok(()) => self.push_log("info", "🔊 صوت Supertonic جاهز.").await,
                Err(e) => self.push_log("warn", format!("Supertonic ما اشتغل، يبقى الصوت العادي: {e}")).await,
            }
        }
    }

    /// Nemotron runs only while it is chosen and English is spoken: it takes 700 MB of memory.
    pub async fn follow_ears(&self) {
        self.invalidate_status_cache();
        if self.cohere.load(Ordering::Relaxed) {
            let _ = tokio::task::spawn_blocking(crate::nemotron::stop).await;
            match tokio::task::spawn_blocking(crate::cohere::start).await.unwrap_or_else(|e| Err(e.into())) {
                Ok(()) => self.push_log("info", "👂 Cohere جاهز ويسمعك.").await,
                Err(e) => self.push_log("warn", format!("Cohere ما اشتغل، يبقى Whisper: {e}")).await,
            }
            return;
        }
        let _ = tokio::task::spawn_blocking(crate::cohere::stop).await;
        if self.nemotron.load(Ordering::Relaxed) && self.hear_language() == "en" {
            if let Err(e) = tokio::task::spawn_blocking(crate::nemotron::start).await.unwrap_or_else(|e| Err(e.into())) {
                self.push_log("warn", format!("Nemotron ما اشتغل، يبقى Whisper: {e}")).await;
            }
        } else {
            let _ = tokio::task::spawn_blocking(crate::nemotron::stop).await;
        }
    }

    /// "whisper", "nemotron" (English only) or "cohere".
    pub async fn set_ears(&self, who: &str) {
        let (nemotron, cohere) = (who == "nemotron", who == "cohere");
        self.nemotron.store(nemotron, Ordering::Relaxed);
        self.cohere.store(cohere, Ordering::Relaxed);
        crate::prefs::update(|p| {
            p.nemotron = Some(nemotron);
            p.cohere = Some(cohere);
        });
        self.push_log("info", if cohere { "👂 يسمعك Cohere. يجهز خلال ثواني." } else if nemotron { "👂 الإنجليزي يسمعه Nemotron." } else { "👂 يسمعك Whisper." }).await;
        self.follow_ears().await;
    }

    pub async fn set_eyes(self: &Arc<Self>, eyes: u8) {
        let eyes = eyes.min(EYES_PICTURE);
        self.eyes.store(eyes, Ordering::Relaxed);
        crate::prefs::update(|p| p.eyes = Some(eyes));
        let msg = ["👁️ قراءة الشاشة: تلقائي.", "👁️ قراءة الشاشة: أسماء الأزرار من ويندوز فقط.", "👁️ قراءة الشاشة: الموديل يشوف الصورة بنفسه."][eyes as usize];
        self.push_log("info", msg).await;
    }

    /// The names of what is on the screen are read while the command is still being understood.
    pub fn look_ahead(&self) {
        if self.eyes.load(Ordering::Relaxed) != EYES_PICTURE && !crate::input::mouse_is_captured() {
            crate::uia::read_ahead();
        }
    }

    /// Hearing directly means acting too: the normal model takes no sound.
    pub async fn set_direct_voice(self: &Arc<Self>, on: bool) -> anyhow::Result<()> {
        self.direct_voice.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.direct_voice = Some(on));
        let msg = if on { "🎙️ صوت مباشر: الموديل يسمعك بدون تحويل لنص." } else { "🎙️ رجعت أكتب الكلام أول وبعدها أنفذ." };
        self.push_log("info", msg).await;
        if self.llama_mode_flag.load(Ordering::Relaxed) {
            let model = self.inner.read().await.llama_model.clone();
            self.set_llama_model(model).await?;
        }
        Ok(())
    }

    /// Restarts a running live model in its new role; Ollama's model leaves the card with it.
    pub async fn set_live_alone(self: &Arc<Self>, on: bool) -> anyhow::Result<()> {
        self.live_alone.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.live_alone = Some(on));
        let msg = if on { "⚡ موديل البث يشتغل لحاله: يسمع ويفهم وينفذ." } else { "⚡ موديل البث يسمع، والموديل العادي يفهم وينفذ." };
        self.push_log("info", msg).await;
        if self.llama_mode_flag.load(Ordering::Relaxed) {
            let model = self.inner.read().await.llama_model.clone();
            self.set_llama_model(model).await?;
        }
        Ok(())
    }

    /// The live model does the looking and clicking itself.
    fn live_acts(&self) -> bool {
        self.llama_mode_flag.load(Ordering::Relaxed) && !self.live_listens.load(Ordering::Relaxed)
    }

    /// Both models share the graphics card: with 4096 tokens there is room left for a playing video.
    fn ctx_beside_live(&self, kv: u32) -> u32 {
        let beside = self.llama_mode_flag.load(Ordering::Relaxed) && self.live_listens.load(Ordering::Relaxed);
        if beside { if kv == 0 { 4096 } else { kv.min(4096) } } else { kv }
    }

    /// Small live models hear better than Whisper but understood only half of 101 test requests,
    /// qwen3-vl 4b 92. With a normal model installed the live one is its ear. Returns its context size.
    async fn choose_live_role(&self, live_model: &str, kv: u32) -> u32 {
        let g = self.inner.read().await;
        let helper = g.available_models.contains(&g.model) && g.model.starts_with("qwen3-vl");
        let acts = self.live_alone.load(Ordering::Relaxed) || self.direct_voice.load(Ordering::Relaxed);
        let listens = helper && live_model.starts_with("lfm3") && !acts;
        self.live_listens.store(listens, Ordering::Relaxed);
        crate::llama_rt::LISTENS_ONLY.store(listens, Ordering::Relaxed);
        if listens { 2048 } else { kv }
    }

    /// What the model should know from the memory for this command.
    async fn recall(&self, goal: &str, mode: AgentMode) -> String {
        if !self.use_memory.load(Ordering::Relaxed) {
            return String::new();
        }
        self.memory.read().await.format_for_prompt(goal, mode == AgentMode::Game)
    }

    /// Removes a model from the disk; "live:<id>" names a live one.
    pub async fn delete_model(self: &Arc<Self>, model: String) -> anyhow::Result<()> {
        if let Some(id) = model.strip_prefix("live:") {
            if self.llama_mode_flag.load(Ordering::Relaxed) {
                self.set_llama_mode(false).await?;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            crate::llama_rt::delete_live_model(id)?;
        } else {
            self.ollama.delete_model(&model).await?;
        }
        self.push_log("info", format!("🗑️ انحذف الموديل من الجهاز: {model}")).await;
        self.refresh_health().await;
        Ok(())
    }

    pub async fn delete_memory(&self, id: u64) -> bool {
        let ok = self.memory.write().await.remove(id);
        if ok {
            self.push_log("info", "تم حذف عنصر من الذاكرة.").await;
        }
        ok
    }

    pub async fn clear_memories(&self) {
        self.memory.write().await.clear();
        self.push_log("info", "تم مسح الذاكرة الدائمة.").await;
    }

    pub async fn enqueue_task(self: &Arc<Self>, text: String, mode_override: Option<AgentMode>) {
        let clean = text.trim().to_string();
        if clean.is_empty() {
            return;
        }
        if !self.running_flag.load(Ordering::Relaxed) {
            self.start_task(clean, mode_override).await;
            return;
        }
        let mode = match mode_override {
            Some(m) => m,
            None => self.inner.read().await.mode,
        };
        let id = self.next_queue_id.fetch_add(1, Ordering::SeqCst);
        {
            let mut guard = self.inner.write().await;
            guard.task_queue.push_back(QueuedTask {
                id,
                text: clean.clone(),
                mode,
            });
        }
        self.push_log("info", format!("📋 أُضيفت المهمة للطابور: {clean}"))
            .await;
    }

    pub async fn remove_queued_task(&self, id: u64) {
        let mut guard = self.inner.write().await;
        guard.task_queue.retain(|t| t.id != id);
    }

    pub async fn clear_queue(&self) {
        let mut guard = self.inner.write().await;
        guard.task_queue.clear();
        drop(guard);
        self.push_log("info", "تم مسح طابور المهام.").await;
    }

    fn apply_mode_model(&self, guard: &mut InnerState) {
        if guard.user_override_model {
            return;
        }
        let preferred = match guard.mode {
            AgentMode::Game => &guard.game_model,
            AgentMode::Desktop | AgentMode::Ask => &guard.desktop_model,
        };
        if guard.available_models.is_empty()
            || guard.available_models.iter().any(|m| m == preferred)
        {
            guard.model = preferred.clone();
        } else if let Some(m) = guard.available_models.iter().find(|m| sees_images(m)) {
            // The chosen model is not on this computer: use one that is
            guard.model = m.clone();
        }
    }

    /// Chooses the model of one mode ("desktop" or "game") and remembers it.
    pub async fn assign_model(self: &Arc<Self>, model: String, role: &str) {
        let is_game = role == "game";
        let active = {
            let mut guard = self.inner.write().await;
            if is_game {
                guard.game_model = model.clone();
            } else {
                guard.desktop_model = model.clone();
            }
            guard.user_override_model = false;
            self.apply_mode_model(&mut guard);
            guard.model.clone()
        };
        crate::prefs::update(|p| {
            let slot = if is_game { &mut p.game_model } else { &mut p.model };
            *slot = Some(model.clone());
        });
        if self.llama_mode_flag.load(Ordering::Relaxed) {
            let _ = self.set_llama_mode(false).await;
        }
        self.spawn_auto_unload(active);
        let place = if is_game { "الألعاب" } else { "سطح المكتب" };
        self.push_log("info", format!("موديل {place}: {model}")).await;
    }

    /// The mode buttons of the window: the best measured model and settings for that kind of work.
    /// Whatever the user changes afterwards stays until the button is pressed again.
    pub async fn apply_preset(self: &Arc<Self>, mode: AgentMode) {
        let game = match mode {
            AgentMode::Game => true,
            AgentMode::Desktop => false,
            AgentMode::Ask => return,
        };
        // Trees broken in 45 s of the 3D test world: 4b 3-4, 2b 2-3, LFM3 live 0-1
        let role = if game { "game" } else { "desktop" };
        let wanted = [auto::MODEL, auto::SMALL_MODEL];
        let model = {
            let g = self.inner.read().await;
            wanted.iter().find(|m| g.available_models.iter().any(|a| a == *m)).map(|m| m.to_string())
        };
        match model {
            Some(m) => self.assign_model(m, role).await,
            None => {
                self.push_log("warn", format!("الأفضل لهذا الوضع موديل {}، تقدر تحمله من صفحة الموديلات.", wanted[0])).await;
            }
        }
        self.auto_picture().await;
    }

    /// Size of the pictures, speed and room for the model, as we suggest them.
    async fn auto_picture(self: &Arc<Self>) {
        self.set_picture_percent(auto::DESKTOP_PERCENT, false).await;
        self.set_picture_percent(auto::GAME_PERCENT, true).await;
        self.set_fps(auto::FPS, Some(auto::FRAMES)).await;
        let _ = self.set_kv_cache(auto::KV_CACHE).await;
        crate::prefs::update(|p| {
            (p.target_fps, p.frames_per_step, p.kv_cache_tokens) = (Some(auto::FPS), Some(auto::FRAMES), Some(auto::KV_CACHE));
        });
    }

    /// The "automatic settings" button. What is not on this PC yet is chosen once it is downloaded.
    pub async fn auto_settings(self: &Arc<Self>) {
        self.auto_picture().await;
        self.set_hear_language("en").await;
        self.set_reply_language("en").await;
        self.set_translate(true).await;
        self.tts_flag.store(true, Ordering::Relaxed);
        crate::prefs::update(|p| p.enable_tts = Some(true));
        if crate::nemotron::installed() {
            self.set_ears("nemotron").await;
        }
        if crate::supertonic::installed() {
            self.set_supertonic(true).await;
        }
        self.push_log("info", "⚙️ تم ضبط الإعدادات التلقائية.").await;
    }

    pub async fn set_cursor_speed(&self, speed: CursorSpeed) {
        {
            let mut guard = self.inner.write().await;
            guard.cursor_speed = speed;
        }
        self.push_log("info", format!("⚡ تم تغيير سرعة حركة الماوس إلى: {speed:?}"))
            .await;
    }

    pub async fn set_fps(&self, target_fps: f32, frames_per_step: Option<usize>) {
        let fps = target_fps.clamp(0.2, 60.0);
        let frames = {
            let mut guard = self.inner.write().await;
            guard.target_fps = fps;
            if let Some(f) = frames_per_step {
                guard.frames_per_step = f.clamp(1, 6);
            }
            guard.frames_per_step
        };
        self.push_log(
            "info",
            format!("🎞️ تم ضبط معدل الإطارات: {fps:.1} FPS ({frames} إطار/قرار)"),
        )
        .await;
    }

    pub async fn set_kv_cache(self: &Arc<Self>, tokens: u32) -> anyhow::Result<u32> {
        let norm = normalize_kv_cache_tokens(tokens);
        {
            let mut guard = self.inner.write().await;
            guard.kv_cache_tokens = norm;
        }
        if norm == 0 {
            self.push_log("info", "🧠 تم تعطيل KV-Cache (سيتم إعادة حساب كل خطوة).")
                .await;
        } else {
            self.push_log(
                "info",
                format!("🧠 تم ضبط حجم KV-Cache إلى {}K توكن/فتحة ({norm} توكن).", norm / 1024),
            )
            .await;
        }

        if self.llama_mode_flag.load(Ordering::Relaxed) {
            self.push_log(
                "info",
                "🔄 جاري إعادة تشغيل llama-server لتطبيق حجم KV-Cache الجديد...",
            )
            .await;
            let llama_model = self.inner.read().await.llama_model.clone();
            {
                let mut mgr = self.llama_mgr.lock().unwrap();
                *mgr = None;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            let live_ctx = self.choose_live_role(&llama_model, norm).await;
            {
                let mut mgr = self.llama_mgr.lock().unwrap();
                *mgr = Some(LlamaServerManager::start(llama_port(), &llama_model, live_ctx)?);
            }
            let ready = self.llama_omni.wait_ready(Duration::from_secs(45)).await;
            if !ready {
                *self.llama_mgr.lock().unwrap() = None;
                self.llama_mode_flag.store(false, Ordering::Relaxed);
                self.refresh_health().await;
                return Err(anyhow::anyhow!(
                    "تعذر إعادة جاهزية llama-server بحجم KV-Cache الجديد."
                ));
            }
            self.refresh_health().await;
            self.push_log("info", "✅ تم تطبيق حجم KV-Cache الجديد على llama-server بنجاح.")
                .await;
        }

        Ok(norm)
    }

    pub async fn set_llama_model(self: &Arc<Self>, model_id: String) -> anyhow::Result<String> {
        let resolved = resolve_llama_model(&model_id)
            .ok_or_else(|| anyhow::anyhow!("موديل البث المباشر المطلوب غير متوفر على الجهاز."))?;
        let new_id = resolved.option.id.clone();
        let new_label = resolved.option.label.clone();
        let kv_tokens = {
            let mut guard = self.inner.write().await;
            guard.llama_model = new_id.clone();
            guard.kv_cache_tokens
        };
        self.push_log("info", format!("⚡ تم اختيار موديل البث المباشر: {new_label}"))
            .await;

        if self.llama_mode_flag.load(Ordering::Relaxed) {
            {
                let mut mgr = self.llama_mgr.lock().unwrap();
                *mgr = None;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _ = self.ollama.unload_all_except(None).await;
            let live_ctx = self.choose_live_role(&new_id, kv_tokens).await;
            {
                let mut mgr = self.llama_mgr.lock().unwrap();
                *mgr = Some(LlamaServerManager::start(
                    llama_port(),
                    &new_id,
                    live_ctx,
                )?);
            }
            let ready = self.llama_omni.wait_ready(Duration::from_secs(45)).await;
            if !ready {
                *self.llama_mgr.lock().unwrap() = None;
                self.llama_mode_flag.store(false, Ordering::Relaxed);
                self.refresh_health().await;
                return Err(anyhow::anyhow!("تعذر تشغيل {new_label} خلال 45 ثانية."));
            }
            self.refresh_health().await;
            self.push_log("info", format!("✅ أصبح موديل البث المباشر جاهزاً: {new_label}"))
                .await;
        }

        Ok(new_id)
    }

    pub async fn set_model(self: &Arc<Self>, model: String) {
        let clean = model.trim().to_string();
        if clean.is_empty() {
            return;
        }
        {
            let mut guard = self.inner.write().await;
            guard.model = clean.clone();
            guard.user_override_model = true;
        }
        self.spawn_auto_unload(clean.clone());
        self.push_log("info", format!("تم تغيير الموديل إلى: {clean}"))
            .await;
    }

    pub async fn set_resolution(&self, width: u32, height: u32, target: Option<&str>) {
        let w = width.clamp(320, 2560);
        let h = height.clamp(180, 1440);
        let label = {
            let mut guard = self.inner.write().await;
            let is_game = match target {
                Some("game") => true,
                Some("desktop") | Some("ask") => false,
                _ => guard.mode == AgentMode::Game,
            };
            let percent = if is_game { &self.game_percent } else { &self.desktop_percent };
            percent.store(0, Ordering::Relaxed);
            crate::prefs::update(|p| *(if is_game { &mut p.game_percent } else { &mut p.desktop_percent }) = None);
            if is_game {
                guard.game_res = (w, h);
                guard.latest_jpeg.clear();
                "وضع الألعاب"
            } else {
                guard.desktop_res = (w, h);
                guard.latest_jpeg.clear();
                "سطح المكتب"
            }
        };
        self.push_log("info", format!("📐 تم تغيير دقة {label} إلى {w}×{h}"))
            .await;
    }

    /// The picture as a part of the screen: it follows when the user changes the resolution of Windows.
    pub async fn set_picture_percent(&self, percent: u8, game: bool) {
        let percent = percent.clamp(10, 100);
        let which = if game { &self.game_percent } else { &self.desktop_percent };
        which.store(percent, Ordering::Relaxed);
        crate::prefs::update(|p| *(if game { &mut p.game_percent } else { &mut p.desktop_percent }) = Some(percent));
        let size = {
            let mut guard = self.inner.write().await;
            guard.latest_jpeg.clear();
            let (desktop, game_size) = self.picture_sizes((guard.desktop_res, guard.game_res));
            if game { game_size } else { desktop }
        };
        let label = if game { "الألعاب" } else { "سطح المكتب" };
        self.push_log("info", format!("📐 صورة {label}: {percent}% من شاشتك، يعني {}×{}", size.0, size.1)).await;
    }

    /// Sizes of the pictures for the desktop and for games on the screen as it is now.
    fn picture_sizes(&self, (desktop, game): ((u32, u32), (u32, u32))) -> ((u32, u32), (u32, u32)) {
        let (sw, sh) = crate::screen::screen_size();
        let screen = (sw.max(0) as u32, sh.max(0) as u32);
        (
            picture_size(self.desktop_percent.load(Ordering::Relaxed), desktop, screen),
            picture_size(self.game_percent.load(Ordering::Relaxed), game, screen),
        )
    }

    pub async fn active_capture_params(&self) -> (u32, u32, u8) {
        let mode = self.inner.read().await.mode;
        self.capture_params(mode).await
    }

    async fn capture_params(&self, mode: AgentMode) -> (u32, u32, u8) {
        let guard = self.inner.read().await;
        let (desktop, game) = self.picture_sizes((guard.desktop_res, guard.game_res));
        let largest = if desktop.0 * desktop.1 > game.0 * game.1 { desktop } else { game };
        crate::ollama::make_room(largest, guard.frames_per_step);
        if mode == AgentMode::Game || guard.mode == AgentMode::Game {
            (game.0, game.1, self.config.game_jpeg_quality)
        } else {
            (desktop.0, desktop.1, self.config.desktop_jpeg_quality)
        }
    }

    pub async fn ensure_whisper_started(&self) {
        let already = {
            let guard = self.whisper_mgr.lock().unwrap();
            guard.is_some()
        };
        if already {
            return;
        }
        // An engine left over from a program that was killed may still hold the usual port
        let port = crate::voice::free_port(self.config.whisper_port);
        self.stt.set_port(port);
        match WhisperServerManager::start(
            &self.config.whisper_bin,
            &self.config.whisper_model,
            port,
            self.config.whisper_threads,
        ) {
            Ok(mgr) => {
                *self.whisper_mgr.lock().unwrap() = Some(mgr);
                self.push_log("info", "جاري تشغيل محرك الصوت العربي السريع (Whisper) على المعالج...")
                    .await;
            }
            Err(e) => {
                self.push_log(
                    "warn",
                    format!("محركات الصوت غير مثبّتة بعد ({e}). حمّلها من صفحة الإعدادات."),
                )
                .await;
            }
        }
    }

    pub async fn set_download_state(
        &self,
        active: bool,
        kind: &str,
        target: &str,
        percent: u8,
        message: impl Into<String>,
        error: Option<String>,
    ) {
        let mut guard = self.inner.write().await;
        guard.download = DownloadState {
            active,
            kind: kind.to_string(),
            target: target.to_string(),
            percent,
            message: message.into(),
            error,
            ..Default::default()
        };
        if !active {
            self.invalidate_status_cache();
        }
    }

    pub async fn refresh_health(&self) {
        let models_res = self.ollama.list_models_sized().await;
        let running_res = self.ollama.list_running_models().await.unwrap_or_default();
        let whisper_ok = self.stt.health_check().await;
        let piper_ok = check_piper_ready(&self.config.piper_bin, &self.config.piper_model);
        let llama_ok = self.llama_omni.health_check().await;
        let mut guard = self.inner.write().await;
        match models_res {
            Ok(list) => {
                guard.ollama_ok = true;
                (guard.available_models, guard.model_sizes) = list.into_iter().unzip();
                let missing = !guard.available_models.contains(&guard.model);
                if missing && !guard.available_models.is_empty() {
                    guard.user_override_model = false;
                    self.apply_mode_model(&mut guard);
                }
            }
            Err(_) => {
                guard.ollama_ok = false;
            }
        }
        let aside = crate::card::saw(&running_res);
        guard.loaded_models = running_res;
        guard.whisper_ok = whisper_ok;
        guard.piper_ok = piper_ok;
        guard.llama_ok = llama_ok;
        drop(guard);
        self.invalidate_status_cache();
        if aside {
            let text = format!("⚠️ الموديل على المعالج مو على {}، عشان كذا بطيء. اضغط «شغّله على الكرت» في صفحة الأوامر.", crate::card::unused());
            self.push_log("warn", text).await;
        }
    }

    pub async fn set_llama_mode(self: &Arc<Self>, enabled: bool) -> anyhow::Result<()> {
        if enabled {
            if !is_llama_omni_installed() {
                return Err(anyhow::anyhow!(
                    "محرك llama-server أو ملفات LFM3-Omni-2B GGUF غير مثبّتة."
                ));
            }
            // Free Ollama VRAM so llama-server gets full RTX 3070 speed
            let _ = self.ollama.unload_all_except(None).await;
            let (kv_tokens, llama_model) = {
                let guard = self.inner.read().await;
                (guard.kv_cache_tokens, guard.llama_model.clone())
            };
            let live_ctx = self.choose_live_role(&llama_model, kv_tokens).await;
            {
                let mut mgr = self.llama_mgr.lock().unwrap();
                if mgr.is_none() {
                    *mgr = Some(LlamaServerManager::start(
                        llama_port(),
                        &llama_model,
                        live_ctx,
                    )?);
                }
            }
            self.push_log(
                "info",
                format!("⚡ جاري تشغيل محرك البث المباشر (llama-server CUDA + {llama_model})..."),
            )
            .await;
            let ready = self.llama_omni.wait_ready(Duration::from_secs(45)).await;
            if !ready {
                *self.llama_mgr.lock().unwrap() = None;
                self.llama_mode_flag.store(false, Ordering::Relaxed);
                self.refresh_health().await;
                return Err(anyhow::anyhow!("تعذر جاهزية llama-server خلال 45 ثانية."));
            }
            self.llama_mode_flag.store(true, Ordering::Relaxed);
            self.refresh_health().await;
            let label = resolve_llama_model(&llama_model).map(|m| m.option.label).unwrap_or(llama_model);
            self.push_log("info", format!("⚡ تم تفعيل البث المباشر: {label}")).await;
            wake_live_eyes(self);
            if self.live_listens.load(Ordering::Relaxed) {
                let model = self.inner.read().await.model.clone();
                self.push_log("info", format!("👂 موديل البث يسمع، و{model} يفهم وينفذ.")).await;
                // Loaded now, or the first command waits 4 s for it
                let st = self.clone();
                tokio::spawn(async move {
                    let hello = serde_json::json!([{ "role": "system", "content": crate::brain::PROMPT }, { "role": "user", "content": "hello" }]);
                    let _ = ask_mind(&st, hello, Some(&crate::brain::schema())).await;
                });
            }
            let lang = self.language().await;
            self.overlay.show_message(
                "SkyRust",
                if lang == Language::Ar {
                    "⚡ تم تفعيل البث المباشر (Llama Omni — صوت مباشر بدون Whisper + نطق 24kHz طبيعي)"
                } else {
                    "⚡ Live Omni mode enabled (llama-server — direct audio, zero Whisper + native 24kHz voice!)"
                },
                lang.is_rtl(),
                3200,
            );
            Ok(())
        } else {
            self.llama_mode_flag.store(false, Ordering::Relaxed);
            *self.llama_mgr.lock().unwrap() = None;
            self.refresh_health().await;
            self.push_log("info", "تم إيقاف محرك البث المباشر والعودة إلى Ollama.")
                .await;
            Ok(())
        }
    }

    pub async fn status(&self) -> StatusSnapshot {
        // Compute cached Win32 / disk snapshots BEFORE acquiring async locks.
        let (only, only_gone, programs) = self.cached_programs_status();
        let disk = self.cached_disk_status();
        let memories = self.memory.read().await.items();
        let guard = self.inner.read().await;
        let (desktop_size, game_size) = self.picture_sizes((guard.desktop_res, guard.game_res));
        let active_res = if guard.mode == AgentMode::Game {
            [game_size.0, game_size.1]
        } else {
            [desktop_size.0, desktop_size.1]
        };
        StatusSnapshot {
            mode: guard.mode,
            mode_label: guard.mode.label_ar().to_string(),
            language: guard.language,
            running: self.running_flag.load(Ordering::Relaxed),
            recording: self.recording_flag.load(Ordering::Relaxed),
            always_listen: self.always_listen_flag.load(Ordering::Relaxed),
            vad_hearing: self.vad_hearing_flag.load(Ordering::Relaxed),
            tts_enabled: self.tts_flag.load(Ordering::Relaxed),
            overlay_enabled: self.overlay.is_enabled(),
            orb_enabled: crate::orb::is_enabled(),
            virtual_cursor: self.ai_cursor.is_enabled(),
            cursor_speed: guard.cursor_speed,
            target_fps: guard.target_fps,
            frames_per_step: guard.frames_per_step,
            kv_cache_tokens: guard.kv_cache_tokens,
            model: guard.model.clone(),
            desktop_model: guard.desktop_model.clone(),            game_model: guard.game_model.clone(),            available_models: guard.available_models.clone(),            model_sizes: guard.model_sizes.clone(),
            loaded_models: guard.loaded_models.clone(),
            plan_steps: guard.plan_steps.clone(),
            task_queue: guard.task_queue.iter().cloned().collect(),
            memories,
            use_memory: self.use_memory.load(Ordering::Relaxed),
            live_alone: self.live_alone.load(Ordering::Relaxed),
            free_model: crate::ollama::is_free(),
            translate: self.translate.load(Ordering::Relaxed),
            direct_voice: self.direct_voice.load(Ordering::Relaxed),
            eyes: self.eyes.load(Ordering::Relaxed),
            only,
            only_gone,
            programs,
            rest_look: self.rest_look.load(Ordering::Relaxed),
            early: guard.available_models.iter().map(|m| early_mark(m)).collect(),
            nemotron: self.nemotron.load(Ordering::Relaxed),
            nemotron_ready: disk.nemotron_ready,
            cohere: self.cohere.load(Ordering::Relaxed),
            cohere_ready: disk.cohere_ready,
            supertonic: crate::supertonic::chosen(),
            supertonic_ready: disk.supertonic_ready,
            desktop_percent: self.desktop_percent.load(Ordering::Relaxed),
            game_percent: self.game_percent.load(Ordering::Relaxed),
            hear_language: self.hear_language().into(),
            reply_language: Language::choice_name(self.replies.load(Ordering::Relaxed)).into(),
            game_bar: crate::borderless::ON.load(Ordering::Relaxed),
            can_direct_voice: self.llama_mode_flag.load(Ordering::Relaxed) && crate::llama_rt::hears(&guard.llama_model),
            desktop_res: [desktop_size.0, desktop_size.1],
            game_res: [game_size.0, game_size.1],
            active_res,
            card_unused: crate::card::unused(),
            card_tried: crate::card::tried(),
            ollama_ok: guard.ollama_ok,
            whisper_ok: guard.whisper_ok,
            piper_ok: guard.piper_ok,
            llama_installed: disk.llama_installed,
            llama_ok: guard.llama_ok,
            llama_mode: self.llama_mode_flag.load(Ordering::Relaxed),
            llama_tts_supported: active_llama_tts_supported(&guard.llama_model),
            llama_model: guard.llama_model.clone(),
            llama_models: disk.llama_models,
            llama_voice: guard.llama_voice.clone(),
            download: guard.download.clone().measured(),
            active_goal: guard.active_goal.clone(),
            last_reply: guard.last_reply.clone(),
            telemetry: guard.telemetry.clone(),
            logs: guard.logs.iter().cloned().collect(),
        }
    }

    pub async fn start_task(self: &Arc<Self>, goal: String, mode_override: Option<AgentMode>) {
        let mut clean_goal = goal.trim().to_string();
        // "اسمه LegacyLauncher": an answer does not change the language of the questions
        let answers = CURRENT.lock().unwrap().is_some();
        if !answers {
            self.follow_language(&clean_goal).await;
        }
        let meant = MEANT.lock().unwrap().take().filter(|m| m.0.elapsed() < PICK_WAIT);
        let mut current = CURRENT.lock().unwrap().take();
        let mut answered = false;
        let mut chained = None;
        // The question was whether it may leave the program that is closed
        let gone = meant.is_some() && crate::only::gone();
        match (meant, crate::intent::yes_or_no(&clean_goal)) {
            (Some((_, command)), Some(true)) if gone => {
                crate::only::choose(None);
                self.push_log("info", "🎯 أشتغل على الجهاز كامل").await;
                answered = current.is_some();
                clean_goal = command;
            }
            (Some(_), Some(false)) if gone => {
                let lang = self.language().await;
                let text = if lang == Language::Ar { "تمام. اختر تطبيق ثاني من صفحة الأوامر." } else { "Okay. Choose another program on the commands page." };
                self.push_log("ai", format!("🤖 {text}")).await;
                self.inner.write().await.last_reply = text.to_string();
                self.present_reply(text, lang).await;
                *CURRENT.lock().unwrap() = current;
                return;
            }
            (Some((_, command)), Some(true)) => {
                answered = current.is_some();
                if !answered && REST.swap(false, Ordering::SeqCst) {
                    chained = WAITING.lock().unwrap().take();
                }
                if let Some((_, name)) = command.split_once(' ') {
                    crate::sound::used(name);
                }
                clean_goal = command;
            }
            (Some(_), Some(false)) => {
                let lang = self.language().await;
                let text = if lang == Language::Ar { "تمام، ما سويت شي. وش اسمه؟" } else { "Okay, I did nothing. What is it called?" };
                self.push_log("ai", format!("🤖 {text}")).await;
                self.inner.write().await.last_reply = text.to_string();
                self.present_reply(text, lang).await;
                // The next words say how it is called
                if current.is_none() {
                    current = asked_at(self).await;
                }
                if let Some(mut c) = current {
                    c.trouble = Trouble::Wrong(text.to_string());
                    c.asked = Instant::now();
                    *CURRENT.lock().unwrap() = Some(c);
                }
                return;
            }
            _ => {}
        }
        if clean_goal.is_empty() {
            return;
        }
        self.look_ahead();

        // Direct explicit memory command ("تذكر أن ..." / "remember that ...")
        let looks_like_action = ["افتح", "ابحث", "شغل", "اضغط", "open ", "search ", "click "]
            .iter()
            .any(|v| clean_goal.to_lowercase().contains(v));
        if !looks_like_action {
            if let Some(fact) = extract_explicit_memory(&clean_goal) {
                self.add_memory(fact.clone()).await;
                let lang = self.language().await;
                let reply = match lang {
                    Language::Ar => format!("تمام، حفظت في الذاكرة: {fact}"),
                    Language::En => format!("Got it, saved to memory: {fact}"),
                };
                self.inner.write().await.last_reply = reply.clone();
                self.present_reply(&reply, lang).await;
                return;
            }
        }

        // Cancel any previous task cleanly
        let my_gen = self.task_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.stop_flag.store(false, Ordering::SeqCst);
        self.running_flag.store(true, Ordering::SeqCst);

        let mode = {
            let mut guard = self.inner.write().await;
            if let Some(m) = mode_override {
                guard.mode = m;
                self.apply_mode_model(&mut guard);
            }
            guard.active_goal = clean_goal.clone();
            guard.plan_steps.clear();
            guard.telemetry.steps_done = 0;
            guard.mode
        };

        self.push_log(
            "info",
            format!("▶️ مهمة جديدة [{}]: {clean_goal}", mode.label_ar()),
        )
        .await;

        let state = self.clone();
        crate::mark::hide();
        let remove = self.pending_uninstall.lock().unwrap().take().filter(|p| p.0.elapsed() < PICK_WAIT);
        if let (Some((_, program)), Some(yes)) = (remove, crate::intent::yes_or_no(&clean_goal)) {
            tokio::spawn(async move {
                let lang = state.language().await;
                let name = program.name.clone();
                let started = yes && tokio::task::spawn_blocking(move || crate::system::run_uninstaller(&program)).await.unwrap_or(false);
                let (ar, en) = if started {
                    (format!("فتحت أداة إزالة «{name}». كمّل منها."), format!("I opened the uninstaller of {name}. Finish it there."))
                } else if yes {
                    (format!("ما قدرت أفتح أداة إزالة «{name}»."), format!("I could not open the uninstaller of {name}."))
                } else {
                    (format!("تمام، ما حذفت «{name}»."), format!("Okay, {name} stays."))
                };
                answer(&state, lang, ar, en).await;
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        let pick = self.pending_pick.lock().unwrap().take().filter(|p| p.asked.elapsed() < PICK_WAIT);
        // "Which one?" while the numbers are up is no answer: it was read as number one
        let shown = pick.is_some() && crate::page::asks_which(&clean_goal);
        if let Some(pick) = pick.clone().filter(|_| shown) {
            tokio::spawn(async move {
                *CURRENT.lock().unwrap() = current;
                ask_pick(&state, state.language().await, pick).await;
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        let reply = pick.as_ref().and_then(|p| p.reply(&clean_goal));
        if let (Some(pick), Some(reply)) = (pick, reply) {
            tokio::spawn(async move {
                let (cancel, none) = (matches!(reply, Reply::Cancel), matches!(reply, Reply::No));
                answer_pick(&state, my_gen, pick, reply).await;
                if let Some(mut c) = current.filter(|_| !is_cancelled(&state, my_gen)) {
                    if none && !has_question(&state) {
                        c.trouble = Trouble::Wrong("None of the things found was the right one.".into());
                    }
                    if none || has_question(&state) {
                        c.asked = Instant::now();
                        *CURRENT.lock().unwrap() = Some(c);
                    } else {
                        resume(&state, my_gen, c, None, cancel).await;
                    }
                } else if none && !has_question(&state) && !is_cancelled(&state, my_gen) {
                    let later = asked_at(&state).await;
                    *CURRENT.lock().unwrap() = later.map(|l| Later { asked: Instant::now(), ..l });
                } else if !cancel && !none && !has_question(&state) && !is_cancelled(&state, my_gen) && REST.swap(false, Ordering::SeqCst) {
                    // "Number one" was only the answer: what was to come after it goes on
                    let rest = WAITING.lock().unwrap().take();
                    if let Some((_, whole, acts)) = rest {
                        state.push_log("info", format!("▶️ أكمل الباقي ({} خطوات).", acts.len())).await;
                        settle(&state, my_gen, Duration::from_secs(5)).await;
                        carry_out(&state, my_gen, false, &whole, (0, String::new()), acts).await;
                    }
                }
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        if let Some((_, whole, mut acts)) = chained {
            let (verb, name) = clean_goal.split_once(' ').unwrap_or(("open", clean_goal.as_str()));
            let what = if name.starts_with("https://") {
                "open_site"
            } else if verb == "close" {
                "close_window"
            } else {
                "open_app"
            };
            acts.insert(0, crate::brain::Act { what: what.into(), text: name.to_string() });
            tokio::spawn(async move {
                carry_out(&state, my_gen, false, &whole, (0, String::new()), acts).await;
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        if current.is_none() && !says_go_on(&clean_goal) {
            current = asked_at(self).await;
        }
        REST.store(false, Ordering::SeqCst);
        // An answer to the question about one job of a long command
        let told = match current.as_ref().map(|c| (&c.trouble, c.asked.elapsed() < PICK_WAIT)) {
            // A whole new command is no answer
            Some((Trouble::Wrong(_), true)) => clean_goal.split_whitespace().count() <= 14 && crate::plan::jobs(&clean_goal).is_empty(),
            Some((Trouble::Page, _)) => says_go_on(&clean_goal),
            _ => answered,
        };
        if let Some(c) = current.take_if(|_| told) {
            tokio::spawn(async move {
                // "Open YouTube and search for horses" was taken for how to do the job that had failed before it
                let why = if let (Trouble::Wrong(why), false) = (&c.trouble, answered) { Some(why.clone()) } else { None };
                if let Some(why) = why {
                    if !belongs(&state, my_gen, &c.job.1, &why, &clean_goal).await {
                        LATER.lock().unwrap().push_front(c);
                        state.follow_language(&clean_goal).await;
                        run_agent_loop(state, my_gen, mode, clean_goal, None).await;
                        return;
                    }
                    // "It is in the games folder" answers what was asked last
                    let asked_where = WHERE_IS.lock().unwrap().is_some() && again_or_leave(&clean_goal).is_none();
                    if let Some(ok) = if asked_where { told_where(&state, my_gen, &clean_goal).await } else { None } {
                        if ok {
                            resume(&state, my_gen, c, None, false).await;
                        } else {
                            *CURRENT.lock().unwrap() = Some(Later { asked: Instant::now(), ..c });
                        }
                        if state.task_gen.load(Ordering::SeqCst) == my_gen {
                            state.running_flag.store(false, Ordering::SeqCst);
                        }
                        return;
                    }
                }
                if crate::appwin::step_aside() {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                }
                let (retry, leave) = match &c.trouble {
                    _ if answered => (Some(clean_goal), false),
                    Trouble::Wrong(why) => match again_or_leave(&clean_goal) {
                        Some(true) => (Some(c.job.1.clone()), false),
                        // Without that step, but the ones after it are still wanted
                        Some(false) if c.rest.is_some() && crate::mend::skips(&clean_goal) => (None, false),
                        Some(false) => (None, true),
                        None => {
                            // "Click on Talk instead" says all of it; put together with the job it looked for the old button again
                            let command = match crate::mend::whole_command(&clean_goal) {
                                Some(whole) => whole,
                                None => put_right(&state, my_gen, &c.job.1, why, &clean_goal).await,
                            };
                            (Some(command), false)
                        }
                    },
                    _ => (None, false),
                };
                resume(&state, my_gen, c, retry, leave).await;
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        // Something else was said: "continue" comes back to it
        if let Some(c) = current {
            LATER.lock().unwrap().push_front(c);
            self.follow_language(&clean_goal).await;
        }
        tokio::spawn(async move {
            run_agent_loop(state, my_gen, mode, clean_goal, None).await;
        });
    }

    /// Starts a direct voice-to-action task on `llama-server` (`LFM3-Omni-2B`),
    /// bypassing Whisper STT completely (0ms STT overhead!).
    pub async fn start_voice_omni_task(self: &Arc<Self>, wav_16k: Vec<u8>) {
        let my_gen = self.task_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.stop_flag.store(false, Ordering::SeqCst);
        self.running_flag.store(true, Ordering::SeqCst);

        let mode = {
            let mut guard = self.inner.write().await;
            guard.active_goal = "🎙️ أمر صوتي مباشر (Llama Omni)".to_string();
            guard.plan_steps.clear();
            guard.telemetry.steps_done = 0;
            guard.telemetry.stt_ms = 0;
            guard.mode
        };

        let live = self.inner.read().await.llama_model.clone();
        self.push_log("user", format!("⚡🎙️ صوت مباشر → {live} (بدون Whisper)")).await;

        let state = self.clone();
        tokio::spawn(async move {
            run_agent_loop(
                state,
                my_gen,
                mode,
                "Follow the user's spoken audio command.".to_string(),
                Some(wav_16k),
            )
            .await;
        });
    }
}

/// `percent` of the screen, or the fixed size; never larger than the screen, where there is nothing more to see.
fn picture_size(percent: u8, fixed: (u32, u32), screen: (u32, u32)) -> (u32, u32) {
    if screen.0 == 0 || screen.1 == 0 {
        return fixed;
    }
    if percent > 0 {
        let part = |v: u32| (v * percent.min(100) as u32 + 50) / 100;
        return (part(screen.0).max(1), part(screen.1).max(1));
    }
    if fixed.0 > screen.0 || fixed.1 > screen.1 { screen } else { fixed }
}

#[cfg(test)]
mod picture_tests {
    #[test]
    fn a_playing_video_does_not_count_as_a_new_screen() {
        use super::{moving, really_changed};
        use std::collections::VecDeque;
        // 100 places, the first 20 are a video
        let look = |n: u8, rest: u8| -> Vec<u8> { (0..100).map(|i| if i < 20 { n * 30 } else { rest }).collect() };
        let looks: VecDeque<Vec<u8>> = (0..6).map(|n| look(n, 50)).collect();
        let moves = moving(&looks);
        assert_eq!(moves.iter().filter(|m| **m).count(), 20);
        assert_eq!(really_changed(&look(1, 50), &look(7, 50), &moves), 0.0);
        assert_eq!(really_changed(&look(1, 50), &look(7, 90), &moves), 100.0);
        // Nothing is left out before it was watched for a while, or if nearly everything moves
        assert_eq!(moving(&looks.iter().take(3).cloned().collect()).iter().filter(|m| **m).count(), 0);
        assert!(really_changed(&look(1, 50), &look(7, 50), &[true; 100]) > 0.0);
    }

    #[test]
    fn the_page_after_a_search_is_its_first_result() {
        let m = super::means_the_result;
        assert!(m("click Amazon", "Amazon") && m("click the first result", "cat food") && m("click the page", "Amazon"));
        for (said, what) in [("try again", Some(true)), ("جرب مرة ثانية", Some(true)), ("خلها", Some(false)), ("skip it", Some(false)), ("copy the one called minecraft", None)] {
            assert_eq!(super::again_or_leave(said), what, "{said}");
        }
        assert!(super::plays("open YouTube, and play the song 'Unethical'") && !super::plays("search youtube for how to play chess"));
        assert!(super::shows_result("open YouTube and play a song") && !super::shows_result("close the browser") && !super::shows_result("copy the file and open nothing"));
        assert!(super::opens_the_copy("open the copy") && super::opens_the_copy("افتح النسخة") && !super::opens_the_copy("open the copy machine manual") && !super::opens_the_copy("copy the file"));
        let opens = |g: &str| crate::files::folder_to_open(g).map(|f| f.0);
        for g in ["open File Explorer and open the Downloads folder", "افتح متصفح الملفات وافتح ملف التنزيلات", "open downloads", "go to the downloads folder"] {
            assert_eq!(opens(g), Some("التنزيلات"), "{g}");
        }
        assert_eq!(opens("open the pictures folder"), Some("الصور"));
        for g in ["open the pictures", "open the downloads folder and copy the first file", "open youtube", "open file explorer"] {
            assert_eq!(opens(g), None, "{g}");
        }
        assert!(super::says_first("search for amazon and open the first result") && !super::says_first("search for amazon and open the page"));
        assert!(m("click Amazon - Google search", "Amazon") && m("click the first search result for Amazon", "Amazon"));
        assert!(!m("click Amazon Jobs", "Amazon") && !m("click the second result", "Amazon") && !m("click Images", "Amazon"));
    }

    #[test]
    fn a_model_weak_at_arabic_does_not_translate() {
        let there: Vec<String> = ["holo-3.1-4b", "gui-owl-1.5:Q8_0", "qwen3-vl:4b-instruct"].map(String::from).to_vec();
        assert_eq!(super::translator("hf.co/x/GUI-Owl-1.5-4B:Q8_0", &there), "hf.co/x/GUI-Owl-1.5-4B:Q8_0");
        assert_eq!(super::translator("holo-3.1-4b", &there), "qwen3-vl:4b-instruct");
        assert_eq!(super::translator("holo-3.1-4b", &there[..1]), "holo-3.1-4b");
    }

    #[test]
    fn a_percentage_follows_the_screen() {
        let of = |p, screen| super::picture_size(p, (1600, 900), screen);
        assert_eq!((of(50, (2560, 1440)), of(50, (1920, 1080)), of(30, (2560, 1440))), ((1280, 720), (960, 540), (768, 432)));
        assert_eq!((of(0, (2560, 1440)), of(0, (1366, 768)), of(100, (1920, 1080))), ((1600, 900), (1366, 768), (1920, 1080)));
    }

    #[test]
    fn frames_from_the_model() {
        let v = serde_json::json!({ "things": [
            { "label": "cat", "bbox_2d": [100, 100, 300, 500] }, { "label": "cat", "bbox_2d": [105, 100, 300, 500] }, { "label": "all", "bbox_2d": [0, 0, 1000, 1000] },
            { "label": "dog", "bbox_2d": [500, 500, 700, 900] }, { "label": "nothing", "bbox_2d": [5, 5, 5, 5] }
        ] });
        let b = super::boxes_in(&v, [0, 0, 2000, 1000]);
        assert_eq!(b.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["cat", "dog"]);
        assert!((b[1].1[0] - 1000).abs() < 4 && (b[1].1[3] - 900).abs() < 4);
        assert_eq!(super::overlap([0, 0, 10, 10], [20, 0, 30, 10]), 0.0);
    }

    #[test]
    fn the_page_is_closed_and_not_the_browser() {
        let of = |n: &str, t: &str| super::names_page(&[n.to_string()], t, "chrome");
        assert!(of("youtube", "Lofi - YouTube - Google Chrome"));
        assert!(!of("chrome", "Lofi - YouTube - Google Chrome"));
        assert!(!of("browser", "Lofi - YouTube - Google Chrome"));
    }

    #[test]
    fn a_number_that_was_said_is_kept() {
        let of = |goal: &str, what: &[&str]| {
            let acts: Vec<_> = what.iter().map(|w| crate::brain::Act { what: w.to_string(), text: String::new() }).collect();
            (0..acts.len()).map(|i| super::rounds_said(goal, &acts, i)).collect::<Vec<_>>()
        };
        assert_eq!(of("go to the next tab three times", &["next_tab"]), [3]);
        assert_eq!(of("close three tabs please", &["close_tab"]), [3]);
        assert_eq!(of("press enter 4 times", &["press"]), [4]);
        assert_eq!(of("make it louder twice", &["pc_louder"]), [2]);
        assert_eq!(of("press enter 2 times", &["press", "press"]), [1, 1]);
        assert_eq!(of("go to the next tab", &["next_tab"]), [1]);
        let n = super::repeated(&[super::Action::Scroll { x: None, y: None, delta: -5 }], 3).unwrap();
        assert_eq!(n.len(), 5);
        assert!(super::repeated(&[super::Action::Click { x: 1, y: 1 }], 3).is_none());
        assert!(super::wait_after("scroll down") < super::Duration::from_secs(1));
        assert_eq!((super::bare_open("open any disk please").as_deref(), super::bare_open("open it and play")), (Some("any disk"), None));
        assert_eq!(super::name_in("Open the app that called Any Disk").as_deref(), Some("Any Disk"));
    }

    #[test]
    fn direct_arabic_commands_bypass_translation() {
        for cmd in ["افتح تبويب جديد", "ارفع الصوت", "افتح مجلد التنزيلات", "سكر المتصفح", "اكتم الصوت"] {
            assert!(super::is_direct_arabic_command(cmd), "expected direct Arabic fast-path for {cmd}");
        }
        // What is on the screen may be written in English: such a name has to be translated
        assert!(!super::is_direct_arabic_command("اضغط على الاعدادات"));
    }

    #[test]
    fn status_cache_invalidates_immediately() {
        let state = super::AppState::new(crate::config::Config::default());
        let g1 = state.status_cache_gen.load(std::sync::atomic::Ordering::Relaxed);
        state.invalidate_status_cache();
        let g2 = state.status_cache_gen.load(std::sync::atomic::Ordering::Relaxed);
        assert!(g2 > g1);
    }
}

/// The thing on the taskbar a click is meant for.
async fn on_the_taskbar(goal: &str) -> Option<crate::uia::UiItem> {
    // Cheap to rule out without looking
    if !is_single_click(&goal.replace(" and ", " ")) && !goal.to_lowercase().contains("task") && !goal.contains("شريط") {
        return None;
    }
    let front = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    let bar = tokio::task::spawn_blocking(crate::uia::taskbar).await.unwrap_or_default();
    crate::target::on_taskbar(goal, front.first().map_or(&[][..], |w| &w.items), &bar)
}

/// Windows that appeared because the user asked for something to be opened: "close them" means these.
static OPENED: std::sync::Mutex<Vec<(Instant, isize)>> = std::sync::Mutex::new(Vec::new());

fn opens_something(goal: &str) -> bool {
    crate::intent::words(goal).iter().any(|w| {
        matches!(w.norm.as_str(), "open" | "run" | "start" | "launch" | "show" | "افتح" | "شغل" | "يفتح" | "تفتح" | "وريني" | "افتحي" | "شغلي" | "افتحها" | "افتحهم")
    })
}

/// Closes a window with its own pointer going to the X, so that the user sees who does it. Blocking.
fn close_visibly(state: &AppState, handle: isize, speed: CursorSpeed) -> bool {
    let at = crate::uia::close_button(handle).filter(|_| state.ai_cursor.is_enabled() && focus_window(handle));
    let mon = crate::screen::monitor_of_window(windows::Win32::Foundation::HWND(handle as *mut _))
        .unwrap_or_else(crate::screen::active_monitor_rect);
    if let Some((x, y)) = at.filter(|p| p.0 >= mon[0] && p.1 >= mon[1] && p.0 < mon[2] && p.1 < mon[3]) {
        let (nx, ny) = crate::screen::px_to_norm_in(x, y, mon);
        let to = Action::Move { x: nx, y: ny };
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
        state.hand().execute(&to, profile, &state.stop_flag);
        if state.stop_flag.load(Ordering::Relaxed) {
            return false;
        }
        state.ai_cursor.flash_click();
    }
    close_window(handle)
}

/// Whether a page in the browser is meant and not the browser itself, whose name ends the title.
fn names_page(names: &[String], title: &str, exe: &str) -> bool {
    let browser = title.rsplit(['-', '—']).next().unwrap_or("");
    !crate::intent::names_window(names, browser, exe) && !names.iter().any(|n| matches!(n.as_str(), "browser" | "المتصفح" | "متصفح"))
}

/// "Close X", "close it", "close them". It only says closed when the window is really gone.
async fn close_asked(state: &Arc<AppState>, my_gen: u64, lang: Language, req: crate::intent::CloseRequest) -> bool {
    let opened = state.opened_window.load(Ordering::Relaxed);
    let speed = state.inner.read().await.cursor_speed;
    let mut list: Vec<(isize, String)> = if req.all || req.many && req.names.is_empty() {
        let ours: Vec<isize> = OPENED.lock().unwrap().iter().filter(|o| o.0.elapsed() < Duration::from_secs(900)).map(|o| o.1).collect();
        crate::uia::windows_to_close(&req, &ours)
    } else {
        window_to_close(&req, opened).into_iter().collect()
    };
    if list.is_empty() && !req.names.is_empty() {
        let said = req.names.join(" ");
        // It may be the name of a tab and not of a window
        let names = req.names.clone();
        let tabs = tokio::task::spawn_blocking(move || {
            let Some(browser) = crate::uia::front_browser() else { return 0 };
            if !crate::tabs::list(browser).iter().any(|t| crate::tabs::fits(&t.item.name, &names)) {
                return 0;
            }
            crate::tabs::close(browser, |t| crate::tabs::fits(&t.item.name, &names), press_ctrl_w)
        });
        let n = tabs.await.unwrap_or(0);
        if n > 0 {
            answer(state, lang, format!("قفلت تبويب «{said}»."), format!("Closed the {said} tab.")).await;
            return true;
        }
        if let Some((sure, known)) = crate::sound::best(&said, &crate::uia::open_names()) {
            if !sure {
                ask_meant(state, &known, format!("close {known}")).await;
                return true;
            }
            state.push_log("info", format!("👂 «{said}» قريبة من «{known}».")).await;
            list = close_request(&format!("close {known}")).and_then(|r| window_to_close(&r, opened)).into_iter().collect();
        }
    }
    if list.is_empty() {
        // Never let the model hunt for a window that is not there
        let what = req.names.join(" ");
        let (ar, en) = if !what.is_empty() {
            (format!("ما لقيت نافذة مفتوحة باسم «{what}»."), format!("I can't find an open window named \"{what}\"."))
        } else if req.many {
            ("ما فيه ملفات أو نوافذ فتحتها لك وباقية مفتوحة. وش اسم اللي تبيني أقفله؟".to_string(), "Nothing I opened for you is still open. What is the name of the one to close?".to_string())
        } else {
            ("ما فيه نافذة مفتوحة أقفلها.".to_string(), "There is no open window to close.".to_string())
        };
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, ar, en).await;
        return false;
    }
    let (mut closed, mut left): (Vec<String>, Vec<(isize, String)>) = (Vec::new(), Vec::new());
    for (handle, title) in list {
        if is_cancelled(state, my_gen) {
            return false;
        }
        let name: String = title.chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}')).take(50).collect();
        // "Close YouTube" is the page and not the browser it is open in, with everything else in there
        let page = req.names.is_empty() || names_page(&req.names, &title, &crate::uia::program_of(handle));
        let one_tab = crate::intent::is_browser_title(&title) && !req.window && !req.many && !req.all && page;
        // "All of them" is the whole window with its tabs
        let file = req.file && !req.all;
        let tabs = req.all && req.folder;
        let st = state.clone();
        let done = tokio::task::spawn_blocking(move || {
            // Only the tab or the file that was asked for, not everything open in the same window
            if (one_tab || file && has_other_tabs(handle)) && focus_window(handle) {
                press_ctrl_w();
                return (true, true);
            }
            // Closed whole, Windows asks whether all the tabs are meant, and waits
            for _ in 0..30 {
                if !tabs || !has_other_tabs(handle) || is_cancelled(&st, my_gen) || !focus_window(handle) {
                    break;
                }
                press_ctrl_w();
                std::thread::sleep(Duration::from_millis(220));
            }
            if tabs && !crate::uia::window_ids().contains(&handle) {
                return (true, false);
            }
            (close_visibly(&st, handle, speed), false)
        });
        let (ok, inside) = done.await.unwrap_or((false, false));
        state.push_log("step", format!("⚡ إغلاق {}: {name} (closed={ok})", if inside { "التبويب" } else { "النافذة" })).await;
        if ok {
            closed.push(if inside { format!("{} ({})", name.rsplit_once(" - ").map_or(name.as_str(), |n| n.0), if lang == Language::Ar { "التبويب فقط" } else { "only the tab" }) } else { name });
        } else {
            left.push((handle, name));
        }
    }
    let gone = closed.join(", ");
    let Some((handle, name)) = left.first().cloned() else {
        answer(state, lang, format!("تم إغلاق: {gone}"), format!("Closed: {gone}")).await;
        return true;
    };
    let (mut ar, mut en) = if crate::uia::out_of_reach(handle) {
        (
            format!("ما قدرت أقفل {name}: يشتغل بصلاحية المسؤول، وويندوز يمنع أي برنامج عادي يلمسه. اقفله أنت، أو شغلني كمسؤول."),
            format!("I could not close {name}: it runs as administrator, and Windows does not let an ordinary program touch it. Close it yourself, or start me as administrator."),
        )
    } else {
        (
            format!("طلبت إغلاق {name} لكنه ما زال مفتوح، يمكن ينتظر ردك على سؤال."),
            format!("I asked {name} to close but it is still open. It may be waiting for your answer."),
        )
    };
    if !gone.is_empty() {
        (ar, en) = (format!("قفلت: {gone}. {ar}"), format!("Closed: {gone}. {en}"));
    }
    state.step_failed.store(true, Ordering::Relaxed);
    answer(state, lang, ar, en).await;
    false
}

fn press_ctrl_w() {
    let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed: CursorSpeed::Normal, is_precision: false };
    let keys = Action::Hotkey { keys: vec!["ctrl".into(), "w".into()] };
    InputController::new().execute(&keys, profile, &AtomicBool::new(false));
}

/// Copies a file or shortcut by its name. When nothing has that name the model says which one could be meant, and
/// the user is asked before anything is copied.
async fn copy_asked(state: &Arc<AppState>, my_gen: u64, copy: crate::files::Copy) -> Option<bool> {
    let lang = state.language().await;
    let (name, sure, source, to) = (copy.name.as_str(), copy.sure, copy.from, copy.to);
    let wanted = name.to_string();
    let open = crate::files::shown_in(&foreground_title());
    let (found, all) = tokio::task::spawn_blocking(move || {
        let mut all = crate::files::all();
        // The folder in front of the user is the one they mean
        if let Some(dir) = open.filter(|_| source.is_none()).and_then(|p| p.folder()) {
            let here: Vec<_> = all.iter().filter(|f| f.path.parent() == Some(dir.as_path())).cloned().collect();
            let found = crate::files::fitting(&here, &wanted);
            if !found.is_empty() {
                return (found, here);
            }
        }
        if let Some(dir) = source.and_then(|p| p.folder()) {
            all.retain(|f| f.path.parent() == Some(dir.as_path()));
        }
        (crate::files::fitting(&all, &wanted), all)
    })
    .await
    .unwrap_or_default();
    // "Copy hello": only when there really is one file of that name
    if !sure && found.len() != 1 {
        return None;
    }
    let (in_ar, in_en) = source.map_or((String::new(), String::new()), |p| (format!(" في {}", p.ar()), format!(" in {}", p.en())));
    let (ok, ar, en) = match found.as_slice() {
        [] => {
            if let Some(like) = likely_file(state, my_gen, name, &all).await {
                let from = source.map_or(String::new(), |p| format!(" from {}", p.en()));
                let to = to.map_or(String::new(), |p| format!(" to {}", p.en()));
                ask_meant(state, &like, format!("copy the file \"{like}\"{from}{to}")).await;
                return Some(true);
            }
            // Games are often started by something with another name
            let mut near: Vec<&str> = all.iter().map(|f| f.name.as_str()).filter(|n| n.to_lowercase().contains("launcher")).collect();
            near.dedup();
            near.truncate(4);
            let (ar, en) = if near.is_empty() { (String::new(), String::new()) } else { (format!(" لقيت بس: {}.", near.join("، ")), format!(" There is only: {}.", near.join(", "))) };
            (
                false,
                format!("ما لقيت شي اسمه «{name}»{in_ar}.{ar} وش اسم الملف بالضبط؟"),
                format!("I found nothing called \"{name}\"{in_en}.{en} What is the file called exactly?"),
            )
        }
        [one] => match to {
            Some(place) => put_copy(state, &one.path, place).await,
            None => {
                let path = one.path.clone();
                let done = tokio::task::spawn_blocking(move || crate::files::to_clipboard(&path)).await.unwrap_or(false);
                if done {
                    state.push_log("step", format!("⚡ نسخت الملف للحافظة: {}", one.path.display())).await;
                    (true, format!("نسخت {}. وين ألصقه؟", one.name), format!("Copied {}. Where should I paste it?", one.name))
                } else {
                    (false, format!("ما قدرت أنسخ {}.", one.name), format!("I could not copy {}.", one.name))
                }
            }
        },
        many => {
            let list: Vec<&str> = many.iter().take(5).map(|f| f.name.as_str()).collect();
            (
                false,
                format!("لقيت أكثر من واحد: {}. أي واحد؟ قل انسخ واسمه كامل.", list.join("، ")),
                format!("I found several: {}. Which one? Say copy and its full name.", list.join(", ")),
            )
        }
    };
    if !ok {
        state.step_failed.store(true, Ordering::Relaxed);
    }
    answer(state, lang, ar, en).await;
    Some(ok)
}

/// The file that was copied last, where it is now.
static LAST_COPY: std::sync::Mutex<Option<(Instant, std::path::PathBuf)>> = std::sync::Mutex::new(None);

/// "Open the copy", "افتح النسخة": the model looked for a button called copy.
fn opens_the_copy(goal: &str) -> bool {
    let w: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
    let copy = |x: &str| matches!(x, "copy" | "copied" | "النسخه" | "نسخه" | "المنسوخ" | "المنسوخه" | "نسخته" | "نسختها");
    let small = |x: &str| matches!(x, "the" | "a" | "that" | "this" | "new" | "file" | "one" | "you" | "just" | "i" | "made" | "now" | "please" | "الملف" | "اللي" | "الجديده" | "هذي" | "هذا" | "لي");
    w.first().is_some_and(|f| matches!(f.as_str(), "open" | "start" | "launch" | "افتح" | "شغل")) && w[1..].iter().any(|x| copy(x)) && w[1..].iter().all(|x| copy(x) || small(x))
}

/// Copies the file into the folder and tells what became of it, in both languages.
async fn put_copy(state: &Arc<AppState>, file: &std::path::Path, place: crate::files::Place) -> (bool, String, String) {
    let from = file.to_path_buf();
    let name = file.file_name().unwrap_or_default().to_string_lossy().to_string();
    let done = tokio::task::spawn_blocking(move || {
        let dir = place.folder().ok_or_else(|| std::io::Error::other("folder not found"))?;
        if from.parent() == Some(dir.as_path()) {
            *LAST_COPY.lock().unwrap() = Some((Instant::now(), from));
            return Ok(None);
        }
        let to = crate::files::copy_to(&from, &dir)?;
        *LAST_COPY.lock().unwrap() = Some((Instant::now(), to.clone()));
        Ok(Some(to))
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())));
    match done {
        Ok(Some(to)) => {
            let made = to.file_name().unwrap_or_default().to_string_lossy().to_string();
            state.push_log("step", format!("⚡ نسخ الملف: {} ← {}", to.display(), file.display())).await;
            (true, format!("نسخت {made} إلى {}.", place.ar()), format!("Copied {made} to {}.", place.en()))
        }
        Ok(None) => (true, format!("{name} موجود أصلاً في {}.", place.ar()), format!("{name} is already in {}.", place.en())),
        Err(e) => (false, format!("ما قدرت أنسخ {name}: {e}"), format!("I could not copy {name}: {e}")),
    }
}

/// "Minecraft" can be a file called "LegacyLauncher": only somebody who knows such programs can tell.
async fn likely_file(state: &Arc<AppState>, my_gen: u64, name: &str, all: &[crate::files::Found]) -> Option<String> {
    let names: Vec<&str> = all.iter().map(|f| f.name.as_str()).filter(|n| n.chars().count() < 60).take(150).collect();
    let list: Vec<String> = names.iter().enumerate().map(|(i, n)| format!("{}: {n}", i + 1)).collect();
    let ask = format!(
        "These files and shortcuts are on the computer:\n{}\nThe user asks for \"{name}\", and none has that name. Which one could be it under another name, in another language, or the launcher that starts it? \
         The launcher of a different game is not it. The user is asked before anything happens. Answer with its number, or 0 if none could be.",
        list.join("\n")
    );
    let form = serde_json::json!({ "type": "object", "properties": { "number": { "type": "integer" } }, "required": ["number"] });
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r.ok()?,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    let n = serde_json::from_str::<serde_json::Value>(&raw).ok()?["number"].as_u64()? as usize;
    names.get(n.checked_sub(1)?).map(|n| n.to_string())
}

/// What the user began to teach when something was still missing: the next words belong to it.
static LESSON: std::sync::Mutex<Option<(Instant, String)>> = std::sync::Mutex::new(None);

/// The user explains something in their own words: the model works out from the talk what is meant, where it belongs,
/// when to do it and how. `None`: nothing was taught.
async fn learn_from(state: &Arc<AppState>, my_gen: u64, said: &str, sure: bool) -> Option<bool> {
    let begun = LESSON.lock().unwrap().take().filter(|l| l.0.elapsed() < Duration::from_secs(120)).map(|l| l.1);
    if !sure && begun.is_none() && !crate::skill::sounds_like_teaching(said) {
        return None;
    }
    // "When I say jump, press space": that needs no thinking and is carried out as it stands
    let alone = crate::intent::words(said);
    if begun.is_none() && alone.len() == 1 && matches!(alone[0].norm.as_str(), "learn" | "تعلم") {
        *LESSON.lock().unwrap() = Some((Instant::now(), said.to_string()));
        let (ar, en) = ("وش تبغاني أتعلم؟ قل لي اسمها وكيف أسويها.", "What should I learn? Tell me what it is called and how it is done.");
        answer(state, state.language().await, ar.into(), en.into()).await;
        return Some(true);
    }
    let last = state.last_goal.lock().unwrap().1.clone();
    if begun.is_none() && crate::learn::parse_lesson(said, &last).is_some_and(|l| crate::intent::parse_combo(&l.1).is_some()) {
        return None;
    }
    if let Some(rule) = crate::skill::rule(said).filter(|_| begun.is_none()) {
        state.add_memory(rule.clone()).await;
        let (mut ar, mut en) = (format!("حفظتها مثل ما قلت: {rule}"), format!("Learned, in your words: {rule}"));
        if !state.use_memory.load(Ordering::Relaxed) {
            ar.push_str(". بس الذاكرة موقوفة الحين، شغلها من الإعدادات.");
            en.push_str(". The memory is switched off now; turn it on in the settings.");
        }
        answer(state, state.language().await, ar, en).await;
        return Some(true);
    }
    let mut about: Vec<String> = Vec::new();
    let title: String = foreground_title().chars().take(80).collect();
    if !title.trim().is_empty() && !title.contains("SkyRust") {
        about.push(format!("In front on the screen: \"{title}\""));
    }
    let talk: Vec<String> = state.talk.lock().unwrap().iter().rev().take(5).rev().map(|(_, u, me)| format!("User: {u:.250}\nAssistant: {me:.250}")).collect();
    if !talk.is_empty() {
        about.push(format!("The conversation until now:\n{}", talk.join("\n")));
    }
    let before = state.last_said.lock().unwrap().clone().filter(|b| b.0.elapsed() < Duration::from_secs(600) && b.1 != said);
    if let Some((_, asked, did)) = before {
        about.push(format!("The last request was \"{asked:.200}\"{}", if did.is_empty() { String::new() } else { format!(", and the assistant did: {did:.200}") }));
    }
    // Only one question back: a new command right after it is a command, not the missing part
    let asked = begun.is_some();
    let whole = match &begun {
        Some(b) => {
            about.push(format!("Before, the user said \"{b:.500}\" and the assistant asked how that is done. If the new words tell it, put both together. If they are a request of their own, kind is none."));
            format!("{b} … {said}")
        }
        None => said.to_string(),
    };
    about.push(format!("The user says now: \"{said:.900}\""));
    if ["your memory", "ذاكرتك"].iter().any(|m| said.to_lowercase().contains(m)) {
        about.push("The user wants you to keep a fact: kind is fact, and how is that fact itself in one sentence, with the names and numbers, taken from the user's words or your last answer above. No steps.".into());
    }
    about.push(match crate::ollama::script_of(&whole) {
        Some(Language::Ar) => "Write name, where, when, how and question in Arabic, with the names of programs and keys as they are.".into(),
        _ => "Write name, where, when, how and question in English.".to_string(),
    });
    let ask = serde_json::json!([{ "role": "system", "content": crate::skill::LEARN }, { "role": "user", "content": about.join("\n\n") }]);
    let form = crate::skill::schema();
    let raw = tokio::select! {
        r = ask_mind(state, ask, Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return Some(false),
    };
    let mut skill = crate::skill::read(&raw.ok()?).filter(|s| !asked || s.question.is_empty())?;
    if skill.question.is_empty() {
        skill = crate::skill::as_said(skill, begun.as_deref(), said);
    }
    let lang = state.language().await;
    let (ar, en) = if !skill.question.is_empty() {
        *LESSON.lock().unwrap() = Some((Instant::now(), whole));
        (skill.question.clone(), skill.question.clone())
    } else if state.memory.read().await.knows(&skill.how) {
        ("هذي عندي من قبل، محفوظة.".to_string(), "I already know that one, it is saved.".to_string())
    } else if skill.kind == "fact" {
        state.add_memory(skill.how.clone()).await;
        (format!("حفظتها: {}", skill.how), format!("I will remember: {}", skill.how))
    } else {
        state.memory.write().await.teach_skill(&skill, false);
        state.push_log("info", format!("🧠 مهارة جديدة: {} | وين: {} | متى: {} | كيف: {}", skill.name, skill.place, skill.when, skill.how)).await;
        let place = if skill.place.is_empty() || skill.place == "anywhere" { String::new() } else { format!(" ({})", skill.place) };
        if skill.verbatim {
            (format!("حفظتها مثل ما قلت: {}", skill.how), format!("Learned, in your words: {}", skill.how))
        } else {
            (format!("تعلمتها: {}{place}. {}", skill.name, skill.how), format!("Learned: {}{place}. {}", skill.name, skill.how))
        }
    };
    let (mut ar, mut en) = (ar, en);
    if skill.question.is_empty() && !state.use_memory.load(Ordering::Relaxed) {
        ar.push_str(" بس الذاكرة موقوفة الحين، شغلها من الإعدادات.");
        en.push_str(" The memory is switched off now; turn it on in the settings.");
    }
    let told = if lang == Language::Ar { ar.clone() } else { en.clone() };
    answer(state, lang, ar, en).await;
    let mut talk = state.talk.lock().unwrap();
    talk.push_back((Instant::now(), said.to_string(), told));
    while talk.len() > 6 {
        talk.pop_front();
    }
    Some(true)
}

/// Something worked only after other tries: it is written down, unless the user is not happy with it.
fn learn_alone(state: &Arc<AppState>, my_gen: u64, goal: String, tried: Vec<String>) {
    if !state.use_memory.load(Ordering::Relaxed) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        // A new request may be a complaint, and the graphics card is needed for it anyway
        if state.task_gen.load(Ordering::SeqCst) != my_gen || state.running_flag.load(Ordering::Relaxed) {
            return;
        }
        let title: String = foreground_title().chars().take(80).collect();
        let told = format!("In front on the screen: \"{title}\"\nThe request: \"{goal:.250}\"\nWhat was tried, in order:\n{}", tried.join("\n"));
        let ask = serde_json::json!([{ "role": "system", "content": crate::skill::ALONE }, { "role": "user", "content": told }]);
        let Ok(raw) = ask_mind(&state, ask, Some(&crate::skill::schema())).await else { return };
        let Some(skill) = crate::skill::read(&raw).filter(|s| s.kind == "skill" && s.question.is_empty() && !crate::skill::by_position(&s.how)) else { return };
        if state.memory.write().await.teach_skill(&skill, true) {
            state.push_log("info", format!("🧠 تعلمت لحالي: {} | وين: {} | كيف: {}", skill.name, skill.place, skill.how)).await;
        }
    });
}

async fn run_agent_loop(
    state: Arc<AppState>,
    mut my_gen: u64,
    mut mode: AgentMode,
    mut goal: String,
    mut first_audio_wav: Option<Vec<u8>>,
) {
    loop {
        let audio = first_audio_wav.take();
        // Our own window must neither cover the screen nor receive the clicks and keys
        if mode == AgentMode::Ask {
            crate::appwin::hide_from_capture(true);
        } else if crate::appwin::step_aside() {
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
        let there = if opens_something(&goal) { crate::uia::window_ids() } else { Vec::new() };
        // One program only: it has to be in front, or its picture is black
        crate::only::refused();
        if crate::only::on() {
            let _ = tokio::task::spawn_blocking(crate::only::come_forward).await;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        let completed_cleanly = if crate::only::gone() && crate::intent::looks_like_command(&goal) {
            say_only(&state).await;
            false
        } else {
            run_goal(&state, my_gen, mode, &goal, audio).await
        };
        if crate::only::refused() && !is_cancelled(&state, my_gen) {
            say_only(&state).await;
        }
        if !there.is_empty() && completed_cleanly {
            tokio::spawn(async move {
                // Programs take a moment to show their window
                tokio::time::sleep(Duration::from_millis(2500)).await;
                let mut opened = OPENED.lock().unwrap();
                opened.retain(|o| o.0.elapsed() < Duration::from_secs(900));
                let new: Vec<isize> = crate::uia::window_ids().into_iter().filter(|w| !there.contains(w) && !opened.iter().any(|o| o.1 == *w)).collect();
                opened.extend(new.into_iter().map(|w| (Instant::now(), w)));
            });
        }
        crate::appwin::hide_from_capture(false);

        if !completed_cleanly
            || state.stop_flag.load(Ordering::Relaxed)
            || state.task_gen.load(Ordering::SeqCst) != my_gen
        {
            break;
        }

        // Pull next queued task cleanly in a loop (no async recursion!)
        let next_task = state.inner.write().await.task_queue.pop_front();
        match next_task {
            Some(next) => {
                my_gen = state.task_gen.fetch_add(1, Ordering::SeqCst) + 1;
                mode = next.mode;
                goal = next.text;
                {
                    let mut guard = state.inner.write().await;
                    guard.mode = mode;
                    state.apply_mode_model(&mut guard);
                    guard.active_goal = goal.clone();
                    guard.plan_steps.clear();
                    guard.telemetry.steps_done = 0;
                }
                state
                    .push_log("info", format!("▶️ بدء المهمة التالية من الطابور: {goal}"))
                    .await;
            }
            None => break,
        }
    }

    if state.task_gen.load(Ordering::SeqCst) == my_gen {
        state.running_flag.store(false, Ordering::SeqCst);
    }
}

/// Finds things on the screen for a live model that acts alone: 14 of 16 test clicks in 0.45 s, the live
/// one 10. It understands spoken commands badly, so it is asked for nothing but clicks.
async fn live_eyes(state: &Arc<AppState>) -> Option<String> {
    if !state.live_acts() {
        return None;
    }
    let g = state.inner.read().await;
    if !g.ollama_ok || !g.llama_model.starts_with("lfm3-omni") {
        return None;
    }
    g.available_models.iter().find(|m| m.to_lowercase().contains("lfm3-vl")).cloned()
}

/// Room for one picture and the command; more would only take memory from the live model.
const EYES_CTX: u32 = 4096;

/// Loaded before the first command, which would wait for it otherwise.
fn wake_live_eyes(state: &Arc<AppState>) {
    let st = state.clone();
    tokio::spawn(async move {
        if let Some(eyes) = live_eyes(&st).await {
            st.push_log("info", format!("👁️ موديل البث يسمع ويرد، و{eyes} يحدد الأماكن على الشاشة.")).await;
            let hello = serde_json::json!([{ "role": "user", "content": "hello" }]);
            let _ = st.ollama.say(&eyes, &hello, None, EYES_CTX).await;
        }
    });
}

/// Best guess from the name; the agent is useless with a text-only model.
fn sees_images(model: &str) -> bool {
    let m = model.to_lowercase();
    ["vl", "omni", "gui", "ui-tars", "vision", "llava", "gemma3", "gemma4", "minicpm-v"]
        .iter()
        .any(|k| m.contains(k))
}

/// How long a reply stays on screen: a long one takes longer to read and to be spoken.
fn reading_ms(text: &str, least: u64) -> u64 {
    (5000 + text.chars().count() as u64 * 75).clamp(least.min(60_000), 60_000)
}

fn active_llama_tts_supported(llama_model: &str) -> bool {
    resolve_llama_model(llama_model)
        .map(|r| r.option.supports_tts)
        .unwrap_or(false)
}

fn search_note(query: &str) -> String {
    format!(
        "The text \"{query}\" has NOT been typed yet. If the search box is visible or focused, output click on it, type_text \"{query}\", and key_press enter together now."
    )
}

/// True when the raw answer lists any action, even one that could not be understood.
fn proposes_actions(raw: &str) -> bool {
    raw.split_once("\"actions\"").is_some_and(|(_, rest)| {
        let list: String = rest.chars().filter(|c| !c.is_whitespace()).take(3).collect();
        list == ":[{"
    })
}

/// Small models sometimes repeat their own instructions as if they were the answer.
pub fn leaks_prompt(speak: &str) -> bool {
    let s = speak.to_lowercase();
    [
        "consecutive frames",
        "oldest to newest",
        "live video stream",
        "spoken audio command",
        "respond with json",
        "elements on screen with",
    ]
    .iter()
    .any(|p| s.contains(p))
}

fn is_cancelled(state: &AppState, my_gen: u64) -> bool {
    state.stop_flag.load(Ordering::Relaxed) || state.task_gen.load(Ordering::SeqCst) != my_gen
}

async fn wait_cancelled(state: &AppState, my_gen: u64) {
    while !is_cancelled(state, my_gen) {
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// Waits until the screen has reacted to the last action and stopped changing, so the next
/// decision is never made on a picture taken before a tab or page appeared.
/// Returns the percentage of the screen that changed.
async fn wait_for_screen(
    state: &AppState,
    my_gen: u64,
    before: &[u8],
    size: (u32, u32),
    acted_at: Instant,
) -> f32 {
    const NO_REACTION_MS: u128 = 800;
    const MAX_MS: u128 = 1600;
    let mut last: Option<CapturedFrame> = None;
    let mut change = 0.0f32;
    let mut stable = 0;
    while !is_cancelled(state, my_gen) {
        let elapsed = acted_at.elapsed().as_millis();
        if let Some(f) = state.live_vision.latest_fresh(400, size.0, size.1) {
            let is_new = f.captured_at > acted_at
                && last.as_ref().map_or(true, |l| f.captured_at > l.captured_at);
            if is_new {
                change = changed_percent(before, &f.signature);
                if let Some(l) = &last {
                    if changed_percent(&l.signature, &f.signature) < 1.0 {
                        stable += 1;
                    } else {
                        stable = 0;
                    }
                }
                last = Some(f);
            }
        }
        if (change > 0.0 && stable >= 2) || (change == 0.0 && elapsed >= NO_REACTION_MS) || elapsed >= MAX_MS
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(35)).await;
    }
    change
}

/// Polls the active window title until it shows the searched text.
async fn wait_for_title(state: &AppState, my_gen: u64, query: &str, max: Duration) -> bool {
    let start = Instant::now();
    loop {
        if title_shows_query(&foreground_title(), query) {
            return true;
        }
        if start.elapsed() >= max || is_cancelled(state, my_gen) {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Runs an unambiguous command directly. Returns the executor and whether the goal is reached.
enum Direct {
    /// Done, or stopped by the user (`false`).
    Finished(bool),
    /// Something ran but its result could not be seen: let the model look.
    Unconfirmed,
    /// The named file is not on the screen, so nothing was clicked.
    Missing(String),
    NotHandled,
}

async fn say_missing(state: &Arc<AppState>, lang: Language, name: &str) {
    state.step_failed.store(true, Ordering::Relaxed);
    answer(
        state,
        lang,
        format!("ما لقيت ملف أو مجلد باسم «{name}» على الشاشة."),
        format!("I can't find a file or folder named \"{name}\" on the screen."),
    )
    .await;
}

/// Says and logs a final answer.
async fn answer(state: &Arc<AppState>, lang: Language, ar: String, en: String) {
    let msg = match lang {
        Language::Ar => ar,
        Language::En => en,
    };
    state.push_log("ai", format!("🤖 {msg}")).await;
    state.inner.write().await.last_reply = msg.clone();
    // In a long command the questions come at the end, when they can be answered
    if asks_later(state) && msg.trim_end().ends_with(['?', '؟']) {
        return;
    }
    state.present_reply(&msg, lang).await;
}

/// Waits for a window to appear after opening a file and remembers it for "close the file".
async fn note_opened_window(state: &AppState, before: &Option<(isize, String)>) -> bool {
    for _ in 0..30 {
        let now = front_window();
        if now.is_some() && now != *before {
            let handle = now.map_or(0, |w| w.0);
            state.opened_window.store(handle, Ordering::Relaxed);
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

pub fn short_title(title: &str) -> String {
    let t: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > 48 { t.chars().take(47).chain(['…']).collect() } else { t }
}

/// What the open programs are called in the list. Two of the same name get a number.
fn named_once(all: Vec<(isize, String, String)>) -> Vec<(isize, String)> {
    let mut out: Vec<(isize, String)> = Vec::new();
    for (w, title, _) in all {
        let name = short_title(&title);
        let mut one = name.clone();
        for n in 2.. {
            if !out.iter().any(|o| o.1 == one) {
                break;
            }
            one = format!("{name} ({n})");
        }
        out.push((w, one));
    }
    out
}

/// Something outside of the one program was wanted.
async fn say_only(state: &Arc<AppState>) {
    let (gone, name) = (crate::only::gone(), short_title(&crate::only::name().unwrap_or_default()));
    crate::only::refused();
    state.step_failed.store(true, Ordering::Relaxed);
    // Closed, it was still the only one allowed: every request after that was turned down
    let goal = state.inner.read().await.active_goal.clone();
    if gone && !goal.trim().is_empty() && !asks_later(state) {
        *MEANT.lock().unwrap() = Some((Instant::now(), goal));
        let (ar, en) = (
            format!("«{name}» مقفل. تبغاني أشتغل على الجهاز كامل؟ قل نعم أو لا."),
            format!("\"{name}\" is closed. Shall I work on the whole computer? Say yes or no."),
        );
        answer(state, state.language().await, ar, en).await;
        return;
    }
    let (ar, en) = if gone {
        (format!("«{name}» مقفل. اختر تطبيق ثاني أو «الجهاز كامل» من صفحة الأوامر."), format!("\"{name}\" is closed. Choose another program or the whole computer on the commands page."))
    } else {
        (
            format!("أنا أشتغل على «{name}» بس، فما سويت شي براه. إذا تبغاه، اختر «الجهاز كامل» من صفحة الأوامر."),
            format!("I only work on \"{name}\", so I did nothing outside of it. If you want that, choose the whole computer on the commands page."),
        )
    };
    answer(state, state.language().await, ar, en).await;
}

/// Whether a program that was started really shows itself. "Opened Steam" was said without a look, and it had not.
async fn app_showed(state: &Arc<AppState>, my_gen: u64, name: &str, ids: &[isize], front: &Option<(isize, String)>) -> bool {
    if crate::only::was_refused() {
        say_only(state).await;
        return false;
    }
    if std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        return true;
    }
    let started = Instant::now();
    let told = crate::intent::words(name).into_iter().map(|w| w.norm).filter(|w| w.chars().count() > 3).collect::<Vec<_>>();
    while started.elapsed() < Duration::from_secs(9) && !is_cancelled(state, my_gen) {
        let now = front_window();
        let in_front = |t: &str| told.iter().any(|w| t.to_lowercase().contains(w.as_str()));
        // It was open already and only came forward, or stood there before
        let there = started.elapsed() > Duration::from_millis(900) && now.as_ref().is_some_and(|w| in_front(&w.1));
        if there || now.is_some() && now != *front || crate::uia::window_ids().iter().any(|w| !ids.contains(w)) {
            if let Some(w) = now.filter(|w| front.as_ref().is_none_or(|f| f.0 != w.0)) {
                state.opened_window.store(w.0, Ordering::Relaxed);
            }
            state.push_log("info", format!("🪟 ظهرت نافذة بعد {}ms.", started.elapsed().as_millis())).await;
            return true;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    if !is_cancelled(state, my_gen) {
        state.step_failed.store(true, Ordering::Relaxed);
        let ar = format!("حاولت أفتح {name}، بس ما طلعت له نافذة.");
        answer(state, state.language().await, ar, format!("I tried to open {name}, but no window came up.")).await;
    }
    false
}

/// What the user said, when this step comes from it; else the step itself.
fn own_words(state: &AppState, goal: &str) -> String {
    let said = state.last_said.lock().unwrap().as_ref().map(|l| l.1.clone()).unwrap_or_default();
    if said.is_empty() { goal.to_string() } else { said }
}

/// A game stands in front. Any game: it keeps the mouse, or did so before in the same window, or it was played here,
/// or it fills the whole screen without being a browser.
async fn in_game(state: &AppState) -> bool {
    static KNOWN: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());
    let Some((window, _)) = front_window() else { return false };
    if crate::uia::front_is_browser() {
        return false;
    }
    let playing = state.inner.read().await.mode == AgentMode::Game;
    let mut known = KNOWN.lock().unwrap();
    if (playing || crate::input::mouse_is_captured()) && !known.contains(&window) {
        known.push(window);
    }
    known.contains(&window) || crate::uia::fills_screen(window)
}

/// The same for a request to play. In its menu a game lets go of the mouse: then it is the program that was chosen, or
/// the one the model named, `called`, by the title it read.
async fn stands_in_game(state: &AppState, called: &str) -> bool {
    if in_game(state).await {
        return true;
    }
    let Some((window, title)) = front_window().filter(|_| !crate::uia::front_is_browser()) else { return false };
    let called = called.trim().to_lowercase();
    crate::only::window() == Some(window) || called.chars().count() > 2 && title.to_lowercase().contains(&called)
}

/// The game the user wants to stay in: its window.
static LOCKED: std::sync::Mutex<Option<isize>> = std::sync::Mutex::new(None);

fn locked_game() -> Option<isize> {
    let mut l = LOCKED.lock().unwrap();
    *l = l.filter(|w| crate::uia::window_exists(*w));
    *l
}

async fn say_locked(state: &Arc<AppState>) {
    state.step_failed.store(true, Ordering::Relaxed);
    let ar = "قلت لي ما أسوي شي برا اللعبة، فما سويتها. قل «تقدر تطلع برا اللعبة» وأسويها.";
    answer(state, state.language().await, ar.into(), "You told me to do nothing outside the game, so I left it. Say: you can leave the game.".into()).await;
}

/// The steps after a question belong to its answer and not only to "continue".
static REST: AtomicBool = AtomicBool::new(false);

/// What was called out while playing, for the next move; and the last thing that was played.
static HINT: std::sync::Mutex<Option<crate::mend::Hint>> = std::sync::Mutex::new(None);
static PLAYED: std::sync::Mutex<Option<(Instant, String)>> = std::sync::Mutex::new(None);

/// Runs commands whose target can be determined exactly, without the vision model.
async fn try_direct(
    state: &Arc<AppState>,
    my_gen: u64,
    goal: &str,
    lang: Language,
    urgency: Option<Urgency>,
    exec: &mut GuardedExecutor,
    in_chain: bool,
) -> Direct {
    let mut plan = fast_command(goal, &foreground_title());
    if let Some(Action::Scroll { delta, x, y }) = plan.as_mut().and_then(|p| p.actions.first_mut()) {
        if let Some((point, turns)) = same_list(goal) {
            (*x, *y, *delta) = (Some(point.0), Some(point.1), delta.signum() * turns);
        } else if let Some((window, _)) = front_window() {
            let order = crate::scroll::Order { dir: delta.signum(), times: 1, place: String::new() };
            *SCROLLED.lock().unwrap() = Some(Scrolled { at: Instant::now(), window, point: (500, 500), turns: 5, order });
        }
    }
    if let Some(text) = text_to_type(goal).filter(|_| in_chain && plan.is_none()) {
        // The step before this one opened or clicked the place to type in
        plan = Some(FastPlan {
            actions: vec![Action::TypeText { text: text.clone() }],
            reply_ar: format!("كتبت: {text}"),
            reply_en: format!("Typed: {text}"),
            verify_title: None,
        });
    }
    if let Some((what, by_title)) = described_video(goal).filter(|_| plan.is_none()) {
        match find_described_video(state, my_gen, lang, &what, by_title, in_chain).await {
            Seen::Video(item) => {
                let (x, y) = item.center_norm();
                let name: String = item.name.chars().take(60).collect();
                plan = Some(FastPlan {
                    actions: vec![Action::Click { x, y }],
                    reply_ar: format!("تم فتح: {name}"),
                    reply_en: format!("Opened: {name}"),
                    verify_title: None,
                });
            }
            Seen::Unsure(items) => {
                state.step_failed.store(true, Ordering::Relaxed);
                ask_pick(state, lang, Pick { items, at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
                return Direct::Finished(true);
            }
            Seen::Nothing => {
                state.step_failed.store(true, Ordering::Relaxed);
                let ar = format!("ما شفت فيديو عليه «{what}» في الفيديوهات الظاهرة، فما ضغطت على شي.");
                let en = format!("I don't see a video with \"{what}\" among the ones on screen, so I clicked nothing.");
                answer(state, lang, ar, en).await;
                return Direct::Finished(true);
            }
            Seen::Unknown => {}
        }
        if is_cancelled(state, my_gen) {
            return Direct::Finished(false);
        }
    }
    let mut opens_file = false;
    let closing = if plan.is_none() { close_request(goal) } else { None };
    if let Some(req) = closing {
        close_asked(state, my_gen, lang, req).await;
        return Direct::Finished(true);
    }
    if let Some((query, true)) = crate::intent::parse_line(goal).filter(|_| in_chain && plan.is_none()) {
        if let Some(ok) = run_line(state, query, true).await {
            return Direct::Finished(ok);
        }
    }
    if let Some(sel) = crate::intent::parse_select_text(goal).filter(|_| plan.is_none()) {
        let (from, to) = (sel.from.clone(), sel.to.clone());
        let done = tokio::task::spawn_blocking(move || crate::uia::select_text(&from, to.as_deref())).await;
        match done {
            Ok(Some(Ok(text))) => {
                let short: String = text.chars().take(50).collect();
                state.push_log("step", format!("⚡ تحديد النص: «{short}»")).await;
                let keys = sel.then.map(|k| Action::Hotkey { keys: vec!["ctrl".into(), k.into()] });
                let Some(key) = keys else {
                    answer(state, lang, format!("حددت: {short}"), format!("Selected: {short}")).await;
                    return Direct::Finished(true);
                };
                plan = Some(FastPlan {
                    actions: vec![key],
                    reply_ar: format!("تم: {short}"),
                    reply_en: format!("Done: {short}"),
                    verify_title: None,
                });
            }
            Ok(Some(Err(missing))) => {
                state.step_failed.store(true, Ordering::Relaxed);
                let (ar, en) = (format!("ما لقيت «{missing}» في النص المفتوح."), format!("I can't find \"{missing}\" in the open text."));
                answer(state, lang, ar, en).await;
                return Direct::Finished(true);
            }
            // This program does not share its text: the model drags over what it sees
            _ => {}
        }
    }    let inside = find_in_place(goal).filter(|(_, p)| plan.is_none() && *p != Place::Windows);
    if let Some((query, place)) = inside {
        let target = if place == Place::Folder { front_folder() } else { front_window() };
        let focused = match target {
            Some((handle, _)) => tokio::task::spawn_blocking(move || focus_window(handle)).await.unwrap_or(false),
            None => false,
        };
        if !focused {
            let (ar, en) = if place == Place::Folder {
                ("ما فيه مجلد مفتوح أبحث فيه. افتح المجلد أول.", "No folder is open. Open the folder first.")
            } else {
                ("ما فيه ملف مفتوح أبحث فيه. افتح الملف أول.", "No file is open. Open the file first.")
            };
            state.step_failed.store(true, Ordering::Relaxed);
            answer(state, lang, ar.into(), en.into()).await;
            return Direct::Finished(true);
        }
        plan = Some(FastPlan {
            actions: vec![
                Action::Hotkey { keys: vec!["ctrl".into(), "f".into()] },
                Action::Wait { ms: 450 },
                Action::TypeText { text: query.clone() },
                Action::KeyPress { key: "enter".into() },
            ],
            reply_ar: format!("بحثت عن: {query}"),
            reply_en: format!("Searched for: {query}"),
            verify_title: None,
        });
    }
    let typing = parse_type_into(goal).filter(|_| plan.is_none());
    // What is typed into a search box is searched for
    let searches = parse_search(goal).is_some();
    if let Some((text, field)) = typing {
        let windows =
            read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
        if is_cancelled(state, my_gen) {
            return Direct::Finished(false);
        }
        if let Some(item) = crate::target::find_field(&field, &windows) {
            let (x, y) = item.center_norm();
            let mut actions = vec![Action::Click { x, y }, Action::TypeText { text: text.clone() }];
            if searches {
                // Over what was searched for before
                actions.insert(1, Action::Hotkey { keys: vec!["ctrl".into(), "a".into()] });
                actions.push(Action::KeyPress { key: "enter".into() });
            }
            plan = Some(FastPlan {
                actions,
                reply_ar: format!("كتبت «{text}» في {}", item.name),
                reply_en: format!("Typed \"{text}\" in {}", item.name),
                verify_title: None,
            });
        }
    }
    let by_picture = state.eyes.load(Ordering::Relaxed) == EYES_PICTURE;
    if plan.is_none() && !by_picture {
        if let Some(item) = on_the_taskbar(goal).await {
            let (x, y) = item.center_norm();
            let label: String = item.name.lines().next().unwrap_or_default().chars().take(40).collect();
            state.push_log("info", format!("🎯 من شريط المهام: {label}")).await;
            plan = Some(FastPlan {
                actions: vec![Action::Click { x, y }],
                reply_ar: format!("ضغطت على: {label}"),
                reply_en: format!("Clicked: {label}"),
                verify_title: None,
            });
        }
    }
    let target = parse_target(goal).filter(|t| !(by_picture && matches!(t, crate::target::Target::Named { .. })));
    if let (None, Some(target)) = (&plan, target) {
        state.note_click(goal);
        let mut windows =
            read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
        // Search results that were opened a moment ago may still be loading
        let video = matches!(target, crate::target::Target::Video(_));
        for _ in 0..if in_chain && video { 8 } else { 0 } {
            if find_target(&target, &windows).is_some() || is_cancelled(state, my_gen) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
        }
        if is_cancelled(state, my_gen) {
            return Direct::Finished(false);
        }
        let (mut actions, action, label) = match find_target(&target, &windows) {
            Some(Found::Click { action, label }) => (vec![], action, label),
            // By the user's own words, not by what the model made of them
            Some(Found::Covered { label, .. }) if !crate::mend::may_uncover(&own_words(state, goal), &label, in_game(state).await || locked_game().is_some()) => {
                state.push_log("info", format!("🙅 «{label}» أيقونة ورا النوافذ، وما أظنك تقصدها.")).await;
                return Direct::NotHandled;
            }
            Some(Found::Covered { action, label }) => {
                let show_desktop = Action::Hotkey {
                    keys: vec!["win".into(), "d".into()],
                };
                (vec![show_desktop, Action::Wait { ms: 700 }], action, label)
            }
            Some(Found::Ask(items)) => {
                let want = crate::target::wanted(goal).map(|w| (crate::choices::page_key(&foreground_title()), w));
                let known = want.as_ref().filter(|_| state.use_memory.load(Ordering::Relaxed));
                match known.and_then(|(page, want)| crate::choices::known(page, want, &items)) {
                    Some(n) => {
                        state.push_log("info", "🧠 تذكرت اختيارك السابق في هذي الصفحة.").await;
                        (vec![], crate::target::click_action(&items[n]), items[n].name.chars().take(60).collect())
                    }
                    None => {
                        state.step_failed.store(true, Ordering::Relaxed);
                        ask_pick(state, lang, Pick { items, at: 0, open: true, asked: Instant::now(), line: None, want }).await;
                        return Direct::Finished(true);
                    }
                }
            }
            None => {
                return match missing_file(&target, &windows) {
                    Some(name) => Direct::Missing(name),
                    None => Direct::NotHandled,
                }
            }
        };
        state
            .push_log("info", format!("🎯 تم تحديد العنصر بالاسم: {label}"))
            .await;
        opens_file = matches!(action, Action::DoubleClick { .. });
        actions.push(action);
        plan = Some(FastPlan {
            actions,
            reply_ar: format!("{}: {label}", if is_single_click(goal) { "ضغطت على" } else { "تم فتح" }),
            reply_en: format!("{}: {label}", if is_single_click(goal) { "Clicked" } else { "Opened" }),
            verify_title: None,
        });
    }
    let Some(plan) = plan else {
        return Direct::NotHandled;
    };
    let profile = MotionProfile {
        is_game: false,
        urgency: urgency.unwrap_or(Urgency::Normal),
        speed: state.inner.read().await.cursor_speed,
        is_precision: false,
    };
    // The executor is moved into a worker thread and handed back
    let placeholder =
        GuardedExecutor::new(InputController::new(), RepeatGuard::new(false, false), None, None);
    let taken = std::mem::replace(exec, placeholder);
    let (returned, ok) = run_fast_plan(state, my_gen, taken, plan, profile, opens_file).await;
    *exec = returned;
    if ok || is_cancelled(state, my_gen) {
        Direct::Finished(ok)
    } else {
        Direct::Unconfirmed
    }
}

async fn run_fast_plan(
    state: &Arc<AppState>,
    my_gen: u64,
    mut exec: GuardedExecutor,
    mut plan: FastPlan,
    profile: MotionProfile,
    opens_file: bool,
) -> (GuardedExecutor, bool) {
    let before = front_window();
    let started = Instant::now();
    let st = state.clone();
    let actions = std::mem::take(&mut plan.actions);
    let opens_app = actions.iter().any(|a| matches!(a, Action::OpenApp { .. })).then(crate::uia::window_ids);
    let (returned, report) = tokio::task::spawn_blocking(move || {
        for act in &actions {
            if is_cancelled(&st, my_gen) {
                break;
            }
            exec.feed(act, profile, &st.stop_flag);
        }
        let report = exec.finish_step();
        (exec, report)
    })
    .await
    .unwrap();
    if opens_file && !is_cancelled(state, my_gen) && !note_opened_window(state, &before).await {
        // Slow programs may still be loading, so do not click again
        plan.reply_ar.push_str(" (ما ظهرت نافذة للحين)");
        plan.reply_en.push_str(" (no window has appeared yet)");
    }
    let ok = match &plan.verify_title {
        Some(q) => wait_for_title(state, my_gen, q, Duration::from_secs(5)).await,
        None => true,
    };
    if is_cancelled(state, my_gen) {
        return (returned, false);
    }
    if let Some(ids) = opens_app {
        let said = state.last_said.lock().unwrap().as_ref().map_or(String::new(), |l| l.1.clone());
        // Of a long command only this step: "I tried to open to YouTube and search for minecraft hous"
        let said = if crate::plan::joined(&said) { AT_STEP.lock().unwrap().clone() } else { said };
        let name = said.split_once(' ').map_or("it".to_string(), |s| s.1.trim_end_matches(['.', '!', '?']).chars().take(40).collect());
        if !app_showed(state, my_gen, &name, &ids, &before).await {
            // It has been said, and clicking around would not help
            state.push_log("step", format!("⚡ تنفيذ مباشر: [{}] (ما ظهرت نافذة)", report.summaries.join(", "))).await;
            return (returned, true);
        }
    }
    state
        .push_log(
            "step",
            format!(
                "⚡ تنفيذ مباشر: [{}] ({}ms)",
                report.summaries.join(", "),
                started.elapsed().as_millis()
            ),
        )
        .await;
    if ok {
        let lang = state.language().await;
        let reply = match lang {
            Language::Ar => plan.reply_ar,
            Language::En => plan.reply_en,
        };
        state.inner.write().await.last_reply = reply.clone();
        state.present_reply(&reply, lang).await;
        state.push_log("info", "✅ اكتملت المهمة.").await;
    }
    (returned, ok)
}

/// Boxed because a spoken question is only recognised inside `run_single_task` itself.
fn answer_question<'a>(
    state: &'a Arc<AppState>,
    my_gen: u64,
    question: &'a str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
    Box::pin(async move {
        let ok = run_single_task(state, my_gen, AgentMode::Ask, question, None, TaskCtx::default()).await;
        if ok {
            note_looked(state, question).await;
        }
        ok
    })
}

/// The last click was wrong: goes back, forgets it and shows everything that could be meant.
async fn retry_click(state: &Arc<AppState>, my_gen: u64, said: &str, last: LastClick) -> bool {
    let lang = state.language().await;
    crate::choices::forget(&last.page, &last.want);
    let title = foreground_title();
    let back = crate::intent::words(said).iter().any(|w| matches!(w.norm.as_str(), "back" | "return" | "ارجع" | "رجع" | "رجعني"));
    if crate::intent::is_browser_title(&title) && (back || crate::choices::page_key(&title) != last.page) {
        let st = state.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed: CursorSpeed::Normal, is_precision: false };
            let keys = Action::Hotkey { keys: vec!["alt".into(), "left".into()] };
            InputController::new().execute(&keys, profile, &st.stop_flag);
        })
        .await;
        state.push_log("step", "⚡ تنفيذ مباشر: [hotkey(alt+left)]").await;
        settle(state, my_gen, Duration::from_secs(5)).await;
    }
    let windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    if is_cancelled(state, my_gen) {
        return false;
    }
    let items = crate::target::alike(&last.want, &windows);
    if items.is_empty() {
        let ar = "ما لقيت شي ثاني بهذا الاسم. وصّفه لي أكثر.";
        answer(state, lang, ar.into(), "I can't find anything else with that name. Please describe it differently.".into()).await;
        return true;
    }
    let want = Some((last.page, last.want));
    ask_pick(state, lang, Pick { items, at: 0, open: true, asked: Instant::now(), line: None, want }).await;
    true
}

/// Marks all candidates with numbers, or points at the next one and asks whether it is right.
async fn ask_pick(state: &Arc<AppState>, lang: Language, pick: Pick) {
    ask_pick_after(state, lang, pick, ("", "")).await
}

/// The same with something said before the question.
async fn ask_pick_after(state: &Arc<AppState>, lang: Language, mut pick: Pick, lead: (&str, &str)) {
    if asks_later(state) {
        let list: Vec<String> = pick.items.iter().map(|x| format!("{:.40}", crate::tabs::title(&x.name))).collect();
        state.push_log("info", format!("❓ احترت بين {}: {}. أسألك بعد ما أخلص الباقي.", list.len(), list.join(" | "))).await;
        *state.pending_pick.lock().unwrap() = Some(pick);
        return;
    }
    if pick.numbered() {
        let rects: Vec<[i32; 4]> = pick.items.iter().map(|i| i.rect).collect();
        crate::mark::show_numbers(&rects, PICK_WAIT.as_millis() as u64);
        let n = rects.len();
        let list: Vec<String> = pick.items.iter().enumerate().map(|(i, x)| format!("{}: {:.40}", i + 1, crate::tabs::title(&x.name))).collect();
        state.push_log("info", format!("🔢 الاقتراحات: {}", list.join(" | "))).await;
        pick.asked = Instant::now();
        *state.pending_pick.lock().unwrap() = Some(pick);
        let ar = format!("{}لقيت {n} ممكن تقصدها. أي رقم؟", lead.0);
        answer(state, lang, ar, format!("{}I found {n} that you could mean. Which number?", lead.1)).await;
        return;
    }
    let item = &pick.items[pick.at];
    let shape = if pick.line.is_some() { crate::mark::Shape::Line } else { crate::mark::Shape::Circle };
    if item.rect != [0; 4] {
        crate::mark::show(shape, item.rect, PICK_WAIT.as_millis() as u64);
    }
    let name: String = item.name.chars().take(50).collect();
    let (n, of) = (pick.at + 1, pick.items.len());
    let ar = format!("{}هذا هو؟ «{name}» ({n} من {of}) قل إيه أو لا.", lead.0);
    let en = format!("{}Is it this one? \"{name}\" ({n} of {of}) Say yes or no.", lead.1);
    pick.asked = Instant::now();
    *state.pending_pick.lock().unwrap() = Some(pick);
    answer(state, lang, ar, en).await;
}

/// The user said yes, no or a number.
async fn answer_pick(state: &Arc<AppState>, my_gen: u64, mut pick: Pick, reply: Reply) {
    let lang = state.language().await;
    match reply {
        Reply::Yes => {}
        Reply::Take(n) => pick.at = n,
        Reply::Cancel => {
            let ar = "تمام، ما ضغطت على شي.";
            return answer(state, lang, ar.into(), "Okay, I clicked nothing.".into()).await;
        }
        Reply::Unclear => return ask_pick(state, lang, pick).await,
        Reply::No => {
            pick.at += 1;
            if !pick.numbered() && pick.at < pick.items.len() {
                ask_pick(state, lang, pick).await;
            } else {
                let ar = "هذي كل اللي لقيتها. وصّفه لي أكثر.";
                answer(state, lang, ar.into(), "That was all I found. Please describe it differently.".into()).await;
            }
            return;
        }
    }
    let old = pick.items[pick.at].clone();
    if let (Some(q), true) = (pick.line.clone(), pick.open) {
        let at = pick.at;
        let now = tokio::task::spawn_blocking(move || crate::uia::find_lines(&q, Some(at))).await.ok().flatten();
        let ok = now.is_some_and(|l| l.get(at).is_some_and(|i| i.name == old.name));
        let (ar, en) = if ok {
            (format!("حددت: {}", old.name), format!("Selected: {}", old.name))
        } else {
            ("تغير النص. عطني الأمر مرة ثانية.".into(), "The text changed. Please say it again.".into())
        };
        answer(state, lang, ar, en).await;
        return;
    }    if !pick.open {
        answer(state, lang, "تمام.".into(), "Great.".into()).await;
        return;
    }
    if crate::appwin::step_aside() {
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
    // The page may have moved while the question was open
    let windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    let same: Vec<crate::uia::UiItem> = windows
        .iter()
        .flat_map(|w| crate::target::videos_and_shorts(&w.items).into_iter().chain(w.items.clone()))
        .filter(|i| match crate::target::any_video_id(&old.url) {
            Some(id) => crate::target::any_video_id(&i.url) == Some(id),
            None => crate::tabs::title(&i.name) == crate::tabs::title(&old.name) && i.url == old.url && i.kind == old.kind,
        })
        .collect();
    let far = |i: &crate::uia::UiItem| (i.rect[0] - old.rect[0]).abs() + (i.rect[1] - old.rect[1]).abs();
    let Some(item) = same.iter().min_by_key(|i| far(i)) else {
        let ar = "تغيرت الشاشة وما عاد أشوفه. عطني الأمر مرة ثانية.";
        answer(state, lang, ar.into(), "The screen changed and I no longer see it. Please say it again.".into()).await;
        return;
    };
    if is_cancelled(state, my_gen) {
        return;
    }
    if let Some((page, want)) = pick.want.take() {
        if state.use_memory.load(Ordering::Relaxed) {
            crate::choices::learn(&page, &want, &old, pick.at);
            state.push_log("info", format!("🧠 حفظت اختيارك لـ«{want}» في هذي الصفحة.")).await;
        }
        *state.last_click.lock().unwrap() = Some(LastClick { at: Instant::now(), page, want });
    }
    let action = crate::target::click_action(item);
    let (st, speed) = (state.clone(), state.inner.read().await.cursor_speed);
    let virtual_mode = state.ai_cursor.is_enabled();
    state.push_log("step", format!("⚡ تنفيذ مباشر: [{}]", action.summary())).await;
    let _ = tokio::task::spawn_blocking(move || {
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
        InputController::with_cursor(st.ai_cursor.clone(), virtual_mode).execute(&action, profile, &st.stop_flag);
    })
    .await;
    let name: String = crate::tabs::title(&item.name).chars().take(60).collect();
    answer(state, lang, format!("تم فتح: {name}"), format!("Opened: {name}")).await;
}

/// "Select the line with X" / "where is line 3". Lines that fit equally well are underlined one by
/// one until the user says yes. `None` when the open program does not offer its text.
async fn run_line(state: &Arc<AppState>, query: crate::intent::LineQuery, selects: bool) -> Option<bool> {
    let lang = state.language().await;
    let q = query.clone();
    let lines = tokio::task::spawn_blocking(move || crate::uia::find_lines(&q, None)).await.ok().flatten()?;
    if lines.is_empty() {
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, "ما لقيت هذا السطر في النص المفتوح.".into(), "I can't find that line in the open text.".into()).await;
        return Some(true);
    }
    if lines.len() > 1 {
        state.step_failed.store(true, Ordering::Relaxed);
        ask_pick(state, lang, Pick { items: lines, at: 0, open: selects, asked: Instant::now(), line: Some(query), want: None }).await;
        return Some(true);
    }
    let name: String = lines[0].name.chars().take(60).collect();
    if selects || lines[0].rect == [0; 4] {
        let _ = tokio::task::spawn_blocking(move || crate::uia::find_lines(&query, Some(0))).await;
        answer(state, lang, format!("حددت: {name}"), format!("Selected: {name}")).await;
    } else {
        crate::mark::show(crate::mark::Shape::Line, lines[0].rect, 9000);
        answer(state, lang, format!("هنا: {name}"), format!("Here: {name}")).await;
    }
    Some(true)
}

/// "Where is X": points at it. Exact when Windows knows its name, otherwise the model's best guess.
async fn run_where(
    state: &Arc<AppState>,
    my_gen: u64,
    what: &str,
    shape: Option<crate::mark::Shape>,
) -> bool {
    use crate::mark::Shape;
    const STAY_MS: u64 = 9000;
    let lang = state.language().await;
    if let Some((desc, by_title)) = described_video(&format!("open {what}")) {
        let items = match find_described_video(state, my_gen, lang, &desc, by_title, false).await {
            Seen::Video(v) => vec![v],
            Seen::Unsure(v) => v,
            _ => Vec::new(),
        };
        match items.as_slice() {
            [] => {}
            [one] => {
                crate::mark::show(shape.unwrap_or(Shape::Square), one.rect, STAY_MS);
                let name: String = one.name.chars().take(60).collect();
                answer(state, lang, format!("هنا: {name}"), format!("Here: {name}")).await;
                return true;
            }
            _ => {
                ask_pick(state, lang, Pick { items, at: 0, open: false, asked: Instant::now(), line: None, want: None }).await;
                return true;
            }
        }
    }
    let windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    let items = crate::target::named_items(what, &windows);
    if let [one] = items.as_slice() {
        crate::mark::show(shape.unwrap_or(Shape::Circle), one.rect, STAY_MS);
        let name: String = one.name.chars().take(60).collect();
        answer(state, lang, format!("هنا: {name}"), format!("Here: {name}")).await;
        return true;
    }
    if !items.is_empty() {
        ask_pick(state, lang, Pick { items, at: 0, open: false, asked: Instant::now(), line: None, want: None }).await;
        return true;
    }
    if is_cancelled(state, my_gen) {
        return false;
    }
    // Only the eyes are left. The place where the model would have clicked was one point for one thing
    let tongue = if lang == Language::Ar { " Write the labels in Arabic." } else { "" };
    let found = frames_of(state, my_gen, &format!("The user wants to be shown on it: \"{what:.200}\".{tongue}")).await;
    if is_cancelled(state, my_gen) {
        return false;
    }
    match (found.as_slice(), shape) {
        ([], _) => answer(state, lang, format!("ما لقيت «{what}» على الشاشة."), format!("I can't find \"{what}\" on the screen.")).await,
        ([(_, rect, _)], Some(shape)) => {
            crate::mark::show(shape, *rect, STAY_MS);
            answer(state, lang, format!("هنا «{what}»."), format!("Here is \"{what}\".")).await;
        }
        _ => return show_found(state, lang, found).await,
    }
    true
}
enum Seen {    Video(crate::uia::UiItem),
    /// Several could be meant, the likeliest first.
    Unsure(Vec<crate::uia::UiItem>),
    /// The videos were looked at and none fits.
    Nothing,
    /// Not on a page with videos, or the model could not be asked.
    Unknown,
}

/// Finds "the video with the sword on it": looks at every thumbnail on its own, because a small
/// model that sees the whole page picks by title or by guess.
async fn find_described_video(
    state: &Arc<AppState>,
    my_gen: u64,
    lang: Language,
    what: &str,
    by_title: bool,
    never_ask: bool,
) -> Seen {
    // The certainty of a plain yes/no was right far more often than a score the model makes up
    let prompt = format!("Does this picture show: {what}? Answer with one word, yes or no.");
    let want: Vec<String> = crate::intent::words(what).into_iter().map(|w| w.norm).collect();
    let live = state.live_acts();
    let (model, ctx) = {
        let g = state.inner.read().await;
        (g.model.clone(), state.ctx_beside_live(g.kv_cache_tokens).clamp(2048, 16384))
    };
    let (mut page, mut waited) = (0, 0);
    while page < 3 {
        let windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
        let Some(w) = windows.iter().find(|w| crate::intent::is_youtube_browser_title(&w.title)) else {
            return Seen::Unknown;
        };
        let mut vids = crate::target::videos_and_shorts(&w.items);
        if vids.iter().any(|v| v.rect[3] - v.rect[1] < 56) {
            let pictures = tokio::task::spawn_blocking(crate::uia::video_pictures).await.unwrap_or_default();
            for v in &mut vids {
                let id = crate::target::any_video_id(&v.url);
                if let Some(p) = pictures.iter().find(|p| crate::target::any_video_id(&p.url) == id) {
                    *v = p.clone();
                }
            }
        }
        vids.retain(|v| v.rect[2] - v.rect[0] >= 100 && v.rect[3] - v.rect[1] >= 56);
        vids.truncate(16);
        if vids.is_empty() {
            if waited < 3 {
                waited += 1; // the page may still be loading
                tokio::time::sleep(Duration::from_millis(700)).await;
                continue;
            }
            return Seen::Unknown;
        }
        let titled = vids.iter().find(|v| {
            let have: Vec<String> = crate::intent::words(&v.name).into_iter().map(|w| w.norm).collect();
            want.iter().all(|w| have.contains(w))
        });
        if let (true, Some(v)) = (by_title, titled) {
            return Seen::Video(v.clone());
        }
        if !by_title {
            if page == 0 {
                let (ar, en) = ("أشوف صور الفيديوهات...", "Looking at the thumbnails...");
                state.overlay.show_message("SkyRust", if lang == Language::Ar { ar } else { en }, lang.is_rtl(), 4000);
            }
            let rects: Vec<[i32; 4]> = vids.iter().map(|v| v.rect).collect();
            let parts = tokio::task::spawn_blocking(move || crate::screen::capture_parts(&rects, 448)).await;
            let Ok(Ok(parts)) = parts else { return Seen::Unknown };
            let started = Instant::now();
            let mut fits: Vec<(f64, usize)> = Vec::new();
            let mut seen = Vec::new();
            for (i, part) in parts.into_iter().enumerate() {
                let ask = async {
                    if live {
                        state.llama_omni.yes_chance(&prompt, &part).await
                    } else {
                        state.ollama.yes_chance(&model, &prompt, &part, ctx).await
                    }
                };
                let v = tokio::select! {
                    v = ask => v,
                    _ = wait_cancelled(state, my_gen) => return Seen::Unknown,
                };
                let Ok(mut score) = v else { continue };
                let title = crate::intent::words(&vids[i].name);
                if score >= 0.4 && want.iter().any(|w| title.iter().any(|t| t.norm == *w)) {
                    score += 0.1; // picture and title agree
                }
                seen.push(format!("{}:{score:.3} {}", i + 1, vids[i].name.chars().take(30).collect::<String>()));
                if score >= 0.5 {
                    fits.push((score, i));
                }
            }
            state.file_log.log("LOOK", &seen.join(" | "));
            state
                .push_log("info", format!("🖼️ شفت {} صورة فيديو ({}ms)", seen.len(), started.elapsed().as_millis()))
                .await;
            fits.sort_by(|a, b| b.0.total_cmp(&a.0));
            if let Some((score, i)) = fits.first().copied() {
                let rival = fits.get(1).is_some_and(|(s, _)| score - s < 0.1);
                if never_ask || (score >= 0.8 && !rival) {
                    return Seen::Video(vids[i].clone());
                }
                return Seen::Unsure(fits.iter().take(6).map(|(_, i)| vids[*i].clone()).collect());
            }
            if seen.is_empty() {
                return Seen::Unknown;
            }
            if let Some(v) = titled {
                return Seen::Video(v.clone());
            }
        }
        if page < 2 {
            let stop = state.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let profile = MotionProfile {
                    is_game: false,
                    urgency: Urgency::Normal,
                    speed: CursorSpeed::from_str_lossy("fast"),
                    is_precision: false,
                };
                let down = Action::Scroll { delta: -6, x: Some(500), y: Some(600) };
                InputController::new().execute(&down, profile, &stop.stop_flag);
            })
            .await;
            settle(state, my_gen, Duration::from_millis(2500)).await;
        }
        page += 1;
        if is_cancelled(state, my_gen) {
            return Seen::Unknown;
        }
    }
    Seen::Nothing
}

/// Waits until the screen has stopped moving.
async fn settle(state: &AppState, my_gen: u64, max: Duration) {
    let started = Instant::now();
    let mut last: Option<Vec<u8>> = None;
    let mut still = 0;
    while started.elapsed() < max && still < 2 && !is_cancelled(state, my_gen) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let Ok(Ok(f)) = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(320, 180, 40, false, false)).await else {
            return;
        };
        still = if last.as_ref().is_some_and(|l| changed_percent(l, &f.signature) < 1.5) { still + 1 } else { 0 };
        last = Some(f.signature);
    }
}

/// What a task has to know about the longer command it belongs to.
#[derive(Default, Clone)]
struct TaskCtx {
    /// Stop playing at this moment.
    deadline: Option<Instant>,
    /// Part of a longer command: what has been finished before it.
    chain: Option<String>,
}

/// Boxed: a spoken command turns out to be long only inside `run_single_task`.
fn run_plan_boxed<'a>(
    state: &'a Arc<AppState>,
    my_gen: u64,
    steps: Vec<Step>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
    Box::pin(run_plan(state, my_gen, steps))
}

fn run_act_boxed<'a>(state: &'a Arc<AppState>, my_gen: u64, run: crate::brain::Run) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
    Box::pin(run_act(state, my_gen, "", run, String::new()))
}

fn run_goal_boxed<'a>(state: &'a Arc<AppState>, my_gen: u64, mode: AgentMode, goal: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
    Box::pin(run_goal(state, my_gen, mode, goal, None))
}

/// "Again": the last real command once more.
async fn run_again(state: &Arc<AppState>, my_gen: u64, times: u32) -> bool {
    let last = state.last_goal.lock().unwrap().1.clone();
    let lang = state.language().await;
    if last.is_empty() {
        answer(state, lang, "ما فيه أمر قبله أكرره.".into(), "There is no command to repeat yet.".into()).await;
        return true;
    }
    state.last_goal.lock().unwrap().0 = my_gen;
    state.push_log("info", format!("🔂 أعيد آخر أمر ({times}): {last}")).await;
    let mode = state.inner.read().await.mode;
    let mode = if mode == AgentMode::Ask { AgentMode::Desktop } else { mode };
    for n in 0..times {
        if n > 0 {
            settle(state, my_gen, Duration::from_secs(2)).await;
        }
        if is_cancelled(state, my_gen) || !run_goal_boxed(state, my_gen, mode, &last).await {
            return false;
        }
    }
    true
}

/// The list of ready commands is off: the model gets the words, the screen and what was said before, and decides.
async fn run_free(state: &Arc<AppState>, my_gen: u64, goal: &str) -> bool {
    *EARLIER.lock().unwrap() = state.last_said.lock().unwrap().replace((Instant::now(), goal.to_string(), String::new()));
    state.inner.write().await.last_reply.clear();
    let before = crate::history::talk(state.talk.lock().unwrap().iter().map(|t| (t.1.as_str(), t.2.as_str())), 3);
    let ask = serde_json::json!([
        { "role": "system", "content": crate::brain::DECIDE },
        { "role": "user", "content": crate::ollama::free_words(goal, &if before.is_empty() { String::new() } else { format!("The conversation until now:\n{before}") }) }
    ]);
    let form = serde_json::json!({ "type": "object", "properties": { "kind": { "type": "string", "enum": ["teach", "talk", "screen", "work"] } }, "required": ["kind"] });
    let started = Instant::now();
    let kind = tokio::select! {
        r = ask_mind(state, ask, Some(&form)) => r.ok().and_then(|a| serde_json::from_str::<serde_json::Value>(&a).ok()).and_then(|v| v["kind"].as_str().map(str::to_string)).unwrap_or_default(),
        _ = wait_cancelled(state, my_gen) => return false,
    };
    let means = match kind.as_str() {
        "talk" => "سوالف، ما ألمس الجهاز",
        "screen" => "سؤال عن الشاشة",
        "teach" => "يعلمني شي",
        _ => "شغل على الجهاز",
    };
    state.push_log("info", format!("🧪 الموديل قرر ({}ms): {means}.", started.elapsed().as_millis())).await;
    let ok = match kind.as_str() {
        "talk" => chat(state, my_gen, goal, "").await,
        "screen" => talk_with(state, my_gen, goal, "", true).await,
        "teach" => match learn_from(state, my_gen, goal, true).await {
            Some(ok) => return ok,
            None => chat(state, my_gen, goal, "").await,
        },
        _ => match close_request(goal) {
            // The model decided that something is to be closed; which window that is, Windows knows better than a picture
            Some(req) => close_asked(state, my_gen, state.language().await, req).await,
            // Inside a 3D game there is no pointer to click with: the keys and the camera of a game are needed
            None if crate::input::mouse_is_captured() => {
                let ctx = TaskCtx { deadline: Some(Instant::now() + Duration::from_secs(30)), ..Default::default() };
                run_single_task(state, my_gen, AgentMode::Game, goal, None, ctx).await
            }
            None => run_single_task(state, my_gen, AgentMode::Desktop, goal, None, TaskCtx::default()).await,
        },
    };
    // Only what was said: with "(did: click(607,131))" behind it, the model read such notes out in its next answers
    let me = state.inner.read().await.last_reply.clone();
    let mut talk = state.talk.lock().unwrap();
    if talk.back().is_none_or(|t| t.1 != goal || t.0.elapsed() > Duration::from_secs(20)) {
        talk.push_back((Instant::now(), goal.to_string(), me));
        while talk.len() > 6 {
            talk.pop_front();
        }
    }
    ok
}

/// Which model translates: the chosen one, unless it is bad at Arabic and a better one is here. Holo turned
/// "delete the file named homework" into another file.
fn translator(chosen: &str, there: &[String]) -> String {
    let good = translates_well;
    if good(chosen) {
        return chosen.to_string();
    }
    let better = there.iter().find(|m| m.contains("qwen3-vl:4b")).or_else(|| there.iter().find(|m| good(m)));
    better.map_or(chosen, |m| m.as_str()).to_string()
}

fn translates_well(m: &str) -> bool {
    let m = m.to_lowercase();
    ["gui-owl", "qwen3-vl:4b", "qwen3-vl:8b", "gemma4"].iter().any(|g| m.contains(g))
}

/// The small model does better with the Arabic words themselves: it turned "less light" into "turn the volume down".
/// Of 30 commands it understood 26 as they were said, and 24 in its own translation.
fn better_untranslated(model: &str) -> bool {
    model.to_lowercase().contains("qwen3-vl:2b")
}

/// True when a deterministic zero-LLM Rust parser handles this Arabic command directly,
/// allowing us to skip the separate Ollama translation round-trip completely (0ms).
fn is_direct_arabic_command(said: &str) -> bool {
    let g = crate::intent::strip_opening(said);
    let clicks = plan(g).iter().any(|s| fast_command(&s.text, "").is_none() && close_request(&s.text).is_none() && crate::system::parse(&s.text).is_none() && parse_target(&s.text).is_some());
    is_exact(g) && !clicks
        || crate::seek::parse(g).is_some()
        || crate::locate::parse(g).is_some()
        || crate::page::asks_which(g)
        || crate::tile::parse(g).is_some_and(|o| o.1 || crate::tile::lately(&o.0) || crate::tile::all_open(&o.0))
        || matches!(crate::desk::parse(g), Some(crate::desk::Order::Arrange { .. } | crate::desk::Order::Undo))
        || crate::files::folder_to_open(g).is_some()
        || crate::files::parse(g).is_some()
        || crate::files::parse_paste(g).is_some()
        || crate::scroll::parse(g).is_some()
        || crate::intent::parse_line(g).is_some()
        || crate::intent::parse_where(g).is_some()
        || crate::tabs::parse(g).is_some()
        || crate::page::copies_link(g)
        || crate::page::button(g).is_some()
        || crate::page::song(g).is_some()
        || crate::mend::game_only(g).is_some()
        || crate::mend::asks_learned(g)
        || crate::mend::numbers_on(g)
        || crate::mend::tries_again(g)
}

/// What was said in Arabic, in English. `None`: nothing to translate, or it did not work and the words stay as they are.
async fn in_english(state: &Arc<AppState>, said: &str) -> Option<String> {
    // The live model on its own is the only one on the card, and too weak at this
    if !state.translate.load(Ordering::Relaxed) || state.llama_mode_flag.load(Ordering::Relaxed) || crate::ollama::script_of(said) != Some(Language::Ar) {
        return None;
    }
    // Zero-LLM fast path for deterministic Arabic commands.
    if is_direct_arabic_command(said) {
        return None;
    }
    // "When I say jump, press space": what will be said stays as it is, only what to do is translated
    if let Some((on, how)) = crate::learn::parse_lesson(said, "") {
        if translated_by(state).await.is_none() {
            return None;
        }
        return Some(format!("when I say {on}, {}", to_english(state, &how).await?));
    }
    if translated_by(state).await.is_none() {
        return None;
    }
    to_english(state, said).await
}

/// The jobs of an Arabic command in English, one line each. Translated as one text a "then" got lost and two jobs
/// became one. `None` when the lines do not come back one for one.
async fn jobs_in_english(state: &Arc<AppState>, jobs: &[String]) -> Option<Vec<String>> {
    let list = jobs.iter().enumerate().map(|(i, j)| format!("{}. {j}", i + 1)).collect::<Vec<_>>().join("\n");
    if in_english_wanted(state, &list) {
        let text = to_english(state, &list).await?;
        // Mostly every line begins with its number again
        let mut rest = text.as_str();
        let mut out: Vec<String> = Vec::new();
        for i in 1..=jobs.len() {
            let at = rest.find(&format!("{i}. "))?;
            rest = &rest[at + format!("{i}. ").len()..];
            let end = if i < jobs.len() { rest.find(&format!("{}. ", i + 1))? } else { rest.len() };
            let one = rest[..end].trim().trim_end_matches([',', '.', ';']).trim().to_string();
            if one.is_empty() {
                return None;
            }
            out.push(one);
            rest = &rest[end..];
        }
        return Some(out);
    }
    None
}

fn in_english_wanted(state: &AppState, said: &str) -> bool {
    state.translate.load(Ordering::Relaxed) && !state.llama_mode_flag.load(Ordering::Relaxed) && crate::ollama::script_of(said) == Some(Language::Ar)
}

/// The model that translates, unless there is only one that should not.
async fn translated_by(state: &Arc<AppState>) -> Option<String> {
    if state.inner.read().await.available_models.is_empty() {
        state.refresh_health().await;
    }
    let g = state.inner.read().await;
    Some(translator(&g.model, &g.available_models)).filter(|m| !better_untranslated(m))
}

async fn to_english(state: &Arc<AppState>, said: &str) -> Option<String> {
    let model = translated_by(state).await?;
    let num_ctx = {
        let g = state.inner.read().await;
        // The size every other request has, or Ollama loads the model again
        let size = state.ctx_beside_live(g.kv_cache_tokens);
        if size == 0 { 4096 } else { size.clamp(2048, 16384) }
    };
    let ask = serde_json::json!([{ "role": "system", "content": crate::brain::TRANSLATE }, { "role": "user", "content": said }]);
    let form = serde_json::json!({ "type": "object", "properties": { "english": { "type": "string" } }, "required": ["english"] });
    let started = Instant::now();
    let answer = tokio::time::timeout(Duration::from_secs(25), state.ollama.say(&model, &ask, Some(&form), num_ctx)).await;
    let english = answer.ok().and_then(|a| a.ok()).and_then(|a| serde_json::from_str::<serde_json::Value>(&a).ok()).and_then(|v| v["english"].as_str().map(|t| t.trim().to_string()));
    match english.filter(|t| t.chars().any(|c| c.is_ascii_alphabetic())) {
        Some(t) => {
            state.push_log("info", format!("🌐 ترجمة ({}ms): {t}", started.elapsed().as_millis())).await;
            Some(t)
        }
        None => {
            state.push_log("warn", "🌐 ما قدرت أترجم، أعطيت الموديل كلامك مثل ما هو.").await;
            None
        }
    }
}

type Rest = (Instant, String, Vec<crate::brain::Act>);
/// Number and words of a job.
type Job = (usize, String);

/// Why a job of a long command is not done.
#[derive(Clone)]
enum Trouble {
    /// Several things could be meant.
    Pick(Pick),
    /// Something of another name was found: the command as it would be then.
    Meant(String),
    /// The page wants the user: a sign-in, a robot check.
    Page,
    /// It did not work; what the program said about it.
    Wrong(String),
}

/// A job that needs the user. It is asked about when everything that does not hang on it is done.
#[derive(Clone)]
struct Later {
    job: Job,
    trouble: Trouble,
    /// The steps still to do in it.
    rest: Option<Rest>,
    /// Jobs that make sense only after it.
    then: Vec<Job>,
    place: Option<Spot>,
    asked: Instant,
}

/// The step a command of several stopped at, in words, and the ones after it.
static STUCK: std::sync::Mutex<Option<(String, Rest)>> = std::sync::Mutex::new(None);

/// The step of a command of several that is being done.
static AT_STEP: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// A step had a question ("is it this one?") and the answer was neither yes nor no, or was no: the step and the ones
/// after it are kept like one that did not work. "Click on Talk instead" was done, and the rest was forgotten.
async fn asked_at(state: &Arc<AppState>) -> Option<Later> {
    if !REST.swap(false, Ordering::SeqCst) {
        return None;
    }
    let (at, whole, acts) = WAITING.lock().unwrap().take()?;
    let what = AT_STEP.lock().unwrap().clone();
    if at.elapsed() >= PICK_WAIT || what.is_empty() {
        return None;
    }
    LATER.lock().unwrap().clear();
    *BOARD.lock().unwrap() = vec![(whole.clone(), Stand::Todo)];
    *TEXTS.lock().unwrap() = vec![what.clone()];
    let why = state.inner.read().await.last_reply.clone();
    Some(Later { job: (1, what), trouble: Trouble::Wrong(why), rest: Some((at, whole, acts)), then: Vec::new(), place: None, asked: at })
}

/// Says which step did not work and why, and keeps what is left: the reason was lost behind "I stopped at step 2", and
/// an answer to it had nothing to go on with. `before`: what was said before this step.
async fn stuck(state: &Arc<AppState>, my_gen: u64, goal: &str, acts: &[crate::brain::Act], i: usize, before: &str) {
    let n = acts.len();
    if n < 2 || is_cancelled(state, my_gen) {
        return;
    }
    let lang = state.language().await;
    let why = state.inner.read().await.last_reply.trim().to_string();
    let why = match lang {
        _ if !why.is_empty() && why != before.trim() => why,
        Language::Ar => "جربتها وما ضبطت.".to_string(),
        _ => "I tried it and it did not work.".to_string(),
    };
    let what = crate::brain::in_words(&acts[i], false);
    note_did(&format!("you stopped at step {} of {n} ({what}), because: {why}", i + 1));
    let ar = format!("وقفت عند الخطوة {} من {n}، {}: {why}", i + 1, crate::brain::in_words(&acts[i], true));
    let en = format!("I stopped at step {} of {n}, {what}: {why}", i + 1);
    let rest: Rest = (Instant::now(), goal.to_string(), acts[i + 1..].to_vec());
    if asks_later(state) {
        *STUCK.lock().unwrap() = Some((what, rest));
        return answer(state, lang, ar, en).await;
    }
    LATER.lock().unwrap().clear();
    *BOARD.lock().unwrap() = vec![(goal.to_string(), Stand::Todo)];
    *TEXTS.lock().unwrap() = vec![what.clone()];
    set_stand(state, 1, Stand::Asks).await;
    let place = tokio::task::spawn_blocking(place_now).await.ok().flatten();
    let rest = Some(rest).filter(|r| !r.2.is_empty());
    *CURRENT.lock().unwrap() = Some(Later { job: (1, what), trouble: Trouble::Wrong(why), rest, then: Vec::new(), place, asked: Instant::now() });
    let ar = format!("{ar} قل لي كيف أسويها، أو «جرب مرة ثانية»، أو «خلها».");
    answer(state, lang, ar, format!("{en} Tell me how to do it, or say try again, or skip it.")).await;
}

/// Whether the user's words are about the job that did not work. What is plain is not asked: the small models took
/// "it is a website, not a program" for something else.
async fn belongs(state: &Arc<AppState>, my_gen: u64, job: &str, why: &str, said: &str) -> bool {
    if again_or_leave(said).is_some() {
        return true;
    }
    if let Some(plain) = crate::mend::speaks_of_it(said) {
        return plain;
    }
    // Another button instead of the one that is not there
    let clicks = |s: &str| crate::intent::words(s).first().is_some_and(|w| matches!(w.norm.as_str(), "click" | "press" | "tap" | "اضغط"));
    if clicks(job) && clicks(said) && !crate::plan::joined(said) {
        return true;
    }
    let form = serde_json::json!({ "type": "object", "properties": { "about": { "type": "string", "enum": ["that job", "something else"] } }, "required": ["about"] });
    let ask = format!(
        "A computer assistant got stuck in a job and told the user why. Does what the user says now belong to that job, or is it something else?\n\
         Examples:\n\
         Job: open the file budget | Problem: I found nothing called budget. | User: its name is money 2025 -> that job\n\
         Job: open the file budget | Problem: I found nothing called budget. | User: open the one in downloads -> that job\n\
         Job: open the file budget | Problem: I found nothing called budget. | User: open Netflix and play a movie -> something else\n\
         Job: click Send | Problem: There is no Send on the screen. | User: click the blue arrow instead -> that job\n\
         Job: click Send | Problem: There is no Send on the screen. | User: what time is it -> something else\n\
         Job: click Send | Problem: There is no Send on the screen. | User: turn the volume down -> something else\n\n\
         Now:\nJob: {job} | Problem: {why:.200} | User: {said} ->"
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r.ok(),
        _ = wait_cancelled(state, my_gen) => None,
    };
    let about = raw.and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()).and_then(|v| v["about"].as_str().map(|a| a == "that job"));
    let about = about.unwrap_or_else(|| !crate::intent::looks_like_command(said));
    state.push_log("info", format!("🧠 كلامك {} «{job}».", if about { "عن المشكلة في" } else { "أمر جديد، مو عن" })).await;
    about
}

/// The site a name stands for when no program and no open tab is called so. The model knows its address, the network
/// whether there is one: no list of sites.
async fn site_called(state: &Arc<AppState>, my_gen: u64, name: &str) -> Option<String> {
    if name.trim().is_empty() || name.chars().count() > 40 {
        return None;
    }
    let form = serde_json::json!({ "type": "object", "properties": { "website": { "type": "boolean" }, "address": { "type": "string" } }, "required": ["website", "address"] });
    let ask = format!(
        "Somebody asked a computer assistant to open \"{name}\". Is that the name of a well-known website? If so, give its address, like example.com. \
         If not, or if you are not sure, website is false and address is empty."
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r.ok()?,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let host = crate::mend::host(v["address"].as_str().filter(|_| v["website"].as_bool() == Some(true))?)?;
    let found = tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host((host.as_str(), 443))).await;
    let there = found.is_ok_and(|r| r.is_ok_and(|mut l| l.next().is_some()));
    state.push_log("info", format!("🌐 «{name}» موقع: {host}{}", if there { "" } else { " (ما له وجود)" })).await;
    there.then_some(host)
}

/// Nothing here is called so, but there is a site of that name.
async fn ask_site(state: &Arc<AppState>, name: &str, host: &str) {
    *MEANT.lock().unwrap() = Some((Instant::now(), format!("open https://{host}")));
    if asks_later(state) {
        return;
    }
    let ar = format!("ما لقيت «{name}» عندك. أفتح موقع {host}؟ قل نعم أو لا.");
    answer(state, state.language().await, ar, format!("I found no \"{name}\" here. Shall I open the site {host}? Say yes or no.")).await;
}

/// The tab to go to is not open: a site that is known is opened, for any other name there may be one to ask about.
async fn open_instead(state: &Arc<AppState>, my_gen: u64, lang: Language, name: &str) -> Option<bool> {
    let Some(url) = crate::input::resolve_app_target(name).filter(|u| u.starts_with("https://")) else {
        let host = site_called(state, my_gen, name).await?;
        ask_site(state, name, &host).await;
        return Some(true);
    };
    if !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::OpenUrl { url }])).await {
        return Some(false);
    }
    let en = format!("{name} was not open, so I opened it.");
    note_did(&en);
    answer(state, lang, format!("ما كان «{name}» مفتوح، ففتحته."), en).await;
    Some(true)
}

static LATER: std::sync::Mutex<VecDeque<Later>> = std::sync::Mutex::new(VecDeque::new());
/// The job whose question is open now.
static CURRENT: std::sync::Mutex<Option<Later>> = std::sync::Mutex::new(None);
/// All jobs of the last long command and how each one stands.
static BOARD: std::sync::Mutex<Vec<(String, Stand)>> = std::sync::Mutex::new(Vec::new());
/// The same jobs the way the model gets them.
static TEXTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// The task that keeps its questions for the end.
static KEEPS_QUESTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stand {
    Todo,
    Doing,
    Done,
    /// Needs the user.
    Asks,
    /// Waits for another job.
    Waits,
    Left,
}

async fn set_stand(state: &AppState, number: usize, stand: Stand) {
    let steps: Vec<PlanStep> = {
        let mut board = BOARD.lock().unwrap();
        if let Some(b) = number.checked_sub(1).and_then(|i| board.get_mut(i)) {
            b.1 = stand;
        }
        board
            .iter()
            .map(|(text, s)| {
                let (mark, status) = match s {
                    Stand::Todo => ("", "pending"),
                    Stand::Doing => ("", "in_progress"),
                    Stand::Done => ("", "done"),
                    Stand::Asks => ("❓ ", "pending"),
                    Stand::Waits => ("⏳ ", "pending"),
                    Stand::Left => ("⏭️ ", "done"),
                };
                PlanStep { title: format!("{mark}{text}"), status: status.to_string() }
            })
            .collect()
    };
    state.inner.write().await.plan_steps = steps;
}

fn count_stand(stand: Stand) -> usize {
    BOARD.lock().unwrap().iter().filter(|b| b.1 == stand).count()
}

fn asks_later(state: &AppState) -> bool {
    let task = KEEPS_QUESTIONS.load(Ordering::SeqCst);
    task != 0 && task == state.task_gen.load(Ordering::SeqCst)
}

/// A question about the last step is open.
fn has_question(state: &AppState) -> bool {
    state.pending_pick.lock().unwrap().is_some() || MEANT.lock().unwrap().is_some()
}

/// A window, and in a browser the tab, to come back to.
#[derive(Clone)]
struct Spot {
    window: isize,
    tab: Option<(usize, String)>,
}

fn place_now() -> Option<Spot> {
    let window = front_window()?.0;
    let tab = crate::uia::front_browser().filter(|b| *b == window).and_then(|b| {
        let list = crate::tabs::list(b);
        let at = list.iter().position(|t| t.current)?;
        Some((at, crate::tabs::title(&list[at].item.name)))
    });
    Some(Spot { window, tab })
}

/// Of two tabs with the same title the one nearest to where it was: new ones open at the end.
fn go_back_to(place: &Spot) -> bool {
    if !focus_window(place.window) {
        return false;
    }
    let Some((at, title)) = &place.tab else { return true };
    let list = crate::tabs::list(place.window);
    let same = list.iter().enumerate().filter(|(_, t)| crate::tabs::title(&t.item.name) == *title).min_by_key(|(i, _)| i.abs_diff(*at));
    // A page renames its tab while it loads: "(31) YouTube" became the name of the song
    same.map(|(_, t)| t).or_else(|| list.get(*at)).is_some_and(|t| t.current || crate::tabs::select(t))
}

/// What the user says about a job that did not work: `Some(true)` try it again, `Some(false)` leave it.
fn again_or_leave(text: &str) -> Option<bool> {
    let w: Vec<String> = crate::intent::words(text).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| w.iter().any(|x| l.contains(&x.as_str()));
    if w.len() > 5 {
        return None;
    }
    if has(&["skip", "leave", "cancel", "forget", "nevermind", "خلها", "خليها", "اتركها", "اترك", "تجاوز", "تجاوزها", "الغاء", "الغها", "كنسل", "خلاص"]) {
        return Some(false);
    }
    if has(&["again", "retry", "ثانيه", "عيد", "عيدها", "اعد", "اعدها", "جرب", "جربها"]) {
        return Some(true);
    }
    crate::intent::yes_or_no(text)
}

/// Which of the jobs still to do make no sense before this one is done. The model decides, one job at a time: with
/// examples it was right for 29 of 30 pairs, asked about a whole list it let everything wait. Nothing is asked as
/// long as every job works.
async fn hang_on(state: &Arc<AppState>, my_gen: u64, broken: &Job, open: &[Job]) -> Vec<usize> {
    const EXAMPLES: &str = "Examples:\n\
        A: open Word | B: write a letter | B needs A: yes (it writes in the program of A)\n\
        A: open Word | B: open Netflix and play a movie | B needs A: no\n\
        A: go to eBay | B: click on the cheapest one | B needs A: yes (it is on the page of A)\n\
        A: play a song | B: copy the invoice file to the documents | B needs A: no\n\
        A: go to eBay | B: open the music folder | B needs A: no\n\
        A: make a new folder | B: put the photos in it | B needs A: yes\n\
        A: play a song | B: turn off the sound | B needs A: no\n";
    let form = serde_json::json!({ "type": "object", "properties": { "needs": { "type": "string", "enum": ["yes", "no"] } }, "required": ["needs"] });
    let needs = |a: String, b: String| {
        let ask = format!("A computer assistant could not do job A. Does job B need what A opens, writes, finds or makes?\n{EXAMPLES}\nNow:\nA: {a} | B: {b} | B needs A:");
        let form = form.clone();
        async move {
            let messages = serde_json::json!([{ "role": "user", "content": ask }]);
            let raw = tokio::select! {
                r = ask_mind(state, messages, Some(&form)) => r.ok(),
                _ = wait_cancelled(state, my_gen) => None,
            };
            let said = raw.and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()).and_then(|v| v["needs"].as_str().map(|n| n == "yes"));
            // Without an answer the one that says "it" waits
            said.unwrap_or_else(|| crate::intent::words(&b).iter().any(|w| matches!(w.norm.as_str(), "it" | "them" | "there" | "فيه" | "فيها")))
        }
    };
    let mut waits: Vec<usize> = Vec::new();
    let mut before = broken.1.clone();
    for job in open {
        // What follows a waiting job may belong to that one
        if needs(before.clone(), job.1.clone()).await {
            waits.push(job.0);
            before = format!("{before} and {}", job.1);
        } else {
            // After a job of its own the next one leans on that one
            break;
        }
    }
    waits
}

/// The user said how a job should be done instead: "the one called Minecraft". Together they are one command.
async fn put_right(state: &Arc<AppState>, my_gen: u64, job: &str, trouble: &str, said: &str) -> String {
    // The small models mix up an Arabic answer with an English job
    let english = in_english(state, said).await;
    let said = english.as_deref().unwrap_or(said);
    let ask = format!(
        "You turn what a user says into the next command for a computer assistant.\n\
         The job: open the file budget\nProblem: I found nothing called budget.\nThe user says: its name is money 2025\nCommand: open the file money 2025\n\n\
         The job: play the song Hello on YouTube\nProblem: It does not look finished.\nThe user says: the one by Adele\nCommand: play the song Hello by Adele on YouTube\n\n\
         The job: {job}\nProblem: {trouble}\nThe user says: {said}\n\
         Write the command in plain English like above, never as program code. Keep the parts of the job the user did not change."
    );
    let form = serde_json::json!({ "type": "object", "properties": { "command": { "type": "string" } }, "required": ["command"] });
    let messages = serde_json::json!([{ "role": "user", "content": ask }]);
    let raw = tokio::select! {
        r = ask_mind(state, messages, Some(&form)) => r.ok(),
        _ = wait_cancelled(state, my_gen) => None,
    };
    raw.and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok())
        .and_then(|v| v["command"].as_str().map(|c| c.trim().to_string()))
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| said.to_string())
}

/// English text of ours for a question in Arabic; as it is when that fails.
async fn in_arabic(state: &Arc<AppState>, my_gen: u64, text: &str) -> String {
    let form = serde_json::json!({ "type": "object", "properties": { "arabic": { "type": "string" } }, "required": ["arabic"] });
    let messages = serde_json::json!([{ "role": "user", "content": format!("Translate into simple Arabic, one short sentence. Keep names as they are: {text}") }]);
    let raw = tokio::select! {
        r = ask_mind(state, messages, Some(&form)) => r.ok(),
        _ = wait_cancelled(state, my_gen) => None,
    };
    raw.and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok())
        .and_then(|v| v["arabic"].as_str().map(|c| c.trim().trim_end_matches('.').to_string()))
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| text.to_string())
}

/// The next job that needs the user: back to its page, then the question. When there is none the whole is done.
async fn ask_next(state: &Arc<AppState>, my_gen: u64) {
    KEEPS_QUESTIONS.store(0, Ordering::SeqCst);
    let lang = state.language().await;
    let n = BOARD.lock().unwrap().len();
    let (done, left) = (count_stand(Stand::Done), count_stand(Stand::Left));
    let Some(mut next) = LATER.lock().unwrap().pop_front() else {
        if n == 1 {
            let (ar, en) = if left == 0 { ("تم، كملت الباقي.", "Done, I finished the rest.") } else { ("تمام، تركتها.", "Okay, I left it.") };
            answer(state, lang, ar.into(), en.into()).await;
        } else if left == 0 {
            answer(state, lang, format!("خلصت المهام كلها ({n})."), format!("All {n} jobs are done.")).await;
        } else {
            answer(state, lang, format!("خلصت. سويت {done} من {n} وتركت {left}."), format!("Finished. I did {done} of {n} and left out {left}.")).await;
        }
        return;
    };
    if let Some(place) = next.place.clone() {
        let back = tokio::task::spawn_blocking(move || go_back_to(&place)).await.unwrap_or(false);
        if !back {
            state.push_log("warn", format!("ما قدرت أرجع لصفحة المهمة {}.", next.job.0)).await;
        }
        settle(state, my_gen, Duration::from_secs(3)).await;
        if is_cancelled(state, my_gen) {
            return;
        }
    }
    // In the user's own words where they are known
    let name = BOARD.lock().unwrap().get(next.job.0.wrapping_sub(1)).map_or(String::new(), |b| b.0.clone());
    let name = if name.is_empty() { next.job.1.clone() } else { name };
    let name = if lang == Language::Ar && crate::ollama::script_of(&name) != Some(Language::Ar) { in_arabic(state, my_gen, &name).await } else { name };
    let (ar, en) = if n == 1 {
        (String::new(), String::new())
    } else {
        (format!("سويت {done} من {n}. باقي المهمة {}، {name}: ", next.job.0), format!("I did {done} of {n}. Left is job {}, {name}: ", next.job.0))
    };
    state.push_log("info", format!("❓ المهمة {}: {}", next.job.0, next.job.1)).await;
    next.asked = Instant::now();
    *CURRENT.lock().unwrap() = Some(next.clone());
    match next.trouble {
        Trouble::Pick(pick) => ask_pick_after(state, lang, pick, (&ar, &en)).await,
        Trouble::Meant(command) if command.starts_with("open https://") => {
            let host = command.trim_start_matches("open https://").to_string();
            *MEANT.lock().unwrap() = Some((Instant::now(), command));
            answer(state, lang, format!("{ar}ما لقيته عندك. أفتح موقع {host}؟ قل نعم أو لا."), format!("{en}I did not find it here. Shall I open the site {host}? Say yes or no.")).await;
        }
        Trouble::Meant(command) => {
            *MEANT.lock().unwrap() = Some((Instant::now(), command.clone()));
            answer(state, lang, format!("{ar}تقصد «{command}»؟ قل نعم أو لا."), format!("{en}do you mean \"{command}\"? Say yes or no.")).await;
        }
        Trouble::Page => answer(state, lang, format!("{ar}فيه شي بالصفحة لازم تسويه أنت. خلصه وقل «كمل»."), format!("{en}something on the page is for you to do. Do it, then say continue.")).await,
        Trouble::Wrong(why) => {
            let why = match (why.is_empty(), lang) {
                (true, Language::Ar) => "ما ضبطت معي.".to_string(),
                (true, _) => "it did not work.".to_string(),
                _ => why,
            };
            answer(
                state,
                lang,
                format!("{ar}{why} قل لي كيف أسويها، أو «جرب مرة ثانية»، أو «خلها»."),
                format!("{en}{why} Tell me how to do it, or say try again, or skip it."),
            )
            .await;
        }
    }
}

/// The user answered. `retry` is the job as it should be done now; without it the answer itself was the missing step.
/// `leave`: not this one, nor what hangs on it.
async fn resume(state: &Arc<AppState>, my_gen: u64, later: Later, retry: Option<String>, leave: bool) {
    let number = later.job.0;
    if leave {
        for n in std::iter::once(number).chain(later.then.iter().map(|t| t.0)) {
            set_stand(state, n, Stand::Left).await;
        }
        return ask_next(state, my_gen).await;
    }
    let mut works = true;
    if let Some(text) = retry {
        works = run_job(state, my_gen, (number, text), &[]).await;
    }
    if let (true, Some((_, whole, acts))) = (works && !is_cancelled(state, my_gen), later.rest.clone()) {
        KEEPS_QUESTIONS.store(my_gen, Ordering::SeqCst);
        settle(state, my_gen, Duration::from_secs(5)).await;
        clear_question(state).await;
        // What was left out or is done by now is not looked for on the screen
        let last = acts.last().map(|a| crate::brain::in_words(a, false));
        let job = match (&later.trouble, last) {
            (Trouble::Wrong(_), Some(last)) => (number, last),
            _ => later.job.clone(),
        };
        let ok = carry_out(state, my_gen, false, &whole, (0, String::new()), acts).await.unwrap_or(false);
        works = note_outcome(state, my_gen, &job, ok, &[]).await;
    }
    if is_cancelled(state, my_gen) {
        return;
    }
    if works {
        set_stand(state, number, Stand::Done).await;
        for t in &later.then {
            set_stand(state, t.0, Stand::Todo).await;
        }
        run_list(state, my_gen, later.then).await;
    } else if let Some(again) = LATER.lock().unwrap().iter_mut().rev().find(|l| l.job.0 == number) {
        again.then = later.then;
        // The answer did not help either: the steps after it are still to do
        if again.rest.is_none() {
            again.rest = later.rest;
        }
    }
    if !is_cancelled(state, my_gen) {
        ask_next(state, my_gen).await;
    }
}

async fn clear_question(state: &AppState) {
    state.step_failed.store(false, Ordering::Relaxed);
    WAITING.lock().unwrap().take();
    STUCK.lock().unwrap().take();
    MEANT.lock().unwrap().take();
    state.pending_pick.lock().unwrap().take();
    state.inner.write().await.last_reply.clear();
}

/// What the screen can prove. A copied file, the volume or a closed window is known without looking.
fn shows_result(job: &str) -> bool {
    let w: Vec<String> = crate::intent::words(job).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| w.iter().any(|x| l.contains(&x.as_str()));
    has(&["open", "play", "search", "write", "type", "go", "launch", "show", "find", "click", "افتح", "شغل", "ابحث", "اكتب", "روح"])
        && !w.first().is_some_and(|f| ["close", "copy", "paste", "minimize", "mute", "delete", "wait", "سكر", "انسخ", "صغر", "احذف"].contains(&f.as_str()))
        && !has(&["volume", "الصوت", "copy", "انسخ"])
        && !is_question(job)
}

/// Looks at the screen after a job and names what of it is not done. Of 16 finished and unfinished jobs the
/// model judged all rightly; describing the screen first made it worse.
async fn still_missing(state: &Arc<AppState>, my_gen: u64, job: &str) -> Option<String> {
    if !shows_result(job) {
        return None;
    }
    let started = Instant::now();
    // A playing video never stands still
    settle(state, my_gen, Duration::from_millis(2000)).await;
    // The page of results carries the search in its title: the model still said that it was not finished
    if crate::mend::search_shows(job, &foreground_title()) {
        state.push_log("info", "🔎 عنوان الصفحة يبين إن البحث صار.").await;
        return None;
    }
    let form = serde_json::json!({
        "type": "object",
        "properties": { "done": { "type": "boolean" }, "missing": { "type": "string" } },
        "required": ["done", "missing"]
    });
    let ask = |front: &str| {
        format!(
            "The picture shows the user's screen after an assistant did this job: \"{job}\"\n{front}Is every part of the job done? \
             A page of search results is not the opened page, and not a playing song or video. It does not matter whether a new tab was used. \
             missing: the part that is not done, else empty."
        )
    };
    // A page that is still loading gets a second look, a program that is still starting a third
    let opens = crate::intent::words(job).iter().any(|w| matches!(w.norm.as_str(), "open" | "launch" | "start" | "افتح" | "شغل"));
    let looks = if opens { 3 } else { 2 };
    for look in 0..looks {
        if look > 0 {
            pause(state, my_gen, Duration::from_millis(if opens { 2500 } else { 1500 })).await;
        }
        // With the name of the window it was right for 20 of 20 pictures, without it for 16
        let title = crate::tabs::title(&foreground_title());
        let front = if title.is_empty() { String::new() } else { format!("The window in front is \"{title:.120}\". Other windows behind it do not matter.\n") };
        let ask = ask(&front);
        let frame = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 80, false, false)).await.ok()?.ok()?;
        #[cfg(debug_assertions)]
        let _ = std::fs::write(format!("logs/check_{look}.b64"), &frame.base64);
        let messages = serde_json::json!([{ "role": "user", "content": ask, "images": [frame.base64] }]);
        let raw = tokio::select! {
            r = ask_mind(state, messages, Some(&form)) => r,
            _ = wait_cancelled(state, my_gen) => return None,
        };
        let read = raw.map_err(|e| e.to_string()).and_then(|r| serde_json::from_str::<serde_json::Value>(&r).map_err(|_| r));
        let v = match read {
            Ok(v) => v,
            Err(e) => {
                state.push_log("warn", format!("🔎 ما قدرت أفحص الشاشة: {e:.120}")).await;
                return None;
            }
        };
        #[cfg(debug_assertions)]
        if !v["done"].as_bool()? {
            let _ = std::fs::write(format!("logs/check_no_{look}.b64"), &frame.base64);
        }
        if v["done"].as_bool()? {
            state.push_log("info", format!("🔎 تأكدت من الشاشة إنها صارت ({}ms).", started.elapsed().as_millis())).await;
            return None;
        }
        if look + 1 == looks {
            let missing = v["missing"].as_str().unwrap_or("").trim().to_string();
            // It repeats the question when it cannot name the part
            let missing = if missing.contains("part that is not done") { String::new() } else { missing };
            state.push_log("info", format!("🔎 الشاشة ما تبين إنها كملت: {missing}")).await;
            return Some(if missing.is_empty() { job.to_string() } else { missing });
        }
    }
    None
}

/// How a job ended: done, or kept for later together with the jobs that hang on it.
async fn note_outcome(state: &Arc<AppState>, my_gen: u64, job: &Job, ok: bool, open: &[Job]) -> bool {
    let ok = ok && !state.step_failed.load(Ordering::Relaxed);
    if is_cancelled(state, my_gen) {
        return false;
    }
    let pick = state.pending_pick.lock().unwrap().take();
    let meant = MEANT.lock().unwrap().take().map(|m| m.1);
    let rest = WAITING.lock().unwrap().take();
    let stopped = STUCK.lock().unwrap().take();
    // The steps ran, but did they do what was asked?
    let missing = if ok && pick.is_none() && meant.is_none() && rest.is_none() { still_missing(state, my_gen, &job.1).await } else { None };
    if is_cancelled(state, my_gen) {
        return false;
    }
    let trouble = match (pick, meant) {
        (Some(p), _) => Trouble::Pick(p),
        (_, Some(m)) => Trouble::Meant(m),
        _ if rest.is_some() => Trouble::Page,
        _ if missing.is_some() => {
            let missing = missing.unwrap_or_default().trim_end_matches('.').to_string();
            let arabic = state.language().await == Language::Ar;
            // Naming the whole job again says nothing
            let same = missing.eq_ignore_ascii_case(job.1.trim_end_matches('.'));
            Trouble::Wrong(match (arabic, same) {
                (true, true) => "نفذتها بس ما أشوف إنها كملت.".into(),
                (false, true) => "I did the steps, but it does not look finished.".into(),
                (true, false) => format!("نفذتها بس ما أشوف إنها كملت. الناقص: {}.", in_arabic(state, my_gen, &missing).await),
                (false, false) => format!("I did the steps, but it does not look finished. Missing: {missing}."),
            })
        }
        _ if ok => {
            set_stand(state, job.0, Stand::Done).await;
            state.push_log("info", format!("✅ المهمة {} اكتملت.", job.0)).await;
            return true;
        }
        _ => Trouble::Wrong(state.inner.read().await.last_reply.clone()),
    };
    let place = tokio::task::spawn_blocking(place_now).await.ok().flatten();
    set_stand(state, job.0, Stand::Asks).await;
    let waits = hang_on(state, my_gen, job, open).await;
    let then: Vec<Job> = open.iter().filter(|o| waits.contains(&o.0)).cloned().collect();
    for t in &then {
        set_stand(state, t.0, Stand::Waits).await;
    }
    let with = if then.is_empty() { String::new() } else { format!(" تنتظرها: {}.", then.iter().map(|t| t.0.to_string()).collect::<Vec<_>>().join("، ")) };
    state.push_log("info", format!("⏸️ المهمة {} فيها مشكلة، أرجع لها في الآخر.{with}", job.0)).await;
    // Only the step it stopped at is asked about and done again, then the ones after it
    let (job, rest) = match (stopped, &trouble) {
        (Some((text, after)), Trouble::Wrong(_)) if !ok => ((job.0, text), Some(after).filter(|r| !r.2.is_empty())),
        _ => (job.clone(), rest),
    };
    LATER.lock().unwrap().push_back(Later { job, trouble, rest, then, place, asked: Instant::now() });
    false
}

/// One job, understood as if it had been said alone. `open`: the ones that come after it.
async fn run_job(state: &Arc<AppState>, my_gen: u64, job: Job, open: &[Job]) -> bool {
    KEEPS_QUESTIONS.store(my_gen, Ordering::SeqCst);
    clear_question(state).await;
    set_stand(state, job.0, Stand::Doing).await;
    state.push_log("info", format!("📌 مهمة {}: {}", job.0, job.1)).await;
    // "Open the copy" leans on the job before it in the command, not on the one that happened to run last
    let before = {
        let mut texts = TEXTS.lock().unwrap();
        if let Some(t) = job.0.checked_sub(1).and_then(|i| texts.get_mut(i)) {
            *t = job.1.clone();
        }
        job.0.checked_sub(2).and_then(|i| texts.get(i).cloned())
    };
    *state.last_said.lock().unwrap() = before.map(|b| (Instant::now(), b, String::new()));
    let ok = Box::pin(run_goal(state, my_gen, AgentMode::Desktop, &job.1, None)).await;
    note_outcome(state, my_gen, &job, ok, open).await
}

/// One after the other. One with a problem does not hold up those that have nothing to do with it.
async fn run_list(state: &Arc<AppState>, my_gen: u64, list: Vec<Job>) {
    for (i, job) in list.iter().enumerate() {
        if BOARD.lock().unwrap().get(job.0.wrapping_sub(1)).is_some_and(|b| b.1 == Stand::Waits) {
            continue;
        }
        let open: Vec<Job> = list[i + 1..].iter().filter(|o| BOARD.lock().unwrap().get(o.0.wrapping_sub(1)).is_some_and(|b| b.1 != Stand::Waits)).cloned().collect();
        run_job(state, my_gen, job.clone(), &open).await;
        if is_cancelled(state, my_gen) {
            return;
        }
        settle(state, my_gen, Duration::from_millis(1200)).await;
    }
}

/// The jobs of a long command: first all that can be done, then the ones with a problem, one question at a time.
/// `said`: the command as the user gave it, before it was translated.
async fn run_jobs(state: &Arc<AppState>, my_gen: u64, said: &str, jobs: Vec<String>) -> bool {
    let own = crate::plan::jobs(said);
    let shown = if own.len() == jobs.len() { own } else { jobs.clone() };
    *TEXTS.lock().unwrap() = jobs.clone();
    state.push_log("info", format!("📋 الأمر فيه {} مهام، أسويها وحدة وحدة.", jobs.len())).await;
    LATER.lock().unwrap().clear();
    CURRENT.lock().unwrap().take();
    *BOARD.lock().unwrap() = shown.into_iter().map(|j| (j, Stand::Todo)).collect();
    run_list(state, my_gen, jobs.into_iter().enumerate().map(|(i, j)| (i + 1, j)).collect()).await;
    if is_cancelled(state, my_gen) {
        return false;
    }
    ask_next(state, my_gen).await;
    LATER.lock().unwrap().is_empty() && CURRENT.lock().unwrap().is_none()
}

async fn run_goal(state: &Arc<AppState>, my_gen: u64, mode: AgentMode, goal: &str, audio: Option<Vec<u8>>) -> bool {
    // Before anything is translated: a message goes out in the words it was said in
    if audio.is_none() && mode == AgentMode::Desktop {
        if let Some(ok) = Box::pin(message_asked(state, my_gen, goal)).await {
            return ok;
        }
    }
    // "Okay, scroll down": only the command counts, unless the user taught exactly these words
    let known = state.use_memory.load(Ordering::Relaxed) && state.memory.read().await.lesson(goal).is_some();
    if !known && audio.is_none() && mode == AgentMode::Desktop && !asks_later(state) && in_english_wanted(state, goal) {
        let own = crate::plan::jobs(goal);
        if !own.is_empty() {
            let lines = tokio::select! {
                l = jobs_in_english(state, &own) => l,
                _ = wait_cancelled(state, my_gen) => return false,
            };
            if let Some(lines) = lines {
                return run_jobs(state, my_gen, goal, lines).await;
            }
        }
    }
    let english = if known || audio.is_some() {
        None
    } else {
        tokio::select! {
            t = in_english(state, goal) => t,
            _ = wait_cancelled(state, my_gen) => return false,
        }
    };
    let said = goal;
    let goal = english.as_deref().unwrap_or(goal);
    let known = known || english.is_some() && state.use_memory.load(Ordering::Relaxed) && state.memory.read().await.lesson(goal).is_some();
    let goal = if known { goal } else { crate::intent::strip_opening(goal) };
    // Game mode stays on after a game: "open YouTube in a new tab" is still work for the desktop
    let mode = if mode == AgentMode::Game && !known && crate::intent::leaves_game(goal) {
        state.push_log("info", "🖥️ هذا أمر لسطح المكتب، أنفذه خارج وضع الألعاب.").await;
        AgentMode::Desktop
    } else {
        mode
    };
    let spoken = audio.is_none() && !known;
    if spoken {
        begin_did(goal);
        if let Some(on) = crate::mend::game_only(goal) {
            *LOCKED.lock().unwrap() = front_window().map(|w| w.0).filter(|_| on);
            let (ar, en) = if on {
                ("تمام، ما أسوي شي برا اللعبة لين تقول «تقدر تطلع برا اللعبة».", "Okay, I do nothing outside the game until you say: you can leave the game.")
            } else {
                ("تمام، أقدر أشتغل برا اللعبة الحين.", "Okay, I can work outside the game again.")
            };
            answer(state, state.language().await, ar.into(), en.into()).await;
            return true;
        }
        if locked_game().is_some() {
            if crate::intent::leaves_game(goal) {
                say_locked(state).await;
                return false;
            }
            if let Some(w) = locked_game().filter(|w| !crate::uia::is_in_front(*w) && close_request(goal).is_none()) {
                let _ = tokio::task::spawn_blocking(move || focus_window(w)).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
        if let Some(ok) = told_where(state, my_gen, goal).await.filter(|_| mode != AgentMode::Game) {
            return ok;
        }
        if crate::mend::asks_learned(goal) {
            return tell_learned(state).await;
        }
        if mode == AgentMode::Desktop && crate::mend::numbers_on(goal) {
            return put_numbers(state).await;
        }
        if mode == AgentMode::Desktop && crate::mend::tries_again(goal) && !asks_later(state) {
            let last = state.last_click.lock().unwrap().take().filter(|l| l.at.elapsed() < Duration::from_secs(90));
            return match last {
                // The same button once more would do the same: all that could be meant are shown
                Some(last) => retry_click(state, my_gen, goal, last).await,
                None => run_again(state, my_gen, 1).await,
            };
        }
        if let Some(right) = put_name_right(state, goal).filter(|_| mode == AgentMode::Desktop) {
            state.push_log("info", format!("🧠 تصحيح منك، أعيدها: {right}")).await;
            return run_goal_boxed(state, my_gen, mode, &right).await;
        }
        // Help for the game that was played a moment ago
        let played = PLAYED.lock().unwrap().clone().filter(|p| p.0.elapsed() < Duration::from_secs(600)).map(|p| p.1);
        if let (Some(last), Some(h)) = (played.filter(|_| crate::input::mouse_is_captured() && !crate::uia::front_is_browser()), crate::mend::hint(goal)) {
            state.push_log("info", format!("🎮 تلميح منك: {}، وأكمل: {last}", h.keys.join("+"))).await;
            *HINT.lock().unwrap() = Some(h);
            return run_plan_boxed(state, my_gen, vec![Step { text: last, game: true, ..Default::default() }]).await;
        }
        if crate::mend::stays_there(goal) {
            let kept = SCROLLED.lock().unwrap().as_mut().filter(|l| l.at.elapsed() < Duration::from_secs(600)).map(|l| {
                l.at = Instant::now();
                l.point
            });
            if let Some((x, y)) = kept {
                run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::Move { x, y }])).await;
                answer(state, state.language().await, "تمام، الماوس باقي على هالقائمة.".into(), "Okay, the mouse stays on that list.".into()).await;
                return true;
            }
        }
    }
    if spoken && says_go_on(goal) {
        let waiting = WAITING.lock().unwrap().take().filter(|w| w.0.elapsed() < Duration::from_secs(600));
        if let Some((_, whole, acts)) = waiting {
            state.push_log("info", format!("▶️ أكمل الباقي ({} خطوات).", acts.len())).await;
            return carry_out(state, my_gen, false, &whole, (0, String::new()), acts).await.unwrap_or(false);
        }
        let open = !LATER.lock().unwrap().is_empty();
        if open {
            ask_next(state, my_gen).await;
            return true;
        }
    }
    if spoken && mode == AgentMode::Desktop && !asks_later(state) {
        let jobs = crate::plan::jobs(goal);
        if !jobs.is_empty() {
            return run_jobs(state, my_gen, said, jobs).await;
        }
    }
    if spoken {
        if let Some(ok) = learn_from(state, my_gen, goal, false).await {
            return ok;
        }
        if let Some(copy) = crate::files::parse(goal).filter(|_| mode != AgentMode::Game) {
            if let Some(ok) = copy_asked(state, my_gen, copy).await {
                return ok;
            }
        }
        if let Some((ar, en, path)) = crate::files::folder_to_open(goal).filter(|_| mode != AgentMode::Game) {
            return open_folder(state, (ar, en, path)).await;
        }
        let opens = crate::intent::words(goal).first().is_some_and(|w| matches!(w.norm.as_str(), "open" | "go" | "افتح"));
        if opens && mode != AgentMode::Game && near_folder(state, goal).await {
            return true;
        }
        let made = LAST_COPY.lock().unwrap().clone().filter(|c| mode != AgentMode::Game && opens_the_copy(goal) && c.0.elapsed() < Duration::from_secs(900) && c.1.exists());
        if let Some((_, path)) = made {
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
            state.push_log("step", format!("⚡ فتح الملف: {}", path.display())).await;
            let dry = std::env::var_os("SKYRUST_DRY_RUN").is_some();
            let ok = crate::only::may_leave() && (dry || std::process::Command::new("explorer.exe").arg(&path).spawn().is_ok());
            let (ar, en) = if ok { (format!("فتحت {name}."), format!("Opened {name}.")) } else { (format!("ما قدرت أفتح {name}."), format!("I could not open {name}.")) };
            answer(state, state.language().await, ar, en).await;
            return ok;
        }
        let paste = crate::files::parse_paste(goal).filter(|_| mode != AgentMode::Game);
        if let Some((place, file)) = paste.and_then(|p| Some((p, crate::files::copied()?))) {
            let (ok, ar, en) = put_copy(state, &file, place).await;
            answer(state, state.language().await, ar, en).await;
            return ok;
        }
    }
    if audio.is_none() && mode == AgentMode::Desktop && crate::ollama::is_free() {
        return run_free(state, my_gen, goal).await;
    }
    let whole = crate::intent::adds_open(goal).filter(|_| spoken && mode == AgentMode::Desktop);
    let goal = whole.as_deref().unwrap_or(goal);
    // "Which one?" after an answer about the screen: it was taken for small talk, and nothing was shown
    if let Some(looked) = looked_lately(state).filter(|_| spoken && mode != AgentMode::Game && crate::page::asks_which(goal)) {
        return run_which(state, my_gen, goal, Some(looked)).await;
    }
    let resolved = state.resolve_it(goal).filter(|_| spoken && mode != AgentMode::Game);
    if let Some(r) = &resolved {
        state.push_log("info", format!("🧠 «{goal}» تعني: {r}")).await;
    } else if spoken && mode == AgentMode::Desktop && matches!(crate::page::refers(goal), Some(crate::page::It::Press | crate::page::It::Mark)) {
        // Without knowing what, it used to press a key called "it" or just anything
        let lang = state.language().await;
        answer(state, lang, "وش تقصد بالضبط؟ قل لي اسمه.".into(), "Which one do you mean? Tell me its name.".into()).await;
        return !asks_later(state);
    }
    // A video named a moment ago: exactly that one, the model once opened its neighbour
    let clicks = resolved.as_deref().and_then(|r| r.strip_prefix("click "));
    if let Some(what) = clicks.filter(|w| w.contains(' ') && crate::page::button(w).is_none()) {
        if let Some(v) = song_on_page(what, false).await {
            return open_video(state, my_gen, &v).await;
        }
    }
    if let Some(what) = resolved.as_deref().and_then(|r| r.strip_prefix("where is ")) {
        if let Some(v) = song_on_page(what, false).await {
            crate::mark::show(crate::mark::Shape::Square, v.rect, 9000);
            let name: String = v.name.chars().take(60).collect();
            answer(state, state.language().await, format!("هنا: {name}"), format!("Here: {name}")).await;
            return true;
        }
    }
    let goal = resolved.as_deref().unwrap_or(goal);
    if let Some(what) = crate::page::subject(goal).filter(|_| spoken) {
        state.name_it(&what);
        let st = state.clone();
        tokio::spawn(async move {
            if song_on_page(&what, false).await.is_some() {
                *st.sure_name.lock().unwrap() = Some((Instant::now(), what));
            }
        });
    }
    // An answer to a question that is no longer open must not turn into clicks
    if crate::intent::bare_answer(goal) {
        let lang = state.language().await;
        if crate::intent::yes_or_no(goal) == Some(true) && spoken {
            if let Some(command) = own_offer(state, my_gen).await {
                state.push_log("info", format!("🧠 وافقت على اقتراحي: {command}")).await;
                return run_goal_boxed(state, my_gen, mode, &command).await;
            }
        }
        answer(state, lang, "تمام. وش تبغاني أسوي؟".into(), "Okay. What should I do?".into()).await;
        return true;
    }
    if audio.is_none() && mode == AgentMode::Desktop && crate::intent::wrong_click(goal) {
        let last = state.last_click.lock().unwrap().take().filter(|l| l.at.elapsed() < Duration::from_secs(90));
        if let Some(last) = last {
            return retry_click(state, my_gen, goal, last).await;
        }
    }
    let before = state.last_goal.lock().unwrap().clone();
    *EARLIER.lock().unwrap() = state.last_said.lock().unwrap().replace((Instant::now(), goal.to_string(), String::new()));
    if !spoken {
        begin_did(goal);
    }
    // "A new tab and search for Amazon": the tab was opened, the search went nowhere, and it was called done
    if let Some(s) = parse_search(goal).filter(|s| spoken && mode == AgentMode::Desktop && s.simple && s.new_tab && !s.youtube && !s.followup) {
        let search = vec![crate::brain::Act { what: "search_google".into(), text: s.query }];
        if let Some(ok) = carry_out(state, my_gen, false, goal, before.clone(), search).await {
            return ok;
        }
    }
    if spoken && mode == AgentMode::Desktop {
        // "I said all of them": the desktop was shown instead
        let closed = EARLIER.lock().unwrap().clone().filter(|e| e.0.elapsed() < Duration::from_secs(120)).and_then(|e| close_request(&e.1));
        if let Some(mut req) = closed.filter(|r| (r.folder || !r.names.is_empty()) && crate::context::says_all(goal)) {
            (req.many, req.all) = (true, true);
            return close_asked(state, my_gen, state.language().await, req).await;
        }
        let looks = crate::context::searches_that(goal);
        if (looks || crate::context::doubts(goal)) && can_search(state).await {
            if let Some(q) = last_question(state) {
                return look_up(state, my_gen, &q, &q, false).await;
            }
            if looks {
                answer(state, state.language().await, "وش تبغاني أبحث عنه؟".into(), "What should I search for?".into()).await;
                return true;
            }
        }
    }
    if audio.is_none() && mode != AgentMode::Ask {
        if let Some(ok) = run_words(state, my_gen, goal, None).await {
            return ok;
        }
    }
    if audio.is_none() && mode != AgentMode::Game {
        let last = SCROLLED.lock().unwrap().clone().filter(|l| l.at.elapsed() < SCROLL_KEPT);
        let order = crate::scroll::parse(goal).or_else(|| last.and_then(|l| crate::scroll::corrected(goal, &l.order)));
        if let Some(order) = order {
            return scroll_there(state, my_gen, goal, order).await;
        }
        if crate::intent::scroll_direction(goal).is_none() {
            *SCROLLED.lock().unwrap() = None;
        }
    }
    if let Some((query, selects)) = crate::intent::parse_line(goal).filter(|_| audio.is_none() && mode != AgentMode::Game) {
        if let Some(ok) = run_line(state, query, selects).await {
            return ok;
        }
    }
    if let Some((what, shape)) = crate::intent::parse_where(goal).filter(|_| audio.is_none() && mode != AgentMode::Game) {
        return run_where(state, my_gen, &what, shape).await;
    }
    if audio.is_some() || mode == AgentMode::Ask {
        return run_single_task(state, my_gen, mode, goal, audio, TaskCtx::default()).await;
    }
    if let Some(ok) = run_understood(state, my_gen, mode, goal, before).await {
        return ok;
    }
    let mut steps = plan(goal);
    // Standing in a 3D game, "break a tree" can only mean the game
    let taught = state.use_memory.load(Ordering::Relaxed) && state.memory.read().await.lesson(goal).is_some();
    let in_world = (taught || crate::world::parse_job(goal, None).is_some()) && crate::input::mouse_is_captured();
    if mode == AgentMode::Game && !taught && crate::intent::unknown_word(goal) && !crate::intent::starts_game(goal) {
        ask_to_teach(state, goal).await;
        return false;
    }
    // "Click Start" in a menu is one click, not a game to play
    let presses = crate::intent::words(goal).first().is_some_and(|w| matches!(w.norm.as_str(), "click" | "press" | "اضغط"));
    if mode == AgentMode::Game && presses && !crate::input::mouse_is_captured() && !is_long(&steps) {
        return run_single_task(state, my_gen, AgentMode::Desktop, goal, None, TaskCtx::default()).await;
    }
    if mode == AgentMode::Game || in_world {
        // The user chose game mode: everything is one game to play
        let total = steps.last().and_then(|s| s.total);
        steps = vec![Step { text: goal.to_string(), game: true, total, ..Default::default() }];
    }
    if !is_long(&steps) {
        // "In this YouTube tab, go to the search bar and search for X" was shortened to its one step
        let text = steps.first().map_or(goal, |s| s.text.as_str()).to_string();
        return run_single_task(state, my_gen, mode, &text, None, TaskCtx::default()).await;
    }
    run_plan(state, my_gen, steps).await
}

/// What the user taught, told from the memory itself.
async fn tell_learned(state: &Arc<AppState>) -> bool {
    let known: Vec<(String, String)> = state.memory.read().await.items().iter().rev().filter_map(|i| Some((i.trigger.clone()?, i.how.clone()?))).collect();
    let list = known.iter().take(4).map(|(t, h)| format!("{t}: {}", h.trim_end_matches('.'))).collect::<Vec<_>>().join(". ");
    let (ar, en) = match known.len() {
        0 => ("للحين ما علمتني شي.".to_string(), "You have not taught me anything yet.".to_string()),
        n if n > 4 => (format!("متعلم {n} أشياء، وآخرها: {list}."), format!("I learned {n} things. The latest: {list}.")),
        n => (format!("متعلم {n}: {list}."), format!("I learned {n}: {list}.")),
    };
    answer(state, state.language().await, ar, en).await;
    true
}

/// Numbers on everything in the window that can be clicked, so that the user only says one.
async fn put_numbers(state: &Arc<AppState>) -> bool {
    let lang = state.language().await;
    let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    let mut items: Vec<crate::uia::UiItem> = windows.first().map(|w| names_list(w, false).0.into_iter().cloned().collect()).unwrap_or_default();
    items.retain(|i| i.rect[2] > i.rect[0] + 8 && i.rect[3] > i.rect[1] + 8);
    // Link and picture of one thing get one number
    let mut kept: Vec<crate::uia::UiItem> = Vec::new();
    for i in items {
        if !kept.iter().any(|k| (k.rect[0] - i.rect[0]).abs() < 24 && (k.rect[1] - i.rect[1]).abs() < 24) {
            kept.push(i);
        }
    }
    kept.truncate(40);
    if kept.len() < 2 {
        answer(state, lang, "هذي النافذة ما تعطيني أسماء أزرارها، فما أقدر أرقمها.".into(), "This window does not tell me its buttons, so I can't number them.".into()).await;
        return false;
    }
    ask_pick(state, lang, Pick { items: kept, at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
    true
}

/// "No, it's not Ross, it's Lost on You": the last request with the right name.
fn put_name_right(state: &AppState, goal: &str) -> Option<String> {
    let (old, right) = crate::mend::renamed(goal)?;
    let (_, asked, did) = state.last_said.lock().unwrap().clone().filter(|l| l.0.elapsed() < Duration::from_secs(180))?;
    if crate::intent::looks_like_command(&right) {
        return Some(right);
    }
    if crate::page::song(&asked).is_some() || did.starts_with("search_youtube") && plays(&asked) {
        return Some(format!("play the song {right} on YouTube"));
    }
    if let Some(s) = parse_search(&asked) {
        return Some(if s.youtube { format!("search YouTube for {right}") } else { format!("search Google for {right}") });
    }
    if did.starts_with("search_youtube") {
        return Some(format!("search YouTube for {right}"));
    }
    if did.starts_with("search_google") {
        return Some(format!("search Google for {right}"));
    }
    let old = old?.to_lowercase();
    let low = asked.to_lowercase();
    // By place in the small letters: Arabic and English keep their length
    let at = low.find(&old).filter(|_| low.len() == asked.len())?;
    Some(format!("{}{right}{}", asked.get(..at)?, asked.get(at + old.len()..)?))
}

/// The last answer offered something, and the user said yes: what that is, as a command.
async fn own_offer(state: &Arc<AppState>, my_gen: u64) -> Option<String> {
    let (asked, reply) = state.talk.lock().unwrap().back().filter(|t| t.0.elapsed() < Duration::from_secs(90)).map(|t| (t.1.clone(), t.2.clone()))?;
    if !crate::mend::offers(&reply) {
        return None;
    }
    let form = serde_json::json!({ "type": "object", "properties": { "command": { "type": "string" } }, "required": ["command"] });
    let ask = format!(
        "The user said: \"{asked:.300}\"\nThe computer assistant answered: \"{reply:.500}\"\nThe user says yes to that offer. \
         Write what the assistant shall do now as one short plain command in English, like \"search Google for the weather in Riyadh\" or \"open Steam\". \
         Empty if nothing was offered that can be done on a computer."
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r.ok()?,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    Some(v["command"].as_str()?.trim().to_string()).filter(|c| !c.is_empty() && !crate::intent::bare_answer(c))
}

/// The last scroll: "scroll down" after it goes on in the same list, and "no, the left one" corrects it.
#[derive(Clone)]
struct Scrolled {
    at: Instant,
    window: isize,
    point: (i32, i32),
    turns: i32,
    order: crate::scroll::Order,
}
static SCROLLED: std::sync::Mutex<Option<Scrolled>> = std::sync::Mutex::new(None);
const SCROLL_KEPT: Duration = Duration::from_secs(180);

/// Where the last scroll was, for one that names no place. "The page" is the middle again.
fn same_list(goal: &str) -> Option<((i32, i32), i32)> {
    if crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "page" | "الصفحه" | "صفحه")) {
        return None;
    }
    let window = front_window()?.0;
    let mut last = SCROLLED.lock().unwrap();
    let l = last.as_mut().filter(|l| l.at.elapsed() < SCROLL_KEPT && l.window == window && !l.order.place.is_empty())?;
    l.at = Instant::now();
    Some((l.point, l.turns))
}

/// Where the model would click for this, without clicking.
async fn point_at(state: &Arc<AppState>, my_gen: u64, goal: &str) -> Option<(i32, i32)> {
    let lang = state.language().await;
    let (w, h, q) = state.capture_params(AgentMode::Desktop).await;
    let frame = tokio::task::spawn_blocking(move || capture_jpeg_with_grid(w, h, q, false, false)).await.ok()?.ok()?;
    let images = [frame.base64];
    let eyes = live_eyes(state).await;
    let live = state.live_acts() && eyes.is_none();
    let (model, kv) = {
        let g = state.inner.read().await;
        eyes.map_or((g.model.clone(), state.ctx_beside_live(g.kv_cache_tokens)), |e| (e, EYES_CTX))
    };
    let ask = async {
        if live {
            let r = state.llama_omni.step_stream(AgentMode::Desktop, lang, goal, "", &[], &images, None, (500, 500), kv > 0, &state.stop_flag, None, (w, h));
            r.await.map(|r| r.0)
        } else {
            state.ollama.step(&model, AgentMode::Desktop, lang, goal, "", None, &[], &images, (500, 500), None, (w, h), kv).await.map(|r| r.0)
        }
    };
    tokio::select! {
        r = ask => r.ok()?.actions.iter().find_map(|a| a.last_click_norm()),
        _ = wait_cancelled(state, my_gen) => None,
    }
}

/// Puts the mouse over the list that is meant and turns the wheel there.
async fn scroll_there(state: &Arc<AppState>, my_gen: u64, goal: &str, order: crate::scroll::Order) -> bool {
    let lang = state.language().await;
    let Some((window, _)) = front_window() else { return false };
    let areas = tokio::task::spawn_blocking(move || crate::scroll::areas(window)).await.unwrap_or_default();
    let mon = crate::screen::active_monitor_rect();
    let sw = mon[2] - mon[0];
    let norm = |r: [i32; 4]| {
        let (x0, y0) = crate::screen::px_to_norm_in(r[0], r[1], mon);
        let (x1, y1) = crate::screen::px_to_norm_in(r[2], r[3], mon);
        ((x0 + x1) / 2, (y0 + y1) / 2)
    };
    let mut found = crate::scroll::only_one(&areas, &order.place, sw).map(|r| (norm(r), crate::scroll::turns(r[3] - r[1]), "ويندوز"));
    if found.is_none() {
        if let Some((x, y)) = point_at(state, my_gen, &format!("click the {}", order.place)).await {
            let around = crate::scroll::around(&areas, crate::screen::norm_to_px_in(x, y, mon), sw);
            // The very middle is what it says when there is no such list: the page was scrolled instead
            let guessed = around.is_none() && (x - 500).abs() <= 3 && (y - 500).abs() <= 3;
            found = (!guessed).then(|| around.map_or(((x, y), 6, "الصورة"), |r| (norm(r), crate::scroll::turns(r[3] - r[1]), "الصورة")));
        }
    }
    if is_cancelled(state, my_gen) {
        return false;
    }
    let Some((point, turns, by)) = found else {
        answer(state, lang, format!("ما لقيت «{}» على الشاشة.", order.place), format!("I can't find the {} on the screen.", order.place)).await;
        return false;
    };
    state.push_log("info", format!("📜 السكرول في «{}» عند ({},{}) من {by}، {} مرة.", order.place, point.0, point.1, order.times)).await;
    if let Some(l) = state.last_said.lock().unwrap().as_mut() {
        l.2 = format!("scroll_{} in the {}", if order.dir > 0 { "up" } else { "down" }, order.place);
    }
    let actions = scrolls(order.dir * turns, point, order.times);
    *SCROLLED.lock().unwrap() = Some(Scrolled { at: Instant::now(), window, point, turns, order });
    run_act(state, my_gen, goal, crate::brain::Run::Do(actions), String::new()).await
}

fn scrolls(delta: i32, (x, y): (i32, i32), times: u32) -> Vec<Action> {
    let one = Action::Scroll { delta, x: Some(x), y: Some(y) };
    let mut out = vec![one.clone()];
    for _ in 1..times {
        out.extend([Action::Wait { ms: 90 }, one.clone()]);
    }
    out
}

/// The words alone say exactly what to do, so nobody has to think about them.
pub fn is_exact(goal: &str) -> bool {
    use crate::intent::{parse_combo, parse_select_text};
    let title = foreground_title();
    let one = |g: &str| {
        let named = crate::intent::words(g).iter().any(|w| {
            matches!(w.norm.as_str(), "file" | "folder" | "video" | "ملف" | "الملف" | "مجلد" | "المجلد" | "فيديو" | "الفيديو")
        });
        crate::system::parse(g).is_some()
            || parse_combo(g).is_some()
            || fast_command(g, &title).is_some()
            || text_to_type(g).is_some()
            || described_video(g).is_some()
            || close_request(g).is_some()
            || parse_select_text(g).is_some()
            || find_in_place(g).is_some()
            || parse_type_into(g).is_some()
            // "Open YouTube and recommend the video for me" was taken for a click on a video, and nobody thought about it
            || (named && !crate::plan::joined(g) && parse_target(g).is_some())
            || matches!(parse_target(g), Some(crate::target::Target::Result(..)))
    };
    !is_question(goal) && !crate::plan::is_complex(goal) && plan(goal).iter().all(|s| s.game || s.wait.is_some() || one(&s.text))
}

/// A command with a name that sounded like one that exists, waiting for the user's yes.
static MEANT: std::sync::Mutex<Option<(Instant, String)>> = std::sync::Mutex::new(None);

/// "Do you mean NVIDIA App?"
async fn ask_meant(state: &Arc<AppState>, name: &str, command: String) {
    *MEANT.lock().unwrap() = Some((Instant::now(), command));
    if asks_later(state) {
        return;
    }
    let name: String = if name.eq_ignore_ascii_case("taskmgr") { "Task Manager".into() } else { name.chars().take(50).collect() };
    answer(state, state.language().await, format!("تقصد «{name}»؟ قل نعم أو لا."), format!("Do you mean {name}? Say yes or no.")).await;
}

/// The words that stand where the name of a program stands: "open the app that called Any Disk".
fn name_in(goal: &str) -> Option<String> {
    let t = crate::intent::words(goal);
    let at = |l: &[&str]| t.iter().rposition(|w| l.contains(&w.norm.as_str()));
    let small = |w: &str| matches!(w, "the" | "a" | "an" | "my" | "me" | "app" | "application" | "program" | "please" | "up" | "that" | "it" | "for" | "now" | "again");
    let app = |w: &str| matches!(w, "app" | "application" | "program");
    let from = at(&["called", "named"]).or_else(|| at(&["open", "launch", "start", "run", "find"]))? + 1;
    let end = t.iter().enumerate().skip(from).find(|(i, w)| matches!(w.norm.as_str(), "on" | "in" | "and" | "then" | "from") || app(&w.norm) && *i > from + 1).map_or(t.len(), |e| e.0);
    let name = t[from..end].iter().filter(|w| !small(&w.norm)).map(|w| w.orig.as_str()).collect::<Vec<_>>();
    (!name.is_empty() && name.len() <= 4).then(|| name.join(" "))
}

/// The name in a sentence that is only "open NAME".
fn bare_open(goal: &str) -> Option<String> {
    let t = crate::intent::words(goal);
    let small = |w: &str| matches!(w, "the" | "a" | "my" | "me" | "for" | "please" | "app" | "program" | "now" | "can" | "you" | "تطبيق" | "برنامج" | "لي" | "الحين" | "ممكن");
    let mut rest = t.iter().filter(|w| !small(&w.norm));
    let opens = rest.next().is_some_and(|w| matches!(w.norm.as_str(), "open" | "launch" | "start" | "run" | "افتح" | "شغل"));
    let name: Vec<_> = rest.map(|w| w.orig.as_str()).collect();
    let more = t.iter().any(|w| matches!(w.norm.as_str(), "and" | "then" | "in" | "on" | "from" | "و" | "في" | "من" | "ثم"));
    (opens && !more && (1..=4).contains(&name.len())).then(|| name.join(" "))
}

/// "Any Disk" became "Disk Cleanup": when what was said sounds more like another program that is there, it stays.
async fn name_as_said(goal: &str, made: &str) -> Option<String> {
    let said = name_in(goal)?;
    if said.eq_ignore_ascii_case(made.trim()) {
        return None;
    }
    let (_, known) = heard_name(&said).await?;
    let (a, b) = (crate::sound::score(&said, &known), crate::sound::score(&said, made));
    (a >= 0.7 && a > b + 0.1 && !known.eq_ignore_ascii_case(made.trim())).then_some(said)
}

/// The program or site of this PC that the heard name sounds like, and whether that is sure.
async fn heard_name(name: &str) -> Option<(bool, String)> {
    let heard = name.to_string();
    let found = tokio::task::spawn_blocking(move || {
        let mut all = crate::apps::names();
        // Also what was never installed and only lies in the downloads
        for f in crate::files::starters() {
            if !all.iter().any(|n| n.eq_ignore_ascii_case(&f.name)) {
                all.push(f.name);
            }
        }
        all.extend(crate::sound::SITES.iter().map(|s| s.to_string()));
        crate::sound::best(&heard, &all)
    });
    found.await.ok()?.filter(|f| !f.1.eq_ignore_ascii_case(name.trim()))
}

/// Keeps the names of what is on the screen up to date while the microphone is open, so that they are there
/// when the command comes. Looks at a tiny picture and asks Windows again only when it changed.
pub async fn watch_screen(state: Arc<AppState>) {
    let mut last: Option<(Vec<u8>, Option<(isize, String)>)> = None;
    let mut read_at = Instant::now();
    // A playing video changes all the time: then it is read ever more rarely
    let mut gap = Duration::from_secs(2);
    loop {
        tokio::time::sleep(Duration::from_millis(600)).await;
        let idle = state.always_listen_flag.load(Ordering::Relaxed) && !state.running_flag.load(Ordering::Relaxed);
        if !idle || state.eyes.load(Ordering::Relaxed) == EYES_PICTURE || crate::input::mouse_is_captured() {
            last = None;
            continue;
        }
        let shot = tokio::task::spawn_blocking(|| (capture_jpeg_with_grid(320, 180, 40, false, false), front_window())).await;
        let Ok((Ok(f), front)) = shot else { continue };
        let same_window = last.as_ref().is_some_and(|l| l.1 == front);
        let same = same_window && last.as_ref().is_some_and(|l| changed_percent(&l.0, &f.signature) < 0.4);
        if same && crate::uia::still_good() {
            gap = Duration::from_secs(2);
        } else if !same_window || read_at.elapsed() >= gap {
            crate::uia::read_now();
            read_at = Instant::now();
            gap = if same_window { (gap * 2).min(Duration::from_secs(10)) } else { Duration::from_secs(2) };
            last = Some((f.signature, front));
        }
    }
}

/// The model that decides what a request means looks at the screen itself, instead of knowing only the window's name.
pub static SEES_FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the model has already taken in while the user was speaking: the picture for clicking by eye, and the one for
/// choosing among the names of the buttons.
#[derive(Clone)]
struct Studied {
    at: Instant,
    /// Not cut short by a command: the model has all of it.
    ready: bool,
    front: Option<(isize, String)>,
    model: String,
    lang: Language,
    full: CapturedFrame,
    small: CapturedFrame,
}

static STUDIED: std::sync::Mutex<Option<Studied>> = std::sync::Mutex::new(None);

/// Places that change all the time by themselves, like a playing video, and when that was last seen.
static MOVING: std::sync::Mutex<Option<(Instant, Vec<bool>)>> = std::sync::Mutex::new(None);

/// The places that changed in at least half of the last looks.
fn moving(looks: &VecDeque<Vec<u8>>) -> Vec<bool> {
    let size = looks.back().map_or(0, Vec::len);
    let pairs: Vec<_> = looks.iter().zip(looks.iter().skip(1)).filter(|(a, b)| a.len() == size && b.len() == size).collect();
    (0..size).map(|i| pairs.len() >= 4 && pairs.iter().filter(|(a, b)| a[i].abs_diff(b[i]) > 2).count() * 2 >= pairs.len()).collect()
}

/// How much has changed (0..100), leaving out what always moves. If that is a large part, nothing is left out.
fn really_changed(a: &[u8], b: &[u8], moves: &[bool]) -> f32 {
    let skipped = moves.iter().filter(|m| **m).count();
    if a.len() != b.len() || moves.len() != a.len() || skipped * 5 > moves.len() * 2 {
        return changed_percent(a, b);
    }
    let changed = a.iter().zip(b).zip(moves).filter(|((x, y), m)| !**m && x.abs_diff(**y) > 2).count();
    changed as f32 * 100.0 / (a.len() - skipped).max(1) as f32
}

/// So little has changed (a clock, a blinking caret) that every button is still where it was.
fn same_screen(a: &CapturedFrame, b: &CapturedFrame) -> bool {
    let moves = MOVING.lock().unwrap().clone().filter(|m| m.0.elapsed() < Duration::from_secs(4)).map(|m| m.1).unwrap_or_default();
    a.target_w == b.target_w && a.target_h == b.target_h && a.view == b.view && really_changed(&a.signature, &b.signature, &moves) < 0.3
}

/// The picture the model knows already, if the screen still looks like that. Otherwise the new one counts.
fn studied(now: &CapturedFrame, small: bool) -> Option<String> {
    let s = STUDIED.lock().unwrap().clone().filter(|s| s.at.elapsed() < Duration::from_secs(240) && s.front == front_window())?;
    let known = if small { s.small } else { s.full };
    same_screen(&known, now).then_some(known.base64)
}

/// From the first word on, the model looks at the screen, and again whenever it changes: when the command is complete,
/// the picture has been taken in.
pub fn open_eyes(state: &Arc<AppState>) {
    if state.running_flag.load(Ordering::Relaxed) || LOOKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let st = state.clone();
    tokio::spawn(async move {
        let (w, h, q) = st.active_capture_params().await;
        st.live_vision.configure(true, w, h, q, false, false);
        let (mut first, mut quiet) = (true, 0);
        // Only a noise, or a command that needed no picture: it ends by itself
        while quiet < 16 && !st.running_flag.load(Ordering::Relaxed) {
            let hears = st.vad_hearing_flag.load(Ordering::Relaxed) || st.recording_flag.load(Ordering::Relaxed);
            if hears || first {
                tokio::select! {
                    _ = study_screen(&st, (w, h, q), false) => {}
                    // The command is there: it goes first
                    _ = async { while !st.running_flag.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_millis(30)).await } } => {}
                }
            }
            first = false;
            quiet = if hears { 0 } else { quiet + 1 };
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if !st.running_flag.load(Ordering::Relaxed) {
            st.live_vision.configure(false, w, h, q, false, false);
        }
        LOOKING.store(false, Ordering::SeqCst);
    });
}

static LOOKING: AtomicBool = AtomicBool::new(false);
/// The model that clicks and its helper were seen on the graphics card together.
static BOTH_FIT: AtomicBool = AtomicBool::new(false);

fn early_mark(model: &str) -> u8 {
    use crate::fit::Keeps;
    if is_omni_video_model(model) || !sees_images(model) {
        return 3;
    }
    let Some(f) = crate::fit::known(model) else { return 0 };
    let alone = crate::ollama::detect_model_style(model) == crate::ollama::ModelStyle::Json;
    let works = if alone { f.clicks != Keeps::No || f.names != Keeps::No } else { f.clicks != Keeps::No && BOTH_FIT.load(Ordering::Relaxed) };
    if works { 1 } else { 2 }
}

/// Speaking, or a command: whatever is done meanwhile stops at once.
async fn until_needed(state: &Arc<AppState>) {
    while !needed(state) {
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

fn needed(state: &Arc<AppState>) -> bool {
    [&state.running_flag, &state.vad_hearing_flag, &state.recording_flag].iter().any(|f| f.load(Ordering::Relaxed))
}

/// While nobody speaks: once the screen has been still for a moment the model takes it in, one time for each screen, so
/// the command finds it ready. A model that is new to the program is tried first.
pub async fn look_at_rest(state: Arc<AppState>) {
    let mut looks: VecDeque<Vec<u8>> = VecDeque::new();
    let mut front = None;
    let mut still = 0u32;
    let mut done: Option<(Vec<u8>, Option<(isize, String)>, String)> = None;
    let mut tried: Option<(Instant, String)> = None;
    loop {
        tokio::time::sleep(Duration::from_millis(700)).await;
        let live = state.llama_mode_flag.load(Ordering::Relaxed);
        if live || state.running_flag.load(Ordering::Relaxed) || crate::input::mouse_is_captured() || crate::uia::front_fills_screen() {
            looks.clear();
            still = 0;
            continue;
        }
        let (model, mode, here, kv, on_card) = {
            let g = state.inner.read().await;
            let here = g.available_models.contains(&g.model);
            let on_card: Vec<String> = g.loaded_models.iter().filter(|m| m.size_vram_mb * 10 >= m.size_mb * 9).map(|m| m.name.clone()).collect();
            (g.model.clone(), g.mode, here, state.ctx_beside_live(g.kv_cache_tokens), on_card)
        };
        if crate::ollama::detect_model_style(&model) != crate::ollama::ModelStyle::Json {
            let helper = names_model(&state).await;
            if on_card.contains(&model) && helper.is_some_and(|h| on_card.contains(&h)) {
                BOTH_FIT.store(true, Ordering::Relaxed);
            }
        }
        if mode != AgentMode::Desktop || !here {
            continue;
        }
        let new = early_mark(&model) == 0 && !tried.as_ref().is_some_and(|t| t.1 == model && t.0.elapsed() < Duration::from_secs(1800));
        if new && !needed(&state) && !LOOKING.swap(true, Ordering::SeqCst) {
            state.push_log("info", "🔎 موديل جديد: أفحص إذا يقدر يحلل الشاشة قبل أمرك (مرة وحدة بس).").await;
            let started = Instant::now();
            tokio::select! {
                outcome = state.ollama.try_early(&model, kv) => {
                    match outcome {
                        Ok(fit) => {
                            crate::fit::save(&model, fit);
                            let said = if early_mark(&model) == 1 { "🟢 ضبط معه: يحلل الشاشة قبل أمرك." } else { "🔵 ما ضبط معه: يشتغل عادي، بس يحلل الشاشة بعد أمرك." };
                            state.push_log("info", format!("{said} ({} ثانية)", started.elapsed().as_secs())).await;
                        }
                        Err(e) => {
                            tracing::warn!("trying {model}: {e}");
                            tried = Some((Instant::now(), model.clone()));
                        }
                    }
                }
                // Tried again at the next quiet moment
                _ = until_needed(&state) => {}
            }
            LOOKING.store(false, Ordering::SeqCst);
            continue;
        }
        // Only while commands can come: an open window alone must not keep the graphics card busy
        let recent = MIND_USED.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(600));
        let ready = state.always_listen_flag.load(Ordering::Relaxed) || recent;
        if !state.rest_look.load(Ordering::Relaxed) || !ready || state.eyes.load(Ordering::Relaxed) == EYES_NAMES {
            continue;
        }
        let shot = tokio::task::spawn_blocking(|| (capture_jpeg_with_grid(320, 180, 40, false, false), front_window())).await;
        let Ok((Ok(small), now_front)) = shot else { continue };
        if now_front != front {
            looks.clear();
            still = 0;
        }
        front = now_front;
        looks.push_back(small.signature);
        if looks.len() > 7 {
            looks.pop_front();
        }
        let moves = moving(&looks);
        let sig = looks.back().unwrap();
        let calm = looks.len() > 1 && really_changed(&looks[looks.len() - 2], sig, &moves) < 0.4;
        *MOVING.lock().unwrap() = Some((Instant::now(), moves.clone()));
        still = if calm { still + 1 } else { 0 };
        let same = done.as_ref().is_some_and(|d| d.1 == front && d.2 == model && really_changed(&d.0, sig, &moves) < 0.3);
        if still < 2 || same || needed(&state) || LOOKING.swap(true, Ordering::SeqCst) {
            continue;
        }
        let seen = sig.clone();
        let size = state.active_capture_params().await;
        tokio::select! {
            _ = study_screen(&state, size, true) => done = Some((seen, front.clone(), model)),
            _ = until_needed(&state) => {}
        }
        LOOKING.store(false, Ordering::SeqCst);
    }
}

/// The model that chooses among the names of the buttons: the chosen one, or the helper of one that only knows clicks.
async fn names_model(state: &Arc<AppState>) -> Option<String> {
    let g = state.inner.read().await;
    let able = |m: &&str| g.available_models.iter().any(|a| a == m) && crate::ollama::detect_model_style(m) == crate::ollama::ModelStyle::Json;
    let found = [g.model.as_str(), g.desktop_model.as_str(), "qwen3-vl:4b-instruct", "qwen3-vl:2b-instruct"].into_iter().find(able);
    found.map(str::to_string)
}

async fn study_screen(state: &Arc<AppState>, (w, h, q): (u32, u32, u8), resting: bool) {
    use crate::fit::Keeps;
    let eyes = state.eyes.load(Ordering::Relaxed);
    if eyes == EYES_NAMES || state.llama_mode_flag.load(Ordering::Relaxed) || crate::input::mouse_is_captured() {
        return;
    }
    let (model, mode, lang, kv) = {
        let g = state.inner.read().await;
        (g.model.clone(), g.mode, g.language, state.ctx_beside_live(g.kv_cache_tokens))
    };
    let namer = names_model(state).await.filter(|m| eyes != EYES_PICTURE && crate::fit::names(m) != Keeps::No);
    // A model that only clicks needs a helper to understand. If the card has no room for both, they would push each other out
    let alone = crate::ollama::detect_model_style(&model) == crate::ollama::ModelStyle::Json;
    let clicks = crate::fit::clicks(&model) != Keeps::No && (alone || BOTH_FIT.load(Ordering::Relaxed));
    if mode != AgentMode::Desktop || (namer.is_none() && !clicks) {
        return;
    }
    let shots = tokio::task::spawn_blocking(move || Some((capture_jpeg_with_grid(w, h, q, false, false).ok()?, capture_jpeg_with_grid(1280, 720, 80, false, false).ok()?)));
    let Some((full, small)) = shots.await.ok().flatten() else { return };
    let front = front_window();
    let before = STUDIED.lock().unwrap().clone().filter(|s| s.ready && s.front == front && s.model == model && s.lang == lang && s.at.elapsed() < Duration::from_secs(200));
    // A playing video changes all the time: not more often than every two seconds
    if before.is_some_and(|s| same_screen(&s.full, &full) || s.at.elapsed() < Duration::from_secs(2)) {
        return;
    }
    let (big, little) = (full.base64.clone(), small.base64.clone());
    let size = (full.target_w, full.target_h);
    let at = Instant::now();
    *STUDIED.lock().unwrap() = Some(Studied { at, ready: false, front, model: model.clone(), lang, full, small });
    let started = Instant::now();
    if let Some(namer) = &namer {
        // The names of the buttons come before the command in the question, so they can be read now as well
        let list = if resting {
            let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
            windows.first().map(|w| names_head(false, &names_list(w, false).1))
        } else {
            None
        };
        if state.ollama.study(namer, None, &little, list.as_deref(), crate::fit::names(namer), kv).await.is_err() {
            return;
        }
    }
    if clicks && state.ollama.study_step(&model, lang, &big, size, kv).await.is_err() {
        return;
    }
    if let Some(s) = STUDIED.lock().unwrap().as_mut().filter(|s| s.at == at) {
        s.ready = true;
    }
    let ms = started.elapsed().as_millis();
    if resting {
        tracing::info!("took in the screen at rest ({ms} ms)");
    } else {
        state.push_log("info", format!("👁️ حللت الشاشة وأنت تتكلم ({ms}ms).")).await;
    }
}

/// When the understanding model was last asked. Ollama puts it away after 5 minutes.
static MIND_USED: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// Loads the understanding model while the user is still speaking: the first command waited 4 s for it.
pub fn wake_mind(state: &Arc<AppState>) {
    let alone = state.live_alone.load(Ordering::Relaxed) || state.direct_voice.load(Ordering::Relaxed);
    let fresh = MIND_USED.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(280));
    if fresh || (alone && state.llama_mode_flag.load(Ordering::Relaxed)) {
        return;
    }
    let st = state.clone();
    tokio::spawn(async move {
        let hello = serde_json::json!([{ "role": "system", "content": crate::brain::PROMPT }, { "role": "user", "content": "hello" }]);
        let _ = ask_mind(&st, hello, Some(&crate::brain::schema())).await;
    });
}

/// Asks the model that understands best, without a picture. In live mode that is not the live one:
/// it hears well but understood only half of the test requests.
async fn ask_mind(state: &Arc<AppState>, messages: serde_json::Value, form: Option<&serde_json::Value>) -> anyhow::Result<String> {
    *MIND_USED.lock().unwrap() = Some(Instant::now());
    let live = state.llama_mode_flag.load(Ordering::Relaxed);
    // The first command right after the start: the list of models was not there yet, and it clicked instead of talking
    let unknown = state.inner.read().await.available_models.is_empty();
    if unknown {
        state.refresh_health().await;
    }
    let (model, num_ctx) = {
        let g = state.inner.read().await;
        let able = |m: &str| {
            g.available_models.iter().any(|a| a == m) && crate::ollama::detect_model_style(m) == crate::ollama::ModelStyle::Json
        };
        let own = if live { None } else { Some(g.model.clone()).filter(|m| able(m)) };
        let alone = live && (state.live_alone.load(Ordering::Relaxed) || state.direct_voice.load(Ordering::Relaxed));
        let model = own.or_else(|| {
            if alone {
                return None; // loading the second model is what the user switched off
            }
            [g.desktop_model.as_str(), "qwen3-vl:4b-instruct", "qwen3-vl:2b-instruct"].into_iter().find(|m| able(m)).map(str::to_string)
        });
        // The same size as for pictures, or Ollama loads the model again. Next to the live model the card is nearly full.
        let size = state.ctx_beside_live(g.kv_cache_tokens);
        (model, if size == 0 { 4096 } else { size.clamp(2048, 16384) })
    };
    let answer = match model {
        Some(m) => state.ollama.say(&m, &messages, form, num_ctx).await,
        None if live => state.llama_omni.say(&messages, form).await,
        None => anyhow::bail!("no model that can talk"),
    }?;
    anyhow::ensure!(!answer.is_empty(), "empty answer");
    Ok(answer)
}

/// What was said and what was really done for it. Asked why it stopped the video, it said that it did not.
static DID: std::sync::Mutex<std::collections::VecDeque<(Instant, String, String)>> = std::sync::Mutex::new(std::collections::VecDeque::new());

fn note_did(what: &str) {
    if let Some(d) = DID.lock().unwrap().back_mut().filter(|d| d.2.chars().count() < 260) {
        if !d.2.is_empty() {
            d.2.push_str("; ");
        }
        d.2.extend(what.chars().take(130));
    }
}

/// What was done for the last requests, without the one that is being answered now.
fn done_lately(last: usize) -> String {
    let did = DID.lock().unwrap();
    let lines: Vec<String> = did
        .iter()
        .take(did.len().saturating_sub(1))
        .filter(|d| !d.2.is_empty() && d.0.elapsed() < Duration::from_secs(600))
        .map(|d| format!("- The user said \"{:.120}\", you did: {}", d.1, d.2))
        .collect();
    lines[lines.len().saturating_sub(last)..].join("\n")
}

fn begin_did(goal: &str) {
    let mut did = DID.lock().unwrap();
    did.push_back((Instant::now(), goal.to_string(), String::new()));
    while did.len() > 6 {
        did.pop_front();
    }
}

/// Searching opens a page: not over a game. A playing video hides the mouse just like a game does, so a browser is
/// no game: because of that nothing was looked up and a president was made up.
async fn can_search(state: &Arc<AppState>) -> bool {
    let page = !crate::only::on() || crate::only::window().map(crate::uia::program_of).is_some_and(|e| ["chrome", "msedge", "firefox", "brave", "opera", "vivaldi"].contains(&e.as_str()));
    page && state.inner.read().await.mode == AgentMode::Desktop && (!crate::input::mouse_is_captured() || crate::uia::front_is_browser())
}

/// The last question about the world in the talk.
fn last_question(state: &AppState) -> Option<String> {
    // Also one that got no answer, because Google wanted to know who asks
    let mut asked: Vec<(Instant, String)> = state.talk.lock().unwrap().iter().map(|t| (t.0, t.1.clone())).collect();
    asked.extend(DID.lock().unwrap().iter().map(|d| (d.0, d.1.clone())));
    asked.sort_by_key(|a| a.0);
    asked.iter().rev().filter(|t| t.0.elapsed() < Duration::from_secs(600)).map(|t| crate::intent::strip_opening(&t.1).to_string()).find(|q| {
        let about_me = crate::intent::words(q).iter().any(|w| matches!(w.norm.as_str(), "you" | "your" | "انت" | "screen" | "tab" | "tabs"));
        is_question(q) && !about_me && q.split_whitespace().count() >= 3
    })
}

/// Whether what is to be clicked can be seen at all. "Halta from Kalami" was clicked twice somewhere.
async fn is_there(state: &Arc<AppState>, my_gen: u64, what: &str) -> bool {
    let Ok(Ok(f)) = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 80, false, false)).await else { return true };
    let form = serde_json::json!({ "type": "object", "properties": { "seen": { "type": "string" }, "fits": { "type": "boolean" } }, "required": ["seen", "fits"] });
    let ask = format!(
        "The user wants to click \"{what}\". The words come from speech recognition and may be nonsense. In seen, name the button, link, icon or thing in this picture \
         that comes closest, as it is written or looks there. fits is true only if that really is what the user names; false if the words make no sense or it is something else."
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask, "images": [f.base64] }]), Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return false,
    };
    let Some(v) = raw.ok().and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()) else { return true };
    // "Subscribe" was asked for, "Subscribe" was seen, and it still said that this is something else
    let fits = v["fits"].as_bool().unwrap_or(true) || says_name(what, v["seen"].as_str().unwrap_or_default());
    state.push_log("info", format!("👁️ أدور «{what:.60}»: {:.60} ({})", v["seen"].as_str().unwrap_or_default(), if fits { "هو" } else { "مو هو" })).await;
    fits
}

async fn say_not_there(state: &Arc<AppState>, what: &str) {
    state.step_failed.store(true, Ordering::Relaxed);
    let ar = format!("ما أشوف «{what}» على الشاشة، فما ضغطت شي. وش اسمه هناك؟");
    let en = format!("I can't see \"{what}\" on the screen, so I clicked nothing. What is it called there?");
    answer(state, state.language().await, ar, en).await;
}

/// When the quality of the video was asked for: a bare number after it is the answer.
static QUALITY: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// "Change the quality to 480": through the menu of the player. It took three minutes of clicking around.
async fn run_quality(state: &Arc<AppState>, lang: Language, goal: &str) -> Option<bool> {
    use crate::context::Quality;
    use crate::page::QualitySet;
    let asked = QUALITY.lock().unwrap().is_some_and(|q| q.elapsed() < Duration::from_secs(60));
    let want = crate::context::quality(goal, asked)?;
    let window = crate::uia::front_youtube()?;
    if std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        state.push_log("step", format!("⚙️ جودة الفيديو: {want:?}")).await;
        *QUALITY.lock().unwrap() = (want == Quality::Ask).then(Instant::now);
        return Some(true);
    }
    let done = tokio::task::spawn_blocking(move || {
        focus_window(window);
        crate::page::set_quality(window, want)
    })
    .await
    .ok()?;
    let (ok, ar, en) = match done {
        QualitySet::Done(q) => {
            *QUALITY.lock().unwrap() = Some(Instant::now());
            state.push_log("step", format!("⚙️ جودة الفيديو: {q}")).await;
            (true, format!("خليت الجودة {q}."), format!("The quality is now {q}."))
        }
        QualitySet::There(list) => {
            *QUALITY.lock().unwrap() = Some(Instant::now());
            let list = list.join(", ");
            (want == Quality::Ask, format!("أي جودة تبي؟ الموجود: {list}."), format!("Which quality? There is {list}."))
        }
        // Some other page of YouTube, without a player
        QualitySet::NoPlayer => (false, "ما لقيت إعدادات الجودة. افتح الفيديو نفسه أول.".into(), "I can't find the quality settings. Open the video itself first.".into()),
    };
    answer(state, lang, ar, en).await;
    Some(ok)
}

/// "Three new File Explorer tabs": they were opened in the browser.
async fn run_folder_tabs(state: &Arc<AppState>, my_gen: u64, n: usize) -> bool {
    let folders = || crate::intent::close_request("close the folders").map(|r| crate::uia::windows_to_close(&r, &[])).unwrap_or_default();
    let mut open = folders();
    let mut left = n;
    if open.is_empty() {
        if !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::OpenApp { app: "explorer".into() }])).await {
            return false;
        }
        for _ in 0..25 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            open = folders();
            if !open.is_empty() || is_cancelled(state, my_gen) {
                break;
            }
        }
        left -= 1; // it opens with one
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let Some((window, _)) = open.first().cloned() else { return false };
    if !tokio::task::spawn_blocking(move || focus_window(window)).await.unwrap_or(false) || is_cancelled(state, my_gen) {
        return false;
    }
    let keys = (0..left).flat_map(|_| [Action::Hotkey { keys: vec!["ctrl".into(), "t".into()] }, Action::Wait { ms: 350 }]).collect::<Vec<_>>();
    let ok = keys.is_empty() || run_act_boxed(state, my_gen, crate::brain::Run::Do(keys)).await;
    if ok {
        answer(state, state.language().await, format!("فتحت {n} من تبويبات المجلدات."), format!("Opened {n} File Explorer {}.", if n == 1 { "tab" } else { "tabs" })).await;
    }
    ok
}

/// The request before this one, and what was done for it. The model decides whether the new one leans on it:
/// going by words like "it" missed "now dogs" and "a bit more".
static EARLIER: std::sync::Mutex<Option<(Instant, String, String)>> = std::sync::Mutex::new(None);

/// "Show me the game you recommended" was searched for with exactly these words: its name stood only in the last answer.
fn with_talk(state: &AppState, request: String) -> String {
    let talk = state.talk.lock().unwrap();
    let recent = talk.iter().filter(|t| t.0.elapsed() < Duration::from_secs(300) && !t.2.trim().is_empty());
    let said = crate::history::talk(recent.map(|t| (t.1.as_str(), t.2.as_str())), 2);
    crate::history::with_talk(&said, request)
}

fn with_earlier(goal: &str) -> String {
    let earlier = EARLIER.lock().unwrap().clone().filter(|e| e.0.elapsed() < Duration::from_secs(180) && e.1 != goal);
    let Some((_, said, done)) = earlier else { return goal.to_string() };
    let done = if done.is_empty() { String::new() } else { format!(", done as: {done}") };
    format!(
        "(The request before this one: \"{said:.160}\"{done}. If the new request is complete by itself, forget that one. \
         If it only makes sense together with it: \"more\" or \"again\" is the same step, \"too much\" or \"put it back\" is the opposite step, \
         \"and dogs\" or \"no, dogs\" is the same step with the new thing.)\nNew request: {goal}"
    )
}

/// The videos of the YouTube page in front that have a title, those of an album or a mix last.
async fn videos_on_page() -> Option<(String, Vec<crate::uia::UiItem>)> {
    let windows = read_windows_within(3, Duration::from_millis(1200), Duration::from_millis(2500)).await;
    let page = windows.iter().find(|w| crate::intent::is_youtube_browser_title(&w.title))?;
    let mut list = crate::target::videos(&page.items);
    list.retain(|v| crate::mend::is_title(&v.name));
    list.sort_by_key(|v| v.url.contains("list="));
    Some((page.title.clone(), list))
}

/// The video on the YouTube page in front whose title holds the name; `any`: one that holds most of it will do.
/// Never just the first: that opened another song and said it was playing.
async fn song_on_page(name: &str, any: bool) -> Option<crate::uia::UiItem> {
    let (_, list) = videos_on_page().await?;
    if let Some(v) = list.iter().find(|v| crate::page::title_has(&v.name, name)) {
        return Some(v.clone());
    }
    let mut best: Option<(f32, &crate::uia::UiItem)> = None;
    for v in list.iter().filter(|v| any && !v.url.contains("list=")) {
        let s = crate::mend::title_share(&v.name, name);
        if s >= 0.6 && best.is_none_or(|b| s > b.0) {
            best = Some((s, v));
        }
    }
    best.map(|b| b.1.clone())
}

/// "Click the song", "click Lost on You" on YouTube: the video itself by its address. By the names of what can be clicked
/// it was the album in the corner, or an entry of its list. `None`: something else is meant.
async fn song_clicked(state: &Arc<AppState>, my_gen: u64, click: &str) -> Option<bool> {
    if !crate::intent::is_youtube_browser_title(&foreground_title()) || crate::page::names_button(click) {
        return None;
    }
    let album = crate::intent::words(click).iter().any(|w| matches!(w.norm.as_str(), "album" | "playlist" | "mix" | "channel" | "tab" | "الالبوم" | "القائمه" | "القناه"));
    if album {
        return None;
    }
    let results = tokio::task::spawn_blocking(|| crate::page::link(crate::uia::front_browser()?)).await.ok().flatten().is_some_and(|l| l.contains("/results"));
    let name = if crate::mend::means_song(click) {
        crate::mend::searched_title(&foreground_title()).filter(|_| results)?
    } else {
        crate::mend::video_named(click).filter(|n| n.contains(' '))?
    };
    let v = song_on_page(&name, results).await?;
    state.push_log("info", format!("🎵 المقصود الفيديو نفسه: «{name}»")).await;
    Some(open_video(state, my_gen, &v).await)
}

/// Goes to the video's own address: nothing beside it can be hit.
async fn open_video(state: &Arc<AppState>, my_gen: u64, v: &crate::uia::UiItem) -> bool {
    let lang = state.language().await;
    let Some(id) = crate::target::any_video_id(&v.url) else { return false };
    let name: String = v.name.chars().take(70).collect();
    let go = vec![
        Action::Hotkey { keys: vec!["ctrl".into(), "l".into()] },
        Action::TypeText { text: format!("https://www.youtube.com/watch?v={id}") },
        Action::KeyPress { key: "delete".into() },
        Action::KeyPress { key: "enter".into() },
    ];
    state.push_log("step", format!("🎵 أفتح: {name}")).await;
    let ok = run_act_boxed(state, my_gen, crate::brain::Run::Browser(go)).await;
    if ok {
        answer(state, lang, format!("شغلت: {name}"), format!("Playing: {name}")).await;
    }
    ok
}

/// "Open the song X": it used to stop at the search results.
async fn run_song(state: &Arc<AppState>, my_gen: u64, lang: Language, goal: &str) -> Option<bool> {
    let crate::page::Song { mut name, new_tab } = crate::page::song(goal)?;
    if plan(goal).len() > 1 && crate::intent::parse_search(goal).is_none() {
        return None;
    }
    let before = state.sure_name.lock().unwrap().clone().filter(|f| f.0.elapsed() < Duration::from_secs(600));
    if let Some((_, said)) = before.filter(|f| crate::page::nearly(&name, &f.1)) {
        state.push_log("info", format!("👂 «{name}» قصدك فيها «{said}» اللي قلتها قبل.")).await;
        name = said;
    }
    state.name_it(&name);
    if new_tab {
        let url = format!("https://www.youtube.com/results?search_query={}", crate::input::url_encode_query(&name));
        // Also opens the browser when none is there
        if !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::OpenUrl { url }])).await {
            return Some(false);
        }
        tokio::time::sleep(Duration::from_millis(1500)).await; // the old tab is still in front
    } else {
        if let Some(v) = song_on_page(&name, false).await {
            *state.sure_name.lock().unwrap() = Some((Instant::now(), name));
            return Some(open_video(state, my_gen, &v).await);
        }
        let search = Step { text: format!("search youtube for {name}"), ..Default::default() };
        if !run_plan_boxed(state, my_gen, vec![search]).await {
            return Some(false);
        }
    }
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) && !is_cancelled(state, my_gen) {
        if let Some(v) = song_on_page(&name, started.elapsed() > Duration::from_secs(5)).await {
            return Some(open_video(state, my_gen, &v).await);
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    if !is_cancelled(state, my_gen) {
        let items: Vec<_> = videos_on_page().await.map(|p| p.1).unwrap_or_default().into_iter().filter(|v| !v.url.contains("list=") && v.rect[3] > v.rect[1]).take(5).collect();
        if items.len() > 1 {
            state.step_failed.store(true, Ordering::Relaxed);
            ask_pick(state, lang, Pick { items, at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
            return Some(true);
        }
        let (ar, en) = (format!("بحثت عن «{name}» بس ما لقيت فيديو أشغله."), format!("I searched for \"{name}\" but found no video to play."));
        answer(state, lang, ar, en).await;
    }
    Some(false)
}

/// YouTube's buttons and the link of the page, by name instead of by picture.
async fn run_page(state: &Arc<AppState>, lang: Language, goal: &str) -> Option<bool> {
    use crate::page::{self, Pressed};
    if page::copies_link(goal) {
        let copied = tokio::task::spawn_blocking(|| {
            let link = page::link(crate::uia::front_browser()?)?;
            page::set_clipboard(&link).then_some(link)
        })
        .await
        .ok()?;
        let (ar, en) = match &copied {
            Some(l) => (format!("نسخت الرابط: {l}"), "Copied the link.".to_string()),
            None => ("ما قدرت أقرأ رابط الصفحة. لازم المتصفح يكون مفتوح.".into(), "I could not read the link. A browser has to be open.".into()),
        };
        state.name_it("link");
        answer(state, lang, ar, en).await;
        return Some(copied.is_some());
    }
    let button = page::button(goal)?;
    let pressed = tokio::task::spawn_blocking(move || crate::uia::front_youtube().map(|w| page::press(w, button))).await.ok()??;
    state.name_it(button.en);
    let (ok, ar, en) = match pressed {
        Pressed::Done => (true, format!("ضغطت {}.", button.ar), format!("Pressed {}.", button.en)),
        Pressed::Already => (true, format!("{} مضغوط من قبل.", button.ar), format!("{} is already on.", button.en)),
        Pressed::NotThere => (
            false,
            format!("ما لقيت زر {} في هذي الصفحة. افتح الفيديو نفسه أول.", button.ar),
            format!("There is no {} button on this page. Open the video itself first.", button.en),
        ),
    };
    state.push_log("step", format!("⚡ زر {} في الصفحة: {}", button.en, if ok { "تم" } else { "غير موجود" })).await;
    answer(state, lang, ar, en).await;
    Some(ok)
}

/// Anything that is no exact command: the model says what is meant, talk or steps to do.
/// `None`: the usual way goes on.
async fn run_understood(state: &Arc<AppState>, my_gen: u64, mode: AgentMode, goal: &str, before: (u64, String)) -> Option<bool> {
    let game = mode == AgentMode::Game;
    // The numbers and the name are in the words themselves: "skip three time" became the next video
    if let Some(secs) = crate::seek::parse(goal).filter(|_| !in_a_world()) {
        return Some(run_seek(state, my_gen, secs).await);
    }
    if let Some(wanted) = crate::locate::parse(goal) {
        return Some(run_find(state, my_gen, wanted).await);
    }
    if let Some(order) = windows_meant(goal).await.filter(|_| !game) {
        return Some(run_tile(state, my_gen, order).await);
    }
    if let Some(order) = crate::desk::parse(goal) {
        return Some(run_desk(state, my_gen, order).await);
    }
    if is_exact(goal) || (game && crate::input::mouse_is_captured() && !is_question(goal)) {
        return None;
    }
    let steps = plan(goal);
    if game || !starts_ahead(&steps) {
        let acts = understand(state, my_gen, goal).await;
        if is_cancelled(state, my_gen) {
            return Some(false);
        }
        return carry_out(state, my_gen, game, goal, before, acts?).await;
    }
    // "Open the browser, choose guest, then ...": it opens while the rest is still being thought about
    state.push_log("info", format!("⚡ أبدأ بـ«{}» وأفكر في الباقي.", steps[0].text)).await;
    state.long_gen.store(my_gen, Ordering::SeqCst);
    let opening = async {
        let front = front_window();
        let ok = run_step(state, my_gen, &steps[0], String::new()).await;
        for _ in 0..if ok { 40 } else { 0 } {
            if front_window() != front || is_cancelled(state, my_gen) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if ok {
            settle(state, my_gen, Duration::from_secs(5)).await;
        }
        ok
    };
    let (opened, acts) = tokio::join!(opening, understand(state, my_gen, goal));
    if is_cancelled(state, my_gen) {
        return Some(false);
    }
    if !opened {
        return carry_out(state, my_gen, game, goal, before, acts?).await;
    }
    let rest: Vec<&str> = steps[1..].iter().map(|s| s.text.as_str()).collect();
    // Drawing is known by its words, no model has to explain it
    if crate::uia::front_program("mspaint").is_some() && steps[1..].iter().all(|s| crate::paint::parse(&s.text).is_some()) {
        return Some(run_plan(state, my_gen, steps[1..].to_vec()).await);
    }
    if let Some(mut acts) = acts {
        if acts.first().is_some_and(|a| a.what == "open_app") {
            acts.remove(0);
        }
        if !acts.is_empty() {
            if let Some(ok) = carry_out(state, my_gen, game, &rest.join(" and "), before, acts).await {
                return Some(ok);
            }
        }
    }
    Some(run_plan(state, my_gen, steps[1..].to_vec()).await)
}

/// The user said the very name of the thing, not just a word that a headline happens to share:
/// "sign me in" once opened an article about signs.
fn says_name(goal: &str, label: &str) -> bool {
    let said: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
    let name = crate::intent::words(label);
    !name.is_empty() && name.iter().all(|w| said.contains(&w.norm))
}

/// In a browser, "I am looking for a job" can mean the page's own "jobs" as well as a search:
/// the screen is looked at before leaving the page.
fn may_be_here(goal: &str, what: &str) -> bool {
    // "Open example.com" says exactly where to go
    if what == "open_site" && names_address(goal) {
        return false;
    }
    let away = ["search", "google", "look", "find", "youtube", "ابحث", "دور", "قوقل", "جوجل", "يوتيوب", "اليوتيوب"];
    let looks_for = goal.to_lowercase().contains("looking for");
    // "You see a spider in the screen" clicked on it
    let looks = crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "see" | "screen" | "تشوف" | "الشاشه"));
    matches!(what, "search_google" | "open_site" | "back" | "press" | "screen")
        && !(what == "screen" && looks)
        && crate::intent::is_browser_title(&foreground_title())
        && !is_question(goal)
        && (looks_for || !crate::intent::words(goal).iter().any(|w| away.contains(&w.norm.as_str())))
}

/// A word like "example.com", not the end of a sentence and no number like 3.5.
fn names_address(goal: &str) -> bool {
    goal.split_whitespace().any(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        w.rsplit_once('.').is_some_and(|(a, b)| a.chars().any(|c| c.is_ascii_alphanumeric()) && b.split('/').next().is_some_and(|e| e.len() >= 2 && e.chars().all(|c| c.is_ascii_alphabetic())))
    })
}

/// Several steps, and the first opens a program that the words name for sure. Not for sites:
/// "open YouTube and search for cats" is one search, not two pages.
fn starts_ahead(steps: &[Step]) -> bool {
    let [first, _, ..] = steps else { return false };
    if first.game || first.repeats() || first.hold || first.wait.is_some() || !crate::plan::opens_one_thing(&first.text) {
        return false;
    }
    let words = crate::intent::words(&first.text);
    let Some(at) = words.iter().position(|w| matches!(w.norm.as_str(), "open" | "افتح" | "شغل")) else { return false };
    let name = |f: fn(&crate::intent::Word) -> &str| words[at + 1..].iter().map(f).collect::<Vec<_>>().join(" ");
    [name(|w| &w.orig), name(|w| &w.norm)].iter().any(|n| {
        crate::input::resolve_app_target(n).is_some_and(|k| !k.starts_with("http") && !k.eq_ignore_ascii_case(n))
    })
}

/// What the request asks for, as the steps the model made of it.
async fn understand(state: &Arc<AppState>, my_gen: u64, goal: &str) -> Option<Vec<crate::brain::Act>> {
    use crate::brain;
    let started = Instant::now();
    // The live model made a Google search of "click the search box". What to click is said already
    if let Some(text) = crate::intent::click_what(goal) {
        if live_eyes(state).await.is_some() {
            state.push_log("info", format!("🧠 ضغطة وحدة: {text}")).await;
            if let Some(l) = state.last_said.lock().unwrap().as_mut() {
                l.2 = format!("click {text}");
            }
            return Some(vec![brain::Act { what: "click".into(), text }]);
        }
    }
    let said = brain::asked_in(&with_talk(state, with_earlier(goal)), &foreground_title());
    // What the user taught belongs to this decision as well: "open the inventory" became a click on a letter E
    let skills = if state.use_memory.load(Ordering::Relaxed) { state.memory.read().await.skills_for(goal) } else { String::new() };
    let said = if skills.is_empty() {
        said
    } else {
        format!("(The user taught you this. If the request is one of these, do exactly its steps; a key on the keyboard is press, never click:\n{skills})\n{said}")
    };
    let mut messages = serde_json::json!([{ "role": "system", "content": brain::PROMPT }, { "role": "user", "content": said }]);
    if SEES_FIRST.load(Ordering::Relaxed) && !(state.llama_mode_flag.load(Ordering::Relaxed) && (state.live_alone.load(Ordering::Relaxed) || state.direct_voice.load(Ordering::Relaxed))) {
        if let Ok(Ok(f)) = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(960, 540, 80, false, false)).await {
            messages[1]["content"] = serde_json::json!(format!("(The picture shows the user's screen now.)\n{said}"));
            messages[1]["images"] = serde_json::json!([f.base64]);
        }
    }
    let form = brain::schema();
    let mut thought = tokio::select! {
        r = ask_mind(state, messages.clone(), Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    // It forgot the last of several steps now and then: the parts are counted, and it is shown what they are
    let first = thought.as_ref().ok().and_then(|a| brain::read(a)).unwrap_or_default();
    let mut alone: Option<Vec<brain::Act>> = None;
    if let Some((parts, hint)) = brain::left_out(goal, &first) {
        messages.as_array_mut()?.extend([
            serde_json::json!({ "role": "assistant", "content": thought.as_deref().unwrap_or_default() }),
            serde_json::json!({ "role": "user", "content": hint }),
        ]);
        let again = tokio::select! {
            r = ask_mind(state, messages, Some(&form)) => r,
            _ = wait_cancelled(state, my_gen) => return None,
        };
        if again.as_ref().ok().and_then(|a| brain::read(a)).is_some_and(|a| a.len() > first.len() && a.len() <= parts.len()) {
            state.push_log("info", "🧠 نسيت خطوة، رجعت حسبتها.").await;
            thought = again;
        } else if let Some(last) = parts.last().filter(|_| parts.len() == first.len() + 1) {
            // Shown the parts it still gave the same answer: the last one is asked about by itself
            let bare = serde_json::json!([{ "role": "system", "content": brain::PROMPT }, { "role": "user", "content": last }]);
            let more = tokio::select! {
                r = ask_mind(state, bare, Some(&form)) => r,
                _ = wait_cancelled(state, my_gen) => return None,
            };
            if let Some([only]) = more.ok().and_then(|m| brain::read(&m)).as_deref() {
                if !matches!(only.what.as_str(), "talk" | "screen" | "new_tab") {
                    state.push_log("info", "🧠 نسيت خطوة، رجعت حسبتها.").await;
                    alone = Some(first.iter().cloned().chain([only.clone()]).collect());
                }
            }
        }
    }
    let acts = match thought {
        Ok(a) => {
            let mut acts = match alone {
                Some(both) => both,
                None => brain::read(&a)?,
            };
            crate::sense::settle(goal, &mut acts);
            // The number that was said counts, not the one the model made of it
            if acts.iter().all(|a| a.what.starts_with("skip_") && a.what == acts[0].what) {
                if let Some(secs) = crate::seek::amount(goal) {
                    acts.truncate(1);
                    acts[0].text = secs.to_string();
                }
            }
            // "Open any disk" is no button when nothing on the screen is called that; the model made up where to click
            if let Some(name) = bare_open(goal).filter(|_| acts.iter().all(|a| matches!(a.what.as_str(), "click" | "press"))) {
                let target = parse_target(&format!("click {name}"));
                let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
                if !target.is_some_and(|t| find_target(&t, &windows).is_some()) {
                    if let Some((_, known)) = heard_name(&name).await.filter(|k| crate::sound::score(&name, &k.1) >= 0.7) {
                        state.push_log("info", format!("👂 «{name}» أقرب لبرنامج «{known}» من زر في الشاشة.")).await;
                        acts = vec![brain::Act { what: "open_app".into(), text: name }];
                    }
                }
            }
            if let [only] = acts.as_mut_slice() {
                if only.what == "open_app" {
                    if let Some(name) = name_as_said(goal, &only.text).await {
                        state.push_log("info", format!("👂 قلت «{name}» مو «{}»، آخذ كلامك.", only.text)).await;
                        only.text = name;
                    }
                }
            }
            // After a search every question became one more: the capital of Japan was looked up. Asked about the bare words
            // the model decides again; "what about dogs" goes to the talk, which knows what was said before and can search too
            let asked_to = crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "search" | "google" | "look" | "find" | "ابحث" | "دور" | "قوقل" | "جوجل"));
            let searches = matches!(acts.as_slice(), [a] if a.what == "look_up" || a.what == "search_google" && is_question(goal));
            if searches && !asked_to && said != goal {
                let bare = serde_json::json!([{ "role": "system", "content": brain::PROMPT }, { "role": "user", "content": goal }]);
                let again = tokio::select! {
                    r = ask_mind(state, bare, Some(&form)) => r,
                    _ = wait_cancelled(state, my_gen) => return None,
                };
                if again.ok().and_then(|a| brain::read(&a)).is_some_and(|a| a[0].what == "talk") {
                    acts = vec![brain::Act { what: "talk".into(), text: String::new() }];
                }
            }
            // "Mute it" after the volume of the computer means the computer
            let before = EARLIER.lock().unwrap().clone().filter(|e| e.0.elapsed() < Duration::from_secs(180)).map(|e| e.2).unwrap_or_default();
            let names = crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "video" | "song" | "youtube" | "computer" | "pc" | "device" | "الفيديو" | "الاغنيه" | "اليوتيوب" | "الجهاز" | "الكمبيوتر"));
            if let ([only], false) = (acts.as_mut_slice(), names) {
                for (from, to) in [("video_", "pc_"), ("pc_", "video_")] {
                    if before.starts_with(to) && ["louder", "quieter", "mute", "unmute"].iter().any(|k| only.what == format!("{from}{k}")) {
                        only.what = only.what.replacen(from, to, 1);
                        break;
                    }
                }
            }
            acts
        }
        Err(e) => {
            state.push_log("info", format!("ما قدرت أحلل الكلام أول: {e}")).await;
            return None;
        }
    };
    let list: Vec<String> = acts.iter().map(|a| format!("{} {}", a.what, a.text).trim().to_string()).collect();
    state.push_log("info", format!("🧠 فهمت ({}ms): {}", started.elapsed().as_millis(), list.join(" ← "))).await;
    if let Some(l) = state.last_said.lock().unwrap().as_mut() {
        l.2 = list.join(", ");
    }
    Some(acts)
}

/// A message that waits for a word of the user: not written yet, because its chat was not found, or written and not sent.
#[derive(Clone)]
struct Unsent {
    at: Instant,
    message: crate::message::Message,
    /// The window it stands in.
    written: Option<isize>,
}

static UNSENT: std::sync::Mutex<Option<Unsent>> = std::sync::Mutex::new(None);

/// A request to send somebody a message, or the answer to "shall I send it?". `None`: it is something else.
async fn message_asked(state: &Arc<AppState>, my_gen: u64, goal: &str) -> Option<bool> {
    use crate::message;
    let lang = state.language().await;
    let waiting = UNSENT.lock().unwrap().take().filter(|u| u.at.elapsed() < Duration::from_secs(180));
    if let Some(u) = waiting {
        if message::says_no(goal) {
            begin_did(goal);
            answer(state, lang, "تمام، ما أرسلتها.".into(), "Okay, I did not send it.".into()).await;
            return Some(true);
        }
        if message::says_yes(goal) {
            begin_did(goal);
            let Some(window) = u.written else { return Some(deliver(state, my_gen, u.message, true).await) };
            if front_window().is_none_or(|w| w.0 != window) {
                let _ = tokio::task::spawn_blocking(move || focus_window(window)).await;
                pause(state, my_gen, Duration::from_millis(400)).await;
            }
            // Somewhere else the key would do something else
            if front_window().is_none_or(|w| w.0 != window) {
                answer(state, lang, "نافذة المحادثة راحت، وما أرسلت شي.".into(), "The chat window is gone, nothing was sent.".into()).await;
                return Some(false);
            }
            return Some(send_now(state, my_gen, lang, &u.message).await);
        }
    }
    if !message::asks(goal) || !crate::plan::jobs(goal).is_empty() {
        return None;
    }
    begin_did(goal);
    let ask = serde_json::json!([{ "role": "system", "content": message::TAKE_APART }, { "role": "user", "content": goal }]);
    let form = message::form();
    let raw = tokio::select! {
        r = ask_mind(state, ask, Some(&form)) => r.unwrap_or_default(),
        _ = wait_cancelled(state, my_gen) => return Some(false),
    };
    let m = message::read(&raw, goal);
    state.push_log("info", format!("✉️ رسالة لـ«{}» في «{}»: {}", m.person, m.program, m.words)).await;
    if m.person.is_empty() || m.words.is_empty() {
        let (ar, en) = if m.person.is_empty() { ("لمين أرسلها؟ قل لي الأمر مع الاسم.", "Who is it for? Say it again with the name.") } else { ("وش أكتب له؟ قل لي الأمر مع الكلام.", "What shall I write? Say it again with the words.") };
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, ar.into(), en.into()).await;
        return Some(false);
    }
    Some(deliver(state, my_gen, m, false).await)
}

/// The window in front, as Windows describes it.
async fn chat_window() -> Option<(isize, crate::uia::UiWindow)> {
    let front = front_window()?;
    let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    Some((front.0, windows.into_iter().next()?))
}

fn chat_shows(person: &str, w: &crate::uia::UiWindow) -> bool {
    let fields: Vec<&str> = w.items.iter().filter(|i| i.kind == ItemKind::Field).map(|i| i.name.as_str()).collect();
    crate::message::is_open(person, &w.title, &fields)
}

/// Opens the chat with the person, writes the message, and sends it only where the chat says that it is theirs.
/// `opened`: the user says that the right chat is open now.
async fn deliver(state: &Arc<AppState>, my_gen: u64, m: crate::message::Message, opened: bool) -> bool {
    use crate::brain::Run;
    use crate::message::Fit;
    let lang = state.language().await;
    let keep = |written: Option<isize>| *UNSENT.lock().unwrap() = Some(Unsent { at: Instant::now(), message: m.clone(), written });
    let in_front = front_window().is_some_and(|w| w.1.to_lowercase().contains(&m.program.to_lowercase()));
    if !m.program.is_empty() && !in_front && !opened {
        if !run_act_boxed(state, my_gen, Run::App(m.program.clone())).await {
            return false;
        }
        settle(state, my_gen, Duration::from_secs(5)).await;
        pause(state, my_gen, Duration::from_millis(700)).await;
    }
    let mut seen = chat_window().await;
    let mut sure = seen.as_ref().is_some_and(|(_, w)| chat_shows(&m.person, w));
    let mut whose = m.person.clone();
    if !sure && !is_cancelled(state, my_gen) {
        let mut best: Vec<(Fit, crate::uia::UiItem)> = Vec::new();
        for i in seen.iter().flat_map(|(_, w)| &w.items).filter(|i| i.kind != ItemKind::Field) {
            let fit = crate::message::fits(&m.person, &i.name);
            if fit > Fit::No && !best.iter().any(|b| b.1.name == i.name) {
                best.push((fit, i.clone()));
            }
        }
        let top = best.iter().map(|b| b.0).fold(Fit::No, |a, b| if b > a { b } else { a });
        best.retain(|b| b.0 == top);
        // "Sara" beside "Sara Work": the one that is called exactly so
        let exact: Vec<_> = best.iter().filter(|b| b.1.name.trim().eq_ignore_ascii_case(m.person.trim())).cloned().collect();
        if !exact.is_empty() {
            best = exact;
        }
        match best.as_slice() {
            [(fit, item)] => {
                whose = item.name.chars().take(40).collect();
                state.push_log("info", format!("✉️ أفتح محادثة: {whose}")).await;
                if !run_act_boxed(state, my_gen, Run::Do(vec![crate::target::click_action(item)])).await {
                    return false;
                }
                settle(state, my_gen, Duration::from_secs(3)).await;
                pause(state, my_gen, Duration::from_millis(500)).await;
                seen = chat_window().await;
                sure = *fit == Fit::Name && seen.as_ref().is_some_and(|(_, w)| chat_shows(&m.person, w));
            }
            _ if opened => whose = String::new(),
            several => {
                keep(None);
                state.step_failed.store(true, Ordering::Relaxed);
                let names = several.iter().take(4).map(|b| format!("«{:.30}»", b.1.name)).collect::<Vec<_>>().join("، ");
                let (ar, en) = if several.is_empty() {
                    (format!("ما لقيت «{}» قدامي، وما أرسلت شي. افتح محادثته وقل «ارسلها».", m.person), format!("I do not see {} here, and I sent nothing. Open the chat and say: send it.", m.person))
                } else {
                    (format!("لقيت أكثر من واحد: {names}. افتح المحادثة الصح وقل «ارسلها»."), format!("There is more than one: {names}. Open the right chat and say: send it."))
                };
                answer(state, lang, ar, en).await;
                return false;
            }
        }
    }
    if is_cancelled(state, my_gen) {
        return false;
    }
    // The box to write in: the one that names the person, else the lowest one. A search box stands at the top
    let field = seen.as_ref().and_then(|(id, w)| {
        let fields = || w.items.iter().filter(|i| i.kind == ItemKind::Field);
        let named = fields().find(|i| crate::message::is_open(&m.person, "", &[i.name.as_str()]));
        Some((*id, named.or_else(|| fields().max_by_key(|i| i.rect[1]))?.clone()))
    });
    let Some((window, field)) = field else {
        keep(None);
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, "ما لقيت خانة الكتابة، وما أرسلت شي. افتح المحادثة وقل «ارسلها».".into(), "I do not see where to write, and I sent nothing. Open the chat and say: send it.".into()).await;
        return false;
    };
    let write = vec![crate::target::click_action(&field), Action::Wait { ms: 250 }, Action::TypeText { text: m.words.clone() }];
    if !run_act_boxed(state, my_gen, Run::Do(write)).await || is_cancelled(state, my_gen) {
        return false;
    }
    if sure && front_window().is_some_and(|w| w.0 == window) {
        return send_now(state, my_gen, lang, &m).await;
    }
    keep(Some(window));
    let (ar, en) = if whose.is_empty() || whose == m.person {
        (format!("كتبتها، بس ما تأكدت إن المحادثة لـ«{}». أرسلها؟", m.person), format!("I wrote it, but I am not sure that this chat is {}'s. Shall I send it?", m.person))
    } else {
        (format!("كتبتها في محادثة «{whose}». أرسلها؟"), format!("I wrote it in the chat \"{whose}\". Shall I send it?"))
    };
    answer(state, lang, ar, en).await;
    true
}

async fn send_now(state: &Arc<AppState>, my_gen: u64, lang: Language, m: &crate::message::Message) -> bool {
    pause(state, my_gen, Duration::from_millis(200)).await;
    if is_cancelled(state, my_gen) || !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::KeyPress { key: "enter".into() }])).await {
        return false;
    }
    answer(state, lang, format!("أرسلت لـ«{}»: {}", m.person, m.words), format!("Sent to {}: {}", m.person, m.words)).await;
    true
}

/// Does what was understood. `None`: the usual way goes on.
async fn carry_out(state: &Arc<AppState>, my_gen: u64, game: bool, goal: &str, before: (u64, String), mut acts: Vec<crate::brain::Act>) -> Option<bool> {
    // "Send him a message": to whom is not said, so it is written and the user looks at it before it goes out
    let sends = acts.len() > 1 && acts.last().is_some_and(|a| a.what == "press" && a.text.eq_ignore_ascii_case("enter")) && acts[acts.len() - 2].what == "type" && crate::message::may_send(goal);
    if !sends {
        return Box::pin(carry_out_all(state, my_gen, game, goal, before, acts)).await;
    }
    acts.pop();
    let words = acts.last().map(|a| a.text.clone()).unwrap_or_default();
    let ok = Box::pin(carry_out_all(state, my_gen, game, goal, before, acts)).await;
    if ok == Some(true) && !has_question(state) {
        if let Some(w) = front_window() {
            *UNSENT.lock().unwrap() = Some(Unsent { at: Instant::now(), message: crate::message::Message { words, ..Default::default() }, written: Some(w.0) });
            answer(state, state.language().await, "كتبتها وما أرسلتها. تأكد من الشخص، وقل «ارسلها».".into(), "I wrote it but did not send it. Check who it is for, then say: send it.".into()).await;
        }
    }
    ok
}

async fn carry_out_all(state: &Arc<AppState>, my_gen: u64, game: bool, goal: &str, before: (u64, String), acts: Vec<crate::brain::Act>) -> Option<bool> {
    use crate::brain::{self, Run};
    let list: Vec<String> = acts.iter().map(|a| format!("{} {}", a.what, a.text).trim().to_string()).collect();
    let runs: Vec<Run> = acts.iter().map(brain::run).collect::<Option<_>>()?;
    if !game && locked_game().is_some() && acts.iter().any(|a| ["open_app", "open_site", "look_up", "new_tab", "switch_tab", "reopen_tab"].contains(&a.what.as_str()) || a.what.starts_with("search_")) {
        say_locked(state).await;
        return Some(false);
    }
    if let [only] = acts.as_slice() {
        if let Some(folder) = folder_act(only) {
            return Some(open_folder(state, folder).await);
        }
        if only.what == "click" && !game {
            if let Some(ok) = Box::pin(song_clicked(state, my_gen, &only.text)).await {
                return Some(ok);
            }
        }
        if ["click", "open_app"].contains(&only.what.as_str()) && near_folder(state, &only.text).await {
            return Some(true);
        }
    }
    let only_answers = runs.iter().all(|r| matches!(r, Run::Talk | Run::Screen | Run::LookUp(_)));
    // "What did I just ask you?" in the middle of a chat is not about the picture on the screen
    let chatting = state.talk.lock().unwrap().back().is_some_and(|t| t.0.elapsed() < Duration::from_secs(180));
    let past = crate::intent::words(goal).iter().any(|w| {
        matches!(
            w.norm.as_str(),
            "said" | "say" | "asked" | "ask" | "told" | "tell" | "remember" | "before" | "earlier"
                | "قلت" | "قلته" | "قلنا" | "سالت" | "سالتك" | "سالته" | "طلبت" | "تتذكر" | "تذكر" | "قبل"
        )
    });
    // In a game its own words stay with the game, and an unknown single word is asked about
    // "Now dogs" after a search for cats is no unknown word: the model linked it to that search
    let searched = |e: &(Instant, String, String)| {
        e.2.starts_with("search_") || crate::intent::words(&e.1).iter().any(|w| matches!(w.norm.as_str(), "search" | "google" | "ابحث" | "دور"))
    };
    let linked = !game && acts[0].what.starts_with("search_") && EARLIER.lock().unwrap().as_ref().is_some_and(|e| e.0.elapsed() < Duration::from_secs(180) && searched(e));
    let opens = matches!(acts[0].what.as_str(), "open_app" | "open_site");
    if !only_answers && (game || crate::intent::unknown_word(goal) && !linked && !opens) {
        return None;
    }
    let eyes = state.eyes.load(Ordering::Relaxed);
    // The user wants the model to look for itself
    if eyes == EYES_PICTURE && matches!((runs.as_slice(), acts[0].what.as_str()), ([_], "click")) {
        return None;
    }
    // The taskbar is known without asking the model about the window in front
    if eyes != EYES_PICTURE && !game && runs.len() == 1 && acts[0].what == "click" && on_the_taskbar(goal).await.is_some() {
        return Some(run_step(state, my_gen, &Step { text: goal.to_string(), ..Default::default() }, String::new()).await);
    }
    // One thing to click that is there by name. "The students button" alone was left to guessing
    if let (Some(Run::Words(text)), "click", 1) = (runs.first(), acts[0].what.as_str(), runs.len()) {
        if let Some(target @ crate::target::Target::Named { .. }) = parse_target(text) {
            state.note_click(text);
            let windows = read_windows_within(4, Duration::from_millis(1500), Duration::from_millis(3000)).await;
            let named = match find_target(&target, &windows) {
                Some(Found::Click { label, .. } | Found::Covered { label, .. }) => says_name(goal, &label),
                found => found.is_some(),
            };
            if named {
                return Some(run_step(state, my_gen, &Step { text: text.clone(), ..Default::default() }, String::new()).await);
            }
        }
    }
    // Not there under the user's words: the model looks at the screen and says what it is called there.
    // "I want to give money" is the link "Donate": 2 s instead of 15 s of trying.
    if runs.len() == 1 && !game && (acts[0].what == "click" || !linked && may_be_here(goal, &acts[0].what)) {
        if let Some(item) = thing_on_screen(state, my_gen, goal, acts[0].what != "click").await {
            if item.kind == ItemKind::Slider {
                if let Some(ok) = slide(state, my_gen, goal, &item).await {
                    return Some(ok);
                }
            } else if acts[0].what == "click" && !fits_click(state, my_gen, &acts[0].text, goal, &item).await {
                if is_cancelled(state, my_gen) {
                    return Some(false);
                }
                // A picture or a drawing has no name in Windows: for "the red circle" it offered Minimize
                if eyes != EYES_NAMES && is_there(state, my_gen, &acts[0].text).await {
                    return None;
                }
                state.step_failed.store(true, Ordering::Relaxed);
                ask_pick(state, state.language().await, Pick { items: vec![item], at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
                return Some(true);
            }
            return Some(run_act(state, my_gen, goal, Run::Do(vec![crate::target::click_action(&item)]), String::new()).await);
        }
    }
    if runs.len() == 1 && !game && acts[0].what == "click" && crate::uia::robot_check() {
        answer(state, state.language().await, ROBOT.0.into(), ROBOT.1.into()).await;
        return Some(false);
    }
    // Nothing on the screen is called so: something of a similar name is still better than guessing
    if let (Some(Run::Words(text)), "click", 1) = (runs.first(), acts[0].what.as_str(), runs.len()) {
        if let Some(target @ crate::target::Target::Named { .. }) = parse_target(text) {
            let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
            if find_target(&target, &windows).is_some() && !is_cancelled(state, my_gen) {
                return Some(run_step(state, my_gen, &Step { text: text.clone(), ..Default::default() }, String::new()).await);
            }
        }
    }
    if eyes == EYES_NAMES && !game && runs.len() == 1 && acts[0].what == "click" {
        let lang = state.language().await;
        let ar = "ما لقيته بين أسماء الأزرار اللي يعطيها ويندوز. من الإعدادات خل قراءة الشاشة «تلقائي» عشان أدور بالصورة.";
        answer(state, lang, ar.into(), "It is not among the names Windows gives me. Set screen reading to automatic and I will look at the picture too.".into()).await;
        return Some(false);
    }
    if runs.len() == 1 && !game && acts[0].what == "click" && !is_there(state, my_gen, &acts[0].text).await {
        if !is_cancelled(state, my_gen) {
            say_not_there(state, &acts[0].text).await;
        }
        return Some(false);
    }
    // "Continue playing" went on with the steps for the desktop: it dragged and clicked, and never pressed a key of the game
    let last = PLAYED.lock().unwrap().clone().filter(|p| p.0.elapsed() < Duration::from_secs(30 * 60)).map(|p| p.1);
    // It was also taken for a video that shall go on, in the middle of a game
    let on_with_game = matches!(runs.as_slice(), [Run::Game]) || acts.len() == 1 && acts[0].what == "play" && last.is_some() && crate::mend::only_plays_on(goal);
    if on_with_game && !game {
        if stands_in_game(state, &acts[0].text).await {
            let what = last.filter(|l| crate::mend::only_plays_on(goal) && !crate::mend::only_plays_on(l)).unwrap_or_else(|| goal.to_string());
            return Some(run_act(state, my_gen, &what, Run::Game, String::new()).await);
        }
    }
    // One thing to click: the whole sentence tells the model more than the shortened one
    if matches!((runs.as_slice(), acts[0].what.as_str()), ([_], "click" | "play_game")) {
        return None;
    }
    if only_answers {
        // "Again" still means the last real command
        *state.last_goal.lock().unwrap() = before.clone();
        return Some(match &runs[0] {
            // Looking is the rule: from the talk alone it claimed there was no such button
            Run::Screen if !(past && chatting) => {
                if crate::page::subject(goal).is_none() && !acts[0].text.is_empty() {
                    state.name_it(&acts[0].text);
                }
                let ok = answer_question(state, my_gen, goal).await;
                let reply = state.inner.read().await.last_reply.clone();
                let mut talk = state.talk.lock().unwrap();
                talk.push_back((Instant::now(), goal.to_string(), reply));
                while talk.len() > 6 {
                    talk.pop_front();
                }
                ok
            }
            Run::LookUp(_) => run_act(state, my_gen, goal, runs.into_iter().next()?, String::new()).await,
            _ => chat(state, my_gen, goal, &before.1).await,
        });
    }
    state.long_gen.store(if runs.len() > 1 { my_gen } else { 0 }, Ordering::SeqCst);
    let lang = state.language().await;
    let n = runs.len();
    let mut finished: Vec<String> = Vec::new();
    let mut missed: Vec<String> = Vec::new();
    REST.store(false, Ordering::SeqCst);
    for (i, (run, what)) in runs.into_iter().zip(&list).enumerate() {
        let mut run = run;
        let said_before = state.inner.read().await.last_reply.clone();
        *AT_STEP.lock().unwrap() = crate::brain::in_words(&acts[i], false);
        if let Some(folder) = folder_act(&acts[i]) {
            if !open_folder(state, folder).await {
                stuck(state, my_gen, goal, &acts, i, &said_before).await;
                return Some(false);
            }
            finished.push(what.clone());
            pause(state, my_gen, Duration::from_millis(700)).await;
            continue;
        }
        // The result of a search on YouTube is the video searched for, whatever the step calls it
        if n > 1 && acts[i].what == "click" {
            let searched = i > 0 && acts[i - 1].what == "search_youtube" && !says_first(goal)
                && crate::intent::words(&acts[i].text).iter().all(|w| !matches!(w.norm.as_str(), "second" | "third" | "fourth" | "fifth" | "last" | "channel"));
            let ok = if searched && (crate::mend::means_song(&acts[i].text) || means_the_result(&acts[i].text, &acts[i - 1].text)) {
                Box::pin(run_song(state, my_gen, lang, &format!("play the song {}", acts[i - 1].text.trim()))).await
            } else {
                Box::pin(song_clicked(state, my_gen, &acts[i].text)).await
            };
            match ok {
                Some(true) if !has_question(state) => {
                    finished.push(what.clone());
                    continue;
                }
                Some(true) => {
                    if i + 1 < n {
                        *WAITING.lock().unwrap() = Some((Instant::now(), goal.to_string(), acts[i + 1..].to_vec()));
                        REST.store(true, Ordering::SeqCst);
                    }
                    return Some(true);
                }
                Some(false) => {
                    stuck(state, my_gen, goal, &acts, i, &said_before).await;
                    return Some(false);
                }
                None => {}
            }
        }
        // "Search for Amazon and open the page": the first result only when the user said so. Otherwise what was
        // searched for, and when several fit the user is asked
        if let (true, Run::Words(text)) = (i > 0 && acts[i - 1].what == "search_google" && acts[i].what == "click", &run) {
            if means_the_result(text, &acts[i - 1].text) {
                let query = acts[i - 1].text.clone();
                let mut found = if says_first(goal) { Vec::new() } else { results_shown(state, my_gen, &query).await };
                if is_cancelled(state, my_gen) {
                    return Some(false);
                }
                let page = crate::choices::page_key(&foreground_title());
                if let Some(k) = crate::choices::known(&page, &query, &found).filter(|_| state.use_memory.load(Ordering::Relaxed)) {
                    state.push_log("info", "🧠 اخترت هذي قبل، أفتحها.").await;
                    found = vec![found[k].clone()];
                }
                run = match found.as_slice() {
                    [] => Run::Words(if says_first(goal) { "open the first website".into() } else { format!("click {query}") }),
                    [one] => Run::Do(vec![crate::target::click_action(one)]),
                    _ => {
                        if i + 1 < n {
                            *WAITING.lock().unwrap() = Some((Instant::now(), goal.to_string(), acts[i + 1..].to_vec()));
                            REST.store(true, Ordering::SeqCst);
                        }
                        ask_pick(state, lang, Pick { items: found, at: 0, open: true, asked: Instant::now(), line: None, want: Some((page, query)) }).await;
                        return Some(true);
                    }
                };
            }
        }
        // "Play the song X" was understood as a search for it, and the page of results was called done
        if let (true, "search_youtube", false) = (i + 1 == n && plays(goal), acts[i].what.as_str(), acts[i].text.trim().is_empty()) {
            let ok = Box::pin(run_song(state, my_gen, lang, &format!("play the song {}", acts[i].text.trim()))).await;
            if let Some(ok) = ok {
                return Some(ok && !is_cancelled(state, my_gen));
            }
        }
        // The screen after the last step may not be the one that was planned for
        // After scrolling the thing is only further down, and a small notice beside it was taken for a wall
        let scrolled = i.checked_sub(1).is_some_and(|b| acts[b].what.starts_with("scroll_"));
        if let (true, "click", Run::Words(text)) = (i > 0 && !scrolled, acts[i].what.as_str(), &run) {
            if let Some(seen) = in_the_way(state, my_gen, text).await {
                *WAITING.lock().unwrap() = Some((Instant::now(), goal.to_string(), acts[i..].to_vec()));
                if asks_later(state) {
                    return Some(true);
                }
                let (ar, en) = match seen {
                    Block::Robot => ROBOT,
                    Block::SignIn => ("طلعت لي صفحة تسجيل دخول. سجّل أنت، وبعدها قل «كمل».", "A sign-in page came up. Please sign in yourself, then say continue."),
                    Block::Popup => ("طلعت لي نافذة ما توقعتها. شف وش تبغى فيها، وبعدها قل «كمل».", "A window I did not expect came up. Please deal with it, then say continue."),
                };
                answer(state, lang, ar.into(), en.into()).await;
                return Some(true);
            }
            if is_cancelled(state, my_gen) {
                return Some(false);
            }
        }
        // The model writes "scroll_down 2", and the list that was named got lost
        if let dir @ ("scroll_down" | "scroll_up") = acts[i].what.as_str() {
            let dir = if dir == "scroll_up" { 1 } else { -1 };
            let said = acts[i].text.trim().parse::<u32>().ok().map(|t| t.clamp(1, 10));
            let place = crate::plan::plan(goal).iter().find_map(|s| crate::scroll::parse(&s.text)).filter(|o| o.dir == dir);
            if let Some(mut order) = place {
                order.times = said.unwrap_or(order.times);
                if !Box::pin(scroll_there(state, my_gen, goal, order)).await {
                    stuck(state, my_gen, goal, &acts, i, &said_before).await;
                    return Some(false);
                }
                finished.push(what.clone());
                continue;
            }
            let alone = acts.iter().filter(|a| a.what.starts_with("scroll_")).count() == 1;
            let times = said.unwrap_or(if n == 1 { crate::scroll::times(goal) } else { crate::context::times_said(goal).filter(|_| alone).map_or(1, |t| t.clamp(1, 10)) });
            let (point, turns) = same_list(goal).unwrap_or(((500, 500), 5));
            run = Run::Do(scrolls(dir * turns, point, times));
        }
        // "Go to the next tab three times": the model writes the step once and loses the number
        let mut rounds = rounds_said(goal, &acts, i);
        if let (true, Run::Do(a) | Run::Browser(a)) = (rounds > 1, &mut run) {
            if let Some(more) = repeated(a, rounds) {
                *a = more;
                rounds = 1;
            }
        }
        // Clicked only to be copied, moved or deleted: a double click opened the file instead
        let marks = acts[i].what == "click"
            && acts.get(i + 1).is_some_and(|a| a.what == "press" && matches!(a.text.to_lowercase().replace(' ', "").as_str(), "ctrl+c" | "ctrl+x" | "delete" | "f2"));
        if let (true, Run::Words(text)) = (marks, &run) {
            run = Run::Words(format!("select {}", text.strip_prefix("click ").unwrap_or(text)));
        }
        if let (true, "click", Run::Words(text)) = (n > 1, acts[i].what.as_str(), &run) {
            let mut windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
            let found = |w: &[crate::uia::UiWindow]| parse_target(text).is_some_and(|t| find_target(&t, w).is_some());
            // "Scroll down and click contact us": it lies further down than one turn, so on until it shows or the page ends
            if let dir @ (1 | -1) = match i.checked_sub(1).map(|b| acts[b].what.as_str()) { Some("scroll_down") => -1, Some("scroll_up") => 1, _ => 0 } {
                let places = |w: &[crate::uia::UiWindow]| w.iter().flat_map(|w| w.items.iter().map(|x| (x.name.clone(), x.rect))).collect::<Vec<_>>();
                let mut same = 0;
                for _ in 0..10 {
                    if found(&windows) || is_cancelled(state, my_gen) {
                        break;
                    }
                    let was = places(&windows);
                    let (point, turns) = same_list(goal).unwrap_or(((500, 500), 5));
                    run_act(state, my_gen, goal, Run::Do(scrolls(dir * turns, point, 1)), String::new()).await;
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
                    // An empty stretch of a page looks like its end
                    same = if places(&windows) == was { same + 1 } else { 0 };
                    if same == 3 {
                        break;
                    }
                }
            }
            if !found(&windows) {
                let seen = thing_on_screen(state, my_gen, text, false).await;
                let fits = match &seen {
                    Some(item) => fits_click(state, my_gen, text, goal, item).await,
                    None => false,
                };
                // What has no name in Windows is looked for in the picture
                let drawn = seen.is_some() && !fits && eyes != EYES_NAMES && is_there(state, my_gen, acts[i].text.trim()).await;
                if let Some(item) = seen.filter(|_| !drawn) {
                    if !fits {
                        if is_cancelled(state, my_gen) {
                            return Some(false);
                        }
                        if i + 1 < n {
                            *WAITING.lock().unwrap() = Some((Instant::now(), goal.to_string(), acts[i + 1..].to_vec()));
                            REST.store(true, Ordering::SeqCst);
                        }
                        ask_pick(state, lang, Pick { items: vec![item], at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
                        return Some(true);
                    }
                    let press = match crate::target::click_action(&item) {
                        Action::DoubleClick { x, y } if marks => Action::Click { x, y },
                        press => press,
                    };
                    run = Run::Do(vec![press]);
                } else if !drawn && !is_cancelled(state, my_gen) && !is_there(state, my_gen, acts[i].text.trim()).await {
                    say_not_there(state, acts[i].text.trim()).await;
                    stuck(state, my_gen, goal, &acts, i, &said_before).await;
                    return Some(false);
                }
            }
        }
        if rounds > 1 {
            crate::input::watch_presses();
        }
        let mut ok = run_act(state, my_gen, goal, run, finished.join("; ")).await;
        if rounds > 1 {
            let seen = crate::input::presses_seen();
            if ok && !has_question(state) && !is_cancelled(state, my_gen) {
                if let Some(all) = press_again(state, my_gen, &seen, rounds - 1).await {
                    ok = all;
                } else {
                    for _ in 1..rounds {
                        let Some(run) = crate::brain::run(&acts[i]).filter(|_| ok && !has_question(state) && !is_cancelled(state, my_gen)) else { break };
                        ok = run_act(state, my_gen, goal, run, finished.join("; ")).await;
                    }
                }
            }
        }
        if is_cancelled(state, my_gen) {
            return Some(false);
        }
        // It has a question: what comes after it waits for the answer
        if has_question(state) {
            if i + 1 < n {
                *WAITING.lock().unwrap() = Some((Instant::now(), goal.to_string(), acts[i + 1..].to_vec()));
                REST.store(true, Ordering::SeqCst);
            }
            return Some(true);
        }
        // A window that could not be closed has nothing to do with the folder to be opened after it
        let alone = |w: &str| w.starts_with("pc_") || w.starts_with("bluetooth") || ["close_window", "close_empty_tabs", "brighter", "darker", "minimize", "maximize"].contains(&w);
        if (!ok || state.step_failed.load(Ordering::Relaxed)) && n > 1 && alone(&acts[i].what) {
            state.step_failed.store(false, Ordering::Relaxed);
            state.push_log("warn", format!("⚠️ «{what}» ما ضبطت، أكمل الباقي.")).await;
            missed.push(what.clone());
            continue;
        }
        if !ok {
            stuck(state, my_gen, goal, &acts, i, &said_before).await;
            return Some(false);
        }
        finished.push(what.clone());
        if i + 1 < n {
            let quick = ["skip_", "scroll_", "video_", "pc_", "press", "type", "pause", "play", "fullscreen", "brighter", "darker", "bluetooth", "minimize", "maximize", "next_tab", "prev_tab"];
            // Clicks need the page to stand still again
            let quick = quick.iter().any(|q| acts[i].what.starts_with(q)) && acts[i].what != "play_game" && acts[i + 1].what != "click";
            settle(state, my_gen, if quick { Duration::from_millis(150) } else { Duration::from_secs(5) }).await;
        } else if acts[i].what == "search_google" {
            return Some(look_up(state, my_gen, goal, acts[i].text.trim(), true).await);
        }
    }
    if !missed.is_empty() {
        state.step_failed.store(true, Ordering::Relaxed);
        let left = missed.join(", ").replace('_', " ");
        let (ar, en) = if finished.is_empty() {
            (format!("ما ضبطت: {left}."), format!("I could not do this: {left}."))
        } else {
            (format!("سويت الباقي، بس ما ضبطت: {left}."), format!("I did the rest, but not this: {left}."))
        };
        note_did(&en);
        answer(state, lang, ar, en).await;
        return Some(false);
    }
    state.push_log("info", "✅ اكتملت المهمة.").await;
    Some(true)
}

type Folder = (&'static str, &'static str, std::path::PathBuf);

/// One of the known folders inside a longer command: "click the downloads folder" was looked for on the screen.
fn folder_act(a: &crate::brain::Act) -> Option<Folder> {
    let named = crate::intent::words(&a.text).iter().any(|w| matches!(w.norm.as_str(), "folder" | "folders" | "مجلد" | "ملف"));
    if !(a.what == "open_app" || a.what == "click" && named) {
        return None;
    }
    crate::files::folder_to_open(&crate::intent::fix_heard(&format!("open {}", a.text)))
}

/// "The loads folder": no such folder is to be seen, so the one of this PC that sounds like it is asked about.
async fn near_folder(state: &Arc<AppState>, text: &str) -> bool {
    let t = crate::intent::words(text);
    if t.len() > 7 || !t.iter().any(|w| matches!(w.norm.as_str(), "folder" | "مجلد" | "المجلد")) {
        return false;
    }
    let bare = t.iter().map(|w| w.orig.as_str()).filter(|w| !["open", "go", "click", "to"].contains(&w.to_lowercase().as_str())).collect::<Vec<_>>().join(" ");
    let mut names = crate::mend::folders();
    names.extend(tokio::task::spawn_blocking(crate::files::desktop_folders).await.unwrap_or_default());
    let Some(known) = crate::mend::nearest(&bare, &names) else { return false };
    let windows = read_windows_within(4, Duration::from_millis(600), Duration::from_millis(2000)).await;
    if parse_target(&format!("open {bare}")).is_some_and(|t| find_target(&t, &windows).is_some()) {
        return false;
    }
    ask_meant(state, &format!("{known} folder"), format!("open the {known} folder")).await;
    true
}

async fn open_folder(state: &Arc<AppState>, (ar, en, path): Folder) -> bool {
    if !crate::only::may_leave() {
        say_only(state).await;
        return false;
    }
    state.push_log("step", format!("⚡ فتح المجلد: {}", path.display())).await;
    let dry = std::env::var_os("SKYRUST_DRY_RUN").is_some();
    let ok = dry || std::process::Command::new("explorer.exe").arg(&path).spawn().is_ok();
    let (ar, en) = if ok { (format!("فتحت {ar}."), format!("Opened {en}.")) } else { (format!("ما قدرت أفتح {ar}."), format!("I could not open {en}.")) };
    answer(state, state.language().await, ar, en).await;
    ok
}

/// Whether the button that came closest is what the user means. The closest one was pressed whatever it was called.
async fn fits_click(state: &Arc<AppState>, my_gen: u64, want: &str, goal: &str, item: &crate::uia::UiItem) -> bool {
    if let Some(fits) = crate::mend::click_fits(want, &item.name) {
        return fits;
    }
    let form = serde_json::json!({ "type": "object", "properties": { "fits": { "type": "boolean" } }, "required": ["fits"] });
    let ask = format!(
        "A user of a computer said: \"{goal:.300}\"\nFor that, \"{want:.120}\" is to be clicked. The only thing found has this name: \"{:.120}\"\n\
         Names can be in another language than the request, or use another word for the same thing (sign in and log in, give money and donate). \
         fits: true only if it is the thing the user means; false if it is something else.",
        item.name
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return false,
    };
    let fits = raw.ok().and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()).and_then(|v| v["fits"].as_bool()).unwrap_or(false);
    state.push_log("info", format!("🤔 «{want:.50}» هو «{:.50}»؟ {}", item.name, if fits { "إيه" } else { "لا، أسأل" })).await;
    fits
}

/// The program that was not found: "it is in the downloads folder" right after it tells where it is.
static WHERE_IS: std::sync::Mutex<Option<(Instant, String)>> = std::sync::Mutex::new(None);

async fn open_program(state: &Arc<AppState>, my_gen: u64, name: &str, path: &std::path::Path) -> bool {
    let (ids, front) = (crate::uia::window_ids(), front_window());
    state.push_log("step", format!("⚡ فتح: {}", path.display())).await;
    let dry = std::env::var_os("SKYRUST_DRY_RUN").is_some();
    let free = crate::only::may_leave();
    let ok = !is_cancelled(state, my_gen) && (!free || dry || std::process::Command::new("explorer.exe").arg(path).spawn().is_ok());
    ok && app_showed(state, my_gen, name, &ids, &front).await
}

/// The answer to "which folder is it in?": the program is looked for there, opened, and its place is kept.
async fn told_where(state: &Arc<AppState>, my_gen: u64, said: &str) -> Option<bool> {
    let name = WHERE_IS.lock().unwrap().take().filter(|w| w.0.elapsed() < Duration::from_secs(120))?.1;
    // Something else is wanted now
    if crate::intent::looks_like_command(said) {
        return None;
    }
    let text = said.to_string();
    let (folder, dir) = tokio::task::spawn_blocking(move || crate::files::place_said(&text)).await.ok()??;
    let (at, wanted) = (dir.clone(), name.clone());
    let found = tokio::task::spawn_blocking(move || crate::files::in_folder(&at, &wanted)).await.unwrap_or_default();
    let lang = state.language().await;
    let Some(one) = found.iter().min_by_key(|f| (f.name.chars().count(), f.path.components().count())) else {
        *WHERE_IS.lock().unwrap() = Some((Instant::now(), name.clone()));
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, format!("دورت في {folder} وما لقيت «{name}». في أي مجلد هو؟"), format!("I looked in {folder} and did not find \"{name}\". Which folder is it in?")).await;
        return Some(false);
    };
    let ok = open_program(state, my_gen, &one.name, &one.path).await;
    if ok && state.use_memory.load(Ordering::Relaxed) {
        state.memory.write().await.teach_place(&name, &one.path);
        state.push_log("info", format!("📍 حفظت مكان «{name}»: {}", one.path.display())).await;
        answer(state, lang, format!("فتحت {} وحفظت مكانه.", one.name), format!("Opened {}, and I will remember where it is.", one.name)).await;
    }
    Some(ok)
}

/// A game that is not found by its name is often started by something called otherwise: the launchers of this PC, to
/// choose from. Empty when the name is no game.
async fn launchers_for(state: &Arc<AppState>, my_gen: u64, name: &str) -> Vec<String> {
    let all = tokio::task::spawn_blocking(crate::files::starters).await.unwrap_or_default();
    let mut l: Vec<String> = all.into_iter().map(|f| f.name).filter(|n| n.to_lowercase().contains("launcher")).collect();
    l.sort();
    l.dedup();
    l.truncate(5);
    if l.is_empty() {
        return l;
    }
    let form = serde_json::json!({ "type": "object", "properties": { "game": { "type": "boolean" } }, "required": ["game"] });
    let ask = format!("Somebody wants to open \"{name:.80}\" on a computer. Is that the name of a video game?");
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask }]), Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return Vec::new(),
    };
    let game = raw.ok().and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()).and_then(|v| v["game"].as_bool()).unwrap_or(false);
    if game { l } else { Vec::new() }
}

/// A program of whatever PC this is, for a name that fits none by its letters: the model gets the list of what is there
/// now. "Minecraft" can stand there as the launcher that starts it.
async fn likely_program(state: &Arc<AppState>, my_gen: u64, name: &str) -> Option<String> {
    let mut all = tokio::task::spawn_blocking(crate::files::starters).await.unwrap_or_default();
    let mut seen: Vec<String> = Vec::new();
    all.retain(|f| {
        let low = f.name.to_lowercase();
        let new = !["uninstall", "readme", "help"].iter().any(|b| low.contains(b)) && !seen.contains(&low);
        seen.push(low);
        new
    });
    let found = likely_file(state, my_gen, name, &all).await;
    state.push_log("info", format!("🤔 «{name}» من {} برنامج على الجهاز: {}", all.len(), found.as_deref().unwrap_or("ولا واحد"))).await;
    found
}

/// The user wants to hear or see it, not to look for it.
fn plays(goal: &str) -> bool {
    let w: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| w.iter().any(|x| l.contains(&x.as_str()));
    has(&["play", "listen", "شغل", "وشغل", "شغلي", "اسمع"]) && !has(&["search", "find", "ابحث", "دور"])
}

/// The results of a search once the page has stopped growing: half loaded it showed one, and that one was opened.
async fn results_shown(state: &Arc<AppState>, my_gen: u64, query: &str) -> Vec<crate::uia::UiItem> {
    let started = Instant::now();
    let mut before: Vec<crate::uia::UiItem> = Vec::new();
    while started.elapsed() < Duration::from_secs(8) && !is_cancelled(state, my_gen) {
        let windows = read_windows_within(1, Duration::from_millis(2500), Duration::from_millis(4000)).await;
        let now = crate::target::results_about(query, &windows).unwrap_or_default();
        let same = now.len() == before.len() && now.iter().zip(&before).all(|(a, b)| a.name == b.name && a.rect == b.rect);
        if same && !now.is_empty() {
            return now;
        }
        before = now;
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    before
}

fn says_first(goal: &str) -> bool {
    crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "first" | "top" | "اول" | "الاول" | "الاولي"))
}

/// After a search, "the page" or the very words searched for mean its result.
fn means_the_result(click: &str, query: &str) -> bool {
    let searched: Vec<String> = crate::intent::words(query).into_iter().map(|w| w.norm).collect();
    let general = |w: &str| {
        matches!(w, "click" | "open" | "the" | "a" | "on" | "first" | "top" | "official" | "page" | "result" | "results" | "site" | "website" | "link" | "it" | "one" | "search" | "homepage" | "home" | "of" | "for" | "google" | "bing" | "about" | "with" | "and")
    };
    crate::intent::words(click).iter().all(|w| general(&w.norm) || searched.contains(&w.norm) || !w.norm.chars().any(char::is_alphanumeric))
}

/// The steps that wait until the user has dealt with a page that was not expected.
static WAITING: std::sync::Mutex<Option<(Instant, String, Vec<crate::brain::Act>)>> = std::sync::Mutex::new(None);

/// "Continue", said after the user signed in.
fn says_go_on(goal: &str) -> bool {
    let w: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
    let go = |w: &String| matches!(w.as_str(), "continue" | "done" | "finished" | "كمل" | "كملها" | "خلصت" | "سجلت" | "تم" | "استمر");
    let filler = |w: &String| matches!(w.as_str(), "i" | "am" | "im" | "i'm" | "now" | "please" | "ok" | "okay" | "it" | "طيب" | "خلاص" | "الحين" | "يلا");
    w.iter().any(go) && w.iter().all(|x| go(x) || filler(x))
}

const ROBOT: (&str, &str) = (
    "الصفحة تبغى تتأكد إنك إنسان. سوّها أنت، وبعدها قل «كمل».",
    "The page wants to make sure you are a person. Please do that yourself, then say continue.",
);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Block {
    Robot,
    SignIn,
    Popup,
}

/// Something other than the planned screen stands before the next step. What offers "Not now" is closed right away.
async fn in_the_way(state: &Arc<AppState>, my_gen: u64, next: &str) -> Option<Block> {
    let target = parse_target(next);
    let there = |windows: &[crate::uia::UiWindow]| target.as_ref().is_some_and(|t| find_target(t, windows).is_some());
    let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    if there(&windows) || is_cancelled(state, my_gen) {
        return None; // the thing is there, nothing to think about
    }
    if crate::uia::robot_check() {
        return Some(Block::Robot);
    }
    let frame = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 80, false, false)).await.ok()?.ok()?;
    let ask = format!(
        "The picture shows the user's screen. The next step is: \"{next}\"\nDoes something block that step? \
         sign_in: a page that wants an e-mail or a password covers the way. popup: a dialog or offer covers the page. nothing: neither, or the next step belongs to it. \
         dismiss: the exact text of a button that puts it away without agreeing to anything (Not now, Skip, No thanks), else empty."
    );
    let form = serde_json::json!({
        "type": "object",
        "properties": {
            "blocked_by": { "type": "string", "enum": ["nothing", "sign_in", "popup"] },
            "dismiss": { "type": "string" }
        },
        "required": ["blocked_by", "dismiss"]
    });
    let messages = serde_json::json!([{ "role": "user", "content": ask, "images": [frame.base64] }]);
    let raw = tokio::select! {
        r = ask_mind(state, messages, Some(&form)) => r.ok()?,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let block = match v["blocked_by"].as_str()? {
        "sign_in" => Block::SignIn,
        "popup" => Block::Popup,
        _ => return None,
    };
    let name = v["dismiss"].as_str().unwrap_or("").trim().to_string();
    state.push_log("info", format!("👁️ شي غير متوقع قدام الخطوة: {block:?} {name}")).await;
    if only_puts_away(&name) {
        let text = format!("click {name}");
        if parse_target(&text).is_some_and(|t| matches!(find_target(&t, &windows), Some(Found::Click { .. })))
            && run_step(state, my_gen, &Step { text, ..Default::default() }, String::new()).await
        {
            settle(state, my_gen, Duration::from_secs(3)).await;
            return None;
        }
    }
    Some(block)
}

/// Where a slider should go, 0 to 1: a number is a percentage, else a step up or down. `None`: not said.
fn slide_to(goal: &str, now: f32) -> Option<f32> {
    let w: Vec<String> = crate::intent::words(goal).into_iter().map(|w| w.norm).collect();
    let has = |l: &[&str]| w.iter().any(|x| l.contains(&x.as_str()));
    if let Some(n) = w.iter().find_map(|x| x.trim_end_matches('%').parse::<f32>().ok()) {
        return Some((n / 100.0).clamp(0.0, 1.0));
    }
    if has(&["max", "maximum", "full", "biggest", "highest", "اخر", "الاخر"]) {
        return Some(1.0);
    }
    if has(&["min", "minimum", "smallest", "lowest", "zero"]) {
        return Some(0.0);
    }
    let up = ["more", "bigger", "thicker", "larger", "higher", "louder", "increase", "raise", "up", "wider", "faster", "brighter", "stronger", "اكبر", "كبر", "اعرض", "اتخن", "ازيد", "زيد", "زود", "ارفع", "اعلى"];
    let down = ["less", "smaller", "thinner", "lower", "quieter", "decrease", "reduce", "down", "narrower", "slower", "darker", "اصغر", "صغر", "انحف", "ارق", "قلل", "نقص", "نزل", "اقل", "خفف"];
    if has(&up) {
        Some((now + 0.25).min(1.0))
    } else if has(&down) {
        Some((now - 0.25).max(0.0))
    } else {
        None
    }
}

/// Drags the handle of a slider in one movement and reads afterwards where it really went.
/// Arabic programs run some of them from right to left, so the other direction is tried when it went wrong.
async fn slide(state: &Arc<AppState>, my_gen: u64, goal: &str, item: &crate::uia::UiItem) -> Option<bool> {
    let rect = item.rect;
    let read = || async move { tokio::task::spawn_blocking(move || crate::uia::slider_at(rect)).await.ok().flatten() };
    let start = read().await?;
    let want = slide_to(goal, start)?;
    let (w, h) = ((rect[2] - rect[0]) as f32, (rect[3] - rect[1]) as f32);
    let place = |v: f32, mirrored: bool| {
        // The handle's own size keeps it off both ends
        let v = 0.04 + if mirrored { 1.0 - v } else { v } * 0.92;
        if h > w {
            [(rect[0] + rect[2]) / 2, rect[3] - (v * h) as i32]
        } else {
            [rect[0] + (v * w) as i32, (rect[1] + rect[3]) / 2]
        }
    };
    let mut now = start;
    for mirrored in [false, true] {
        let (a, b) = (place(now, mirrored), place(want, mirrored));
        let points = (0..=8).map(|i| [a[0] + (b[0] - a[0]) * i / 8, a[1] + (b[1] - a[1]) * i / 8]).collect();
        if !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::DragPath { points }])).await || is_cancelled(state, my_gen) {
            return Some(false);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        now = read().await?;
        // The right way is enough, not every bar is evenly divided
        if (now - want).abs() < 0.08 || (now - start) * (want - start) > 0.0 && (now - start).abs() > 0.03 {
            break;
        }
    }
    state.push_log("info", format!("🎚️ «{:.40}» من {:.0}% إلى {:.0}%", item.name, start * 100.0, now * 100.0)).await;
    Some((now - start) * (want - start) > 0.0 || (now - want).abs() < 0.02)
}

/// Names from Windows with the picture, and the picture alone where there are no names.
pub const EYES_AUTO: u8 = 0;
pub const EYES_NAMES: u8 = 1;
pub const EYES_PICTURE: u8 = 2;

/// What was drawn in Paint since it was last cleared: name, colour, lines on the screen.
type Drawn = (String, Option<usize>, Vec<Vec<[i32; 2]>>);
static DRAWN: std::sync::Mutex<Vec<Drawn>> = std::sync::Mutex::new(Vec::new());
/// The colour Paint was last set to, which erasing in white has to give back.
static INK: std::sync::Mutex<usize> = std::sync::Mutex::new(9);

/// Draws, recolours and erases in Paint.
async fn run_paint(state: &Arc<AppState>, my_gen: u64, lang: Language, jobs: Vec<crate::paint::Job>) -> bool {
    use crate::paint::{self, Job};
    const WHITE: usize = 10;
    let windows = read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)).await;
    let items = windows.first().map(|w| w.items.clone()).unwrap_or_default();
    let click = |i: &crate::uia::UiItem| {
        let (x, y) = i.center_norm();
        Action::Click { x, y }
    };
    let pick = |c: usize| items.iter().find(|i| paint::is_color(&i.name, c)).map(click);
    let brush = items.iter().find(|i| matches!(i.name.trim(), "Brushes" | "الفرش" | "Brush" | "فرشاة")).map(click);
    let lines = |l: &[Vec<[i32; 2]>]| l.iter().map(|p| Action::DragPath { points: p.clone() }).collect::<Vec<_>>();
    let picture = || async { tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 90, false, false)).await.ok()?.ok().map(|f| f.jpeg_bytes) };
    let mut now: Option<usize> = None;
    let mut told = Vec::new();
    for job in jobs {
        let mut spot: Option<[f32; 4]> = None;
        let mut before: Option<Vec<u8>> = None;
        let mut actions: Vec<Action> = Vec::new();
        match &job {
            Job::Color(c) | Job::Draw { color: Some(c), .. } | Job::Recolor { color: c, .. } => {
                let Some(a) = pick(*c) else {
                    answer(state, lang, "ما لقيت هذا اللون في الرسام.".into(), "I could not find that colour in Paint.".into()).await;
                    return false;
                };
                actions.push(a);
                now = Some(*c);
                *INK.lock().unwrap() = *c;
            }
            _ => {}
        }
        match job {
            Job::Color(_) => told.push("colour"),
            Job::Undo => {
                actions.push(Action::Hotkey { keys: vec!["ctrl".into(), "z".into()] });
                DRAWN.lock().unwrap().pop();
                told.push("undone");
            }
            Job::Clear => {
                actions.push(Action::Hotkey { keys: vec!["ctrl".into(), "a".into()] });
                actions.push(Action::Wait { ms: 250 });
                actions.push(Action::KeyPress { key: "delete".into() });
                DRAWN.lock().unwrap().clear();
                told.push("cleared");
            }
            Job::Draw { what, .. } => {
                // The model decides what it consists of, where and how big; the hand only follows it
                before = picture().await;
                let page = before.as_deref().and_then(paint::page).unwrap_or([200.0, 240.0, 600.0, 600.0]);
                let [x, y, w, h] = paint::area(page, crate::screen::screen_size());
                spot = Some([x, y, w, h]);
                let there: Vec<String> = DRAWN
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|d| {
                        let all: Vec<[f32; 2]> = d.2.iter().flatten().map(|p| [(p[0] as f32 - x) / w * paint::PAGE[0], (p[1] as f32 - y) / h * paint::PAGE[1]]).collect();
                        let [l, t, dw, dh] = paint::bounds(&all);
                        format!("{} {l:.0},{t:.0},{:.0},{:.0}", d.0, l + dw, t + dh)
                    })
                    .collect();
                // Told only where the old drawing is, it still drew the new one on top of it
                let all: Vec<[f32; 2]> = DRAWN.lock().unwrap().iter().flat_map(|d| d.2.iter().flatten().map(|p| [(p[0] as f32 - x) / w * paint::PAGE[0], 0.0])).collect();
                let mut there = there.join(" / ");
                if !all.is_empty() {
                    let [l, _, dw, _] = paint::bounds(&all);
                    let (from, to) = if l > paint::PAGE[0] - l - dw { (5.0, l - 5.0) } else { (l + dw + 5.0, paint::PAGE[0] - 5.0) };
                    if to - from > 30.0 {
                        there.push_str(&format!(". The free room is x {from:.0} to {to:.0}: put the whole drawing there"));
                    }
                }
                let mut ask = serde_json::json!({ "role": "user", "content": paint::question(&what, &there) });
                if let Some(seen) = before.as_deref().and_then(|b| paint::cut(b, [x, y, w, h])) {
                    ask["images"] = serde_json::json!([seen]);
                }
                let form = paint::form(&what);
                let think = |messages: serde_json::Value| {
                    let form = &form;
                    async move {
                        tokio::select! {
                            r = ask_mind(state, messages, Some(form)) => r.ok(),
                            _ = wait_cancelled(state, my_gen) => None,
                        }
                    }
                };
                let mut raw = think(serde_json::json!([ask.clone()])).await.unwrap_or_default();
                // It is told what went wrong and works it out again itself
                let wrong = paint::outside(&raw);
                if !wrong.is_empty() && !is_cancelled(state, my_gen) {
                    state.push_log("info", format!("🎨 طلع برا الصفحة ({wrong:.90})، أخليه يحسبها من جديد.")).await;
                    let again = format!("That leaves the page: {wrong}. Plan the whole drawing again, smaller or moved, so that every part is on the page.");
                    let talk = serde_json::json!([ask, { "role": "assistant", "content": raw.clone() }, { "role": "user", "content": again }]);
                    raw = think(talk).await.unwrap_or(raw);
                }
                if is_cancelled(state, my_gen) {
                    return false;
                }
                let Some((mut plan, parts)) = paint::read(&raw) else {
                    answer(state, lang, format!("ما عرفت كيف أرسم «{what}»."), format!("I could not work out how to draw \"{what}\".")).await;
                    return false;
                };
                paint::even(&what, &mut plan);
                state.push_log("info", format!("🎨 قررت أرسم «{what}» من: {}", parts.join("، "))).await;
                let on: Vec<Vec<[i32; 2]>> = plan
                    .iter()
                    .map(|l| l.iter().map(|p| [(x + p[0] * w).round() as i32, (y + p[1] * h).round() as i32]).collect())
                    .collect();
                actions.extend(brush.clone());
                actions.extend(lines(&on));
                DRAWN.lock().unwrap().push((what, now, on));
                told.push("drawn");
            }
            Job::Recolor { what, color } => {
                let old = {
                    let mut d = DRAWN.lock().unwrap();
                    let at = d.iter().rposition(|x| what.as_ref().is_none_or(|w| x.0.contains(w.as_str())));
                    at.map(|i| {
                        d[i].1 = Some(color);
                        d[i].2.clone()
                    })
                };
                // Nothing of that name: then only the colour was meant
                if let Some(old) = old {
                    actions.extend(brush.clone());
                    actions.extend(lines(&old));
                }
                told.push("recoloured");
            }
            Job::Remove(what) => {
                let old = {
                    let mut d = DRAWN.lock().unwrap();
                    d.iter().rposition(|x| x.0.contains(&what)).map(|i| d.remove(i))
                };
                let (Some(old), Some(white)) = (old, pick(WHITE)) else {
                    answer(state, lang, "ما رسمت شي بهذا الاسم.".into(), "I have not drawn anything of that name.".into()).await;
                    return false;
                };
                // Drawn over in white, so the rest of the picture stays
                actions.push(white);
                actions.extend(brush.clone());
                for _ in 0..2 {
                    actions.extend(lines(&old.2));
                }
                let ink = *INK.lock().unwrap();
                actions.extend(pick(now.unwrap_or(ink)));
                told.push("removed");
            }
        }
        if !run_act_boxed(state, my_gen, crate::brain::Run::Do(actions)).await || is_cancelled(state, my_gen) {
            return false;
        }
        // "Done" is only said when the lines are really there
        if let (Some(part), Some(before)) = (spot, before) {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let after = picture().await.unwrap_or_default();
            if paint::changed(&before, &after, part) < 40 {
                DRAWN.lock().unwrap().pop();
                answer(state, lang, "حاولت أرسم بس ما طلع شي على الصفحة.".into(), "I tried to draw, but nothing appeared on the page.".into()).await;
                return false;
            }
        }
        if crate::uia::front_program("mspaint").is_none() {
            answer(state, lang, "طلعت من الرسام، فوقفت.".into(), "Paint is no longer in front, so I stopped.".into()).await;
            return false;
        }
    }
    state.push_log("info", format!("🎨 {}", told.join(", "))).await;
    true
}

/// Buttons that agree to nothing. Any other is left to the user, whatever the model says.
fn only_puts_away(name: &str) -> bool {
    let name = name.to_lowercase();
    matches!(
        name.trim(),
        "not now" | "skip" | "no thanks" | "no, thanks" | "maybe later" | "later" | "dismiss" | "stay signed out"
            | "ليس الآن" | "ليس الان" | "تخطي" | "لا شكرا" | "لا شكرًا" | "لا، شكرًا" | "لاحقا" | "لاحقًا"
    )
}

#[cfg(test)]
mod chain_tests {
    use super::*;

    #[test]
    fn sliders_go_where_the_words_say() {
        assert_eq!(slide_to("make the brush thicker", 0.1), Some(0.35));
        assert_eq!(slide_to("make it smaller", 0.1), Some(0.0));
        assert_eq!(slide_to("set the size to 60", 0.1), Some(0.6));
        assert_eq!(slide_to("click the size", 0.1), None);
    }

    #[test]
    fn the_first_program_opens_while_the_rest_is_thought_about() {
        let ahead = |g: &str| {
            let steps = plan(g);
            println!("{:?}", steps.iter().map(|s| (&s.text, s.repeats(), s.hold, s.game, crate::plan::opens_one_thing(&s.text))).collect::<Vec<_>>());
            starts_ahead(&steps)
        };
        assert!(ahead("open the browser and choose guest then open youtube and search for lost on you"));
        assert!(ahead("افتح المتصفح واختر كالضيف وبعدها افتح اليوتيوب وابحث عن lost on you"));
        assert!(ahead("open paint and draw a circle"));
        assert!(!ahead("open youtube and search for cats"));
        assert!(!ahead("open calculator"));
    }

    #[test]
    fn an_address_is_no_button() {
        for g in ["open example.com", "افتح example.com", "go to sub.site.org/page."] {
            assert!(names_address(g), "{g}");
        }
        for g in ["open the jobs page", "open it.", "set it to 3.5", "open the site. Then wait"] {
            assert!(!names_address(g), "{g}");
        }
    }

    #[test]
    fn a_shared_word_is_not_the_name() {
        assert!(says_name("click the students button", "Students"));
        assert!(!says_name("sign me in", "A new sign in the city"));
    }

    #[test]
    fn going_on_and_putting_away() {
        assert!(says_go_on("okay continue"));
        assert!(says_go_on("خلاص كمل"));
        assert!(!says_go_on("continue the video"));
        assert!(only_puts_away("Not now"));
        assert!(!only_puts_away("Accept all"));
    }
}

/// Which of the things on the screen the user means. Windows gives their names and exact places in any language,
/// so the model neither has to read small Arabic words in a picture nor to guess where to click: it picks a number.
/// `sure`: only a real match counts, because the request may not be about this screen at all.
async fn thing_on_screen(state: &Arc<AppState>, my_gen: u64, goal: &str, sure: bool) -> Option<crate::uia::UiItem> {
    thing_among(state, my_gen, goal, sure, false).await
}

/// The things of a window that have a name, each once, and the numbered list of them for the model.
fn names_list(window: &crate::uia::UiWindow, sliders: bool) -> (Vec<&crate::uia::UiItem>, String) {
    let all = &window.items;
    let mut items: Vec<&crate::uia::UiItem> = Vec::new();
    let mut list = String::new();
    // Links are only found in the page, so what lies above the first one belongs to the browser itself:
    // asked for the newest posts it once took a button of the window
    let top = all.iter().filter(|i| i.kind == ItemKind::Link).map(|i| i.rect[1]).min().unwrap_or(0);
    let browser = crate::intent::is_browser_title(&window.title);
    let outer = |i: &crate::uia::UiItem| browser && i.rect[3] <= top;
    for item in all.iter().filter(|i| !outer(i)).chain(all.iter().filter(|i| outer(i))).filter(|i| !sliders || i.kind == ItemKind::Slider) {
        let name: String = item.name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(45).collect();
        if name.is_empty() || items.iter().any(|i| i.name == item.name && i.url == item.url) {
            continue;
        }
        if list.len() > 4200 {
            break;
        }
        items.push(item);
        let bar = match item.kind {
            ItemKind::Slider => " (slider: makes that more or less)",
            _ if outer(item) => " (button of the browser, not of the page)",
            _ => "",
        };
        list.push_str(&format!("{}: {name}{bar}\n", items.len()));
    }
    (items, list)
}

/// The question as far as it does not depend on the command.
fn names_head(blind: bool, list: &str) -> String {
    let sees = if blind { "The user looks at a screen. " } else { "The picture shows the user's screen. " };
    format!("{sees}These things on it can be clicked:\n{list}\n")
}

async fn thing_among(state: &Arc<AppState>, my_gen: u64, goal: &str, sure: bool, only_all: bool) -> Option<crate::uia::UiItem> {
    let eyes = state.eyes.load(Ordering::Relaxed);
    if eyes == EYES_PICTURE {
        return None;
    }
    // Without a picture "what comes closest" is only a guess, and it was clicked
    let sure = sure || eyes == EYES_NAMES;
    let (windows, frame) = tokio::join!(
        read_windows_within(1, Duration::from_millis(1500), Duration::from_millis(3000)),
        tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 80, false, false))
    );
    let frame = frame.ok()?.ok()?;
    let keeps = match names_model(state).await {
        Some(m) if !state.llama_mode_flag.load(Ordering::Relaxed) => crate::fit::names(&m),
        _ => crate::fit::Keeps::No,
    };
    // "Make the brush thicker" once took the pencil: more or less of something is a slider, if there is one for it
    let all = &windows.first()?.items;
    let sliders = !only_all && slide_to(goal, 0.5).is_some() && all.iter().any(|i| i.kind == ItemKind::Slider);
    let (items, list) = names_list(windows.first()?, sliders);
    // Too few names: the program tells Windows nothing about itself, so the picture has to do
    if items.is_empty() || (eyes == EYES_AUTO && items.len() < 5 && !sliders) {
        return None;
    }
    let ask = format!(
        "{}The user says: \"{goal}\"\n\
         The names can be in another language than the request: go by what they mean. \
         Buttons and menu entries of the page itself come before headlines that only share a word. {}",
        names_head(eyes == EYES_NAMES, &list),
        if sure {
            "Which one does that? Answer with its number, or 0 if none of them does it."
        } else {
            "Which one does that, or comes closest to it? Answer with its number; 0 only if nothing there has to do with the request."
        }
    );
    let form = serde_json::json!({ "type": "object", "properties": { "number": { "type": "integer" } }, "required": ["number"] });
    let messages = if eyes == EYES_NAMES {
        serde_json::json!([{ "role": "user", "content": ask }])
    } else {
        let picture = studied(&frame, true).filter(|_| keeps != crate::fit::Keeps::No).unwrap_or(frame.base64);
        if keeps == crate::fit::Keeps::Apart {
            serde_json::json!([crate::ollama::picture_message(&[picture]), { "role": "user", "content": ask }])
        } else {
            serde_json::json!([{ "role": "user", "content": ask, "images": [picture] }])
        }
    };
    let raw = tokio::select! {
        r = ask_mind(state, messages, Some(&form)) => r.ok()?,
        _ = wait_cancelled(state, my_gen) => return None,
    };
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let n = usize::try_from(v["number"].as_i64()?).ok()?;
    if n == 0 && sliders {
        return Box::pin(thing_among(state, my_gen, goal, sure, true)).await;
    }
    let item = items.get(n.checked_sub(1)?).copied().cloned()?;
    state.push_log("info", format!("👁️ شفت {} زر، المقصود رقم {n}: {:.50}", items.len(), item.name)).await;
    Some(item)
}

async fn run_act(state: &Arc<AppState>, my_gen: u64, goal: &str, run: crate::brain::Run, done_before: String) -> bool {
    use crate::brain::Run;
    let lang = state.language().await;
    let step = |text: String| Step { text, ..Default::default() };
    let actions = match run {
        Run::Talk => return chat(state, my_gen, goal, "").await,
        Run::Screen => return answer_question(state, my_gen, goal).await,
        Run::LookUp(query) => {
            if can_search(state).await {
                return look_up(state, my_gen, goal, &query, false).await;
            }
            return chat(state, my_gen, goal, "").await;
        }
        Run::System(req) => return run_system(state, lang, req).await,
        Run::Words(text) => return run_step(state, my_gen, &step(text), done_before).await,
        Run::Wait(d) => return run_step(state, my_gen, &Step { wait: Some(d), ..Default::default() }, done_before).await,
        Run::Game => return run_step(state, my_gen, &Step { text: goal.to_string(), game: true, ..Default::default() }, done_before).await,
        Run::Tile(Some(order)) => return run_tile(state, my_gen, order).await,
        Run::Tile(None) => {
            state.step_failed.store(true, Ordering::Relaxed);
            answer(state, lang, "أي نافذة، ووين أحطها؟ مثل: حط المتصفح يسار والمفكرة يمين.".into(), "Which window, and where to? For example: put the browser on the left and Notepad on the right.".into()).await;
            return false;
        }
        // After "choose guest" the page belongs in that very window; opened from outside it lands in another profile
        Run::Do(actions) if done_before.contains("click ") && crate::intent::is_browser_title(&foreground_title()) => match actions.as_slice() {
            [Action::OpenUrl { url }] => vec![
                Action::Hotkey { keys: vec!["ctrl".into(), "t".into()] },
                Action::Wait { ms: 300 },
                Action::TypeText { text: url.clone() },
                Action::KeyPress { key: "enter".into() },
            ],
            _ => actions,
        },
        Run::Browser(actions) => {
            let there = tokio::task::spawn_blocking(|| crate::uia::front_browser().map(focus_window)).await.unwrap_or(None);
            if there == Some(false) {
                answer(state, lang, "المتصفح مفتوح، بس ويندوز ما خلاني أقدمه للأمام. اضغط عليه وقلها مرة ثانية.".into(), "The browser is open, but Windows did not let me bring it to the front. Click on it and say it again.".into()).await;
                return false;
            }
            if there.is_none() {
                answer(state, lang, "ما فيه متصفح مفتوح.".into(), "No browser is open.".into()).await;
                return false;
            }
            actions
        }
        Run::Do(actions) => actions,
        Run::Seek(secs) => return run_seek(state, my_gen, secs).await,
        Run::Point(what) if what.trim().is_empty() || crate::page::asks_which(goal) => return run_which(state, my_gen, goal, looked_lately(state)).await,
        Run::Point(what) => return Box::pin(run_where(state, my_gen, &what, None)).await,
        Run::Desk(Some(order)) if !matches!(order, crate::desk::Order::Put { .. } | crate::desk::Order::Near { .. }) || crate::desk::says_where(goal) => return run_desk(state, my_gen, order).await,
        Run::Desk(_) => {
            state.step_failed.store(true, Ordering::Relaxed);
            answer(state, lang, "أي أيقونة، ووين أحطها؟ مثل: انقل أيقونة الرسام فوق يمين.".into(), "Which icon, and where to? For example: move the Paint icon to the top right.".into()).await;
            return false;
        }
        Run::Find(name) => return run_find(state, my_gen, crate::locate::Wanted { name, kind: crate::locate::Kind::Any }).await,
        Run::App(name) => {
            let text = format!("open {name}");
            if fast_command(&text, "").is_some() {
                return run_step(state, my_gen, &step(text), done_before).await;
            }
            // "Painter" is Paint, whatever it was called
            if let Some(known) = crate::input::resolve_app_target(&name).filter(|k| ["mspaint", "msedge"].contains(&k.as_str()) || !k.eq_ignore_ascii_case(&name)) {
                let (ids, front) = (crate::uia::window_ids(), front_window());
                return run_act_boxed(state, my_gen, Run::Do(vec![Action::OpenApp { app: known }])).await && app_showed(state, my_gen, &name, &ids, &front).await;
            }
            // An icon of that name on the screen, else the programs of this PC
            if let Some(target) = parse_target(&text) {
                let windows = read_windows_within(4, Duration::from_millis(600), Duration::from_millis(2000)).await;
                if matches!(find_target(&target, &windows), Some(Found::Click { .. } | Found::Covered { .. })) {
                    return run_step(state, my_gen, &step(text), done_before).await;
                }
            }
            // Never the first thing the Start menu happens to offer: that opened Photoshop for a drawing program
            let wanted = name.clone();
            let found = tokio::task::spawn_blocking(move || crate::apps::find(&wanted)).await.unwrap_or_default();
            if found.is_empty() {
                // Where the user said it is; it may lie elsewhere by now
                let kept = if state.use_memory.load(Ordering::Relaxed) { state.memory.read().await.place_of(&name) } else { None };
                if let Some((_, path)) = kept.as_ref().filter(|k| k.1.exists()) {
                    return open_program(state, my_gen, &name, path).await;
                }
                // A shortcut that Windows does not list as a program, by its full name
                let wanted = kept.as_ref().and_then(|k| Some(k.1.file_stem()?.to_string_lossy().to_string())).unwrap_or_else(|| name.clone());
                let links = tokio::task::spawn_blocking(move || crate::files::fitting(&crate::files::starters(), &wanted)).await.unwrap_or_default();
                if let Some(link) = links.first().filter(|l| links.iter().all(|o| o.name == l.name)) {
                    if let Some((known, old)) = &kept {
                        state.push_log("info", format!("📍 «{known}» ما عاد في {}، لقيته في {}", old.display(), link.path.display())).await;
                        state.memory.write().await.teach_place(known, &link.path);
                    }
                    return open_program(state, my_gen, &link.name, &link.path).await;
                }
                *WHERE_IS.lock().unwrap() = Some((Instant::now(), name.clone()));
                if let Some((known, old)) = kept {
                    state.step_failed.store(true, Ordering::Relaxed);
                    let was = old.parent().and_then(|p| p.file_name()).map_or_else(|| old.display().to_string(), |n| n.to_string_lossy().to_string());
                    answer(state, lang, format!("«{known}» كان في مجلد {was} وما عاد موجود هناك. وين صار؟"), format!("{known} was in the folder {was}, but it is not there any more. Where is it now?")).await;
                    return false;
                }
                // By sound alone it asked for "Antigravity" when Minecraft was said
                let heard = match heard_name(&name).await {
                    Some((true, known)) => Some((true, known)),
                    unsure => {
                        let close = unsure.map(|u| u.1).filter(|k| crate::sound::score(&name, k) >= 0.7);
                        likely_program(state, my_gen, &name).await.or(close).map(|k| (false, k))
                    }
                };
                if is_cancelled(state, my_gen) {
                    return false;
                }
                match heard {
                    Some((true, known)) => {
                        state.push_log("info", format!("👂 «{name}» قريبة من «{known}»، أفتحه.")).await;
                        return run_act_boxed(state, my_gen, Run::App(known)).await;
                    }
                    Some((false, known)) => {
                        ask_meant(state, &known, format!("open {known}")).await;
                        return true;
                    }
                    None => {
                        if let Some(host) = site_called(state, my_gen, &name).await {
                            WHERE_IS.lock().unwrap().take();
                            ask_site(state, &name, &host).await;
                            return true;
                        }
                        let l = launchers_for(state, my_gen, &name).await;
                        if is_cancelled(state, my_gen) {
                            return false;
                        }
                        if !l.is_empty() {
                            state.step_failed.store(true, Ordering::Relaxed);
                            let ar = format!("ما لقيت «{name}» بهالاسم. هذي مشغلات الألعاب على جهازك: {}. أي واحد يشغلها؟ قل افتح واسمه.", l.join("، "));
                            let en = format!("I found nothing called \"{name}\". These game launchers are on this PC: {}. Which one starts it? Say open and its name.", l.join(", "));
                            answer(state, lang, ar, en).await;
                            return false;
                        }
                    }
                }
            }
            let names: Vec<&str> = found.iter().take(4).map(|a| a.name.as_str()).collect();
            let (ok, ar, en) = match found.as_slice() {
                [] => (false, format!("ما لقيت برنامج اسمه «{name}». في أي مجلد هو؟"), format!("I found no program called \"{name}\". Which folder is it in?")),
                [one] => {
                    let (ids, front) = (crate::uia::window_ids(), front_window());
                    let ok = !is_cancelled(state, my_gen) && crate::apps::open(one);
                    crate::sound::used(&one.name);
                    if ok && !app_showed(state, my_gen, &one.name, &ids, &front).await {
                        return false;
                    }
                    (ok, format!("أفتح {}.", one.name), format!("Opening {}.", one.name))
                }
                _ => (
                    true,
                    format!("لقيت أكثر من برنامج: {}. أي واحد؟ قل افتح واسمه كامل.", names.join("، ")),
                    format!("I found several programs: {}. Which one? Say open and its full name.", names.join(", ")),
                ),
            };
            answer(state, lang, ar, en).await;
            return ok;
        }
    };
    let speed = state.inner.read().await.cursor_speed;
    let label: Vec<String> = actions.iter().map(|a| a.summary()).collect();
    let st = state.clone();
    let done = tokio::task::spawn_blocking(move || {
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
        let mut hand = st.hand();
        for a in &actions {
            if is_cancelled(&st, my_gen) {
                break;
            }
            hand.execute(a, profile, &st.stop_flag);
        }
    })
    .await;
    state.push_log("step", format!("⚡ تنفيذ مباشر: [{}]", label.join(", "))).await;
    done.is_ok() && !is_cancelled(state, my_gen)
}

/// A game that holds the pointer. YouTube hides it too while a video plays, and that is no game.
fn in_a_world() -> bool {
    crate::input::mouse_is_captured() && !crate::uia::front_is_browser()
}

/// Moves the video by exactly so many seconds, all presses in one go. It pressed the 10 second key once, whatever
/// number was said.
async fn run_seek(state: &Arc<AppState>, my_gen: u64, secs: i32) -> bool {
    let lang = state.language().await;
    let speed = state.inner.read().await.cursor_speed;
    let st = state.clone();
    let done = tokio::task::spawn_blocking(move || {
        if is_cancelled(&st, my_gen) {
            return None;
        }
        // Near the end it goes less far, and that is right
        if let Some(went) = crate::system::seek(secs) {
            return Some((secs.abs() - went.abs(), true));
        }
        let tube = crate::uia::front_youtube();
        if !tube.or_else(crate::uia::front_browser).is_some_and(focus_window) {
            return None;
        }
        let bar = crate::uia::video_bar(true);
        // Without a video on the page the keys would write or turn over something else
        if tube.is_none() && bar.is_none() {
            return None;
        }
        let (mut tens, mut fives, left) = crate::seek::presses(secs);
        if tube.is_none() {
            // Only YouTube knows the keys for ten
            (tens, fives) = (0, fives + 2 * tens);
        }
        let (ten, five) = if secs > 0 { ("l", "right") } else { ("j", "left") };
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
        let mut hand = st.hand();
        for (key, n) in [(ten, tens), (five, fives)] {
            for _ in 0..n {
                if is_cancelled(&st, my_gen) {
                    return Some((0, false));
                }
                hand.execute(&Action::KeyPress { key: key.into() }, profile, &st.stop_flag);
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        let mut off = left;
        // One or two seconds more or less: no key does that, the bar does when it is long enough
        if let Some((_, _, all)) = bar.filter(|_| left != 0) {
            std::thread::sleep(Duration::from_millis(250));
            if let Some((r, now, _)) = crate::uia::video_bar(false).filter(|b| b.2 == all && all / f64::from(b.0[2] - b.0[0]) <= 1.0) {
                let to = (now + f64::from(left * secs.signum())).clamp(0.0, all);
                let x = r[0] + (f64::from(r[2] - r[0]) * to / all).round() as i32;
                let (x, y) = crate::screen::px_to_norm(x, (r[1] + r[3]) / 2);
                if !is_cancelled(&st, my_gen) {
                    hand.execute(&Action::Click { x, y }, profile, &st.stop_flag);
                    off = 0;
                }
            }
        }
        Some((off, true))
    })
    .await;
    let Ok(Some((off, ok))) = done else {
        answer(state, lang, "ما لقيت فيديو أقدر أحركه.".into(), "I found no video that I can move.".into()).await;
        return false;
    };
    if !ok || is_cancelled(state, my_gen) {
        return false;
    }
    let went = secs - off * secs.signum();
    state.push_log("step", format!("⏩ حركت الفيديو {went:+} ثانية (المطلوب {secs:+}).")).await;
    if off != 0 {
        answer(state, lang, format!("أقرب شي قدرت عليه {} ثانية.", went.abs()), format!("The closest I could do was {} seconds.", went.abs())).await;
    }
    true
}

/// What is to be done with the open windows, if the words are about them.
async fn windows_meant(goal: &str) -> Option<crate::tile::Order> {
    let (order, sure) = crate::tile::parse(goal)?;
    if sure || crate::tile::lately(&order) {
        return Some(order);
    }
    // "Put Chrome on the left": only a window if Chrome is open
    let o = order.clone();
    tokio::task::spawn_blocking(move || crate::tile::all_open(&o)).await.unwrap_or(false).then_some(order)
}

/// Arranges the open windows and says what became of it.
async fn run_tile(state: &Arc<AppState>, my_gen: u64, order: crate::tile::Order) -> bool {
    use crate::tile::{Order, Outcome};
    let lang = state.language().await;
    if crate::appwin::step_aside() {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let at = Instant::now();
    let o = order.clone();
    let out = tokio::task::spawn_blocking(move || crate::tile::run(&o, my_gen)).await.unwrap_or(Outcome::Refused(Vec::new()));
    state.push_log("step", format!("🪟 النوافذ: {order:?} ← {out:?} ({}ms)", at.elapsed().as_millis())).await;
    if is_cancelled(state, my_gen) {
        return false;
    }
    let list = |l: &[String]| l.join(", ");
    let (ok, ar, en) = match out {
        Outcome::Done { names, missing, overlap } => {
            let (mut ar, mut en) = match &order {
                Order::Undo => ("رجعت النوافذ مثل ما كانت.".to_string(), "The windows are back as they were.".to_string()),
                Order::Tile => (format!("رتبت {} نوافذ على الشاشة.", names.len()), format!("I arranged {} windows on the screen.", names.len())),
                Order::Share { .. } => (format!("قسمت الشاشة بين {}.", names.join(" و ")), format!("The screen is split between {}.", names.join(" and "))),
                Order::Big(_) => (format!("كبرت {}.", list(&names)), format!("Maximized {}.", list(&names))),
                Order::Small(_) => (format!("نزلت {}.", list(&names)), format!("Minimized {}.", list(&names))),
                Order::Front(_) => (format!("جبت {} قدام.", list(&names)), format!("{} is in front.", list(&names))),
                Order::Only(_) => (format!("خليت {} بس.", list(&names)), format!("Only {} is left.", list(&names))),
                Order::Put(_) => (format!("حطيت {} مكانها.", list(&names)), format!("Placed {}.", list(&names))),
                _ => (format!("غيرت حجم {}.", list(&names)), format!("Resized {}.", list(&names))),
            };
            if !overlap.is_empty() {
                ar.push_str(&format!(" بس {} ما تصغر أكثر، فبعضها فوق بعض.", list(&overlap)));
                en.push_str(&format!(" But {} would not get smaller, so they overlap.", list(&overlap)));
            }
            if !missing.is_empty() {
                ar.push_str(&format!(" {} مو مفتوح.", list(&missing)));
                en.push_str(&format!(" {} is not open.", list(&missing)));
            }
            (missing.is_empty(), ar, en)
        }
        Outcome::Maybe { said, name } => {
            ask_meant(state, &name, order.ask(&said, &name)).await;
            return true;
        }
        Outcome::Missing { said, there } => {
            let all: Vec<_> = there.into_iter().map(|name| crate::files::Found { name, path: Default::default() }).collect();
            if let Some(name) = likely_file(state, my_gen, &said, &all).await {
                ask_meant(state, &name, order.ask(&said, &name)).await;
                return true;
            }
            (false, format!("«{said}» مو مفتوح. افتحه أول وبعدها أرتبه لك."), format!("\"{said}\" is not open. Open it first, then I can arrange it."))
        }
        Outcome::Same(name) => (true, format!("{name} على هالحجم أصلاً، وما فيه مساحة أكثر."), format!("{name} is that size already, there is no more room.")),
        Outcome::TooFew => (false, "ما فيه نوافذ كافية مفتوحة.".into(), "There are not enough open windows.".into()),
        Outcome::NothingToUndo => (false, "ما غيرت مكان أي نافذة، فما عندي شي أرجعه.".into(), "I have not moved any window, so there is nothing to put back.".into()),
        Outcome::Refused(l) => (false, format!("ما قدرت أغير {}. يمكن يشتغل كمسؤول أو معلق.", list(&l)), format!("I could not change {}. It may run as administrator, or hang.", list(&l))),
    };
    if !ok {
        state.step_failed.store(true, Ordering::Relaxed);
    }
    answer(state, lang, ar, en).await;
    ok
}

/// Moves icons on the desktop and says what really changed.
async fn run_desk(state: &Arc<AppState>, my_gen: u64, order: crate::desk::Order) -> bool {
    use crate::desk::{Order, Outcome};
    let lang = state.language().await;
    if !crate::only::may_leave() {
        say_only(state).await;
        return false;
    }
    state.push_log("step", format!("🗂️ أيقونات سطح المكتب: {}", order.say())).await;
    let o = order.clone();
    let out = tokio::task::spawn_blocking(move || crate::desk::run(&o)).await.unwrap_or(Outcome::Refused);
    if is_cancelled(state, my_gen) {
        return false;
    }
    let (ok, ar, en) = match out {
        Outcome::Moved { moved, auto_off, names, .. } => {
            let (mut ar, mut en) = match &order {
                Order::Undo => ("رجعت الأيقونات مثل ما كانت.".to_string(), "The icons are back where they were.".to_string()),
                Order::Arrange { .. } => (format!("رتبت سطح المكتب، نقلت {moved} أيقونة. إذا ما عجبك قل: رجع الأيقونات."), format!("Your desktop is arranged, I moved {moved} icons. If you don\u{2019}t like it, say: put the icons back.")),
                _ if names.len() <= 3 => (format!("نقلت {}.", names.join("، ")), format!("Moved {}.", names.join(", "))),
                _ => (format!("نقلت {moved} أيقونة."), format!("Moved {moved} icons.")),
            };
            if auto_off {
                ar.push_str(" وقفت الترتيب التلقائي حق ويندوز، لأنه يرجعها مكانها.");
                en.push_str(" I switched off the auto arrange of Windows, because it pulls them back.");
            }
            (true, ar, en)
        }
        Outcome::Same => (true, "هي أصلاً كذا.".into(), "They are that way already.".into()),
        Outcome::Maybe { said, name } => {
            ask_meant(state, &name, order.with(&said, &name).say()).await;
            return true;
        }
        Outcome::Several(l) => {
            let l = l.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
            (false, format!("لقيت أكثر من وحدة: {l}. قل لي الاسم كامل."), format!("I found several: {l}. Tell me the full name."))
        }
        Outcome::Missing { said, there } => {
            // The name can be written in another language there
            let all: Vec<_> = there.into_iter().map(|name| crate::files::Found { name, path: Default::default() }).collect();
            if let Some(name) = likely_file(state, my_gen, &said, &all).await {
                ask_meant(state, &name, order.with(&said, &name).say()).await;
                return true;
            }
            (false, format!("ما فيه أيقونة باسم «{said}» على سطح المكتب."), format!("There is no icon called \"{said}\" on the desktop."))
        }
        Outcome::Full => (false, "ما تكفي مساحة سطح المكتب لها كلها، فما حركت شي.".into(), "They do not all fit on the desktop, so I moved nothing.".into()),
        Outcome::NothingToUndo => (false, "ما حركت أيقونات من يوم اشتغلت، فما عندي شي أرجعه.".into(), "I have not moved any icons since I was started, so there is nothing to put back.".into()),
        Outcome::Refused => (false, "ويندوز ما خلاني أحركها.".into(), "Windows did not let me move them.".into()),
        Outcome::NoDesktop => (false, "ما قدرت أوصل لسطح المكتب.".into(), "I could not reach the desktop.".into()),
    };
    if !ok {
        state.step_failed.store(true, Ordering::Relaxed);
    }
    answer(state, lang, ar, en).await;
    ok
}

/// The last question about the screen and what was answered: "which one?" is about that.
static LOOKED: std::sync::Mutex<Option<(Instant, String, String)>> = std::sync::Mutex::new(None);

async fn note_looked(state: &AppState, question: &str) {
    let reply = state.inner.read().await.last_reply.clone();
    if !reply.trim().is_empty() {
        *LOOKED.lock().unwrap() = Some((Instant::now(), question.to_string(), reply));
    }
}

/// The answer about the screen that "which one?" means, unless something else was named since.
fn looked_lately(state: &AppState) -> Option<(String, String)> {
    let l = LOOKED.lock().unwrap().clone().filter(|l| l.0.elapsed() < Duration::from_secs(300))?;
    let newer = state.focus.lock().unwrap().as_ref().is_some_and(|f| f.0 > l.0);
    (!newer).then_some((l.1, l.2))
}

/// How sure the model is that this part of the screen shows it.
async fn shows(state: &Arc<AppState>, rects: &[[i32; 4]], names: &[String]) -> Vec<f64> {
    let r = rects.to_vec();
    let Ok(Ok(parts)) = tokio::task::spawn_blocking(move || crate::screen::capture_parts(&r, 448)).await else { return vec![0.0; rects.len()] };
    let (model, kv) = {
        let g = state.inner.read().await;
        (g.model.clone(), state.ctx_beside_live(g.kv_cache_tokens))
    };
    let eyes = live_eyes(state).await;
    let live = state.live_acts() && eyes.is_none();
    let (model, kv) = eyes.map_or((model, kv), |e| (e, EYES_CTX));
    let mut out = Vec::new();
    for (p, name) in parts.iter().zip(names) {
        let check = format!("Does this picture show: {name}? Answer with one word, yes or no.");
        out.push(if live { state.llama_omni.yes_chance(&check, p).await } else { state.ollama.yes_chance(&model, &check, p, kv.clamp(2048, 16384)).await }.unwrap_or(0.0));
    }
    out
}

/// Finds things in the picture of the screen, with a frame around each. `about` says which ones.
async fn frames_of(state: &Arc<AppState>, my_gen: u64, about: &str) -> Vec<(String, [i32; 4], f64)> {
    let Ok(Ok(f)) = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(1280, 720, 85, false, false)).await else { return Vec::new() };
    let mon = f.monitor;
    let form = serde_json::json!({ "type": "object", "properties": { "things": { "type": "array", "maxItems": 6, "items": {
        "type": "object",
        "properties": { "label": { "type": "string" }, "bbox_2d": { "type": "array", "items": { "type": "integer" }, "minItems": 4, "maxItems": 4 } },
        "required": ["label", "bbox_2d"]
    } } }, "required": ["things"] });
    let ask = format!(
        "This picture is the user\u{2019}s screen now. {about}\nGive every such thing that you can really see in the picture its label (a few plain words that tell it from the others) and bbox_2d [x1, y1, x2, y2], \
         tight around it, each number from 0 to 1000. Only the things themselves, not the text that talks about them. An empty list if none is there."
    );
    let raw = tokio::select! {
        r = ask_mind(state, serde_json::json!([{ "role": "user", "content": ask, "images": [f.base64] }]), Some(&form)) => r,
        _ = wait_cancelled(state, my_gen) => return Vec::new(),
    };
    let found = match raw.and_then(|r| Ok(serde_json::from_str::<serde_json::Value>(&r)?)) {
        Ok(v) => boxes_in(&v, mon),
        Err(e) => {
            state.push_log("warn", format!("ما قدرت أقرأ أماكن الأشياء: {e}")).await;
            Vec::new()
        }
    };
    if found.is_empty() {
        return Vec::new();
    }
    // What Windows knows by place it knows exactly
    let windows = read_windows_within(2, Duration::from_millis(1000), Duration::from_millis(2000)).await;
    let known: Vec<[i32; 4]> = windows.iter().flat_map(|w| w.items.iter().map(|i| i.rect)).collect();
    let (names, rects): (Vec<String>, Vec<[i32; 4]>) = found
        .into_iter()
        .map(|(n, r)| (n, known.iter().copied().filter(|k| overlap(*k, r) > 0.6).max_by(|a, b| overlap(*a, r).total_cmp(&overlap(*b, r))).unwrap_or(r)))
        .unzip();
    let sure = shows(state, &rects, &names).await;
    let all: Vec<_> = names.into_iter().zip(rects).zip(sure).map(|((n, r), s)| (n, r, s)).collect();
    state.push_log("info", format!("👁️ {}", all.iter().map(|a| format!("«{:.40}» {:?} {:.0}%", a.0, a.1, a.2 * 100.0)).collect::<Vec<_>>().join(" | "))).await;
    all.into_iter().filter(|a| a.2 >= 0.3).collect()
}

/// The frames that the model gave, in pixels. The same thing twice counts once, and the whole screen is no answer.
fn boxes_in(v: &serde_json::Value, mon: [i32; 4]) -> Vec<(String, [i32; 4])> {
    let mut out: Vec<(String, [i32; 4])> = Vec::new();
    for t in v["things"].as_array().into_iter().flatten() {
        let b: Vec<i32> = t["bbox_2d"].as_array().into_iter().flatten().filter_map(|n| n.as_i64()).map(|n| n.clamp(0, 1000) as i32).collect();
        let (Some(name), &[x0, y0, x1, y1]) = (t["label"].as_str().map(str::trim).filter(|n| !n.is_empty()), b.as_slice()) else { continue };
        if x1 - x0 < 4 || y1 - y0 < 4 || (x1 - x0) * (y1 - y0) > 900_000 {
            continue;
        }
        let (a, b) = (crate::screen::norm_to_px_in(x0, y0, mon), crate::screen::norm_to_px_in(x1, y1, mon));
        let r = [a.0, a.1, b.0, b.1];
        if !out.iter().any(|o| overlap(o.1, r) > 0.6) {
            out.push((name.to_string(), r));
        }
    }
    out
}

/// The part that two rectangles share, of what they cover together: 0 to 1.
fn overlap(a: [i32; 4], b: [i32; 4]) -> f64 {
    let area = |r: [i32; 4]| f64::from((r[2] - r[0]).max(0)) * f64::from((r[3] - r[1]).max(0));
    let both = area([a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]);
    both / (area(a) + area(b) - both).max(1.0)
}

/// "Which one do you mean?", "mark it for me": a frame around what the last answer was about, numbers when it is several.
async fn run_which(state: &Arc<AppState>, my_gen: u64, said: &str, looked: Option<(String, String)>) -> bool {
    let lang = state.language().await;
    if crate::appwin::step_aside() {
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
    let talked = looked.or_else(|| state.talk.lock().unwrap().back().filter(|t| t.0.elapsed() < Duration::from_secs(300)).map(|t| (t.1.clone(), t.2.clone())));
    let Some((asked, reply)) = talked else {
        answer(state, lang, "وش تقصد بالضبط؟ قل لي اسمه.".into(), "Which one do you mean? Tell me its name.".into()).await;
        return true;
    };
    let tongue = if lang == Language::Ar { " Write the labels in Arabic." } else { "" };
    let about = format!("Before, the user asked you about the screen: \"{asked:.300}\" You answered: \"{reply:.500}\" Now the user says: \"{said:.150}\", and wants to see on the screen what your answer is about: only what your answer names, nothing else. If your answer says that it is not there or that you do not see it, the list is empty.{tongue}");
    let found = frames_of(state, my_gen, &about).await;
    if is_cancelled(state, my_gen) {
        return false;
    }
    show_found(state, lang, found).await
}

async fn show_found(state: &Arc<AppState>, lang: Language, found: Vec<(String, [i32; 4], f64)>) -> bool {
    const STAY_MS: u64 = 12_000;
    let short = |n: &str| n.chars().take(60).collect::<String>();
    match found.as_slice() {
        [] => {
            let ar = "ما عاد أشوفه على الشاشة الحين. إذا كان في فيديو، رجعه شوي واسألني مرة ثانية.";
            answer(state, lang, ar.into(), "I can\u{2019}t see it on the screen any more. If it was in a video, go back a little and ask me again.".into()).await;
        }
        [(name, rect, sure)] => {
            crate::mark::show(crate::mark::Shape::Square, *rect, STAY_MS);
            let name = short(name);
            let (ar, en) = if *sure >= 0.7 { (format!("هذا: {name}."), format!("This one: {name}.")) } else { (format!("مو متأكد، بس أتوقع هذا: {name}."), format!("I\u{2019}m not sure, but I think it is this one: {name}.")) };
            answer(state, lang, ar, en).await;
        }
        many => {
            crate::mark::show_numbers(&many.iter().map(|m| m.1).collect::<Vec<_>>(), STAY_MS);
            // Six times "menu item" helps nobody
            if many.iter().all(|m| m.0 == many[0].0) {
                let (n, name) = (many.len(), short(&many[0].0));
                answer(state, lang, format!("لقيت {n}، كلها {name}. حددتها لك بالأرقام."), format!("I found {n}, all of them {name}. They are marked with numbers.")).await;
                return true;
            }
            let list = many.iter().enumerate().map(|(i, m)| format!("{}: {}", i + 1, short(&m.0))).collect::<Vec<_>>().join(", ");
            answer(state, lang, format!("حددتها لك بالأرقام. {list}."), format!("I marked them with numbers. {list}.")).await;
        }
    }
    true
}

/// Looks for a file, folder or program among the files of this PC and shows it.
async fn run_find(state: &Arc<AppState>, my_gen: u64, wanted: crate::locate::Wanted) -> bool {
    use crate::locate::{self, Kind};
    let lang = state.language().await;
    if wanted.name.trim().is_empty() {
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, "وش اسمه؟ قل لي: دور لي مجلد، واسمه.".into(), "What is it called? Say: find the folder, and its name.".into()).await;
        return false;
    }
    if !crate::only::may_leave() {
        say_only(state).await;
        return false;
    }
    let name = wanted.name.clone();
    state.push_log("info", format!("🔎 أدور في الجهاز عن «{name}»...")).await;
    let ask = wanted.clone();
    let found = tokio::task::spawn_blocking(move || locate::find(&ask));
    let found = tokio::select! {
        f = found => f.unwrap_or_default(),
        _ = wait_cancelled(state, my_gen) => return false,
    };
    let Some(first) = found.first().cloned() else {
        // "Any disk" is AnyDesk
        if matches!(wanted.kind, Kind::Any | Kind::App) {
            if let Some((_, known)) = heard_name(&name).await {
                ask_meant(state, &known, format!("open {known}")).await;
                return true;
            }
        }
        state.step_failed.store(true, Ordering::Relaxed);
        answer(state, lang, format!("دورت في جهازك وما لقيت «{name}»."), format!("I looked on this PC and found nothing called \"{name}\".")).await;
        return false;
    };
    let path = first.path.clone();
    let ok = tokio::task::spawn_blocking(move || locate::show(&path)).await.unwrap_or(false);
    state.push_log("step", format!("📂 لقيت {}: {}", found.len(), found.iter().take(5).map(|f| f.path.display().to_string()).collect::<Vec<_>>().join(" | "))).await;
    let place = |f: &crate::files::Found| f.path.parent().and_then(|p| p.file_name()).map_or_else(|| f.path.display().to_string(), |p| p.to_string_lossy().to_string());
    let (ar, en) = if let [one] = found.as_slice() {
        (format!("لقيته في {}.", place(one)), format!("Found it in {}.", place(one)))
    } else {
        let more = found.iter().skip(1).take(3).map(place).collect::<Vec<_>>().join(", ");
        (
            format!("لقيت {} بهالاسم. عرضت لك اللي في {}، والباقي في: {more}.", found.len(), place(&first)),
            format!("I found {} with that name. This one is in {}, others are in: {more}.", found.len(), place(&first)),
        )
    };
    answer(state, lang, ar, en).await;
    ok
}

/// A step made only of keys or the wheel, done `n` times in one go. Each round waited more than a second before.
async fn run_quick(state: &Arc<AppState>, my_gen: u64, text: &str, n: u32) -> Option<bool> {
    if let Some(secs) = crate::seek::parse(text) {
        return Some(run_seek(state, my_gen, secs.saturating_mul(n as i32).clamp(-21_600, 21_600)).await);
    }
    let fast = fast_command(text, &foreground_title()).filter(|f| f.verify_title.is_none())?;
    let actions = repeated(&fast.actions, n.min(100))?;
    let ok = run_act_boxed(state, my_gen, crate::brain::Run::Do(actions)).await;
    if ok {
        state.push_log("info", format!("🔂 تكرر الأمر {n} مرة.")).await;
    }
    Some(ok)
}

/// Presses the same thing `n` more times. `None` when it was more than one press, or something else lies there now.
async fn press_again(state: &Arc<AppState>, my_gen: u64, seen: &[Action], n: u32) -> Option<bool> {
    if let [Action::Click { x, y }] = seen {
        let (x, y) = (*x, *y);
        let under = move || crate::uia::name_at(x, y);
        let first = tokio::task::spawn_blocking(under).await.ok().flatten()?;
        for _ in 0..n {
            // Two clicks that follow closer than this are a double click
            pause(state, my_gen, Duration::from_millis(550)).await;
            if is_cancelled(state, my_gen) {
                return Some(false);
            }
            if tokio::task::spawn_blocking(under).await.ok().flatten().as_ref() != Some(&first) {
                state.push_log("warn", "تغير اللي تحت المؤشر، وقفت التكرار.").await;
                return Some(false);
            }
            if !run_act_boxed(state, my_gen, crate::brain::Run::Do(vec![Action::Click { x, y }])).await {
                return Some(false);
            }
        }
        return Some(true);
    }
    let actions = repeated(seen, n)?;
    Some(run_act_boxed(state, my_gen, crate::brain::Run::Do(actions)).await)
}

/// The same keys again and again, with only as much time between them as programs need. `None`: more than keys.
fn repeated(actions: &[Action], n: u32) -> Option<Vec<Action>> {
    let gap = match actions {
        [Action::Scroll { .. }] => 90,
        [Action::KeyPress { .. }] => 40,
        // Pages back and forward, or a video that has to load
        [Action::Hotkey { keys }] if keys.iter().any(|k| k == "alt") || keys.iter().any(|k| k == "n") && keys.iter().any(|k| k == "shift") => 700,
        [Action::Hotkey { .. }] => 120,
        _ => return None,
    };
    let mut out = actions.to_vec();
    for _ in 1..n {
        out.push(Action::Wait { ms: gap });
        out.extend_from_slice(actions);
    }
    Some(out)
}

/// An answer like in any conversation: it knows what was said before and what it did last.
async fn chat(state: &Arc<AppState>, my_gen: u64, said: &str, last_command: &str) -> bool {
    talk_with(state, my_gen, said, last_command, false).await
}

/// Searches Google (unless that is done already), reads what came up and tells the user.
async fn look_up(state: &Arc<AppState>, my_gen: u64, said: &str, query: &str, opened: bool) -> bool {
    let lang = state.language().await;
    if !opened {
        state.push_log("info", format!("🔎 جوابها يتغير أو ما يعرفه، يبحث عن: {query}")).await;
        let search = crate::brain::Act { what: "search_google".into(), text: query.to_string() };
        let Some(run) = crate::brain::run(&search) else { return false };
        if !run_act_boxed(state, my_gen, run).await {
            return false;
        }
    }
    // The page is there when its text no longer grows
    let started = Instant::now();
    let first_word = crate::intent::words(query).into_iter().map(|w| w.orig.to_lowercase()).max_by_key(|w| w.chars().count()).unwrap_or_default();
    let mut text = String::new();
    let mut still = 0;
    while started.elapsed() < Duration::from_secs(9) && still < 2 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        if is_cancelled(state, my_gen) {
            return false;
        }
        if !foreground_title().to_lowercase().contains(&first_word) {
            continue;
        }
        let now = tokio::task::spawn_blocking(|| crate::uia::front_text(9000)).await.ok().flatten().unwrap_or_default();
        still = if now.len() > 600 && now.len() == text.len() { still + 1 } else { 0 };
        text = now;
        if crate::brain::search_refused(&text) {
            break;
        }
    }
    if crate::brain::search_refused(&text) {
        let ar = "جوجل يبغى يتأكد إنك إنسان، فما طلعت النتائج. سوّها أنت في الصفحة، وبعدها اسألني مرة ثانية.";
        answer(state, lang, ar.into(), "Google wants to make sure you are a person, so there are no results yet. Please do that on the page, then ask me again.".into()).await;
        return false;
    }
    if crate::uia::robot_check() {
        answer(state, lang, ROBOT.0.into(), ROBOT.1.into()).await;
        return false;
    }
    let page: String = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n").chars().take(4500).collect();
    if page.chars().count() < 200 {
        answer(state, lang, format!("فتحت لك البحث عن «{query}»، بس ما قدرت أقرأ النتائج."), format!("I opened the search for \"{query}\", but I could not read the results.")).await;
        return true;
    }
    let tongue = if lang == Language::Ar { "Answer in simple Arabic, the way people in the Gulf talk." } else { "Answer in English." };
    let ask = serde_json::json!([
        { "role": "system", "content": format!("{} {tongue}", crate::brain::FOUND) },
        { "role": "user", "content": format!("The user said: \"{said}\"\nSearched for: {query}\nText of the page:\n{page}\n\n({tongue})") }
    ]);
    state.reply_aloud();
    let reply = tokio::select! {
        r = ask_mind(state, ask, None) => r,
        _ = wait_cancelled(state, my_gen) => {
            state.tts.drop_live();
            return false;
        }
    };
    let reply = match reply {
        Ok(r) => r,
        Err(e) => {
            state.push_log("error", format!("ما قدرت أقرأ النتيجة: {e}")).await;
            return false;
        }
    };
    {
        let mut talk = state.talk.lock().unwrap();
        talk.push_back((Instant::now(), said.to_string(), reply.clone()));
        while talk.len() > 6 {
            talk.pop_front();
        }
    }
    answer(state, crate::ollama::script_of(&reply).unwrap_or(lang), reply.clone(), reply).await;
    true
}

/// `look`: the words are about the screen, so the model sees it while it answers.
async fn talk_with(state: &Arc<AppState>, my_gen: u64, said: &str, last_command: &str, look: bool) -> bool {
    const KEEP: Duration = Duration::from_secs(15 * 60);
    let is_arabic = |t: &str| t.chars().any(|c| ('\u{0621}'..='\u{064A}').contains(&c));
    let mut system = crate::brain::CHAT.to_string();
    system.push_str(match state.language().await {
        Language::Ar => " Answer in simple Arabic, the way people in the Gulf talk. The user may speak English too.",
        Language::En => " Answer in English. The user may speak Arabic too.",
    });
    let earlier = EARLIER.lock().unwrap().clone().filter(|e| e.0.elapsed() < Duration::from_secs(300) && !e.2.is_empty() && !e.2.starts_with("talk"));
    if let Some((_, asked, did)) = earlier {
        system.push_str(&format!("\nJust before, the user said \"{asked:.160}\" and you did this on the computer: {did:.200}"));
    } else if !last_command.is_empty() {
        system.push_str(&format!("\nThe last thing the user had you do: {last_command}"));
    }
    let did = done_lately(4);
    if !did.is_empty() {
        system.push_str(&format!("\nWhat you really did on the computer in the last minutes, the newest last:\n{did}"));
    }
    let may_search = !look && can_search(state).await;
    if may_search {
        system.push_str(crate::brain::OR_SEARCH);
        system.push_str(&crate::brain::today());
    } else if !look {
        system.push_str(crate::brain::NO_SEARCH);
    }
    let title: String = foreground_title().chars().take(80).collect();
    if !title.trim().is_empty() && !title.contains("SkyRust") {
        system.push_str(&format!("\nIn front on the screen now: {title}"));
    }
    let about = state.recall(said, AgentMode::Ask).await;
    if !about.is_empty() {
        system.push_str(&format!("\nWhat you know about the user:\n{about}"));
    }
    let mut messages = vec![serde_json::json!({ "role": "system", "content": system })];
    {
        let mut talk = state.talk.lock().unwrap();
        talk.retain(|t| t.0.elapsed() < KEEP);
        // What was done without a word stands above already
        for (_, user, me) in talk.iter().filter(|t| !t.2.trim().is_empty()) {
            messages.push(serde_json::json!({ "role": "user", "content": user }));
            messages.push(serde_json::json!({ "role": "assistant", "content": me }));
        }
    }
    // Asked in translated words it answered in English, whatever stood above
    let answer_in = match state.language().await {
        Language::Ar if !is_arabic(said) => "\n(Answer in Arabic.)",
        // After a talk in Arabic it stayed with it
        Language::En if messages.iter().skip(1).any(|m| m["content"].as_str().is_some_and(is_arabic)) => "\n(Answer in English.)",
        _ => "",
    };
    messages.push(serde_json::json!({ "role": "user", "content": format!("{said}{answer_in}") }));
    if look {
        if let Ok(Ok(f)) = tokio::task::spawn_blocking(|| capture_jpeg_with_grid(960, 540, 80, false, false)).await {
            messages[0]["content"] = serde_json::json!(format!("{}\nThe picture shows the user's screen now. Answer from what you really see there.", messages[0]["content"].as_str().unwrap_or_default()));
            if let Some(last) = messages.last_mut() {
                last["images"] = serde_json::json!([f.base64]);
            }
        }
    }
    state.reply_aloud();
    let reply = tokio::select! {
        r = ask_mind(state, serde_json::Value::Array(messages), None) => r,
        _ = wait_cancelled(state, my_gen) => {
            state.tts.drop_live();
            return false;
        }
    };
    let reply = match reply {
        Ok(r) => r,
        Err(e) => {
            state.push_log("error", format!("ما قدرت أرد: {e}")).await;
            return false;
        }
    };
    if let Some(query) = crate::brain::wants_search(&reply).filter(|_| may_search) {
        return look_up(state, my_gen, said, &query, false).await;
    }
    {
        let mut talk = state.talk.lock().unwrap();
        talk.push_back((Instant::now(), said.to_string(), reply.clone()));
        while talk.len() > 6 {
            talk.pop_front();
        }
    }
    // Read out by the voice of the language it is written in
    answer(state, if is_arabic(&reply) { Language::Ar } else { Language::En }, reply.clone(), reply).await;
    if look {
        note_looked(state, said).await;
    }
    true
}

async fn ask_to_teach(state: &Arc<AppState>, goal: &str) {
    let (lang, word) = (state.language().await, goal.trim());
    if state.inner.read().await.mode != AgentMode::Game {
        if let Some((_, known)) = heard_name(word).await {
            return ask_meant(state, &known, format!("open {known}")).await;
        }
        let ar = format!("سمعت «{word}» بس. وش تبغاني أسوي؟");
        let en = format!("I only heard \"{word}\". What should I do?");
        return answer(state, lang, ar, en).await;
    }
    let ar = format!("ما أعرف «{word}». علمني، مثل: لما أقولك {word} اضغط w و shift");
    let en = format!("I don't know \"{word}\" yet. Teach me, like: when I say {word}, press w and shift");
    answer(state, lang, ar, en).await;
}

/// Lessons, settings of the computer and keys held together: understood from the words alone.
/// "Go back to the YouTube tab", "close the unused tabs". `None`: it is about something else.
async fn run_tabs(state: &Arc<AppState>, lang: Language, goal: &str) -> Option<bool> {
    use crate::tabs::{self, TabCommand};
    let mut command = tabs::parse(goal)?;
    if let TabCommand::Go { name, .. } = &mut command {
        if name.is_empty() {
            // Only right after going to a tab; otherwise "the second one" is something else
            let last = state.last_tab.lock().unwrap().clone().filter(|l| l.0.elapsed() < Duration::from_secs(120))?;
            *name = last.1;
        }
    }
    let Some(browser) = crate::uia::front_browser() else {
        if matches!(command, TabCommand::Go { maybe: true, .. }) {
            return None;
        }
        if let TabCommand::Go { name, .. } = &command {
            if let Some(ok) = open_instead(state, state.task_gen.load(Ordering::SeqCst), lang, &name.join(" ")).await {
                return Some(ok);
            }
        }
        answer(state, lang, "ما فيه متصفح مفتوح.".into(), "No browser is open.".into()).await;
        return Some(false);
    };
    enum Out {
        Went(String),
        Several(Vec<crate::uia::UiItem>),
        Closed(usize),
        Nothing,
    }
    let what = command.clone();
    let done = tokio::task::spawn_blocking(move || {
        let ctrl_w = press_ctrl_w;
        match what {
            // Nothing is closed when the one to keep is not there: then the name was heard wrong
            TabCommand::KeepOnly { name } => {
                if tabs::list(browser).iter().any(|t| tabs::fits(&t.item.name, &name)) {
                    Out::Closed(tabs::close(browser, |t| !tabs::fits(&t.item.name, &name), ctrl_w))
                } else {
                    Out::Nothing
                }
            }
            TabCommand::CloseNth { n, name } => {
                let list = tabs::list(browser);
                match list.iter().filter(|t| tabs::fits(&t.item.name, &name)).nth(n - 1).map(|t| t.item.rect) {
                    Some(at) => {
                        let left = std::cell::Cell::new(1);
                        Out::Closed(tabs::close(browser, |t| t.item.rect == at && left.replace(0) == 1, ctrl_w))
                    }
                    None => Out::Nothing,
                }
            }
            TabCommand::CloseEmpty => Out::Closed(tabs::close(browser, |t| tabs::is_empty(&t.item.name), ctrl_w)),
            TabCommand::CloseLast(n) => {
                let mut closed = 0;
                for _ in 0..n {
                    // By its place: several can have the same name
                    let Some(last) = tabs::list(browser).last().map(|t| t.item.rect) else { break };
                    let left = std::cell::Cell::new(1);
                    if tabs::close(browser, |t| t.item.rect == last && left.replace(0) == 1, ctrl_w) == 0 {
                        break;
                    }
                    closed += 1;
                    std::thread::sleep(Duration::from_millis(250)); // the others move up
                }
                Out::Closed(closed)
            }
            TabCommand::Close { name, all } => {
                let list = tabs::list(browser);
                let fitting: Vec<_> = list.iter().filter(|t| tabs::fits(&t.item.name, &name)).collect();
                match (fitting.len(), all) {
                    (0, _) => Out::Nothing,
                    (1, _) | (_, true) => Out::Closed(tabs::close(browser, |t| tabs::fits(&t.item.name, &name), ctrl_w)),
                    // Of several the one in front is meant
                    _ if fitting.iter().any(|t| t.current) => {
                        let left = std::cell::Cell::new(1);
                        Out::Closed(tabs::close(browser, |t| t.current && tabs::fits(&t.item.name, &name) && left.replace(0) == 1, ctrl_w))
                    }
                    _ => Out::Several(Vec::new()),
                }
            }
            TabCommand::Go { name, .. } => {
                let list = tabs::list(browser);
                let mut fitting: Vec<_> = list.iter().filter(|t| tabs::fits(&t.item.name, &name)).collect();
                if fitting.len() > 1 {
                    fitting.retain(|t| !t.current);
                }
                focus_window(browser);
                match fitting.as_slice() {
                    [] => Out::Nothing,
                    [one] if one.current || tabs::select(one) => Out::Went(one.item.name.clone()),
                    many => Out::Several(many.iter().map(|t| t.item.clone()).take(9).collect()),
                }
            }
        }
    })
    .await
    .ok()?;
    let named = match &command {
        TabCommand::Go { name, .. } | TabCommand::Close { name, .. } | TabCommand::KeepOnly { name } => name.join(" "),
        TabCommand::CloseNth { name, .. } => name.join(" "),
        TabCommand::CloseEmpty | TabCommand::CloseLast(_) => String::new(),
    };
    // "Go to YouTube" with no such tab stopped the whole command
    if let (Out::Nothing, TabCommand::Go { maybe: false, .. }) = (&done, &command) {
        if let Some(ok) = open_instead(state, state.task_gen.load(Ordering::SeqCst), lang, &named).await {
            return Some(ok);
        }
    }
    let (ok, ar, en) = match done {
        Out::Went(title) => {
            let t: String = title.chars().take(50).collect();
            (true, format!("رحت لتبويب: {t}"), format!("Switched to: {t}"))
        }
        Out::Several(items) if !items.is_empty() => {
            state.step_failed.store(true, Ordering::Relaxed);
            if let TabCommand::Go { name, .. } = command {
                *state.last_tab.lock().unwrap() = Some((Instant::now(), name));
            }
            ask_pick(state, lang, Pick { items, at: 0, open: true, asked: Instant::now(), line: None, want: None }).await;
            return Some(false);
        }
        Out::Several(_) => (
            false,
            format!("فيه أكثر من تبويب باسم «{named}». روح للي تبيه وقل: اقفل هذا التبويب."),
            format!("Several tabs are named \"{named}\". Go to the one you mean and say: close this tab."),
        ),
        Out::Closed(0) if command == TabCommand::CloseEmpty => (true, "ما فيه تبويبات فاضية.".into(), "There are no empty tabs.".into()),
        Out::Closed(0) => (false, "ما قدرت أقفل التبويب.".into(), "I could not close that tab.".into()),
        Out::Closed(n) => (true, format!("قفلت {n} من التبويبات."), format!("Closed {n} {}.", if n == 1 { "tab" } else { "tabs" })),
        // "Open the X tab" can be a button of that name
        Out::Nothing if matches!(command, TabCommand::Go { maybe: true, .. }) => return None,
        Out::Nothing => (false, format!("ما فيه تبويب مفتوح باسم «{named}»."), format!("No open tab is named \"{named}\".")),
    };
    note_did(&en);
    if let (TabCommand::Go { name, .. }, true) = (command, ok) {
        *state.last_tab.lock().unwrap() = Some((Instant::now(), name));
    }
    answer(state, lang, ar, en).await;
    Some(ok)
}

async fn run_words(state: &Arc<AppState>, my_gen: u64, goal: &str, total: Option<Duration>) -> Option<bool> {
    use crate::intent::parse_combo;
    let lang = state.language().await;
    if let Some(jobs) = crate::paint::parse(goal) {
        if crate::uia::front_program("mspaint").is_some() {
            return Some(run_paint(state, my_gen, lang, jobs).await);
        }
    }
    if let Some(ok) = run_quality(state, lang, goal).await {
        return Some(ok);
    }
    if let Some(n) = crate::context::folder_tabs(goal) {
        return Some(run_folder_tabs(state, my_gen, n).await);
    }
    if let Some(secs) = crate::seek::parse(goal).filter(|_| !in_a_world()) {
        return Some(run_seek(state, my_gen, secs).await);
    }
    if let Some(wanted) = crate::locate::parse(goal) {
        return Some(run_find(state, my_gen, wanted).await);
    }
    if let Some(order) = windows_meant(goal).await.filter(|_| !in_a_world()) {
        return Some(run_tile(state, my_gen, order).await);
    }
    if let Some(order) = crate::desk::parse(goal) {
        return Some(run_desk(state, my_gen, order).await);
    }
    let complex = crate::plan::is_complex(goal);
    if !complex {
        if let Some(ok) = run_tabs(state, lang, goal).await {
            return Some(ok);
        }
        if let Some(ok) = run_page(state, lang, goal).await {
            return Some(ok);
        }
        if let Some(ok) = run_song(state, my_gen, lang, goal).await {
            return Some(ok);
        }
    }
    if state.lesson_gen.load(Ordering::SeqCst) != my_gen {
        let last = state.last_goal.lock().unwrap().1.clone();
        if let Some((on, how)) = crate::learn::parse_lesson(goal, &last) {
            state.memory.write().await.teach(&on, &how);
            state.push_log("info", format!("🧠 تعلمت: {on} ← {how}")).await;
            let (mut ar, mut en) = (format!("تعلمتها: «{on}» يعني {how}"), format!("Learned: \"{on}\" means {how}"));
            if !state.use_memory.load(Ordering::Relaxed) {
                ar.push_str(". بس الذاكرة موقوفة الحين، شغلها من الإعدادات.");
                en.push_str(". The memory is switched off now; turn it on in the settings.");
            }
            answer(state, lang, ar, en).await;
            return Some(true);
        }
        if let Some(what) = crate::learn::parse_forget(goal) {
            let found = state.memory.write().await.forget(&what);
            let (ar, en) = if found { ("تمام، نسيتها.", "Okay, forgotten.") } else { ("ما عندي شي متعلمه بهذا الاسم.", "I never learned that.") };
            answer(state, lang, ar.into(), en.into()).await;
            return Some(true);
        }
        let lesson = if state.use_memory.load(Ordering::Relaxed) { state.memory.read().await.lesson(goal) } else { None };
        let again = crate::intent::parse_repeat(lesson.as_ref().map_or(goal, |l| &l.1));
        if let Some(times) = again {
            return Some(run_again(state, my_gen, times).await);
        }
        let unknown = crate::intent::unknown_word(goal);
        if !crate::intent::is_question(goal) && (lesson.is_some() || !unknown) {
            // The steps of a longer command do not replace the command itself
            let mut last = state.last_goal.lock().unwrap();
            if last.0 != my_gen {
                *last = (my_gen, goal.to_string());
            }
        }
        if let Some((_, how)) = lesson {
            let steps = plan(&how);
            let known = |s: &Step| {
                s.wait.is_some()
                    || parse_combo(&s.text).is_some()
                    || crate::system::parse(&s.text).is_some()
                    || fast_command(&s.text, "").is_some()
                    || text_to_type(&s.text).is_some()
                    || parse_target(&s.text).is_some()
            };
            let whole = parse_combo(&how).is_some();
            // Hitting something in a 3D game needs aiming first: the model does that, with the lesson
            let uses_mouse = |s: &str| matches!(parse_combo(s), Some(Action::Combo { mouse, .. }) if !mouse.is_empty());
            let aims = crate::input::mouse_is_captured()
                && (uses_mouse(&how) || steps.iter().any(|s| uses_mouse(&s.text)))
                && crate::world::parse_job(goal, Some(&how)).is_some();
            // A word that means nothing by itself stands for its lesson, whatever that says
            if !aims && (whole || (!steps.is_empty() && (unknown || steps.iter().all(known)))) {
                state.push_log("info", format!("🧠 متعلمها من قبل: {how}")).await;
                state.lesson_gen.store(my_gen, Ordering::SeqCst);
                let steps = if whole { vec![Step { text: how, ..Default::default() }] } else { steps };
                let ok = run_plan_boxed(state, my_gen, steps).await;
                state.lesson_gen.store(0, Ordering::SeqCst);
                return Some(ok);
            }
        }
    }
    if complex {
        return None;
    }
    if let Some(mut req) = crate::system::parse(goal) {
        // "Mute it" in front of a video means the video, not the whole computer
        if let crate::system::Request::Mute(on) = req {
            let it = crate::intent::words(goal).iter().any(|w| matches!(w.norm.as_str(), "it" | "اكتمه" | "اكتمها"));
            if it && crate::intent::is_youtube_browser_title(&foreground_title()) {
                req = if on { crate::system::Request::VideoVolume(crate::system::Level::To(0)) } else { crate::system::Request::VideoUnmute };
            }
        }
        if let crate::system::Request::Play(on) = req {
            let done = tokio::task::spawn_blocking(move || crate::system::set_playing(on)).await;
            let Ok(Ok(already)) = done else {
                return None; // a player Windows does not know about: the model looks for its button
            };
            state.push_log("step", format!("⚡ تنفيذ مباشر: [{}]", if on { "تشغيل" } else { "إيقاف مؤقت" })).await;
            let (ar, en) = match (on, already) {
                (true, false) => ("كملت التشغيل.", "Playing again."),
                (true, true) => ("هو شغال أصلاً.", "It is already playing."),
                (false, false) => ("وقفته مؤقتاً.", "Paused."),
                (false, true) => ("هو موقف أصلاً.", "It is already paused."),
            };
            answer(state, lang, ar.into(), en.into()).await;
            return Some(true);
        }
        return Some(run_system(state, lang, req).await);
    }
    let Some(Action::Combo { x, y, keys, mouse, mut ms }) = parse_combo(goal) else {
        return None;
    };
    if let Some(d) = total {
        ms = (d.as_millis() as u64).min(60_000);
    }
    let act = Action::Combo { x, y, keys, mouse, ms };
    let label = act.summary();
    let st = state.clone();
    let speed = state.inner.read().await.cursor_speed;
    let done = tokio::task::spawn_blocking(move || {
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
        InputController::new().execute(&act, profile, &st.stop_flag);
    })
    .await;
    state.push_log("step", format!("⚡ تنفيذ مباشر: [{label}]")).await;
    Some(done.is_ok() && !is_cancelled(state, my_gen))
}

async fn run_system(state: &Arc<AppState>, lang: Language, req: crate::system::Request) -> bool {
    use crate::system::{self as sys, Request};
    type Said = (bool, (String, String), Option<sys::Program>);
    if matches!(req, Request::Brightness(_) | Request::Bluetooth(_) | Request::Page(_) | Request::Uninstall(_)) && !crate::only::may_leave() {
        say_only(state).await;
        return false;
    }
    state.push_log("step", format!("⚙️ إعدادات الجهاز: {req:?}")).await;
    let speed = state.inner.read().await.cursor_speed;
    let work = tokio::task::spawn_blocking(move || -> Said {
        let say = |ok: bool, ar: String, en: String| (ok, (ar, en), None);
        let failed = |e: anyhow::Error| (false, (format!("ما قدرت أسويها: {e}"), format!("I could not do it: {e}")), None);
        match req {
            Request::Volume(l) => match sys::set_volume(l) {
                Ok((from, to)) => say(true, format!("الصوت صار {to}% (كان {from}%)."), format!("Volume is now {to}% (was {from}%).")),
                Err(e) => failed(e),
            },
            Request::VideoVolume(_) | Request::VideoUnmute => {
                let want = |now: i32| match req {
                    Request::VideoVolume(l) => sys::target(now, l),
                    _ if now == 0 => 50,
                    _ => now,
                };
                let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
                let mut hand = InputController::new();
                let go = AtomicBool::new(false);
                let press = |k: &str| {
                    hand.execute(&Action::KeyPress { key: k.into() }, profile, &go);
                };
                match crate::uia::player_volume(want, press) {
                    Some((from, to)) if from == to && want(from) != from => say(
                        false,
                        format!("ما تغير صوت المشغل، باقي على {to}%."),
                        format!("The player's volume did not change, it is still {to}%."),
                    ),
                    Some((from, to)) => {
                        say(true, format!("صوت المشغل صار {to}% (كان {from}%)."), format!("The player's volume is now {to}% (was {from}%)."))
                    }
                    None => say(
                        false,
                        "ما لقيت مشغل فيديو ظاهر في المتصفح أغير صوته.".into(),
                        "I can't find a video player in the browser to change its volume.".into(),
                    ),
                }
            }
            Request::Play(on) => match sys::set_playing(on) {
                Ok(_) => say(true, "تم.".into(), "Done.".into()),
                Err(e) => failed(e),
            },
            Request::Mute(on) => match sys::set_mute(on) {
                Ok(()) if on => say(true, "كتمت الصوت.".into(), "Muted.".into()),
                Ok(()) => say(true, "رجعت الصوت.".into(), "The sound is back on.".into()),
                Err(e) => failed(e),
            },
            Request::Brightness(l) => match sys::set_brightness(l) {
                Ok((from, to)) => say(true, format!("السطوع صار {to}% (كان {from}%)."), format!("Brightness is now {to}% (was {from}%).")),
                Err(_) => say(
                    false,
                    "شاشتك ما تسمح بتغيير السطوع من الجهاز.".into(),
                    "This monitor does not let the computer change its brightness.".into(),
                ),
            },
            Request::Bluetooth(on) => match sys::set_bluetooth(on) {
                Ok(already) => {
                    let ar = match (on, already) {
                        (true, true) => "البلوتوث شغال من قبل.",
                        (true, false) => "شغلت البلوتوث.",
                        (false, true) => "البلوتوث مقفل من قبل.",
                        (false, false) => "قفلت البلوتوث.",
                    };
                    let en = format!("Bluetooth is {} {}.", if already { "already" } else { "now" }, if on { "on" } else { "off" });
                    say(true, ar.into(), en)
                }
                Err(e) => failed(e),
            },
            Request::WifiOff => say(
                false,
                "ما أقفل الشبكة، لأن الجهاز متصل عليها. تقدر تقفلها بنفسك.".into(),
                "I don't switch the network off, the computer needs it. You can do it yourself.".into(),
            ),
            Request::Page(uri) => say(sys::open_page(uri), "فتحت الإعدادات.".into(), "Opened the settings.".into()),
            Request::Uninstall(name) => match sys::find_programs(&name).into_iter().next() {
                None => {
                    sys::open_page("ms-settings:appsfeatures");
                    say(
                        false,
                        format!("ما لقيت برنامج باسم «{name}»، ففتحت لك قائمة التطبيقات."),
                        format!("I found no program named {name}, so I opened the list of apps."),
                    )
                }
                Some(p) => {
                    let ar = format!("تبغاني أحذف «{}» من الجهاز؟ قل إيه أو لا.", p.name);
                    let en = format!("Remove \"{}\" from this computer? Say yes or no.", p.name);
                    (true, (ar, en), Some(p))
                }
            },
        }
    });
    let Ok((ok, (ar, en), program)) = work.await else { return false };
    if let Some(p) = program {
        *state.pending_uninstall.lock().unwrap() = Some((Instant::now(), p));
    }
    if !ok {
        state.step_failed.store(true, Ordering::Relaxed);
    }
    answer(state, lang, ar, en).await;
    ok
}

/// Picture size for games, measured in a 3D test world.

/// Finds, reaches and works on things in a 3D game. `None`: back to the normal game loop, because
/// a menu opened or the time is over.
async fn play_world(state: &Arc<AppState>, my_gen: u64, job: &crate::world::Job, model: &str, deadline: Option<Instant>) -> Option<bool> {
    use crate::world::{answer_schema, next_move, question, read_answer, Move};
    let lang = state.language().await;
    let live = state.live_acts();
    let (mut w, mut h, q) = state.capture_params(AgentMode::Game).await;
    let lfm = live && state.inner.read().await.llama_model.starts_with("lfm3");
    if lfm && w < 1280 {
        // In smaller pictures it points beside things; this one takes only 0.06 s longer
        (w, h) = (1280, 720);
    }
    let (ctx, speed) = {
        let g = state.inner.read().await;
        (g.kv_cache_tokens.clamp(2048, 16384), g.cursor_speed)
    };
    let pixels = if live { crate::llama_rt::live_in_pixels() } else { crate::px::answers_in_pixels(model) };
    let schema = if pixels { crate::px::schema(answer_schema(), (w, h)) } else { answer_schema() };
    let give_up = Instant::now() + Duration::from_secs(150);
    let mut controller = InputController::new();
    let (mut unseen, mut blocked, mut acted, mut done, mut misses) = (0u32, 0u32, false, 0u32, 0u32);
    // How wide the target was before the last walk
    let mut before_walk: Option<[i32; 4]> = None;
    state.push_log("info", format!("🎯 أدور «{}» وأوجه الكاميرا عليه.", job.target)).await;
    let st = state.clone();
    let measured = tokio::task::spawn_blocking(move || {
        let name = front_window().map(|w| crate::games::name_of(&w.1)).unwrap_or_default();
        let mut game = crate::games::load(&name);
        let first = game.half_turn == 0;
        if first {
            let picture = || capture_jpeg_with_grid(320, 180, 60, false, false).ok().map(|f| f.signature);
            game.half_turn = crate::input::measure_look(picture, &st.stop_flag).unwrap_or(0);
            crate::games::save(&name, &game);
        }
        crate::input::set_half_turn(game.half_turn);
        crate::input::level_camera();
        first.then_some(game.half_turn)
    })
    .await
    .ok()
    .flatten();
    if let Some(px) = measured {
        state.push_log("info", format!("🎥 قست حساسية الكاميرا: {px}")).await;
    }
    // Degrees below the horizon, by what the camera was told so far
    let mut pitch = 0f32;
    let window = front_window().map(|w| w.0);
    let mut wet: Option<Instant> = None;
    let mut swims = 0u32;
    // Whether what was hit last looks different afterwards: from the pictures, not from hoping
    let mut broke: Option<u32> = None;
    loop {
        if is_cancelled(state, my_gen) {
            return Some(false);
        }
        if let Some(p) = PLAYED.lock().unwrap().as_mut() {
            p.0 = Instant::now();
        }
        let told = HINT.lock().unwrap().take();
        if let Some(h) = told.filter(|_| crate::input::mouse_is_captured()) {
            let keys: Vec<String> = h.keys.iter().map(|k| k.to_string()).collect();
            let ms = if keys.is_empty() { 60 } else { 1300 };
            let y = crate::input::place(-pitch, crate::input::REACH.1);
            pitch = 0.0;
            let go = Action::Combo { x: h.turn, y, keys, mouse: String::new(), ms };
            state.push_log("step", format!("[3D] 🗣️ مثل ما قلت لي: {}", go.summary())).await;
            (blocked, before_walk, acted, broke) = (0, None, false, None);
            let st = state.clone();
            let Ok(c) = tokio::task::spawn_blocking(move || {
                if window.is_none_or(crate::uia::is_in_front) {
                    let profile = MotionProfile { is_game: true, urgency: Urgency::Normal, speed, is_precision: false };
                    controller.execute(&go, profile, &st.stop_flag);
                }
                controller
            })
            .await
            else {
                return Some(false);
            };
            controller = c;
            continue;
        }
        let away = window.is_some_and(|w| !crate::uia::is_in_front(w));
        if deadline.is_some_and(|end| Instant::now() >= end) || away || !crate::input::mouse_is_captured() {
            return None;
        }
        if deadline.is_none() && !job.many && Instant::now() > give_up {
            answer(state, lang, format!("ما قدرت أوصل لـ«{}».", job.target), format!("I could not get to the {}.", job.target)).await;
            return Some(false);
        }
        let started = Instant::now();
        let mut prompt = question(&job.target);
        if pixels {
            prompt = prompt.replace(crate::world::GRID, "in pixels of the picture");
        }
        let frame = match tokio::task::spawn_blocking(move || capture_jpeg_with_grid(w, h, q, false, false)).await {
            Ok(Ok(f)) => f,
            _ => return Some(false),
        };
        let bytes = frame.jpeg_bytes.clone();
        let sinking = tokio::task::spawn_blocking(move || {
            image::load_from_memory(&bytes).is_ok_and(|i| crate::world::under_water(&i.to_rgb8()))
        });
        if sinking.await.unwrap_or(false) {
            // Up for air and forward onto the bank; another direction when that did not help
            swims += 1;
            wet = Some(Instant::now());
            (blocked, before_walk, acted) = (0, None, false);
            let x = if swims % 3 == 0 { 950 } else { 500 };
            let y = crate::input::place(-pitch, crate::input::REACH.1);
            pitch = 0.0;
            state.push_log("step", format!("[3D] 🌊 تحت الموية، أسبح لفوق ({swims}).")).await;
            let up = Action::Combo { x, y, keys: vec!["w".into(), "space".into()], mouse: String::new(), ms: 1500 };
            let st = state.clone();
            let Ok(c) = tokio::task::spawn_blocking(move || {
                if window.is_none_or(crate::uia::is_in_front) {
                    let profile = MotionProfile { is_game: true, urgency: Urgency::Normal, speed, is_precision: false };
                    controller.execute(&up, profile, &st.stop_flag);
                }
                controller
            })
            .await
            else {
                return Some(false);
            };
            controller = c;
            continue;
        }
        let afloat = wet.is_some_and(|t| t.elapsed() < Duration::from_secs(4));
        if !afloat {
            swims = 0;
        }
        let ask = async {
            if live {
                state.llama_omni.look(&prompt, &[frame.base64.clone()], None, &schema).await
            } else {
                state.ollama.look(model, &prompt, &frame.base64, &schema, ctx).await
            }
        };
        let seen = tokio::select! {
            r = ask => r.ok().and_then(|v| {
                let v = if pixels { serde_json::from_str(&crate::px::to_grid(&v.to_string(), (w, h))).ok()? } else { v };
                read_answer(&v, lfm)
            }),
            _ = wait_cancelled(state, my_gen) => return Some(false),
        };
        let seen = seen.filter(|b| crate::world::plausible(job, *b));
        let look_ms = started.elapsed().as_millis();
        if let Some(old) = before_walk.take() {
            // The same thing at the same size after walking: something is in the way
            let stuck = seen.is_some_and(|b| {
                let (was, now) = (old[2] - old[0], b[2] - b[0]);
                (now - was).abs() * 100 <= was.max(20) * 8 && ((old[0] + old[2]) - (b[0] + b[2])).abs() < 160
            });
            blocked = if stuck { blocked + 1 } else { 0 };
        }
        // Gone from the middle after the work on it: this one is finished
        let worked = acted;
        // Trees stand close together: another one in the middle does not mean that this one is still whole, and one that
        // is no longer seen is not broken for that
        let still = match broke.take() {
            Some(change) if job.vanishes => change < crate::world::BROKE,
            _ => seen.is_some_and(|b| matches!(next_move(job, b, 0), Move::Act { x, .. } if (x - 500).abs() < 150)),
        };
        if worked && job.vanishes && still {
            misses += 1;
        }
        if worked && !(job.vanishes && still) {
            done += 1;
            misses = 0;
            if !job.many && deadline.is_none() {
                answer(state, lang, "تم، خلصتها.".into(), "Done.".into()).await;
                return Some(true);
            }
        }
        acted = false;
        let combo = |x, y, keys: &[&str], mouse: &str, ms| Action::Combo {
            x,
            y,
            keys: keys.iter().map(|k| k.to_string()).collect(),
            mouse: mouse.into(),
            ms,
        };
        let mut moves = match seen {
            None => {
                unseen += 1;
                blocked = 0;
                // Look all around, then try from another place
                if unseen % 6 == 0 {
                    vec![combo(500, 500, &["w"], "", 2000)]
                } else {
                    vec![combo(980, 500, &[], "", 60)]
                }
            }
            Some(b) => {
                unseen = 0;
                match next_move(job, b, blocked) {
                    Move::Turn { x, y } => vec![combo(x, y, &[], "", 60)],
                    Move::Walk { x, y, ms, jump } => {
                        before_walk = Some(b);
                        match blocked {
                            // Something stands in the way: around it, a little further each time
                            2.. if blocked % 2 == 0 => {
                                // The other side when the first one did not help, and jumping along the way
                                let side = if blocked % 4 == 2 { "d" } else { "a" };
                                vec![combo(500, 500, &[side, "w", "space"], "", 500 + 250 * blocked.min(6) as u64)]
                            }
                            _ => vec![combo(x, y, if jump { &["w", "space"] } else { &["w"] }, "", ms)],
                        }
                    }
                    // Hit without effect: still out of reach, so step closer first
                    Move::Act { x, .. } if worked && misses > 0 => {
                        vec![combo(x, 500, &["w"], "", 350)]
                    }
                    Move::Act { x, y } => {
                        acted = true;
                        if job.mouse.is_empty() && job.keys.is_empty() {
                            vec![combo(x, y, &["w"], "", 300)]
                        } else {
                            let work = Action::Combo { x: 500, y: 500, keys: job.keys.clone(), mouse: job.mouse.clone(), ms: job.ms };
                            vec![combo(x, y, &[], "", 60), work]
                        }
                    }
                }
            }
        };
        // What a broken block drops lies where it stood
        if worked && !still && job.vanishes && job.mouse == "left" {
            moves.insert(0, combo(500, 500, &["w"], "", 550));
            before_walk = None;
        }
        for m in moves.iter_mut() {
            if let Action::Combo { y, keys, mouse, .. } = m {
                // The hit itself follows a turn and must not move the camera
                if mouse.is_empty() || *y != 500 {
                    *y = crate::world::keep_level(job, *y, pitch, !keys.is_empty() || seen.is_none());
                }
                pitch += crate::input::angle(*y, crate::input::REACH.1);
            }
        }
        // Only just out of the water: whoever stops jumping sinks again
        if afloat {
            for m in moves.iter_mut() {
                if let Action::Combo { keys, mouse, ms, .. } = m {
                    if mouse.is_empty() && !keys.iter().any(|k| k == "space") {
                        keys.push("space".into());
                        *ms = (*ms).max(300);
                    }
                }
            }
        }
        // Small errors add up: start from the horizon again
        let relevel = unseen > 0 && unseen % 6 == 0;
        if relevel {
            pitch = 0.0;
        }
        let label = moves.iter().map(|m| m.summary()).collect::<Vec<_>>().join(", ");
        state.push_log("step", format!("[3D] {} seen={seen:?} look={look_ms}ms blocked={blocked} done={done}: {label}", job.target)).await;
        if let (Some(end), Some(Action::Combo { ms, .. })) = (deadline, moves.last_mut()) {
            *ms = (*ms).min(end.saturating_duration_since(Instant::now()).as_millis() as u64);
        }
        let st = state.clone();
        let checks = acted && job.vanishes;
        let Ok((c, change)) = tokio::task::spawn_blocking(move || {
            if relevel {
                crate::input::level_camera();
            }
            let picture = || {
                std::thread::sleep(Duration::from_millis(120));
                let f = capture_jpeg_with_grid(1280, 720, 85, false, false).ok()?;
                Some(image::load_from_memory(&f.jpeg_bytes).ok()?.to_rgb8())
            };
            let mut change = None;
            for m in &moves {
                if window.is_some_and(|w| !crate::uia::is_in_front(w)) {
                    break;
                }
                let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed, is_precision: false };
                let hits = checks && matches!(m, Action::Combo { mouse, .. } if mouse == "left");
                let before = if hits { picture() } else { None };
                controller.execute(m, profile, &st.stop_flag);
                if let (Some(a), Some(b)) = (before, if hits { picture() } else { None }) {
                    change = Some(crate::world::hit_change(&a, &b));
                }
            }
            // The picture must show the end of the move
            std::thread::sleep(Duration::from_millis(60));
            (controller, change)
        })
        .await
        else {
            return Some(false);
        };
        controller = c;
        if let Some(change) = change {
            broke = Some(change);
            state.push_log("info", format!("🪓 تغيّر مكان الضربة {change}%: {}", if change >= crate::world::BROKE { "انكسر" } else { "ما انكسر" })).await;
        }
    }
}

async fn show_plan(state: &AppState, steps: &[Step], current: usize) {
    // The list of jobs stays on the screen, not the steps of one of them
    if steps.len() < 2 || asks_later(state) {
        return;
    }
    state.inner.write().await.plan_steps = steps
        .iter()
        .enumerate()
        .map(|(i, s)| PlanStep {
            title: s.text.clone(),
            status: if i < current { "done" } else if i == current { "in_progress" } else { "pending" }.to_string(),
        })
        .collect();
}

/// Runs the steps of a long command one after another and stops at the first that fails.
async fn run_plan(state: &Arc<AppState>, my_gen: u64, steps: Vec<Step>) -> bool {
    state.long_gen.store(my_gen, Ordering::SeqCst);
    let lang = state.language().await;
    let n = steps.len();
    if n > 1 {
        state.push_log("info", format!("📋 قسمت الأمر إلى {n} خطوات.")).await;
    }
    let mut finished: Vec<String> = Vec::new();
    let mut missed: Vec<String> = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        show_plan(state, &steps, i).await;
        if n > 1 {
            state.push_log("info", format!("➡️ خطوة {} من {n}: {}", i + 1, step.text)).await;
        }
        let before = front_window();
        let ok = run_step(state, my_gen, step, finished.join("; ")).await;
        if is_cancelled(state, my_gen) {
            return false;
        }
        // A window that stays open does not keep the folder after it from being opened
        let closes = crate::intent::words(&step.text).first().is_some_and(|w| matches!(w.norm.as_str(), "close" | "minimize" | "سكر" | "قفل" | "اقفل" | "اغلق" | "صغر"));
        if !ok && n > 1 && closes && !step.game {
            state.step_failed.store(false, Ordering::Relaxed);
            state.push_log("warn", format!("⚠️ «{}» ما ضبطت، أكمل الباقي.", step.text)).await;
            missed.push(step.text.clone());
            continue;
        }
        if !ok {
            if n > 1 {
                let ar = format!("وقفت عند الخطوة {} من {n}: {}", i + 1, step.text);
                let en = format!("I stopped at step {} of {n}: {}", i + 1, step.text);
                let why = state.inner.read().await.last_reply.clone();
                note_did(&format!("{en}, because: {why}"));
                let (ar, en) = if why.trim().is_empty() { (ar, en) } else { (format!("{ar}. {why}"), format!("{en}. {why}")) };
                answer(state, lang, ar, en).await;
            }
            return false;
        }
        finished.push(step.text.clone());
        if i + 1 < n && step.wait.is_none() {
            // The next step needs the program or page this one opened
            if opens_one_thing(&step.text) {
                for _ in 0..40 {
                    if front_window() != before || is_cancelled(state, my_gen) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            settle(state, my_gen, wait_after(&step.text)).await;
        }
    }
    show_plan(state, &steps, n).await;
    // "All steps are done" was said although nothing had been searched for
    let last = steps.last().map_or("", |s| s.text.as_str());
    if n > 1 && !asks_later(state) && !has_question(state) && crate::intent::words(last).iter().any(|w| matches!(w.norm.as_str(), "search" | "ابحث" | "play" | "شغل")) {
        if still_missing(state, my_gen, last).await.is_some() {
            state.step_failed.store(true, Ordering::Relaxed);
            note_did(&format!("the last step did not work: {last}"));
            answer(state, lang, format!("سويت الخطوات، بس ما أشوف إن الأخيرة ضبطت: {last}"), format!("I did the steps, but the last one does not look done: {last}")).await;
            return false;
        }
    }
    if is_cancelled(state, my_gen) {
        return false;
    }
    if !missed.is_empty() {
        state.step_failed.store(true, Ordering::Relaxed);
        let left = missed.join(", ");
        note_did(&format!("this did not work: {left}"));
        let (ar, en) = if finished.is_empty() {
            (format!("ما ضبطت: {left}."), format!("I could not do this: {left}."))
        } else {
            (format!("سويت الباقي، بس ما ضبطت: {left}."), format!("I did the rest, but not this: {left}."))
        };
        answer(state, lang, ar, en).await;
        return false;
    }
    if n > 1 {
        answer(state, lang, format!("خلصت كل الخطوات ({n})."), format!("All {n} steps are done.")).await;
    }
    true
}

/// How often step `i` is to be done. The model writes a step once, and the number that was said got lost.
fn rounds_said(goal: &str, acts: &[crate::brain::Act], i: usize) -> u32 {
    let what = acts[i].what.as_str();
    // These have their own number, or mean nothing done twice
    if what.starts_with("scroll_") || what.starts_with("skip_") || matches!(what, "talk" | "screen" | "look_up" | "wait" | "find_file" | "play_game" | "type" | "open_app" | "open_site" | "search_google" | "search_youtube") {
        return 1;
    }
    // The model already wrote it out
    if acts.iter().filter(|a| **a == acts[i]).count() > 1 {
        return 1;
    }
    let said = if acts.len() == 1 {
        crate::seek::times(goal).or_else(|| crate::seek::tabs(goal).filter(|_| matches!(what, "new_tab" | "close_tab")))
    } else {
        // Which of the steps it belongs to is only sure when the sentence has as many parts
        let parts = plan(goal);
        (parts.len() == acts.len()).then(|| parts[i].times).flatten()
    };
    said.unwrap_or(1).clamp(1, 50)
}

/// How long a step may keep the next one waiting. A playing video never stands still, so it was always 5 seconds.
fn wait_after(step: &str) -> Duration {
    let keys = fast_command(step, "").is_some_and(|f| f.verify_title.is_none() && repeated(&f.actions, 1).is_some());
    Duration::from_millis(if keys || crate::seek::parse(step).is_some() || crate::system::parse(step).is_some() { 150 } else { 5000 })
}

/// Sleeps, but wakes up as soon as the task is stopped.
async fn pause(state: &AppState, my_gen: u64, d: Duration) {
    tokio::select! {
        _ = tokio::time::sleep(d) => {}
        _ = wait_cancelled(state, my_gen) => {}
    }
}

/// One step, repeated as often as it asks for. `false` when it failed or was stopped.
async fn run_step(state: &Arc<AppState>, my_gen: u64, step: &Step, done_before: String) -> bool {
    if let Some(d) = step.wait {
        state.push_log("info", format!("⏱️ أنتظر {} ثانية.", d.as_secs())).await;
        pause(state, my_gen, d).await;
        return !is_cancelled(state, my_gen);
    }
    if !step.game && step.times.is_none() && step.every.is_none() {
        if let Some(folder) = crate::files::folder_to_open(&step.text) {
            return open_folder(state, folder).await && !is_cancelled(state, my_gen);
        }
        if let Some(ok) = run_words(state, my_gen, &step.text, step.total).await {
            return ok && !is_cancelled(state, my_gen);
        }
    }
    if let (Some(n), false, None, None, false) = (step.times, step.game, step.every, step.total, step.hold) {
        if let Some(ok) = run_quick(state, my_gen, &step.text, n).await {
            return ok && !is_cancelled(state, my_gen);
        }
    }
    let started = Instant::now();
    let deadline = step.total.map(|d| started + d);
    let mode = if step.game { AgentMode::Game } else { AgentMode::Desktop };
    let ctx = TaskCtx { deadline, chain: Some(done_before) };
    if step.game {
        state.push_log("info", "🎮 ألعب لين توقفني (F9 أو قل «وقف»).").await;
        return run_single_task(state, my_gen, mode, &step.text, None, ctx).await;
    }
    let (mut pass, mut failed) = (0u32, 0u32);
    let counted = step.times.filter(|n| *n > 1 && step.every.is_none() && step.total.is_none() && !step.hold);
    if counted.is_some() {
        crate::input::watch_presses();
    }
    loop {
        pass += 1;
        let at = Instant::now();
        state.step_failed.store(false, Ordering::Relaxed);
        let ok = run_single_task(state, my_gen, mode, &step.text, None, ctx.clone()).await
            && !state.step_failed.load(Ordering::Relaxed);
        if is_cancelled(state, my_gen) {
            return false;
        }
        if step.hold {
            if let Some(end) = deadline.filter(|_| ok) {
                pause(state, my_gen, end.saturating_duration_since(Instant::now())).await;
            }
            return ok && !is_cancelled(state, my_gen);
        }
        if !step.repeats() {
            return ok;
        }
        // It took one press: the other rounds are the same press, without asking the model again each time
        if let (Some(n), 1) = (counted, pass) {
            let seen = crate::input::presses_seen();
            if ok && !has_question(state) {
                if let Some(ok) = press_again(state, my_gen, &seen, n - 1).await {
                    state.push_log("info", format!("🔂 تكرر الأمر {n} مرة.")).await;
                    return ok;
                }
            }
        }
        failed = if ok { 0 } else { failed + 1 };
        if failed >= 3 {
            return false;
        }
        if step.times.is_some_and(|n| pass >= n) {
            break;
        }
        // Without an end the user needs time to see each round and stop it; a number of times is just done
        let gap = step.every.unwrap_or(Duration::from_millis(if step.times.is_some() { 150 } else { 1200 }));
        let next = if step.every.is_some() { at + gap } else { Instant::now() + gap };
        if deadline.is_some_and(|end| next >= end) {
            if let Some(end) = deadline {
                pause(state, my_gen, end.saturating_duration_since(Instant::now())).await;
            }
            break;
        }
        pause(state, my_gen, next.saturating_duration_since(Instant::now())).await;
        if is_cancelled(state, my_gen) {
            return false;
        }
    }
    state.push_log("info", format!("🔂 تكرر الأمر {pass} مرة.")).await;
    !is_cancelled(state, my_gen)
}

/// The model for this task. "Play the game" said in desktop mode uses the game model.
fn model_for(g: &InnerState, mode: AgentMode) -> String {
    let game = mode == AgentMode::Game && g.mode != AgentMode::Game && !g.user_override_model;
    if game && g.available_models.contains(&g.game_model) {
        g.game_model.clone()
    } else {
        g.model.clone()
    }
}

async fn run_single_task(
    state: &Arc<AppState>,
    my_gen: u64,
    mode: AgentMode,
    goal: &str,
    mut pending_audio_wav: Option<Vec<u8>>,
    ctx: TaskCtx,
) -> bool {
    let free = mode == AgentMode::Desktop && crate::ollama::is_free();
    // "What is on my screen?" must be answered; in desktop mode the model starts clicking instead
    let mode = if mode == AgentMode::Desktop && !free && pending_audio_wav.is_none() && is_question(goal) {
        AgentMode::Ask
    } else {
        mode
    };
    let max_steps = match mode {
        AgentMode::Ask => 1,
        AgentMode::Desktop if free => state.config.max_steps_per_task.clamp(1, 12),
        // The small live model wanders off after a few steps, clicking things nobody asked for
        AgentMode::Desktop if state.live_acts() => {
            let limit = if needs_plan(goal) { 14 } else { 7 };
            state.config.max_steps_per_task.clamp(1, limit)
        }
        // One simple request that is not reached in a few steps only ends in random clicks
        AgentMode::Desktop => {
            let limit = if opens_one_thing(goal) { 6 } else if needs_plan(goal) { 40 } else { 15 };
            state.config.max_steps_per_task.clamp(1, limit)
        }
        AgentMode::Game => usize::MAX, // until F9, "stop" or a new command
    };

    let step_delay_ms = match mode {
        AgentMode::Game => state.config.game_step_delay_ms,
        _ => state.config.desktop_step_delay_ms,
    };

    let initial_virtual = state.ai_cursor.is_enabled() && mode != AgentMode::Game;
    let (init_model, init_lang) = {
        let guard = state.inner.read().await;
        (model_for(&guard, mode), guard.language)
    };
    let goal_urgency = detect_goal_urgency(goal);
    let desktop = mode == AgentMode::Desktop;
    let search = if desktop && !free { parse_search(goal) } else { None };
    let mut exec = GuardedExecutor::new(
        InputController::with_cursor(state.ai_cursor.clone(), initial_virtual),
        RepeatGuard::new(desktop, wants_repetition(goal)),
        search.as_ref().map(|s| s.query.clone()),
        if desktop && !free { scroll_direction(goal) } else { None },
    );
    exec.open_files = desktop && !only_selects(goal);
    let mut nudged = false;
    // What was tried and whether it did anything
    let mut trace: Vec<String> = Vec::new();
    let mut history: Vec<String> = Vec::new();
    if let Some(before) = ctx.chain.as_ref().filter(|c| !c.is_empty()) {
        history.push(format!("Earlier, already finished (do NOT repeat): {before}"));
    }

    if desktop && !free && state.config.fast_commands && pending_audio_wav.is_none() {
        match try_direct(state, my_gen, goal, init_lang, goal_urgency, &mut exec, ctx.chain.is_some()).await {
            Direct::Finished(ok) => return ok,
            Direct::Unconfirmed => {
                history.push("Step 0: tried a direct shortcut, result not confirmed".to_string());
            }
            Direct::Missing(name) => {
                say_missing(state, init_lang, &name).await;
                return true;
            }
            Direct::NotHandled if crate::intent::unknown_word(goal) => {
                ask_to_teach(state, goal).await;
                return false;
            }
            Direct::NotHandled => {}
        }
    }

    // Looking for a button, the model sometimes opened another video instead
    if desktop && !free && pending_audio_wav.is_none() && crate::page::names_button(goal) {
        let windows = read_windows_within(2, Duration::from_millis(600), Duration::from_millis(1500)).await;
        exec.avoid = windows.iter().flat_map(|w| crate::target::videos_and_shorts(&w.items)).map(|i| i.rect).collect();
    }

    // Ensure only the active model is resident in VRAM/RAM before running

    // The size every other request has: with its own one Ollama loaded the model again, and once more for the next request
    let plan_ctx = {
        let size = state.ctx_beside_live(state.inner.read().await.kv_cache_tokens);
        if size == 0 { 4096 } else { size.clamp(2048, 16384) }
    };
    let use_llama_rt = state.live_acts() || (pending_audio_wav.is_some() && state.llama_mode_flag.load(Ordering::Relaxed));
    if !use_llama_rt {
        let _ = state.ollama.unload_all_except(Some(&init_model)).await;
    }

    let no_model = {
        let guard = state.inner.read().await;
        guard.ollama_ok && guard.available_models.is_empty()
    };
    if no_model && !use_llama_rt {
        let msg = match init_lang {
            Language::Ar => "ما فيه موديل محمّل. افتح صفحة الموديلات في SkyRust وحمّل واحد.",
            Language::En => "No model is installed. Open the Models page in SkyRust and download one.",
        };
        state.push_log("warn", msg).await;
        state.inner.write().await.last_reply = msg.to_string();
        state.present_reply(msg, init_lang).await;
        return false;
    }

    // Parallel Task Planning (Skydive-style): plan sub-steps in the background while Step 1 starts immediately!
    let memory_ctx = state.recall(goal, mode).await;
    if mode == AgentMode::Desktop && !free && !use_llama_rt && ctx.chain.is_none() {
        let st_plan = state.clone();
        let plan_model = init_model.clone();
        let plan_goal = goal.to_string();
        let plan_mem = memory_ctx.clone();
        tokio::spawn(async move {
            let steps_list = st_plan
                .ollama
                .plan_task(&plan_model, init_lang, &plan_goal, &plan_mem, plan_ctx)
                .await
                .unwrap_or_else(|_| vec![plan_goal.clone()]);
            if st_plan.task_gen.load(Ordering::SeqCst) != my_gen {
                return;
            }
            let plan_steps: Vec<PlanStep> = steps_list
                .into_iter()
                .enumerate()
                .map(|(idx, title)| PlanStep {
                    title,
                    status: if idx == 0 {
                        "in_progress".to_string()
                    } else {
                        "pending".to_string()
                    },
                })
                .collect();
            let count = plan_steps.len();
            st_plan.inner.write().await.plan_steps = plan_steps;
            if count > 1 {
                st_plan
                    .push_log("info", format!("📋 تم تقسيم المهمة إلى {count} خطوات مرتّبة (بالتوازي)."))
                    .await;
            }
        });
    }

    // Enable continuous background vision capture for instant ~0ms frame grabs
    let (init_w, init_h, init_q) = state.capture_params(mode).await;
    state.live_vision.configure(
        mode != AgentMode::Ask,
        init_w,
        init_h,
        init_q,
        mode == AgentMode::Game,
        false,
    );

    let mut completed_cleanly = false;
    // Told from the very first step: the model otherwise tends to click the box and stop there
    let mut warning: Option<String> = search.as_ref().map(|s| search_note(&s.query));
    let mut blocked_streak = 0u32;
    let mut no_effect_streak = 0u32;
    let mut empty_action_streak: u32 = 0;
    let mut model_errors = 0u32;
    let mut last_signature: Option<Vec<u8>> = None;
    let mut game_idle = 0u32;
    // Steering moves in a row that did nothing
    let (mut steered, mut dead_steering, mut steering_works) = (false, 0u32, false);
    let mut acted_at: Option<Instant> = None;
    let mut last_actions: Vec<Action> = Vec::new();
    crate::ollama::set_game_goal(goal);
    crate::ollama::ban_in_game(None);
    crate::ollama::set_game_heat(0);
    let mut stubborn = 0u32;
    let mut menu_tries = 0u32;
    let (mut same_move, mut same_count): (Option<Action>, u32) = (None, 0);
    let _view = (mode == AgentMode::Game).then_some(crate::games::ViewGuard);
    let mut looked_for_game: Option<Instant> = None;
    let (mut game_name, mut game) = (String::new(), crate::games::Game::default());
    let mut dead_since: Vec<(Instant, (i32, i32))> = Vec::new();
    let game_started = Instant::now();
    let mut last_spoken = String::new();
    const VOICE_PLACEHOLDER: &str = "Follow the user's spoken audio command.";
    let mut active_goal = goal.to_string();

    'steps: for step in 1..=max_steps {
        if state.stop_flag.load(Ordering::Relaxed)
            || state.task_gen.load(Ordering::SeqCst) != my_gen
        {
            break;
        }

        if ctx.deadline.is_some_and(|end| Instant::now() >= end) {
            completed_cleanly = true;
            let min = (game_started.elapsed().as_secs_f32() / 60.0).max(0.1);
            let (ar, en) = (format!("خلص الوقت، لعبت {min:.1} دقيقة."), format!("Time is up, I played for {min:.1} minutes."));
            answer(state, init_lang, ar, en).await;
            break;
        }

        if mode == AgentMode::Desktop
            && state.config.enable_failsafe_corner
            && is_mouse_in_failsafe_corner()
        {
            exec.controller.release_all_keys();
            state
                .emergency_stop("تحرك الماوس إلى الزاوية العلوية اليسرى (أمان)")
                .await;
            return false;
        }

        let step_start = Instant::now();
        // Read resolution & FPS settings live on each step so UI changes apply immediately
        let (target_w, target_h, quality) = state.capture_params(mode).await;
        let (target_fps, req_frames, step_model) = {
            let guard = state.inner.read().await;
            (
                guard.target_fps.clamp(0.2, 60.0),
                guard.frames_per_step.clamp(1, 6),
                model_for(&guard, mode),
            )
        };
        let omni_video = is_omni_video_model(&step_model) && mode != AgentMode::Ask;
        let burst_count = if mode == AgentMode::Ask {
            1
        } else if omni_video {
            req_frames.clamp(2, 6)
        } else {
            req_frames
        };
        let burst_interval_ms = (1000.0 / target_fps).clamp(16.0, 800.0) as u64;
        // Allow for timer jitter, otherwise every second frame is skipped at high rates
        let clip_gap_ms = (1000.0 / target_fps * 0.9).clamp(14.0, 500.0) as u128;
        state.live_vision.set_fps(target_fps);

        if step == 1 && omni_video {
            state
                .push_log(
                    "info",
                    format!("🎬 وضع بث الفيديو المباشر ({target_fps:.0} FPS / {burst_count} إطار) مفعّل للموديل {step_model}"),
                )
                .await;
        }

        // Keep background live vision buffer aligned with live resolution settings
        // The game was minimised or the user went to another window: keys would land there
        if let Some(w) = exec.only_window.filter(|w| mode == AgentMode::Game && !crate::uia::is_in_front(*w)) {
            exec.controller.release_all_keys();
            state.push_log("info", "⏸️ اللعبة مو قدامي، أنتظر لين ترجع لها.").await;
            while crate::uia::window_exists(w) && !crate::uia::is_in_front(w) {
                if is_cancelled(state, my_gen) {
                    break 'steps;
                }
                if ctx.deadline.is_some_and(|end| Instant::now() >= end) {
                    continue 'steps;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            exec.only_window = None;
            (looked_for_game, last_signature, acted_at) = (None, None, None);
            tokio::time::sleep(Duration::from_millis(400)).await;
            continue;
        }
        if mode == AgentMode::Game && exec.only_window.is_none() {
            exec.only_window = tokio::task::spawn_blocking(front_window).await.ok().flatten().map(|w| w.0);
        }
        if mode == AgentMode::Game && looked_for_game.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            let first = looked_for_game.is_none() || game_name.is_empty();
            looked_for_game = Some(Instant::now());
            let look = tokio::task::spawn_blocking(move || crate::uia::game_page(first));
            // The browser answers the first question slowly, and a click before that hits another game
            let patience = Duration::from_millis(if step > 1 { 1500 } else { 4000 });
            let mut page = tokio::time::timeout(patience, look).await.ok().and_then(|r| r.ok()).flatten();
            // While a game loads, the only things to click would be adverts and other games
            for _ in 0..5 {
                if step > 1 || is_cancelled(state, my_gen) || matches!(&page, Some((_, Some(_), _))) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(600)).await;
                let look = tokio::task::spawn_blocking(|| crate::uia::game_page(true));
                page = tokio::time::timeout(Duration::from_millis(1500), look).await.ok().and_then(|r| r.ok()).flatten();
            }
            let (title, area, mut text) = page.unwrap_or_default();
            let name = if area.is_some() { crate::games::name_of(&title) } else { String::new() };
            if area.is_none() && !game_name.is_empty() && crate::games::name_of(&title) == game_name && crate::uia::front_is_browser() {
                state.push_log("info", "🎮 الصفحة نزلت عن اللعبة، أرجع لها.").await;
                let st = state.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let up = Action::Hotkey { keys: vec!["ctrl".into(), "home".into()] };
                    let profile = MotionProfile { is_game: true, urgency: Urgency::Normal, speed: Default::default(), is_precision: false };
                    InputController::new().execute(&up, profile, &st.stop_flag);
                })
                .await;
                tokio::time::sleep(Duration::from_millis(500)).await;
                looked_for_game = None;
                last_signature = None;
                continue;
            }
            if area != crate::games::view() {
                crate::games::set_view(area);
                last_signature = None;
                dead_since.clear();
                if let Some(a) = area {
                    state.push_log("info", format!("🎮 أركز على اللعبة: {name} ({}x{})", a[2] - a[0], a[3] - a[1])).await;
                }
            }
            if !first {
                crate::games::save(&game_name, &game);
            }
            if !name.is_empty() && name != game_name {
                game = crate::games::load(&name);
                game.plays += 1;
                if text.is_empty() {
                    let look = tokio::task::spawn_blocking(|| crate::uia::game_page(true));
                    text = tokio::time::timeout(Duration::from_millis(1500), look).await.ok().and_then(|r| r.ok()).flatten().unwrap_or_default().2;
                }
                if let Some(how) = crate::games::how_to_play(&text) {
                    state.push_log("info", format!("📖 قريت طريقة اللعب: {how}")).await;
                    game.how = how;
                }
                crate::games::save(&name, &game);
                game_name = name;
            }
        }
        // The cross at the pointer covers small games and looks like a piece on the board
        let draw_cursor = mode == AgentMode::Game && crate::games::view().is_none();
        // Models point better without a coordinate ruler drawn over the picture (measured)
        let draw_grid = false;
        state.live_vision.configure(
            mode != AgentMode::Ask,
            target_w,
            target_h,
            quality,
            draw_cursor,
            draw_grid,
        );

        // In a game the picture must already show the last move
        if let Some(t) = acted_at.take() {
            let feed = state.live_vision.clone();
            let _ = tokio::task::spawn_blocking(move || feed.wait_newer_than(t + Duration::from_millis(30))).await;
        }
        // 1. Screen capture: prefer rolling clip from LiveFrameBuffer (~0ms wait!)
        let mut frames_b64: Vec<String> = Vec::with_capacity(burst_count);
        let mut last_frame = None;
        if (omni_video || burst_count > 1) && mode != AgentMode::Ask {
            let clip = state
                .live_vision
                .recent_clip(burst_count, clip_gap_ms, crate::screen::CLIP_MAX_AGE_MS, target_w, target_h);
            if let Some(newest) = clip.last() {
                if newest.captured_at.elapsed().as_millis() <= 250 {
                    for mut f in clip {
                        f.capture_ms = 0;
                        frames_b64.push(f.base64.clone());
                        last_frame = Some(f);
                    }
                }
            }
        }
        if frames_b64.is_empty() {
            for f_idx in 0..burst_count {
                if state.stop_flag.load(Ordering::Relaxed)
                    || state.task_gen.load(Ordering::SeqCst) != my_gen
                {
                    break;
                }
                let cached = if f_idx == 0 && mode != AgentMode::Ask {
                    state.live_vision.latest_fresh(180, target_w, target_h)
                } else {
                    None
                };
                let f = if let Some(mut cf) = cached {
                    cf.capture_ms = 0; // grabbed instantly from live background feed!
                    cf
                } else {
                    match tokio::task::spawn_blocking(move || {
                        capture_jpeg_with_grid(target_w, target_h, quality, draw_cursor, draw_grid)
                    })
                    .await
                    {
                        Ok(Ok(f)) => f,
                        Ok(Err(e)) => {
                            state
                                .push_log("error", format!("خطأ في التقاط الشاشة: {e}"))
                                .await;
                            state.live_vision.configure(false, target_w, target_h, quality, false, false);
                            return false;
                        }
                        Err(e) => {
                            state
                                .push_log("error", format!("خطأ داخلي في الالتقاط: {e}"))
                                .await;
                            state.live_vision.configure(false, target_w, target_h, quality, false, false);
                            return false;
                        }
                    }
                };
                frames_b64.push(f.base64.clone());
                last_frame = Some(f);
                if f_idx + 1 < burst_count {
                    tokio::time::sleep(Duration::from_millis(burst_interval_ms)).await;
                }
            }
        }
        let frame = match last_frame {
            Some(f) => f,
            None => break,
        };

        if let (AgentMode::Desktop, [only]) = (mode, frames_b64.as_mut_slice()) {
            if let Some(known) = studied(&frame, false).filter(|_| crate::fit::clicks(&step_model) != crate::fit::Keeps::No) {
                *only = known;
            }
        }

        exec.guard.begin_step(step);

        // While playing, tell the model whether its last move did anything
        if mode == AgentMode::Game {
            if let (Some(before), Some(last)) = (&last_signature, history.last_mut()) {
                let change = changed_percent(before, &frame.signature);
                let moved = change >= 0.1;
                game.record(&last_actions, moved);
                // Glowing boards and confetti always move a little: the same move over and over with
                // hardly any change counts as one that does nothing
                let same = match (last_actions.as_slice(), &same_move) {
                    ([Action::Click { x, y }], Some(Action::Click { x: a, y: b })) => (x - a).abs() <= 25 && (y - b).abs() <= 25,
                    ([Action::KeyHold { key, .. }], Some(Action::KeyHold { key: k, .. })) => key == k,
                    _ => false,
                };
                same_count = if same && change < 4.0 { same_count + 1 } else { 0 };
                same_move = last_actions.first().cloned();
                let limit = if matches!(same_move, Some(Action::Click { .. })) { 1 } else { 3 };
                let futile = same_count >= limit;
                if futile {
                    same_count = 0;
                    if matches!(same_move, Some(Action::KeyHold { .. })) {
                        warning = Some("WARNING: this key does nothing any more. The level is probably over: click the Next, Continue, Retry or Play button.".to_string());
                    }
                }
                let moved = moved && !futile;
                // Another screen or level: every place may work again
                if change > 25.0 {
                    dead_since.clear();
                } else if let (false, [Action::Click { x, y }]) = (moved, last_actions.as_slice()) {
                    dead_since.push((Instant::now(), (*x, *y)));
                }
                last.push_str(if moved { " -> screen changed" } else { " -> NO visible change" });
                game_idle = if moved { 0 } else { game_idle + 1 };
                if steered {
                    steering_works |= moved;
                    dead_steering = if moved { 0 } else { dead_steering + 1 };
                }
                // Small models repeat a blocked move forever: take it away until something changes
                if moved {
                    crate::ollama::ban_in_game(None);
                } else {
                    crate::ollama::ban_in_game(Some(&last_actions));
                }
                if game_idle > 0 && game_idle % 2 == 0 && press_start_button(state, my_gen).await {
                    history.push("Clicked the start button".to_string());
                    crate::ollama::ban_in_game(None);
                    dead_steering = 0;
                    game_idle = 0;
                    last_signature = None;
                    acted_at = Some(Instant::now());
                    continue;
                }
                if dead_steering >= 2 && !steering_works {
                    crate::ollama::ban_in_game(None);
                    dead_steering = 0;
                    exec.other_move_keys = !exec.other_move_keys;
                    state.push_log("info", "🎮 اللعبة ما تستجيب لأزرار الحركة، أجرب الثانية (WASD / الأسهم).").await;
                }
            }
            last_signature = Some(frame.signature.clone());
            if game_idle >= 3 {
                game_idle = 0;
                warning = Some(
                    "WARNING: the game did not react to your last moves. Do something else now: click a Start, Play, Continue or Restart button if one is visible, otherwise click the middle of the game to focus it, or use other keys."
                        .to_string(),
                );
            }
        }
        {
            let mut guard = state.inner.write().await;
            guard.latest_jpeg = frame.jpeg_bytes.clone();
            guard.telemetry.capture_ms = frame.capture_ms;
        }

        // 2. Ask Ollama VLM
        let (model, lang, cursor_speed, current_substep) = {
            let guard = state.inner.read().await;
            let sub = guard
                .plan_steps
                .iter()
                .find(|s| s.status == "in_progress")
                .map(|s| s.title.clone());
            (model_for(&guard, mode), guard.language, guard.cursor_speed, sub)
        };
        let mut memory_ctx = state.recall(&active_goal, mode).await;
        if free {
            let did = done_lately(2);
            if !did.is_empty() {
                memory_ctx.push_str(&format!("\nWhat you did for the requests before this one:\n{did}"));
            }
            let talk = state.talk.lock().unwrap();
            let said = crate::history::talk(talk.iter().filter(|t| t.0.elapsed() < Duration::from_secs(15 * 60)).map(|t| (t.1.as_str(), t.2.as_str())), 6);
            if !said.is_empty() {
                memory_ctx.push_str(&format!("\nThe conversation until now, oldest first:\n{said}"));
            }
        }
        if mode == AgentMode::Game {
            dead_since.retain(|d| d.0.elapsed() < Duration::from_secs(12));
            exec.dead_spots = dead_since.iter().map(|d| d.1).collect();
            memory_ctx = format!("{}{memory_ctx}", game.hint());
            if !exec.dead_spots.is_empty() && warning.is_none() {
                let spots: Vec<String> = exec.dead_spots.iter().map(|d| format!("({},{})", d.0, d.1)).collect();
                warning = Some(format!("Clicks at {} do nothing. Click a DIFFERENT place or use a key.", spots.join(" ")));
            }
        }
        // Without a pointer on the screen the game is played through the camera
        let mut world = mode == AgentMode::Game && crate::input::mouse_is_captured();
        // A pause menu or an open chest: the key that opened it also closes it. LFM3 never found "Back to Game"
        if mode == AgentMode::Game
            && !world
            && menu_tries < 2
            && game_name.contains("Minecraft")
            && !crate::uia::front_is_browser()
            && crate::world::parse_job(&active_goal, None).is_some()
        {
            menu_tries += 1;
            state.push_log("step", "🎮 أطلع من القائمة (Esc).").await;
            let st = state.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let profile = MotionProfile { is_game: true, urgency: Urgency::Normal, speed: Default::default(), is_precision: false };
                InputController::new().execute(&Action::KeyPress { key: "escape".into() }, profile, &st.stop_flag);
                std::thread::sleep(Duration::from_millis(500));
            })
            .await;
            world = crate::input::mouse_is_captured();
        }
        if world {
            menu_tries = 0;
            let lesson = if state.use_memory.load(Ordering::Relaxed) { state.memory.read().await.lesson(&active_goal) } else { None };
            if let Some(job) = crate::world::parse_job(&active_goal, lesson.as_ref().map(|l| l.1.as_str())) {
                *PLAYED.lock().unwrap() = Some((Instant::now(), active_goal.clone()));
                if let Some(ok) = play_world(state, my_gen, &job, &model, ctx.deadline).await {
                    completed_cleanly = ok;
                    break 'steps;
                }
                last_signature = None;
                continue;
            }
        }
        crate::ollama::set_game_world(world);
        if world {
            memory_ctx = format!("{}\n{memory_ctx}", crate::ollama::WORLD_HINT);
        }
        let virtual_now = state.ai_cursor.is_enabled() && mode != AgentMode::Game;
        let cursor_norm = if virtual_now {
            state.ai_cursor.position_norm()
        } else {
            (frame.cursor_x_norm, frame.cursor_y_norm)
        };
        // Exact element positions from Windows, so the model does not have to estimate them
        let mut spots: Vec<crate::history::Spot> = Vec::new();
        let mut som_legend: Option<String> = None;
        let elements = if desktop {
            let mut windows =
                read_windows_within(3, Duration::from_millis(300), Duration::from_millis(900))
                    .await
                    .into_iter();
            windows.next().and_then(|mut front| {
                // The PC depends on its Wi-Fi: nothing the model decides may press that switch
                let network = |i: &&crate::uia::UiItem| {
                    let n = i.name.to_lowercase();
                    i.kind == ItemKind::Control && ["wi-fi", "wifi", "airplane mode", "واي فاي", "wi‑fi", "وضع الطيران"].iter().any(|w| n.contains(w))
                };
                exec.avoid.extend(front.items.iter().filter(network).map(|i| i.rect));
                // Set-of-Marks: annotate unlabeled icon controls so the model reads exact centers
                if mode == AgentMode::Desktop
                    && frames_b64.len() == 1
                    && !front.unnamed.is_empty()
                    && (step > 1 || front.items.len() < 8 || studied(&frame, false).is_none())
                {
                    let marked: Vec<_> = front.unnamed.iter().take(18).collect();
                    let rects: Vec<[i32; 4]> = marked.iter().map(|i| i.rect).collect();
                    if let Some((_, b64)) =
                        crate::screen::draw_som_marks(&frame.jpeg_bytes, &rects, frame.monitor, quality)
                    {
                        frames_b64[0] = b64;
                        let parts: Vec<String> = marked
                            .iter()
                            .enumerate()
                            .map(|(idx, i)| {
                                let (cx, cy) = i.center_px();
                                let (nx, ny) =
                                    crate::screen::px_to_norm_in(cx, cy, frame.monitor);
                                let kind_lbl = match i.kind {
                                    ItemKind::Field => "field",
                                    _ => "icon",
                                };
                                format!("#{} {kind_lbl} ({nx},{ny})", idx + 1)
                            })
                            .collect();
                        som_legend = Some(format!(
                            "Unlabeled controls marked with amber numbers on screenshot: {}. Use their exact (x,y) center if clicking them.",
                            parts.join(", ")
                        ));
                    }
                }
                // Desktop icons and files stay reachable beside the front window
                front.items.extend(
                    windows.flat_map(|w| w.items).filter(|i| i.kind == ItemKind::File),
                );
                spots = crate::history::spots_in(&front.items, frame.monitor);
                describe_elements(&active_goal, &front, 40)
            })
        } else {
            None
        };
        let elements = match (elements, som_legend) {
            (Some(e), Some(l)) => Some(format!("{e}\n{l}")),
            (None, Some(l)) => Some(l),
            (e, None) => e,
        };
        // Where the program ends: what lies outside belongs to something else
        let elements = match crate::uia::front_box().filter(|_| desktop) {
            Some((title, [l, t, r, b])) => {
                let edges = format!("The window in front is \"{title:.60}\". It covers x {l} to {r} and y {t} to {b}: click and drag inside it, everything outside belongs to another program.");
                Some(elements.map_or(edges.clone(), |e| format!("{edges}\n{e}")))
            }
            None => elements,
        };
        let notes = match (warning.take(), elements.as_deref()) {
            (Some(w), Some(e)) => Some(format!("{e}\n{w}")),
            (Some(w), None) => Some(w),
            (None, e) => e.map(str::to_string),
        };
        let mut rt_history = history.clone();
        rt_history.extend(elements);
        let step_audio = pending_audio_wav.take();
        let had_audio = step_audio.is_some();
        let kv_cache_tokens = state.ctx_beside_live(state.inner.read().await.kv_cache_tokens);
        let hold_actions = desktop && had_audio && state.config.fast_commands;
        let front_before = if desktop { front_window() } else { None };
        let mut already_executed = false;
        let mut action_ms = 0u128;
        let mut report = ExecReport::default();
        let mut early_barge_break = false;

        let eyes = if desktop && !had_audio && model_errors == 0 && is_single_click(goal) { live_eyes(state).await } else { None };
        let res = 'ask: { if let Some(eyes) = &eyes {
            tokio::select! {
                r = state.ollama.step(
                    eyes, mode, lang, goal, "", None, &history, &frames_b64, cursor_norm, notes.as_deref(), (target_w, target_h), EYES_CTX,
                ) => r,
                _ = wait_cancelled(state, my_gen) => break 'steps,
            }
        } else if use_llama_rt && mode != AgentMode::Ask {
            let (early_tx, mut early_rx) = tokio::sync::mpsc::unbounded_channel::<Action>();
            let early_profile = MotionProfile {
                is_game: mode == AgentMode::Game,
                urgency: goal_urgency.unwrap_or(Urgency::Normal),
                speed: cursor_speed,
                is_precision: false,
            };
            exec.controller.set_virtual_mode(virtual_now);
            let state_for_exec = state.clone();
            let exec_handle = tokio::task::spawn_blocking(move || {
                let mut act_start_opt: Option<Instant> = None;
                while let Some(act) = early_rx.blocking_recv() {
                    if state_for_exec.stop_flag.load(Ordering::Relaxed)
                        || state_for_exec.task_gen.load(Ordering::SeqCst) != my_gen
                    {
                        break;
                    }
                    let _ = act_start_opt.get_or_insert_with(Instant::now);
                    exec.feed(&act, early_profile, &state_for_exec.stop_flag);
                }
                let elapsed = act_start_opt
                    .map(|s| s.elapsed().as_millis())
                    .unwrap_or(0);
                let rep = exec.finish_step();
                (exec, rep, elapsed)
            });

            let llama_res = state
                .llama_omni
                .step_stream(
                    mode,
                    lang,
                    &active_goal,
                    &memory_ctx,
                    &rt_history,
                    &frames_b64,
                    step_audio.as_deref(),
                    cursor_norm,
                    kv_cache_tokens > 0,
                    &state.stop_flag,
                    // A spoken command is first checked against exact targets below
                    (!hold_actions).then_some(&early_tx),
                    (target_w, target_h),
                )
                .await;

            match llama_res {
                Ok((mr, ttft_ms, total_ms, emitted_count)) => {
                    if let Some(q) = crate::page::asked(&mr.thought).filter(|_| hold_actions) {
                        drop(early_tx);
                        (exec, _, _) = exec_handle.await.unwrap();
                        if is_cancelled(state, my_gen) {
                            break 'steps;
                        }
                        state.push_log("user", format!("🗣️ ({total_ms}ms): {q}?")).await;
                        if let Some(what) = crate::page::subject(&q) {
                            state.name_it(&what);
                        }
                        state.live_vision.configure(false, 1280, 720, 85, false, false);
                        return answer_question(state, my_gen, &q).await;
                    }
                    let mut heard = if hold_actions { reported_commands(&mr.thought) } else { Vec::new() };
                    if heard.is_empty() && hold_actions {
                        heard.extend(crate::intent::plain_command(&mr.thought));
                    }
                    if let Some(h) = heard.first_mut() {
                        *h = crate::intent::fix_heard(crate::intent::strip_opening(h));
                    }
                    if !heard.is_empty() {
                        drop(early_tx);
                        (exec, _, _) = exec_handle.await.unwrap();
                        if is_cancelled(state, my_gen) {
                            break 'steps;
                        }
                        // "Press it", heard directly, leans on what was named before too
                        if let Some(meant) = state.resolve_it(&heard[0]) {
                            state.push_log("info", format!("🧠 «{}» تعني: {meant}", heard[0])).await;
                            let named = meant.strip_prefix("click ").filter(|w| w.contains(' ') && crate::page::button(w).is_none());
                            if let Some(what) = named {
                                if let Some(v) = song_on_page(what, false).await {
                                    state.live_vision.configure(false, 1280, 720, 85, false, false);
                                    return open_video(state, my_gen, &v).await;
                                }
                            }
                            heard = vec![meant];
                        } else if matches!(crate::page::refers(&heard[0]), Some(crate::page::It::Press | crate::page::It::Mark)) {
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            answer(state, lang, "وش تقصد بالضبط؟ قل لي اسمه.".into(), "Which one do you mean? Tell me its name.".into()).await;
                            return true;
                        } else if let Some(what) = crate::page::subject(&heard[0]) {
                            state.name_it(&what);
                        }
                        exec.open_files = !heard.iter().any(|h| only_selects(h));
                        active_goal = heard[0].clone();
                        state.inner.write().await.active_goal = heard[0].clone();
                        state
                            .push_log("user", format!("🗣️ ({total_ms}ms): {}", heard[0]))
                            .await;
                        if let Some(ok) = run_words(state, my_gen, &heard[0], None).await {
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            return ok;
                        }
                        if let Some((query, selects)) = crate::intent::parse_line(&heard[0]) {
                            if let Some(ok) = run_line(state, query, selects).await {
                                state.live_vision.configure(false, 1280, 720, 85, false, false);
                                return ok;
                            }
                        }
                        if let Some((what, shape)) = crate::intent::parse_where(&heard[0]) {
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            return run_where(state, my_gen, &what, shape).await;
                        }
                        if is_question(&heard[0]) {
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            return answer_question(state, my_gen, &heard[0]).await;
                        }
                        let steps = plan(&heard[0]);
                        if ctx.chain.is_none() && is_long(&steps) {
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            return run_plan_boxed(state, my_gen, steps).await;
                        }
                        let mut missing = None;
                        for h in &heard {
                            match try_direct(state, my_gen, h, lang, goal_urgency, &mut exec, false).await {
                                Direct::Finished(ok) => {
                                    state.live_vision.configure(false, 1280, 720, 85, false, false);
                                    return ok;
                                }
                                Direct::Unconfirmed => {
                                    missing = None;
                                    break;
                                }
                                Direct::Missing(name) => missing = Some(name),
                                Direct::NotHandled => {}
                            }
                        }
                        if let Some(name) = missing {
                            say_missing(state, lang, &name).await;
                            state.live_vision.configure(false, 1280, 720, 85, false, false);
                            return true;
                        }
                        // Not a known target: the model's own actions run through the normal path
                        break 'ask Ok((mr, total_ms));
                    }
                    for rem in mr.actions.iter().skip(emitted_count) {
                        let _ = early_tx.send(rem.clone());
                    }
                    drop(early_tx);
                    let (returned, rep, ms) = exec_handle.await.unwrap();
                    exec = returned;
                    report = rep;
                    action_ms = ms;
                    already_executed = true;
                    state
                        .push_log(
                            "info",
                            format!("⚡ Llama RT: TTFT {ttft_ms}ms | total {total_ms}ms"),
                        )
                        .await;
                    Ok((mr, total_ms))
                }
                Err(e) => {
                    drop(early_tx);
                    let (returned, _, _) = exec_handle.await.unwrap();
                    exec = returned;
                    if state.stop_flag.load(Ordering::Relaxed)
                        || state.task_gen.load(Ordering::SeqCst) != my_gen
                    {
                        early_barge_break = true;
                    }
                    Err(e)
                }
            }
        } else if use_llama_rt {
            match state
                .llama_omni
                .step_stream(
                    mode,
                    lang,
                    &active_goal,
                    &memory_ctx,
                    &rt_history,
                    &frames_b64,
                    step_audio.as_deref(),
                    cursor_norm,
                    kv_cache_tokens > 0,
                    &state.stop_flag,
                    None,
                    (target_w, target_h),
                )
                .await
            {
                Ok((mr, ttft_ms, total_ms, _)) => {
                    state
                        .push_log(
                            "info",
                            format!("⚡ Llama RT: TTFT {ttft_ms}ms | total {total_ms}ms"),
                        )
                        .await;
                    Ok((mr, total_ms))
                }
                Err(e) => {
                    if state.stop_flag.load(Ordering::Relaxed)
                        || state.task_gen.load(Ordering::SeqCst) != my_gen
                    {
                        early_barge_break = true;
                    }
                    Err(e)
                }
            }
        } else if mode != AgentMode::Ask
            && crate::ollama::detect_model_style(&model) == crate::ollama::ModelStyle::Json
        {
            // Stream Ollama JSON actions early so pointer moves begin before `speak` finishes.
            let (early_tx, mut early_rx) = tokio::sync::mpsc::unbounded_channel::<Action>();
            let early_profile = MotionProfile {
                is_game: mode == AgentMode::Game,
                urgency: goal_urgency.unwrap_or(Urgency::Normal),
                speed: cursor_speed,
                is_precision: false,
            };
            exec.controller.set_virtual_mode(virtual_now);
            let state_for_exec = state.clone();
            let exec_handle = tokio::task::spawn_blocking(move || {
                let mut act_start_opt: Option<Instant> = None;
                while let Some(act) = early_rx.blocking_recv() {
                    if state_for_exec.stop_flag.load(Ordering::Relaxed)
                        || state_for_exec.task_gen.load(Ordering::SeqCst) != my_gen
                    {
                        break;
                    }
                    let _ = act_start_opt.get_or_insert_with(Instant::now);
                    exec.feed(&act, early_profile, &state_for_exec.stop_flag);
                }
                let elapsed = act_start_opt
                    .map(|s| s.elapsed().as_millis())
                    .unwrap_or(0);
                let rep = exec.finish_step();
                (exec, rep, elapsed)
            });

            let ollama_res = tokio::select! {
                r = state.ollama.step_stream(
                    &model,
                    mode,
                    lang,
                    goal,
                    &memory_ctx,
                    current_substep.as_deref(),
                    &history,
                    &frames_b64,
                    cursor_norm,
                    notes.as_deref(),
                    (target_w, target_h),
                    kv_cache_tokens,
                    Some(&early_tx),
                ) => Some(r),
                _ = wait_cancelled(state, my_gen) => None,
            };

            match ollama_res {
                Some(Ok((mr, llm_ms, emitted_count))) => {
                    for rem in mr.actions.iter().skip(emitted_count) {
                        let _ = early_tx.send(rem.clone());
                    }
                    drop(early_tx);
                    let (returned, rep, ms) = exec_handle.await.unwrap();
                    exec = returned;
                    report = rep;
                    action_ms = ms;
                    already_executed = true;
                    if exec.avoided {
                        state.step_failed.store(true, Ordering::Relaxed);
                        let ar = "ما لقيت هذا الزر في الصفحة، فما ضغطت على شي. جرّب تنزل الصفحة أو قل لي جنب وش.";
                        let en = "I can't find that button on the page, so I clicked nothing. Scroll to it or tell me what it is next to.";
                        answer(state, lang, ar.into(), en.into()).await;
                        return true;
                    }
                    Ok((mr, llm_ms))
                }
                Some(Err(e)) => {
                    drop(early_tx);
                    let (returned, rep, ms) = exec_handle.await.unwrap();
                    exec = returned;
                    if rep.summaries.is_empty() {
                        Err(e)
                    } else {
                        // Part of it is done already: asked again as if nothing had happened, it typed the text twice
                        state.push_log("warn", format!("انقطع رد الموديل بعد ما نفذت: {}", rep.summaries.join(", "))).await;
                        report = rep;
                        action_ms = ms;
                        already_executed = true;
                        let mut half = crate::ollama::parse_model_response("{\"thought\":\"\",\"actions\":[]}").unwrap_or_else(|_| unreachable!("an empty answer can be read"));
                        half.raw_json = "{\"actions\":[{\"type\":\"cut off\"}]}".into();
                        Ok((half, ms))
                    }
                }
                None => {
                    drop(early_tx);
                    let (returned, _, _) = exec_handle.await.unwrap();
                    exec = returned;
                    state.tts.drop_live();
                    break 'steps;
                }
            }
        } else {
            if mode == AgentMode::Ask {
                state.reply_aloud();
            }
            // Dropping the request on stop/new command frees the GPU for the next one
            tokio::select! {
                r = state.ollama.step(
                    &model,
                    mode,
                    lang,
                    goal,
                    &memory_ctx,
                    current_substep.as_deref(),
                    &history,
                    &frames_b64,
                    cursor_norm,
                    notes.as_deref(),
                    (target_w, target_h),
                    kv_cache_tokens,
                ) => r,
                _ = wait_cancelled(state, my_gen) => {
                    state.tts.drop_live();
                    break 'steps;
                }
            }
        } };

        if early_barge_break
            || state.stop_flag.load(Ordering::Relaxed)
            || state.task_gen.load(Ordering::SeqCst) != my_gen
        {
            break;
        }

        let (mut model_resp, llm_ms) = match res {
            Ok(pair) => {
                model_errors = 0;
                pair
            }
            // One unreadable answer is no reason to end a game or a longer task
            Err(e) if model_errors < if mode == AgentMode::Game { 8 } else { 1 } && mode != AgentMode::Ask && !had_audio => {
                model_errors += 1;
                state.push_log("warn", format!("رد غير مفهوم من الموديل، أعيد المحاولة: {e}")).await;
                pause(state, my_gen, Duration::from_millis(300 * model_errors as u64)).await;
                continue;
            }
            Err(e) => {
                let eng = if use_llama_rt { "Llama Omni" } else { "Ollama" };
                state
                    .push_log("error", format!("خطأ في التواصل مع {eng}: {e}"))
                    .await;
                state
                    .speak_if_enabled("تعذر الاتصال بموديل الذكاء الاصطناعي.")
                    .await;
                break;
            }
        };

        // The small voice model narrates its next step ("Click the Close button...") as if talking
        // to the user. Only a plain answer to a question, with no action, is really for them.
        let narrates = desktop && !free && use_llama_rt && (step > 1 || proposes_actions(&model_resp.raw_json));
        if narrates || leaks_prompt(&model_resp.speak) {
            model_resp.speak.clear();
        }
        // It decided to talk only: the answer itself comes as in a conversation, where it does not repeat itself
        let only_talks = free && (step == 1 || nudged && step == 2) && model_resp.actions.is_empty() && !proposes_actions(&model_resp.raw_json);
        // "Closing it for you now", and nothing was done: that is no answer to a request for work
        if only_talks && step == 1 && max_steps > 1 {
            nudged = true;
            state.push_log("info", "🔁 قال بيسويها وما أرسل أي حركة، أطلبها منه مرة ثانية.").await;
            history.push("Step 1: you gave NO action, so nothing happened on the computer. Give the actions that do it now.".to_string());
            continue;
        }
        if only_talks {
            model_resp.speak.clear();
            model_resp.done = true;
        }
        if had_audio && active_goal == VOICE_PLACEHOLDER {
            let inferred = if !model_resp.thought.trim().is_empty() {
                model_resp.thought.trim()
            } else {
                model_resp.speak.trim()
            };
            if !inferred.is_empty() {
                let short: String = inferred.chars().take(160).collect();
                active_goal = short.clone();
                state.inner.write().await.active_goal = short;
            }
        }

        {
            let mut guard = state.inner.write().await;
            guard.telemetry.llm_ms = llm_ms;
            guard.telemetry.steps_done = step;
            if !model_resp.speak.trim().is_empty() {
                guard.last_reply = model_resp.speak.trim().to_string();
            }
        }

        let spoken = model_resp.speak.trim();
        let is_duplicate_reply = !spoken.is_empty() && spoken == last_spoken;
        if !spoken.is_empty() && !is_duplicate_reply {
            last_spoken = spoken.to_string();
            state.push_log("ai", format!("🤖 {spoken}")).await;
            state.present_reply(spoken, lang).await;
        }

        // "I should respond naturally", it thought, and said nothing: then it is asked for the answer itself
        let silent = spoken.is_empty() && model_resp.actions.is_empty() && !proposes_actions(&model_resp.raw_json);
        if desktop && (step == 1 || nudged && step == 2) && silent && model_resp.done && !is_cancelled(state, my_gen) {
            state.live_vision.configure(false, 1280, 720, 85, false, false);
            state.push_log("info", if free { "💬 قرر إنها سوالف، ما ألمس الجهاز." } else { "💬 ما كتب رد، أطلبه منه." }).await;
            return talk_with(state, my_gen, &active_goal, "", free).await;
        }

        // 3. Execute the action batch; repeats are dropped by the guard
        if !already_executed && mode != AgentMode::Ask && !model_resp.actions.is_empty() {
            let actions = model_resp.actions.clone();
            let act_start = Instant::now();
            let effective_urgency = match goal_urgency {
                Some(u) => u,
                None => model_resp.urgency,
            };
            let profile = MotionProfile {
                is_game: mode == AgentMode::Game,
                urgency: effective_urgency,
                speed: cursor_speed,
                is_precision: false,
            };
            exec.controller.set_virtual_mode(virtual_now);
            let state_for_exec = state.clone();
            let (returned, rep) = tokio::task::spawn_blocking(move || {
                for act in &actions {
                    if is_cancelled(&state_for_exec, my_gen) {
                        break;
                    }
                    exec.feed(act, profile, &state_for_exec.stop_flag);
                }
                let rep = exec.finish_step();
                (exec, rep)
            })
            .await
            .unwrap();
            exec = returned;
            report = rep;
            action_ms = act_start.elapsed().as_millis();
            if exec.avoided {
                state.step_failed.store(true, Ordering::Relaxed);
                let ar = "ما لقيت هذا الزر في الصفحة، فما ضغطت على شي. جرّب تنزل الصفحة أو قل لي جنب وش.";
                let en = "I can't find that button on the page, so I clicked nothing. Scroll to it or tell me what it is next to.";
                answer(state, lang, ar.into(), en.into()).await;
                return true;
            }
        }

        let ExecReport {
            last_click,
            summaries,
            dropped,
            submitted_search,
            opened_file,
            unfocused_typing,
        } = report;
        if mode == AgentMode::Game {
            stubborn = if summaries.is_empty() && !dropped.is_empty() { stubborn + 1 } else { 0 };
            crate::ollama::set_game_heat(stubborn);
            if stubborn > 0 {
                // Its own old moves are what it keeps repeating
                history.clear();
            }
            model_resp.done = false; // only the user or the clock ends a game
            acted_at = Some(Instant::now());
            last_actions = model_resp.actions.clone();
            steered = model_resp.actions.iter().any(crate::guard::is_move_key);
        }
        if unfocused_typing {
            model_resp.done = false; // nothing was typed, so it cannot be finished
        }
        if desktop && !summaries.is_empty() && summaries.iter().all(|s| s.starts_with("scroll")) && crate::intent::is_single_scroll(&active_goal) {
            model_resp.done = true;
        }

        // 4. See what the actions really did before deciding anything else
        let mut last_diff: Option<f32> = None;
        if desktop && !summaries.is_empty() {
            let mut change = 0.0;
            // A folder or program window can take longer to appear than a page reaction
            if opened_file.is_some() {
                note_opened_window(state, &front_before).await;
            }
            for _ in 0..if opened_file.is_some() { 3 } else { 1 } {
                change = wait_for_screen(
                    state,
                    my_gen,
                    &frame.signature,
                    (target_w, target_h),
                    Instant::now(),
                )
                .await;
                if change > 0.0 || is_cancelled(state, my_gen) {
                    break;
                }
            }
            // Too little to see on the picture, but the page or program itself says that it is somewhere else now
            if change == 0.0 && front_before.is_some() && front_window() != front_before {
                change = 0.1;
            }
            last_diff = Some(change);
            exec.guard.set_effect(change > 0.0);
            no_effect_streak = if change > 0.0 { 0 } else { no_effect_streak + 1 };
        }

        if let Some((cx, cy)) = last_click {
            if let Some(annotated) = draw_click_marker(&frame.jpeg_bytes, cx, cy) {
                let mut guard = state.inner.write().await;
                guard.latest_jpeg = annotated;
                guard.last_click = Some((cx, cy));
            }
        }

        {
            let mut guard = state.inner.write().await;
            guard.telemetry.action_ms = action_ms;
        }

        let joined = summaries.join(", ");
        let llama_log_name = if use_llama_rt {
            state.inner.read().await.llama_model.clone()
        } else {
            String::new()
        };
        let log_model = if let Some(eyes) = &eyes {
            eyes.as_str()
        } else if use_llama_rt {
            llama_log_name.as_str()
        } else {
            model.as_str()
        };
        state.file_log.log_step(
            step,
            mode.label_ar(),
            log_model,
            frame.capture_ms,
            llm_ms,
            action_ms,
            last_diff,
            &model_resp.raw_json,
            &joined,
            model_resp.done,
        );

        if free && !summaries.is_empty() {
            if let Some(l) = state.last_said.lock().unwrap().as_mut().filter(|l| l.2.len() < 200) {
                l.2 = format!("{} {joined}", l.2).trim().to_string();
            }
        }
        if !summaries.is_empty() {
            empty_action_streak = 0;
            state
                .push_log(
                    "step",
                    format!(
                        "خطوة #{step}: [{joined}] (cap {c}ms | llm {llm_ms}ms | act {action_ms}ms)",
                        c = frame.capture_ms
                    ),
                )
                .await;
            let effect = match last_diff {
                Some(d) if d > 0.0 => " -> screen changed",
                Some(_) => " -> NO visible change",
                None => "",
            };
            trace.push(format!("{}. {:.200} | {joined}{effect}", trace.len() + 1, model_resp.thought.trim()));
            note_did(&format!("because you thought: {}", model_resp.thought.trim()));
            history.push(if desktop {
                crate::history::line(step, &joined, &model_resp.thought, effect, &spots)
            } else {
                format!("Step {step}: {joined}{effect}")
            });
            if history.len() > 8 {
                history.remove(0);
            }
        } else if !dropped.is_empty() {
            history.push(format!("Step {step}: repeat of {} was blocked", unique_join(&dropped)));
        } else {
            empty_action_streak += 1;
            if !model_resp.thought.trim().is_empty() {
                history.push(format!("Step {step}: {}", model_resp.thought.trim()));
            }
            // Conversational auto-finish guard: prevent Desktop loop from repeating chat replies!
            if mode == AgentMode::Desktop && !model_resp.done {
                if !spoken.is_empty() || empty_action_streak >= 2 {
                    {
                        let mut guard = state.inner.write().await;
                        for s in &mut guard.plan_steps {
                            s.status = "done".to_string();
                        }
                    }
                    completed_cleanly = true;
                    state
                        .push_log("info", "✅ اكتمل الرد بدون حاجة لإجراءات إضافية.")
                        .await;
                    break;
                }
            }
        }

        if is_cancelled(state, my_gen) {
            break;
        }

        // "Done" cannot be true when the click changed nothing: look again instead of giving up
        if desktop && last_diff == Some(0.0) && last_click.is_some() {
            model_resp.done = false;
        }

        // "Open file X" is finished once it was opened: a second look only invites extra clicks
        if let Some(name) = opened_file.filter(|_| last_diff > Some(0.0) && summaries.len() == 1) {
            if parse_target(&active_goal).is_some() {
                for s in &mut state.inner.write().await.plan_steps {
                    s.status = "done".to_string();
                }
                completed_cleanly = true;
                if last_spoken.is_empty() {
                    let msg = match lang {
                        Language::Ar => format!("تم فتح: {name}"),
                        Language::En => format!("Opened: {name}"),
                    };
                    state.push_log("ai", format!("🤖 {msg}")).await;
                    state.inner.write().await.last_reply = msg.clone();
                    state.present_reply(&msg, lang).await;
                }
                state.push_log("info", "✅ اكتملت المهمة.").await;
                break;
            }
        }

        // "Open the video with the sword": once a click has opened something, another look only
        // makes a small model open the next thing as well
        if desktop && opens_one_thing(&active_goal) && last_click.is_some() {
            let new_title = front_window() != front_before;
            let enough = if names_video(&active_goal) { 10.0 } else { 30.0 };
            if last_diff > Some(0.0) && (new_title || last_diff >= Some(enough)) {
                for s in &mut state.inner.write().await.plan_steps {
                    s.status = "done".to_string();
                }
                completed_cleanly = true;
                if last_spoken.is_empty() {
                    let title: String = foreground_title().chars().take(60).collect();
                    answer(state, lang, format!("تم الفتح: {title}"), format!("Opened: {title}")).await;
                }
                state.push_log("info", "✅ اكتملت المهمة.").await;
                break;
            }
        }

        // "Click X" is finished after one click that did something: another look means a second click
        if desktop && last_diff > Some(0.0) && is_single_click(&active_goal) {
            if let [one] = summaries.as_slice() {
                if one.starts_with("click(") || one.starts_with("double_click(") {
                    for s in &mut state.inner.write().await.plan_steps {
                        s.status = "done".to_string();
                    }
                    completed_cleanly = true;
                    if last_spoken.is_empty() {
                        answer(state, lang, "تم الضغط.".into(), "Clicked.".into()).await;
                    }
                    state.push_log("info", "✅ اكتملت المهمة.").await;
                    break;
                }
            }
        }

        // A plain search is finished once the window title shows the query: no extra model call
        if submitted_search {
            if let Some(s) = search.as_ref().filter(|s| !s.followup) {
                if wait_for_title(state, my_gen, &s.query, Duration::from_millis(1500)).await {
                    for s in &mut state.inner.write().await.plan_steps {
                        s.status = "done".to_string();
                    }
                    completed_cleanly = true;
                    state.push_log("info", "✅ اكتملت المهمة.").await;
                    break;
                }
            }
        }

        if desktop && !model_resp.done {
            let only_repeats = summaries.is_empty() && !dropped.is_empty();
            blocked_streak = if only_repeats { blocked_streak + 1 } else { 0 };
            if only_repeats {
                state
                    .push_log("info", format!("🔁 تم منع تكرار: [{}]", unique_join(&dropped)))
                    .await;
            }
            if blocked_streak >= 2 && exec.guard.last_step_had_effect() {
                completed_cleanly = true;
                state
                    .push_log("info", "✅ نُفّذ الأمر وتغيرت الشاشة — توقفت بدل تكرار نفس الخطوة.")
                    .await;
                break;
            }
            if blocked_streak >= 2 || no_effect_streak >= 4 {
                state.step_failed.store(true, Ordering::Relaxed);
                let msg = match lang {
                    Language::Ar => "ما قدرت أكمل: الضغط ما غيّر شيء على الشاشة. جرّب توضح الأمر أكثر.",
                    Language::En => "I got stuck: my actions are not changing the screen. Please rephrase the command.",
                };
                state.push_log("warn", msg).await;
                state.present_reply(msg, lang).await;
                break;
            }

            let mut notes: Vec<String> = Vec::new();
            if only_repeats {
                notes.push(format!(
                    "WARNING: you already did {}. It was NOT repeated. If the goal is achieved, set \"done\": true. Otherwise do the NEXT different action.",
                    unique_join(&dropped)
                ));
            } else if last_diff == Some(0.0) {
                if let (true, Some(missed_pt)) = (no_effect_streak == 1, last_click) {
                    if let Some(refined) = refine_missed_click_zoom(
                        state,
                        &model,
                        use_llama_rt,
                        &active_goal,
                        missed_pt,
                        kv_cache_tokens,
                    )
                    .await
                    {
                        match refined {
                            Some((rx, ry))
                                if (rx - missed_pt.0).abs().max((ry - missed_pt.1).abs()) >= 4 =>
                            {
                                notes.push(format!(
                                    "ZOOM REFINEMENT: your click at ({},{}) missed slightly; zoomed inspection shows the exact target center is at ({rx},{ry}). Click ({rx},{ry}) now.",
                                    missed_pt.0, missed_pt.1
                                ));
                            }
                            None => {
                                notes.push(format!(
                                    "ZOOM CHECK: the target is NOT anywhere near ({},{}). Do NOT click that corner/area again — look at the opposite side of the window (remember RTL puts Close/buttons on the opposite side) or use a keyboard shortcut.",
                                    missed_pt.0, missed_pt.1
                                ));
                            }
                            _ => {
                                notes.push(
                                    "WARNING: the last action changed nothing on screen. Use a different target or method."
                                        .to_string(),
                                );
                            }
                        }
                    } else {
                        notes.push(
                            "WARNING: the last action changed nothing on screen. Use a different target or method."
                                .to_string(),
                        );
                    }
                } else {
                    notes.push(
                        "WARNING: the last action changed nothing on screen. Use a different target or method."
                            .to_string(),
                    );
                }
            }
            if let Some(s) = search.as_ref().filter(|_| !exec.guard.has_typed()) {
                notes.push(search_note(&s.query));
            }
            if !notes.is_empty() {
                let w = notes.join("\n");
                if use_llama_rt {
                    history.push(w.clone());
                }
                warning = Some(w);
            }
        }

        if model_resp.step_done && !model_resp.done {
            let next_title = {
                let mut guard = state.inner.write().await;
                if let Some(pos) = guard.plan_steps.iter().position(|s| s.status == "in_progress") {
                    guard.plan_steps[pos].status = "done".to_string();
                    if pos + 1 < guard.plan_steps.len() {
                        guard.plan_steps[pos + 1].status = "in_progress".to_string();
                        Some(guard.plan_steps[pos + 1].title.clone())
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(nt) = next_title {
                state.push_log("info", format!("➡️ الانتقال للخطوة التالية: {nt}")).await;
            }
        }

        if model_resp.done {
            {
                let mut guard = state.inner.write().await;
                for s in &mut guard.plan_steps {
                    s.status = "done".to_string();
                }
            }
            completed_cleanly = true;
            state.push_log("info", "✅ اكتملت المهمة.").await;
            break;
        }

        if step == max_steps {
            state
                .push_log("warn", "تم الوصول إلى الحد الأقصى للخطوات.")
                .await;
            if desktop {
                let (ar, en) = ("ما قدرت أكمل الأمر، فوقفت بدل ما أضغط عشوائي.", "I could not finish this, so I stopped instead of clicking around.");
                answer(state, lang, ar.into(), en.into()).await;
            }
            break;
        }

        let step_elapsed_ms = step_start.elapsed().as_millis().max(1) as u64;
        let target_period_ms = (1000.0 / target_fps.max(0.2)) as u64;
        let wait_ms = if last_diff.is_some() {
            0 // wait_for_screen already waited exactly as long as needed
        } else if target_fps >= 8.0 {
            target_period_ms.saturating_sub(step_elapsed_ms)
        } else {
            target_period_ms
                .saturating_sub(step_elapsed_ms)
                .max(step_delay_ms.min(target_period_ms))
        };
        let total_ms = step_elapsed_ms + wait_ms;
        let actual_fps = ((1000.0 / total_ms.max(1) as f32) * 10.0).round() / 10.0;
        {
            state.inner.write().await.telemetry.actual_fps = actual_fps;
        }
        if wait_ms > 0 {
            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
        }
    }

    if desktop && completed_cleanly && trace.len() >= 3 && trace.iter().any(|t| t.ends_with("NO visible change")) {
        learn_alone(state, my_gen, goal.to_string(), trace);
    }

    // Stop background live vision capture so idle CPU stays ~0%
    state.live_vision.configure(false, 1280, 720, 85, false, false);

    // Always release any held keys on exit!
    let _ = tokio::task::spawn_blocking(move || {
        exec.controller.release_all_keys();
    })
    .await;

    completed_cleanly
}

/// Crop & Zoom refinement after a missed click (`diff == 0.0`): inspects a sharp native-resolution
/// `380x240` region around the failed click and maps any refined target back to full-monitor `(0..1000)`.
/// Returns `Some(Some((x, y)))` when refined, `Some(None)` when the target is not in that region,
/// or `None` if capture/model failed.
async fn refine_missed_click_zoom(
    state: &Arc<AppState>,
    model: &str,
    use_llama_rt: bool,
    goal: &str,
    (cx, cy): (i32, i32),
    kv: u32,
) -> Option<Option<(i32, i32)>> {
    let (px, py) = crate::screen::norm_to_px(cx, cy);
    let (crop_b64, crop, mon) =
        tokio::task::spawn_blocking(move || crate::screen::capture_zoom_crop(px, py, 380, 240))
            .await
            .ok()?
            .ok()?;
    let prompt = format!(
        "This zoomed crop surrounds a missed click (marked by a red crosshair). Goal: \"{goal}\". \
         If the target button/icon/element is visible inside this crop, return visible=true and its exact center (x,y) on a 0..1000 grid of THIS crop. \
         If the target is NOT inside this crop, return visible=false with x=0,y=0. Respond JSON only."
    );
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "visible": { "type": "boolean" },
            "x": { "type": "integer", "minimum": 0, "maximum": 1000 },
            "y": { "type": "integer", "minimum": 0, "maximum": 1000 }
        },
        "required": ["visible", "x", "y"]
    });
    let val = if use_llama_rt {
        state
            .llama_omni
            .look(&prompt, &[crop_b64], None, &schema)
            .await
            .ok()?
    } else {
        let msgs = serde_json::json!([{ "role": "user", "content": prompt, "images": [crop_b64] }]);
        let raw = state
            .ollama
            .say(model, &msgs, Some(&schema), kv.clamp(2048, 16384))
            .await
            .ok()?;
        serde_json::from_str::<serde_json::Value>(raw.trim()).ok()?
    };
    if !val["visible"].as_bool().unwrap_or(false) {
        return Some(None);
    }
    let rx = val["x"].as_i64()?.clamp(0, 1000) as i32;
    let ry = val["y"].as_i64()?.clamp(0, 1000) as i32;
    let (abs_px, abs_py) = crate::screen::norm_to_px_in(rx, ry, crop);
    Some(Some(crate::screen::px_to_norm_in(abs_px, abs_py, mon)))
}

/// Clicks a visible Start / Play / Restart button of the game in front, if Windows knows of one.
async fn press_start_button(state: &Arc<AppState>, my_gen: u64) -> bool {
    let windows = read_windows_within(1, Duration::from_millis(300), Duration::from_millis(600)).await;
    let Some(item) = windows.first().and_then(|w| w.items.iter().find(|i| i.kind == ItemKind::Control && crate::intent::starts_game(&i.name)))
    else {
        return false;
    };
    if is_cancelled(state, my_gen) {
        return false;
    }
    let (x, y) = item.center_norm();
    state.push_log("step", format!("🎮 ضغط زر البداية: {}", item.name)).await;
    let st = state.clone();
    let profile = MotionProfile { is_game: true, urgency: Urgency::Normal, speed: state.inner.read().await.cursor_speed, is_precision: false };
    let _ = tokio::task::spawn_blocking(move || {
        InputController::new().execute(&Action::Click { x, y }, profile, &st.stop_flag);
    })
    .await;
    true
}

fn detect_goal_urgency(goal: &str) -> Option<Urgency> {
    let g = goal.to_lowercase();
    if [
        "بسرعة", "بسرعه", "سريع", "عاجل", "بسرعة فائقة", "fast", "quick", "hurry", "asap",
        "urgent", "rush",
    ]
    .iter()
    .any(|w| g.contains(w))
    {
        return Some(Urgency::Urgent);
    }
    if ["بهدوء", "بدقة", "شوي شوي", "على مهلك", "careful", "slowly", "precise"]
        .iter()
        .any(|w| g.contains(w))
    {
        return Some(Urgency::Careful);
    }
    None
}

fn now_hms() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    // Add local offset approx? Show UTC-independent H:M:S from system time via simple modulo
    let total_local = secs + 3 * 3600; // Riyadh/UTC+3 default display
    let h = (total_local / 3600) % 24;
    let m = (total_local / 60) % 60;
    let s = total_local % 60;
    format!("{h:02}:{m:02}:{s:02}")
}
