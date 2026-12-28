// No console window behind the app; --self-test and friends still print to the calling terminal
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod borderless;
mod files;
mod fit;
mod skill;
mod appwin;
mod brain;
mod apps;
mod meter;
mod supertonic;
mod scroll;
mod sense;
mod shift;
mod silero;
mod sound;
mod choices;
mod chores;
mod context;
mod crash;
mod danger;
mod page;
mod paint;
mod tabs;
mod cohere;
mod config;
mod cursor;
mod games;
mod guard;
mod gui;
mod intro;
mod input;
mod keep;
mod intent;
mod learn;
mod llama_rt;
mod logger;
mod mark;
mod nemotron;
mod only;
mod memory;
mod message;
mod mend;
mod card;
mod ollama;
mod order;
mod say;
mod history;
mod holo;
mod own;
mod orb;
mod ask_bar;
mod overlay;
mod plan;
mod reader;
mod prefs;
mod px;
mod screen;
mod seek;
mod locate;
mod desk;
mod tile;
mod trusted;
mod system;
mod target;
mod ways;
mod world;
mod uia;
mod update;
mod voice;
mod web;

use agent::AppState;
use anyhow::Result;
use config::Config;
use input::poll_hotkeys;
use ollama::AgentMode;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use voice::{
    resample_wav_to_16k_mono, synthesize_piper_wav, AudioRecorder, SttClient, WhisperServerManager,
};
use web::{build_router, process_voice_wav, WebCtx};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Ensures working directory is the SkyRust project root even when launched
/// from a Desktop shortcut or another directory.
fn resolve_project_root() {
    // The config beside the program wins over whatever folder it was started from
    if let Ok(exe) = std::env::current_exe() {
        let mut dir: Option<PathBuf> = exe.parent().map(PathBuf::from);
        for _ in 0..4 {
            if let Some(d) = dir.clone() {
                if d.join("config.toml").exists() {
                    let _ = std::env::set_current_dir(own_files(&d));
                    return;
                }
                dir = d.parent().map(PathBuf::from);
            } else {
                break;
            }
        }
        if std::path::Path::new("config.toml").exists() {
            return;
        }
        // Shared as a single file without config.toml: keep our files beside the program
        if let Some(d) = exe.parent() {
            let _ = std::env::set_current_dir(own_files(d));
        }
    }
}

/// Where settings, memory and the log go: beside the program, or into the user's folder where nothing can be written
/// there. That is so for an app from the Microsoft Store, and under "Program Files".
fn own_files(beside: &std::path::Path) -> PathBuf {
    let probe = beside.join(format!(".write_test_{}", std::process::id()));
    if std::fs::write(&probe, "").is_ok() {
        let _ = std::fs::remove_file(&probe);
        return beside.to_path_buf();
    }
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    let own = PathBuf::from(home).join(".skyrust").join("app");
    if std::fs::create_dir_all(&own).is_err() {
        return beside.to_path_buf();
    }
    if !own.join("config.toml").exists() {
        let _ = std::fs::copy(beside.join("config.toml"), own.join("config.toml"));
    }
    own
}

/// Where the in-app installer puts Ollama (a plain-ASCII folder outside the app folder).
pub fn bundled_ollama() -> PathBuf {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".skyrust").join("ollama").join("ollama.exe")
}

/// Whether Ollama is on this computer, running or not.
pub fn ollama_installed() -> bool {
    let own = std::env::var("LOCALAPPDATA").map(|l| PathBuf::from(l).join(r"Programs\Ollama\ollama.exe"));
    own.is_ok_and(|p| p.exists())
        || bundled_ollama().exists()
        || std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("ollama.exe").exists()))
}

async fn is_already_running(port: u16) -> bool {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(400))
        .build()
        .unwrap_or_default();
    let url = format!("http://127.0.0.1:{port}/api/status");
    matches!(client.get(&url).send().await, Ok(r) if r.status().is_success())
}

pub async fn ensure_ollama_running(ollama_url: &str) -> bool {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(1))
        .build()
        .unwrap_or_default();
    let tags_url = format!("{}/api/tags", ollama_url.trim_end_matches('/'));
    if client.get(&tags_url).send().await.is_ok() {
        return true;
    }

    println!("⏳ جاري تشغيل خادم Ollama تلقائياً في الخلفية...");
    let candidate = std::env::var("LOCALAPPDATA")
        .map(|l| format!(r"{l}\Programs\Ollama\ollama.exe"))
        .ok()
        .filter(|p| std::path::Path::new(p).exists())
        .or_else(|| Some(bundled_ollama()).filter(|p| p.exists()).map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "ollama".to_string());

    let mut cmd = Command::new(&candidate);
    cmd.arg("serve")
        .env("OLLAMA_MAX_LOADED_MODELS", "1")
        // What the model remembers of a talk takes half the room: an 8B model then fits on a card of 8 GB
        .env("OLLAMA_FLASH_ATTENTION", "1")
        .env("OLLAMA_KV_CACHE_TYPE", "q8_0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.envs(card::settings_for_ollama());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    match cmd.spawn() {
        // Ollama that the user or another program started is not ours to end
        Ok(child) => voice::end_with_app(&child),
        Err(_) => return false, // not installed
    }

    for _ in 0..15 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if client.get(&tags_url).send().await.is_ok() {
            card::started_here();
            println!("✅ خادم Ollama جاهز.");
            return true;
        }
    }
    eprintln!("⚠️ تعذر التأكد من تشغيل Ollama تلقائياً. تأكد من تثبيته.");
    false
}

/// Shows output in the terminal that started us (a windowed program gets none by default).
fn attach_terminal() {
    use windows::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
    unsafe {
        let has_output = GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
        if !has_output {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("SkyRust {}", update::VERSION);
        return Ok(());
    }
    if std::env::args().any(|a| a == cohere::FLAG) {
        cohere::serve();
        return Ok(());
    }
    if std::env::args().any(|a| a == silero::FLAG) {
        silero::serve();
        return Ok(());
    }
    if std::env::args().any(|a| a == supertonic::FLAG) {
        supertonic::serve();
        return Ok(());
    }
    if std::env::var_os("SKYRUST_SEES").is_some() {
        agent::SEES_FIRST.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // Critical: Per-Monitor DPI Awareness v2 so coordinates match 2560x1440 accurately
    screen::init_dpi_awareness();
    attach_terminal();
    resolve_project_root();
    crash::watch();
    let mut words = std::env::args().skip_while(|a| a != "--after").skip(1);
    if let Some(pid) = words.next().and_then(|p| p.parse().ok()) {
        update::wait_for(pid);
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "skyrust=info,warn".into()),
        )
        .init();

    let cfg = Config::load();
    let args: Vec<String> = std::env::args().collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let rt = tokio::runtime::Runtime::new()?;

    if has("--self-test") {
        return rt.block_on(async {
            ensure_ollama_running(&cfg.ollama_url).await;
            run_self_test(&cfg).await
        });
    }

    // Writes a text, spoken by Supertonic, into a file: nothing is heard
    #[cfg(debug_assertions)]
    if let Some(p) = args.iter().position(|a| a == "--say-probe") {
        let list = std::fs::read_to_string(args.get(p + 1).map_or("", |s| s))?;
        let to = args.get(p + 2).cloned().unwrap_or_default();
        let t = std::time::Instant::now();
        supertonic::start()?;
        println!("loaded in {} ms", t.elapsed().as_millis());
        for (i, text) in list.lines().enumerate() {
            let t = std::time::Instant::now();
            let wav = supertonic::say(text, ollama::script_of(text) == Some(ollama::Language::Ar))?;
            println!("{} ms, {} bytes: {text}", t.elapsed().as_millis(), wav.len());
            std::fs::write(format!("{to}{i}.wav"), wav)?;
        }
        return Ok(());
    }

    // When a reply that is written slowly is seen and heard, with the voice at volume 0
    #[cfg(debug_assertions)]
    if has("--aloud-probe") {
        std::env::set_var("SKYRUST_MUTE", "1");
        supertonic::choose(true);
        supertonic::start()?;
        let tts = voice::TtsEngine::new(String::new(), String::new());
        for text in [
            "The Burj Khalifa is the tallest building in the world, and it stands in Dubai. It is 828 meters high and has 163 floors. Would you like to know more about it?",
            "I am looking at a Windows desktop filled with many icons, and there's an open Task Manager window showing system performance metrics like CPU usage (43%) and GPU temperature (52°C).",
            "Yes, I am sure about that. Tell me if you want me to look again.",
        ] {
            for live in [false, true] {
                let start = voice::sounding().1;
                let mut aloud = voice::Aloud::new(live.then(|| tts.clone()), |_| {});
                // About as fast as the 4B models write
                for (at, _) in text.char_indices().step_by(4) {
                    aloud.read(&text[..at]);
                    std::thread::sleep(Duration::from_millis(13));
                }
                let written = voice::sounding().1 - start;
                if !tts.finish(text) {
                    tts.speak(text, ollama::Language::En);
                }
                while voice::sounding().0 < start {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let heard = voice::sounding().0 - start;
                // Gaps between the parts
                let (mut last, mut gap) = (voice::sounding().0, 0);
                while voice::sounding().1 - voice::sounding().0 < 2500 {
                    let now = voice::sounding().0;
                    gap = gap.max(now - last);
                    last = now;
                    std::thread::sleep(Duration::from_millis(5));
                }
                println!("while written={live}: text complete {written} ms, first sound {heard} ms, longest gap {gap} ms, end {} ms: {:.40}", last - start, text);
            }
        }
        return Ok(());
    }
    if let Some(p) = args.iter().position(|a| a == "--clip-probe") {
        println!("copied: {}", page::set_clipboard(args.get(p + 1).map_or("", |s| s)));
        return Ok(());
    }

    // What every request of a list turns into, without doing it: "exact" ones never reach the model
    #[cfg(debug_assertions)]
    if let Some(p) = args.iter().position(|a| a == "--mind-probe") {
        let list = std::fs::read_to_string(args.get(p + 1).map_or("", |s| s))?;
        let model = args.get(p + 2).cloned().unwrap_or_else(|| "qwen3-vl:4b-instruct".into());
        let client = ollama::OllamaClient::new("http://127.0.0.1:11434");
        let form = brain::schema();
        for said in list.lines().filter_map(|l| l.split_once(" => ")).map(|l| l.0) {
            if agent::is_exact(said) {
                println!("{said}\texact");
                continue;
            }
            let placed = brain::asked_in(said, args.get(p + 3).map_or("", |t| t));
            let messages = serde_json::json!([{ "role": "system", "content": brain::PROMPT }, { "role": "user", "content": placed }]);
            let raw = tokio::runtime::Runtime::new()?.block_on(client.say(&model, &messages, Some(&form), 4096))?;
            let mut acts = brain::read(&raw).unwrap_or_default();
            sense::settle(said, &mut acts);
            println!("{said}\t{}", acts.iter().map(|a| format!("{}:{}", a.what, a.text)).collect::<Vec<_>>().join(";"));
        }
        return Ok(());
    }

    // Lists the tabs of the browser in front; with a command it is carried out
    if let Some(p) = args.iter().position(|a| a == "--tabs-probe") {
        if let Some(browser) = uia::front_browser() {
            let show = || {
                for t in tabs::list(browser) {
                    println!("{} {:?} empty={} {:?}", if t.current { ">" } else { " " }, t.item.name, tabs::is_empty(&t.item.name), t.item.rect);
                }
            };
            show();
            println!("link: {:?}", page::link(browser));
            match args.get(p + 1).and_then(|g| tabs::parse(g)) {
                Some(tabs::TabCommand::Go { name, .. }) => {
                    for t in tabs::list(browser).iter().filter(|t| !t.current && tabs::fits(&t.item.name, &name)).take(1) {
                        println!("selected: {}", tabs::select(t));
                    }
                    show();
                }
                Some(tabs::TabCommand::CloseEmpty) => {
                    println!("closed: {}", tabs::close(browser, |t| tabs::is_empty(&t.item.name), || println!("(needs the keyboard)")));
                    show();
                }
                _ => {}
            }
        }
        return Ok(());
    }

    // The parts of the window in front that scroll by themselves
    #[cfg(debug_assertions)]
    if has("--scroll-probe") {
        if let Some((window, title)) = uia::front_window() {
            let started = std::time::Instant::now();
            let areas = scroll::areas(window);
            println!("{title:.60}: {areas:?} {}ms", started.elapsed().as_millis());
        }
        return Ok(());
    }

    // Shows what a command would click, without clicking anything
    if let Some(p) = args.iter().position(|a| a == "--ui-probe") {
        let goal = args.get(p + 1).cloned().unwrap_or_default();
        run_ui_probe(&goal);
        return Ok(());
    }

    let url = format!("http://127.0.0.1:{}", cfg.web_port);
    let open_browser = || {
        let _ = Command::new("cmd").args(["/C", "start", "", &url]).spawn();
    };
    // Already running: bring that window forward instead of starting a second agent
    if rt.block_on(is_already_running(cfg.web_port)) {
        if has("--web") {
            open_browser();
        } else if !has("--no-browser") {
            use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            let shown = rt.block_on(async {
                let r = reqwest::Client::new().post(format!("{url}/api/window/show")).send().await.ok()?;
                r.json::<serde_json::Value>().await.ok()?["shown"].as_bool()
            });
            if shown != Some(true) {
                open_browser(); // an older or windowless copy is running: show its page instead
            }
        }
        return Ok(());
    }

    if update::at_start() {
        return Ok(());
    }
    let port = cfg.web_port;
    if has("--no-browser") || has("--web") {
        if has("--web") {
            open_browser();
        }
        return rt.block_on(serve(cfg));
    }
    // The window owns the main thread, the agent runs beside it
    std::thread::spawn(move || {
        if let Err(e) = rt.block_on(serve(cfg)) {
            tracing::error!("engine stopped: {e}");
        }
    });
    let page = args.iter().position(|a| a == "--page").and_then(|p| args.get(p + 1));
    gui::run(port, page.map(String::as_str)).map_err(|e| anyhow::anyhow!("window: {e}"))
}

async fn serve(cfg: Config) -> Result<()> {
    let url = format!("http://127.0.0.1:{}", cfg.web_port);

    println!("=====================================================");
    println!("  SkyRust {} — وكيل التحكم الذكي المحلي (Rust)", update::VERSION);
    println!("  سطح المكتب: {} | الألعاب: {}", cfg.model, cfg.game_model);
    println!("  الرابط: {url}");
    println!("  الاختصارات: F8 (تكلم) | F9 (إيقاف فوري) | F10 (تبديل الوضع)");
    println!("=====================================================");

    llama_rt::set_llama_port(cfg.llama_port);
    let state = AppState::new(cfg.clone());
    agent::register_shared_state(&state);
    orb::set_enabled(cfg.enable_orb);
    orb::start(state.clone());
    state.file_log.log(
        "CONFIG",
        &format!(
            "model={} game_model={} lang={} fps={} frames={} res={}x{}/{}x{} virtual_cursor={}",
            cfg.model,
            cfg.game_model,
            cfg.language,
            cfg.target_fps,
            cfg.frames_per_step,
            cfg.desktop_width,
            cfg.desktop_height,
            cfg.game_width,
            cfg.game_height,
            cfg.virtual_cursor
        ),
    );

    // Start local Whisper.cpp server on CPU if already downloaded
    state.ensure_whisper_started().await;
    {
        let st = state.clone();
        tokio::spawn(async move { tokio::join!(st.follow_ears(), st.follow_voice()) }); // loading a model takes seconds
    }

    // Wait briefly for Whisper & Ollama readiness in background
    {
        let st = state.clone();
        tokio::spawn(async move {
            ensure_ollama_running(&st.config.ollama_url).await;
            st.file_log.log("CONFIG", &card::report());
            st.refresh_health().await;
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                st.refresh_health().await;
            }
        });
    }

    let (vad_tx, mut vad_rx) = tokio::sync::mpsc::unbounded_channel::<voice::Utterance>();
    let (barge_tx, mut barge_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let (short_tx, mut short_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (spec_tx, mut spec_rx) = tokio::sync::mpsc::unbounded_channel::<(u64, Vec<u8>)>();
    voice::set_speculative_sender(spec_tx);
    {
        let st = state.clone();
        tokio::spawn(async move {
            while let Some((gen, wav)) = spec_rx.recv().await {
                let st2 = st.clone();
                tokio::spawn(async move {
                    web::pretranscribe_speculative(st2, gen, wav).await;
                });
            }
        });
    }
    {
        let st = state.clone();
        tokio::spawn(async move {
            while let Some(wav) = short_rx.recv().await {
                web::stop_at_once(&st, wav).await;
            }
        });
    }
    if let Some(dir) = voice::whisper_dir(&cfg.whisper_bin) {
        silero::set_place(dir);
    }
    let recorder = AudioRecorder::new(
        Some(vad_tx),
        Some(barge_tx),
        Some(short_tx),
        cfg.vad_silence_ms,
    );

    // Consume utterances detected automatically by continuous hands-free VAD
    {
        let st = state.clone();
        tokio::spawn(async move {
            while let Some(u) = vad_rx.recv().await {
                st.more_follows(u.cut);
                process_voice_wav(st.clone(), u.wav, true).await;
            }
        });
    }

    // Instant Barge-in: interrupt running TTS, SSE stream, and actions the moment user speaks
    {
        let st = state.clone();
        tokio::spawn(async move {
            while barge_rx.recv().await.is_some() {
                agent::wake_mind(&st);
                agent::open_eyes(&st);
                st.barge_in();
            }
        });
    }
    tokio::spawn(update::watch(state.clone()));
    tokio::spawn(agent::watch_screen(state.clone()));
    tokio::spawn(agent::look_at_rest(state.clone()));

    // Mirror VAD speech-activity flag into AppState for live UI indicator
    {
        let st = state.clone();
        let rec = recorder.clone();
        tokio::spawn(async move {
            let mut held = false;
            loop {
                st.vad_hearing_flag
                    .store(rec.is_vad_hearing(), Ordering::Relaxed);
                // The key for speaking is held down
                let holds = st.recording_flag.load(Ordering::Relaxed);
                if holds && !held {
                    agent::wake_mind(&st);
                    agent::open_eyes(&st);
                }
                held = holds;
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
        });
    }

    // Auto-start always-listening mode if enabled in config.toml
    if cfg.always_listen {
        if recorder.set_always_listen(true, cfg.vad_threshold).is_ok() {
            state.always_listen_flag.store(true, Ordering::Relaxed);
            state
                .push_log("info", "👂 الاستماع المستمر مفعّل تلقائياً.")
                .await;
        }
    }

    // Global hotkey watchdog thread: F8 (PTT), F9 (Emergency Stop), F10 (Mode Cycle)
    spawn_hotkey_watchdog(state.clone(), recorder.clone());

    // Terminal interactive input reader
    {
        let st = state.clone();
        tokio::spawn(async move {
            let stdin = BufReader::new(tokio::io::stdin());
            let mut lines = stdin.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let cmd = line.trim().to_string();
                if cmd.is_empty() {
                    continue;
                }
                if cmd.eq_ignore_ascii_case("stop") || cmd == "قف" {
                    st.emergency_stop("أمر نصي من الطرفية").await;
                } else {
                    st.start_task(cmd, None).await;
                }
            }
        });
    }

    let ctx = WebCtx {
        state: state.clone(),
        recorder,
    };
    let app = build_router(ctx);

    let addr = format!("127.0.0.1:{}", cfg.web_port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let url = format!("http://{addr}");
    println!("🌐 واجهة التحكم العربية جاهزة على: {url}");

    axum::serve(listener, app).await?;
    Ok(())
}

fn spawn_hotkey_watchdog(state: Arc<AppState>, recorder: AudioRecorder) {
    let rt = tokio::runtime::Handle::current();
    std::thread::Builder::new()
        .name("skyrust-hotkeys".to_string())
        .spawn(move || {
            let mut prev_f8 = false;
            let mut prev_f9 = false;
            let mut prev_f10 = false;

            loop {
                let hk = poll_hotkeys();

                // F9: Emergency Stop
                if hk.stop_f9_down && !prev_f9 {
                    let st = state.clone();
                    rt.spawn(async move {
                        st.emergency_stop("تم الضغط على F9").await;
                    });
                }

                // F10: Cycle mode
                if hk.mode_f10_down && !prev_f10 {
                    let st = state.clone();
                    rt.spawn(async move {
                        st.cycle_mode().await;
                    });
                }

                // F8: Hold Push-to-Talk
                if hk.ptt_f8_down && !prev_f8 {
                    match recorder.start() {
                        Ok(()) => {
                            state.recording_flag.store(true, Ordering::Relaxed);
                            let st = state.clone();
                            rt.spawn(async move {
                                st.push_log("info", "🎙️ استمع الآن... (اترك F8 للإرسال)").await;
                            });
                        }
                        Err(e) => {
                            let st = state.clone();
                            let msg = format!("تعذر تشغيل الميكروفون: {e}");
                            rt.spawn(async move {
                                st.push_log("error", msg).await;
                            });
                        }
                    }
                } else if !hk.ptt_f8_down && prev_f8 {
                    let wav_res = recorder.stop_and_wav();
                    state.recording_flag.store(false, Ordering::Relaxed);
                    match wav_res {
                        Ok(wav) => {
                            let st = state.clone();
                            rt.spawn(async move {
                                process_voice_wav(st, wav, false).await;
                            });
                        }
                        Err(e) => {
                            let st = state.clone();
                            let msg = format!("تنبيه صوتي: {e}");
                            rt.spawn(async move {
                                st.push_log("warn", msg).await;
                            });
                        }
                    }
                }

                prev_f8 = hk.ptt_f8_down;
                prev_f9 = hk.stop_f9_down;
                prev_f10 = hk.mode_f10_down;
                std::thread::sleep(Duration::from_millis(25));
            }
        })
        .ok();
}

fn run_ui_probe(goal: &str) {
    let start = std::time::Instant::now();
    let windows = uia::read_windows(4, std::time::Duration::from_millis(1500));
    println!("read {} windows in {}ms", windows.len(), start.elapsed().as_millis());
    for w in &windows {
        let count = |k| w.items.iter().filter(|i| i.kind == k).count();
        println!(
            "- {:.40} | files={} links={} controls={} videos={}",
            w.title,
            count(uia::ItemKind::File),
            count(uia::ItemKind::Link),
            count(uia::ItemKind::Control),
            target::videos(&w.items).len()
        );
    }
    let parsed = target::parse_target(goal);
    println!("target: {parsed:?}");
    if let Some(want) = target::wanted(goal) {
        for i in target::alike(&want, &windows) {
            println!("  like {want:?}: {:?} {:?} {:?}", i.name, i.kind, i.rect);
        }
    }
    match parsed.and_then(|t| target::find_target(&t, &windows)) {
        Some(target::Found::Click { action, label }) => println!("would {} on {label:?}", action.summary()),
        Some(target::Found::Covered { action, label }) => println!("would show the desktop, then {} on {label:?}", action.summary()),
        Some(target::Found::Ask(names)) => println!("would ask which one: {names:?}"),
        None => println!("no exact element: the vision model decides"),
    }
}

async fn run_self_test(cfg: &Config) -> Result<()> {
    println!("=== SkyRust v0.2 Self-Test ===");

    // 1. Screen capture benchmark (Desktop 1280x720 + Turbo Game 512x288)
    let desk_frame = screen::capture_jpeg(
        cfg.desktop_width,
        cfg.desktop_height,
        cfg.desktop_jpeg_quality,
        true,
    )?;
    let game_frame = screen::capture_jpeg(
        cfg.game_width,
        cfg.game_height,
        cfg.game_jpeg_quality,
        true,
    )?;
    println!(
        "[1/4] CAPTURE DESKTOP ({}x{}): OK | jpeg={} bytes | time={}ms",
        cfg.desktop_width,
        cfg.desktop_height,
        desk_frame.jpeg_bytes.len(),
        desk_frame.capture_ms
    );
    println!(
        "[1/4] CAPTURE GAME    ({}x{}): OK | jpeg={} bytes | time={}ms",
        cfg.game_width,
        cfg.game_height,
        game_frame.jpeg_bytes.len(),
        game_frame.capture_ms
    );
    if desk_frame.jpeg_bytes.len() < 5_000 {
        anyhow::bail!(
            "Captured JPEG is unexpectedly small ({} bytes)",
            desk_frame.jpeg_bytes.len()
        );
    }

    // 2. Ollama Desktop Vision test (qwen3-vl:4b-instruct @ 1280x720)
    let ollama = ollama::OllamaClient::new(cfg.ollama_url.clone());
    let models = ollama.list_models().await?;
    println!("[2/4] OLLAMA MODELS: {:?}", models);
    let lang = ollama::Language::from_str_lossy(&cfg.language);
    let _ = ollama
        .step(
            &cfg.model,
            AgentMode::Ask,
            lang,
            "اوصف ما تراه باختصار",
            "",
            None,
            &[],
            std::slice::from_ref(&desk_frame.base64),
            (desk_frame.cursor_x_norm, desk_frame.cursor_y_norm),
            None,
            (cfg.desktop_width, cfg.desktop_height),
            cfg.kv_cache_tokens,
        )
        .await?;
    let (resp, llm_ms) = ollama
        .step(
            &cfg.model,
            AgentMode::Ask,
            lang,
            "اوصف ما تراه على الشاشة الآن بجملة عربية قصيرة",
            "",
            None,
            &[],
            std::slice::from_ref(&desk_frame.base64),
            (desk_frame.cursor_x_norm, desk_frame.cursor_y_norm),
            None,
            (cfg.desktop_width, cfg.desktop_height),
            cfg.kv_cache_tokens,
        )
        .await?;
    println!(
        "[2/4] DESKTOP VISION WARM ({}): OK | time={}ms | speak=\"{}\"",
        cfg.model, llm_ms, resp.speak
    );

    // 3. Turbo Game Mode Vision test (qwen3-vl:2b-instruct @ 512x288)
    let _ = ollama
        .step(
            &cfg.game_model,
            AgentMode::Game,
            lang,
            "Move forward and look around",
            "",
            None,
            &[],
            std::slice::from_ref(&game_frame.base64),
            (game_frame.cursor_x_norm, game_frame.cursor_y_norm),
            None,
            (cfg.game_width, cfg.game_height),
            cfg.kv_cache_tokens,
        )
        .await?;
    let (g_resp, g_ms) = ollama
        .step(
            &cfg.game_model,
            AgentMode::Game,
            lang,
            "Move forward and look around",
            "",
            None,
            &[],
            std::slice::from_ref(&game_frame.base64),
            (game_frame.cursor_x_norm, game_frame.cursor_y_norm),
            None,
            (cfg.game_width, cfg.game_height),
            cfg.kv_cache_tokens,
        )
        .await?;
    println!(
        "[3/4] GAME VISION WARM    ({}): OK | time={}ms | actions={}",
        cfg.game_model,
        g_ms,
        g_resp.actions.len()
    );

    // 4. Voice round-trip test: Piper Arabic TTS -> resample 16kHz -> Whisper STT
    let sample_phrase = "افتح المتصفح وابحث عن الطقس";
    let piper_wav = synthesize_piper_wav(&cfg.piper_bin, &cfg.piper_model, sample_phrase)?;
    println!("[4/4] PIPER TTS: OK | wav={} bytes", piper_wav.len());
    let wav_16k = resample_wav_to_16k_mono(&piper_wav)?;
    println!("[4/4] RESAMPLE 16kHz: OK | wav={} bytes", wav_16k.len());

    let mut _whisper = WhisperServerManager::start(
        &cfg.whisper_bin,
        &cfg.whisper_model,
        cfg.whisper_port,
        cfg.whisper_threads,
    )?;
    let stt = SttClient::new(cfg.whisper_port);
    if !stt.wait_ready(Duration::from_secs(30)).await {
        anyhow::bail!("whisper-server failed to become ready within 30s");
    }
    let (transcribed, stt_ms) = stt.transcribe_wav(wav_16k, ollama::Language::Ar).await?;
    println!(
        "[4/4] WHISPER STT (ar, {}): OK | time={}ms | output=\"{}\"",
        cfg.whisper_model, stt_ms, transcribed
    );

    println!("=== ALL SELF-TESTS PASSED ===");
    Ok(())
}
