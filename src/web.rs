use crate::agent::AppState;
use crate::input::{CursorSpeed, InputController, MotionProfile};
use crate::ollama::{AgentMode, Language, Urgency};
use crate::prefs;
use crate::screen::capture_jpeg;
use crate::voice::{download_voice_runtimes, is_whisper_hallucination, AudioRecorder};
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use std::sync::atomic::Ordering;
use std::sync::Arc;

const INDEX_HTML: &str = include_str!("../web/index.html");

#[derive(Clone)]
pub struct WebCtx {
    pub state: Arc<AppState>,
    pub recorder: AudioRecorder,
}

/// Any page in the browser can send requests to 127.0.0.1. Only the page served here may, and programs, which name no
/// origin. The host is checked as well: a foreign name can be made to point to this PC.
fn is_own_request(path: &str, headers: &axum::http::HeaderMap) -> bool {
    let read = |name: &str| headers.get(name).map(|v| v.to_str().unwrap_or("?").to_ascii_lowercase());
    let host = read("host");
    let bare = |h: &str| h.rsplit_once(':').filter(|p| p.1.chars().all(|c| c.is_ascii_digit())).map_or(h, |p| p.0).to_string();
    if host.as_deref().is_some_and(|h| !matches!(bare(h).as_str(), "127.0.0.1" | "localhost" | "[::1]")) {
        return false;
    }
    if let Some(from) = read("origin") {
        return host.is_some_and(|h| from == format!("http://{h}"));
    }
    // Pictures and links from a foreign page carry no origin
    path == "/" || !matches!(read("sec-fetch-site").as_deref(), Some("cross-site" | "same-site"))
}

async fn only_own(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    if is_own_request(req.uri().path(), req.headers()) {
        next.run(req).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    }
}

pub fn build_router(ctx: WebCtx) -> Router {
    let router = Router::new();
    // Debug builds can be tested with a recorded command instead of a microphone
    #[cfg(debug_assertions)]
    let router = router.route(
        "/api/debug/wav",
        post(|State(ctx): State<WebCtx>, wav: axum::body::Bytes| async move {
            process_voice_wav(ctx.state, wav.to_vec(), false).await;
        }),
    );
    // The same way as from the open microphone: first the short piece, then the whole
    #[cfg(debug_assertions)]
    let router = router.route(
        "/api/debug/heard",
        post(|State(ctx): State<WebCtx>, wav: axum::body::Bytes| async move {
            let started = std::time::Instant::now();
            stop_at_once(&ctx.state, wav.to_vec()).await;
            let ms = started.elapsed().as_millis();
            let stopped = !ctx.state.running_flag.load(Ordering::Relaxed);
            process_voice_wav(ctx.state, wav.to_vec(), true).await;
            Json(serde_json::json!({ "ms": ms as u64, "stopped": stopped }))
        }),
    );
    router
        .route("/", get(index))
        .route("/api/status", get(api_status))
        .route("/api/screen", get(api_screen))
        .route("/api/command", post(api_command))
        .route("/api/stop", post(api_stop))
        .route("/api/quit", post(api_quit))
        .route("/api/mode", post(api_mode))
        .route("/api/language", post(api_language))
        .route("/api/language/hear", post(api_language_hear))
        .route("/api/language/reply", post(api_language_reply))
        .route("/api/game-bar", post(api_game_bar))
        .route("/api/model", post(api_model))
        .route("/api/model/assign", post(api_model_assign))
        .route("/api/setup/ollama", post(api_setup_ollama))
        .route("/api/window/show", post(api_window_show))
        .route("/api/models/pull", post(api_models_pull))
        .route("/api/models/unload", post(api_models_unload))
        .route("/api/llama/toggle", post(api_llama_toggle))
        .route("/api/llama/model", post(api_llama_model))
        .route("/api/llama/voice", post(api_llama_voice))
        .route("/api/queue/add", post(api_queue_add))
        .route("/api/queue/remove", post(api_queue_remove))
        .route("/api/queue/clear", post(api_queue_clear))
        .route("/api/memory/add", post(api_memory_add))
        .route("/api/memory/delete", post(api_memory_delete))
        .route("/api/memory/clear", post(api_memory_clear))
        .route("/api/memory/toggle", post(api_memory_toggle))
        .route("/api/llama/alone", post(api_llama_alone))
        .route("/api/llama/helper", post(api_llama_helper))
        .route("/api/free", post(api_free))
        .route("/api/translate", post(api_translate))
        .route("/api/auto", post(api_auto))
        .route("/api/rest-look", post(api_rest_look))
        .route("/api/ask-danger", post(api_ask_danger))
        .route("/api/update/restart", post(api_update_restart))
        .route("/api/update/seen", post(api_update_seen))
        .route("/api/trial/hear", post(api_trial_hear))
        .route("/api/ways/clear", post(api_ways_clear))
        .route("/api/update/open", post(api_update_open))
        .route("/api/voice/supertonic", post(api_supertonic))
        .route("/api/look", post(api_look))
        .route("/api/voice/direct", post(api_voice_direct))
        .route("/api/eyes", post(api_eyes))
        .route("/api/only", post(api_only))
        .route("/api/ears", post(api_ears))
        .route("/api/models/delete", post(api_models_delete))
        .route("/api/logs/file", get(api_logs_file))
        .route("/api/logs/open", post(api_logs_open))
        .route("/api/setup/voice", post(api_setup_voice))
        .route("/api/ollama/retry", post(api_ollama_retry))
        .route("/api/ollama/card", post(api_ollama_card))
        .route("/api/resolution", post(api_resolution))
        .route("/api/fps", post(api_fps))
        .route("/api/kv-cache", post(api_kv_cache))
        .route("/api/tts/toggle", post(api_tts_toggle))
        .route("/api/overlay/toggle", post(api_overlay_toggle))
        .route("/api/overlay/test", post(api_overlay_test))
        .route("/api/orb/toggle", post(api_orb_toggle))
        .route("/api/cursor/toggle", post(api_cursor_toggle))
        .route("/api/cursor/speed", post(api_cursor_speed))
        .route("/api/cursor/test", post(api_cursor_test))
        .route("/api/voice/always-listen", post(api_always_listen))
        .route("/api/ptt/toggle", post(api_ptt_toggle))
        .layer(axum::middleware::from_fn(only_own))
        .with_state(ctx)
}

async fn index() -> impl IntoResponse {
    (
        [(
            header::CACHE_CONTROL,
            "no-store, no-cache, must-revalidate",
        )],
        Html(INDEX_HTML),
    )
}

async fn api_status(State(ctx): State<WebCtx>) -> Json<crate::agent::StatusSnapshot> {
    Json(ctx.state.status().await)
}

async fn api_screen(State(ctx): State<WebCtx>) -> Response {
    let running = ctx.state.running_flag.load(Ordering::Relaxed);
    if running {
        let existing = ctx.state.inner.read().await.latest_jpeg.clone();
        if !existing.is_empty() {
            return ([(header::CONTENT_TYPE, "image/jpeg")], existing).into_response();
        }
    }
    let (w, h, q) = ctx.state.active_capture_params().await;
    match tokio::task::spawn_blocking(move || capture_jpeg(w, h, q, true)).await {
        Ok(Ok(f)) => {
            let mut guard = ctx.state.inner.write().await;
            guard.latest_jpeg = f.jpeg_bytes.clone();
            guard.telemetry.capture_ms = f.capture_ms;
            ([(header::CONTENT_TYPE, "image/jpeg")], f.jpeg_bytes).into_response()
        }
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "capture failed").into_response(),
    }
}

#[derive(Deserialize)]
struct CommandReq {
    text: String,
    #[serde(default)]
    mode: Option<AgentMode>,
}

async fn api_command(State(ctx): State<WebCtx>, Json(req): Json<CommandReq>) -> Json<serde_json::Value> {
    ctx.state.start_task(req.text, req.mode).await;
    Json(serde_json::json!({ "ok": true }))
}

async fn api_stop(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    ctx.state.emergency_stop("زر الإيقاف في الواجهة").await;
    Json(serde_json::json!({ "ok": true }))
}

async fn api_quit(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    ctx.state.emergency_stop("إغلاق التطبيق بالكامل").await;
    let st = ctx.state.clone();
    tokio::spawn(async move {
        let _ = st.ollama.unload_all_except(None).await;
        {
            let mut mgr = st.whisper_mgr.lock().unwrap();
            *mgr = None; // drops WhisperServerManager, killing whisper-server.exe cleanly
        }
        {
            let mut lm = st.llama_mgr.lock().unwrap();
            *lm = None; // drops LlamaServerManager, killing llama-server.exe cleanly
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        crate::update::leave();
    });
    Json(serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
struct ModeReq {
    mode: AgentMode,
    /// Also choose the best model and settings for this mode.
    #[serde(default)]
    best: bool,
}

async fn api_mode(State(ctx): State<WebCtx>, Json(req): Json<ModeReq>) -> Json<serde_json::Value> {
    ctx.state.set_mode(req.mode).await;
    if req.best {
        ctx.state.apply_preset(req.mode).await;
    }
    Json(serde_json::json!({ "ok": true, "mode": req.mode }))
}

#[derive(Deserialize)]
struct LangReq {
    language: Language,
}

async fn api_language(State(ctx): State<WebCtx>, Json(req): Json<LangReq>) -> Json<serde_json::Value> {
    ctx.state.set_language(req.language).await;
    prefs::update(|p| {
        p.language = Some(req.language.code().to_string());
        (p.hear_language, p.reply_language) = (None, None);
    });
    ctx.state.follow_ears().await;
    Json(serde_json::json!({ "ok": true, "language": req.language }))
}

#[derive(Deserialize)]
struct LangPick {
    /// "both", "ar" or "en".
    who: String,
}

async fn api_language_hear(State(ctx): State<WebCtx>, Json(req): Json<LangPick>) -> Json<serde_json::Value> {
    ctx.state.set_hear_language(&req.who).await;
    Json(serde_json::json!({ "ok": true }))
}

async fn api_language_reply(State(ctx): State<WebCtx>, Json(req): Json<LangPick>) -> Json<serde_json::Value> {
    ctx.state.set_reply_language(&req.who).await;
    Json(serde_json::json!({ "ok": true }))
}

async fn api_game_bar(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let next = !crate::borderless::ON.fetch_xor(true, Ordering::Relaxed);
    prefs::update(|p| p.game_bar = Some(next));
    let msg = if next { "🎮 الشريط يطلع فوق ماينكرافت: أحولها لشاشة كاملة بدون حدود." } else { "🎮 أترك ماينكرافت مثل ما هي." };
    ctx.state.push_log("info", msg).await;
    Json(serde_json::json!({ "ok": true, "game_bar": next }))
}

async fn api_overlay_toggle(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let next = !ctx.state.overlay.is_enabled();
    ctx.state.overlay.set_enabled(next);
    prefs::update(|p| p.enable_overlay = Some(next));
    ctx.state
        .push_log(
            "info",
            if next {
                "💬 تم تفعيل النص العائم فوق الشاشة."
            } else {
                "تم إخفاء النص العائم فوق الشاشة."
            },
        )
        .await;
    Json(serde_json::json!({ "ok": true, "overlay_enabled": next }))
}

async fn api_orb_toggle() -> Json<serde_json::Value> {
    let next = !crate::orb::is_enabled();
    crate::orb::set_enabled(next);
    prefs::update(|p| p.enable_orb = Some(next));
    Json(serde_json::json!({ "ok": true, "orb_enabled": next }))
}

async fn api_overlay_test(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let lang = ctx.state.language().await;
    let was_enabled = ctx.state.overlay.is_enabled();
    if !was_enabled {
        ctx.state.overlay.set_enabled(true);
    }
    let msg = match lang {
        Language::Ar => "مرحباً! هذا هو النص العائم — يظهر فوق أي تطبيق أو لعبة بدون ما يأخذ التحكم.",
        Language::En => "Hello! This floating overlay stays on top of any app or game without stealing focus.",
    };
    ctx.state.overlay.show_message("SkyRust", msg, lang.is_rtl(), 4000);
    Json(serde_json::json!({ "ok": true, "overlay_enabled": true }))
}

async fn api_cursor_toggle(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let next = !ctx.state.ai_cursor.is_enabled();
    ctx.state.ai_cursor.set_enabled(next);
    prefs::update(|p| p.virtual_cursor = Some(next));
    ctx.state
        .push_log(
            "info",
            if next {
                "🖱️ تم تفعيل المؤشر الثاني المستقل للذكاء الاصطناعي (AI)."
            } else {
                "🖱️ تم التحويل لاستخدام الماوس الأساسي مباشرةً."
            },
        )
        .await;
    Json(serde_json::json!({ "ok": true, "virtual_cursor": next }))
}

#[derive(Deserialize)]
struct CursorSpeedReq {
    speed: CursorSpeed,
}

async fn api_cursor_speed(
    State(ctx): State<WebCtx>,
    Json(req): Json<CursorSpeedReq>,
) -> Json<serde_json::Value> {
    ctx.state.set_cursor_speed(req.speed).await;
    Json(serde_json::json!({ "ok": true, "cursor_speed": req.speed }))
}

async fn api_cursor_test(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let cursor = ctx.state.ai_cursor.clone();
    if !cursor.is_enabled() {
        cursor.set_enabled(true);
    }
    let speed = ctx.state.inner.read().await.cursor_speed;
    let stop_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    tokio::task::spawn_blocking(move || {
        let mut ctrl = InputController::with_cursor(cursor.clone(), true);
        let p_fast = MotionProfile {
            is_game: false,
            urgency: Urgency::Urgent,
            speed,
            is_precision: false,
        };
        let p_careful = MotionProfile {
            is_game: false,
            urgency: Urgency::Careful,
            speed,
            is_precision: true,
        };
        ctrl.smooth_move(280, 320, p_fast, &stop_flag);
        cursor.flash_click();
        std::thread::sleep(std::time::Duration::from_millis(220));
        ctrl.smooth_move(720, 340, p_careful, &stop_flag);
        cursor.flash_click();
        std::thread::sleep(std::time::Duration::from_millis(220));
        ctrl.smooth_move(500, 560, p_fast, &stop_flag);
        cursor.flash_click();
    });
    ctx.state
        .push_log("info", "✨ عرض حركة المؤشر الثاني السلسة (بدون لمس ماوسك).")
        .await;
    Json(serde_json::json!({ "ok": true, "virtual_cursor": true }))
}

#[derive(Deserialize, Default)]
struct AlwaysListenReq {
    #[serde(default)]
    enabled: Option<bool>,
}

async fn api_always_listen(
    State(ctx): State<WebCtx>,
    body: Option<Json<AlwaysListenReq>>,
) -> Json<serde_json::Value> {
    let current = ctx.recorder.is_always_listening();
    let target = body.and_then(|b| b.enabled).unwrap_or(!current);
    match ctx
        .recorder
        .set_always_listen(target, ctx.state.config.vad_threshold)
    {
        Ok(()) => {
            ctx.state.always_listen_flag.store(target, Ordering::Relaxed);
            prefs::update(|p| p.always_listen = Some(target));
            if !target {
                ctx.state.vad_hearing_flag.store(false, Ordering::Relaxed);
            }
            if target {
                crate::agent::wake_mind(&ctx.state);
            }
            ctx.state
                .push_log(
                    "info",
                    if target {
                        "👂 تم تفعيل الاستماع المستمر — تحدث مباشرة بدون ضغط أي زر!"
                    } else {
                        "تم إيقاف الاستماع المستمر."
                    },
                )
                .await;
            Json(serde_json::json!({ "ok": true, "always_listen": target }))
        }
        Err(e) => {
            ctx.state
                .push_log("error", format!("تعذر تفعيل الاستماع المستمر: {e}"))
                .await;
            Json(serde_json::json!({ "ok": false, "error": e.to_string(), "always_listen": false }))
        }
    }
}

#[derive(Deserialize)]
struct ModelReq {
    model: String,
}

async fn api_model(State(ctx): State<WebCtx>, Json(req): Json<ModelReq>) -> Json<serde_json::Value> {
    ctx.state.set_model(req.model).await;
    Json(serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
struct AssignReq {
    model: String,
    role: String,
}

async fn api_model_assign(State(ctx): State<WebCtx>, Json(req): Json<AssignReq>) -> Json<serde_json::Value> {
    ctx.state.assign_model(req.model, &req.role).await;
    Json(serde_json::json!({ "ok": true }))
}

async fn api_window_show() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "ok": true, "shown": crate::appwin::show() }))
}

/// Gets Ollama running: starts it, and downloads it first when it is not on this computer.
async fn provide_ollama(state: &Arc<AppState>) -> anyhow::Result<()> {
    let url = &state.config.ollama_url;
    if crate::ensure_ollama_running(url).await {
        return Ok(());
    }
    if crate::ollama_installed() {
        anyhow::bail!("Ollama مثبت لكنه ما اشتغل. اضغط تشغيل أو أعد تشغيل الجهاز.");
    }
    state.push_log("info", "⬇️ Ollama غير موجود، أثبته أول.").await;
    let st = state.clone();
    let rt = tokio::runtime::Handle::current();
    crate::voice::download_ollama(move |pct, msg| {
        let st = st.clone();
        rt.spawn(async move {
            st.set_download_state(true, "engine", "Ollama", pct, msg, None).await;
        });
    })
    .await?;
    if !crate::ensure_ollama_running(url).await {
        anyhow::bail!("تم تثبيت Ollama لكنه ما اشتغل. اضغط تشغيل.");
    }
    state.refresh_health().await;
    state.push_log("info", "✅ تم تثبيت Ollama وتشغيله.").await;
    Ok(())
}

async fn api_setup_ollama(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    if ctx.state.inner.read().await.download.active {
        return Json(serde_json::json!({ "ok": false, "error": "يوجد تحميل آخر قيد التنفيذ حالياً" }));
    }
    let state = ctx.state.clone();
    state
        .set_download_state(true, "engine", "Ollama", 1, "جاري بدء تنزيل Ollama...", None)
        .await;
    tokio::spawn(async move {
        let res = provide_ollama(&state).await;
        state.refresh_health().await;
        let (pct, msg, err) = match res {
            Ok(()) => (100, "Ollama جاهز ويشتغل.".to_string(), None),
            Err(e) => (0, format!("فشل تثبيت Ollama: {e}"), Some(e.to_string())),
        };
        if err.is_some() {
            state.push_log("error", msg.clone()).await;
        }
        state.set_download_state(false, "engine", "Ollama", pct, msg, err).await;
    });
    Json(serde_json::json!({ "ok": true }))
}

async fn api_models_unload(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let unloaded = ctx.state.unload_all_models().await;
    Json(serde_json::json!({ "ok": true, "unloaded": unloaded }))
}

#[derive(Deserialize, Default)]
struct LlamaToggleReq {
    #[serde(default)]
    enabled: Option<bool>,
}

async fn api_llama_toggle(
    State(ctx): State<WebCtx>,
    body: Option<Json<LlamaToggleReq>>,
) -> Json<serde_json::Value> {
    let cur = ctx.state.llama_mode_flag.load(Ordering::Relaxed);
    let target = body.and_then(|b| b.enabled).unwrap_or(!cur);
    match ctx.state.set_llama_mode(target).await {
        Ok(()) => Json(serde_json::json!({
            "ok": true,
            "llama_mode": ctx.state.llama_mode_flag.load(Ordering::Relaxed),
            "llama_ok": ctx.state.llama_omni.health_check().await
        })),
        Err(e) => {
            ctx.state
                .push_log("error", format!("تعذر تبديل محرك البث المباشر: {e}"))
                .await;
            Json(serde_json::json!({ "ok": false, "error": e.to_string(), "llama_mode": false }))
        }
    }
}

#[derive(Deserialize)]
struct LlamaVoiceReq {
    voice: String,
}

async fn api_llama_voice(
    State(ctx): State<WebCtx>,
    Json(req): Json<LlamaVoiceReq>,
) -> Json<serde_json::Value> {
    let v = ctx.state.set_llama_voice(&req.voice).await;
    Json(serde_json::json!({ "ok": true, "llama_voice": v }))
}

async fn api_llama_model(
    State(ctx): State<WebCtx>,
    Json(req): Json<ModelReq>,
) -> Json<serde_json::Value> {
    match ctx.state.set_llama_model(req.model).await {
        Ok(id) => Json(serde_json::json!({
            "ok": true,
            "llama_model": id,
            "llama_ok": ctx.state.llama_omni.health_check().await
        })),
        Err(e) => {
            ctx.state
                .push_log("error", format!("تعذر تبديل موديل البث المباشر: {e}"))
                .await;
            Json(serde_json::json!({ "ok": false, "error": e.to_string() }))
        }
    }
}

#[derive(Deserialize)]
struct KvCacheReq {
    tokens: u32,
}

async fn api_kv_cache(
    State(ctx): State<WebCtx>,
    Json(req): Json<KvCacheReq>,
) -> Json<serde_json::Value> {
    match ctx.state.set_kv_cache(req.tokens).await {
        Ok(norm) => {
            prefs::update(|p| p.kv_cache_tokens = Some(norm));
            Json(serde_json::json!({ "ok": true, "kv_cache_tokens": norm }))
        }
        Err(e) => {
            ctx.state
                .push_log("error", format!("تعذر تغيير حجم KV-Cache: {e}"))
                .await;
            Json(serde_json::json!({ "ok": false, "error": e.to_string() }))
        }
    }
}

#[derive(Deserialize)]
struct QueueAddReq {
    text: String,
    #[serde(default)]
    mode: Option<AgentMode>,
}

async fn api_queue_add(
    State(ctx): State<WebCtx>,
    Json(req): Json<QueueAddReq>,
) -> Json<serde_json::Value> {
    ctx.state.enqueue_task(req.text, req.mode).await;
    Json(serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
struct IdReq {
    id: u64,
}

async fn api_queue_remove(
    State(ctx): State<WebCtx>,
    Json(req): Json<IdReq>,
) -> Json<serde_json::Value> {
    ctx.state.remove_queued_task(req.id).await;
    Json(serde_json::json!({ "ok": true }))
}

async fn api_queue_clear(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    ctx.state.clear_queue().await;
    Json(serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
struct MemoryAddReq {
    text: String,
}

async fn api_memory_add(
    State(ctx): State<WebCtx>,
    Json(req): Json<MemoryAddReq>,
) -> Json<serde_json::Value> {
    let item = ctx.state.write_memory(req.text).await;
    Json(serde_json::json!({ "ok": item.is_some(), "item": item }))
}

async fn api_memory_delete(
    State(ctx): State<WebCtx>,
    Json(req): Json<IdReq>,
) -> Json<serde_json::Value> {
    let ok = ctx.state.delete_memory(req.id).await;
    Json(serde_json::json!({ "ok": ok }))
}

#[derive(Deserialize)]
struct OnlyReq {
    /// The window of the program, 0 for the whole computer.
    window: isize,
}

async fn api_only(State(ctx): State<WebCtx>, Json(req): Json<OnlyReq>) -> Json<serde_json::Value> {
    if !crate::only::choose((req.window != 0).then_some(req.window)) {
        return Json(serde_json::json!({ "ok": false, "error": "هذا التطبيق انقفل. اختر غيره." }));
    }
    ctx.state.invalidate_status_cache();
    let now = crate::only::name().map_or("الجهاز كامل".to_string(), |n| format!("«{}» بس", crate::agent::short_title(&n)));
    ctx.state.push_log("info", format!("🎯 أشتغل على {now}")).await;
    Json(serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
struct EyesReq {
    eyes: u8,
}

async fn api_eyes(State(ctx): State<WebCtx>, Json(req): Json<EyesReq>) -> Json<serde_json::Value> {
    ctx.state.set_eyes(req.eyes).await;
    Json(serde_json::json!({ "ok": true, "eyes": req.eyes }))
}

#[derive(Deserialize)]
struct EarsReq {
    who: String,
}

/// Who hears the user. Nemotron and Cohere are downloaded the first time they are chosen.
async fn api_ears(State(ctx): State<WebCtx>, Json(req): Json<EarsReq>) -> Json<serde_json::Value> {
    let cohere = req.who == "cohere";
    let here = match req.who.as_str() {
        "cohere" => crate::cohere::installed(),
        "nemotron" => crate::nemotron::installed(),
        "whisper" => true,
        _ => return Json(serde_json::json!({ "ok": false, "error": "unknown" })),
    };
    if here {
        let state = ctx.state.clone();
        tokio::spawn(async move { state.set_ears(&req.who).await });
        return Json(serde_json::json!({ "ok": true }));
    }
    let name = if cohere { "Cohere" } else { "Nemotron" };
    if ctx.state.inner.read().await.download.active {
        return Json(serde_json::json!({ "ok": false, "error": "يوجد تحميل آخر قيد التنفيذ حالياً" }));
    }
    let state = ctx.state.clone();
    begin_voice(&state, name).await;
    tokio::spawn(async move { get_voice(&state, name).await });
    Json(serde_json::json!({ "ok": true }))
}

async fn begin_voice(state: &Arc<AppState>, name: &str) {
    state.set_download_state(true, "voice", name, 1, format!("جاري بدء تنزيل {name}..."), None).await;
}

/// Downloads "Nemotron", "Cohere" or "Supertonic" and uses it from then on.
async fn get_voice(state: &Arc<AppState>, name: &'static str) -> Result<(), String> {
    let shown = state.clone();
    let rt = tokio::runtime::Handle::current();
    let show = move |pct, msg: String| {
        let st = shown.clone();
        rt.spawn(async move { st.set_download_state(true, "voice", name, pct, msg, None).await });
    };
    let res = match name {
        "Cohere" => crate::cohere::download(show).await,
        "Nemotron" => crate::nemotron::download(show).await,
        _ => crate::supertonic::download(show).await,
    };
    // The last progress message may still be on its way
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    if let Err(e) = res {
        let msg = format!("فشل تحميل {name}: {e}");
        state.set_download_state(false, "voice", name, 0, msg.clone(), Some(e.to_string())).await;
        state.push_log("error", format!("❌ {msg}")).await;
        return Err(msg);
    }
    state.set_download_state(false, "voice", name, 100, format!("تم تحميل {name} ✅"), None).await;
    match name {
        "Supertonic" => state.set_supertonic(true).await,
        _ => state.set_ears(&name.to_lowercase()).await,
    }
    Ok(())
}

#[derive(Deserialize)]
struct AutoReq {
    /// The suggested model somebody chose at the first start. Without it, whoever has a model keeps it.
    #[serde(default)]
    model: Option<String>,
}

/// All suggested settings with one press. What they need and is missing on this PC is downloaded, one after the other:
/// first the model, no command works without it.
async fn api_auto(State(ctx): State<WebCtx>, Json(req): Json<AutoReq>) -> Json<serde_json::Value> {
    use crate::config::auto;
    let state = ctx.state.clone();
    if state.inner.read().await.download.active {
        return Json(serde_json::json!({ "ok": false, "error": "يوجد تحميل آخر قيد التنفيذ حالياً" }));
    }
    let chosen = match req.model.as_deref() {
        None => None,
        Some(m) => match [auto::MODEL, auto::SMALL_MODEL].into_iter().find(|s| *s == m) {
            Some(m) => Some(m),
            None => return Json(serde_json::json!({ "ok": false, "error": "unknown" })),
        },
    };
    tokio::spawn(async move {
        let mut failed = Vec::new();
        let st = state.status().await;
        let wanted = chosen.or_else(|| (st.available_models.is_empty() && !st.llama_mode).then(crate::card::fitting_model));
        if let Some(model) = wanted {
            let here = st.available_models.iter().any(|m| m == model);
            if !here {
                begin_model(&state, model).await;
            }
            match if here { Ok(()) } else { get_model(&state, model).await } {
                Ok(()) => {
                    for role in ["desktop", "game"] {
                        state.assign_model(model.to_string(), role).await;
                    }
                }
                Err(e) => failed.push(e),
            }
        }
        state.auto_settings().await;
        if !(st.whisper_ok && st.piper_ok) {
            begin_voice_files(&state).await;
            failed.extend(get_voice_files(&state).await.err());
        }
        for (name, here) in [("Nemotron", crate::nemotron::installed()), ("Supertonic", crate::supertonic::installed())] {
            if !here {
                begin_voice(&state, name).await;
                failed.extend(get_voice(&state, name).await.err());
            }
        }
        // A later download hides that an earlier one failed
        if let Some(e) = failed.first() {
            state.set_download_state(false, "auto", "auto", 0, e.clone(), Some(e.clone())).await;
        }
    });
    Json(serde_json::json!({ "ok": true }))
}

async fn api_voice_direct(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let on = !ctx.state.direct_voice.load(Ordering::Relaxed);
    match ctx.state.set_direct_voice(on).await {
        Ok(()) => Json(serde_json::json!({ "ok": true, "direct_voice": on })),
        Err(e) => Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
    }
}

async fn api_llama_alone(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let on = !ctx.state.live_alone.load(Ordering::Relaxed);
    match ctx.state.set_live_alone(on).await {
        Ok(()) => Json(serde_json::json!({ "ok": true, "live_alone": on })),
        Err(e) => Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
    }
}

async fn api_llama_helper(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let on = !ctx.state.live_helper.load(Ordering::Relaxed);
    ctx.state.set_live_helper(on).await;
    Json(serde_json::json!({ "ok": true, "live_helper": on }))
}

/// As if somebody began to speak, for trying it out without a microphone. Debug builds only.
async fn api_look(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    if cfg!(debug_assertions) {
        crate::agent::open_eyes(&ctx.state);
    }
    Json(serde_json::json!({ "ok": cfg!(debug_assertions) }))
}

#[derive(Deserialize)]
struct SupertonicReq {
    on: bool,
}

/// Who speaks the replies. Supertonic is downloaded the first time it is chosen.
async fn api_supertonic(State(ctx): State<WebCtx>, Json(req): Json<SupertonicReq>) -> Json<serde_json::Value> {
    let state = ctx.state.clone();
    if !req.on || crate::supertonic::installed() {
        tokio::spawn(async move { state.set_supertonic(req.on).await });
        return Json(serde_json::json!({ "ok": true }));
    }
    if state.inner.read().await.download.active {
        return Json(serde_json::json!({ "ok": false, "error": "يوجد تحميل آخر قيد التنفيذ حالياً" }));
    }
    begin_voice(&state, "Supertonic").await;
    tokio::spawn(async move { get_voice(&state, "Supertonic").await });
    Json(serde_json::json!({ "ok": true }))
}

async fn api_rest_look(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let on = !ctx.state.rest_look.load(Ordering::Relaxed);
    ctx.state.set_rest_look(on).await;
    Json(serde_json::json!({ "ok": true, "rest_look": on }))
}

/// Only in builds for trying things out: a recording instead of the microphone.
async fn api_trial_hear(State(ctx): State<WebCtx>, Json(req): Json<serde_json::Value>) -> Json<serde_json::Value> {
    let wav = if cfg!(debug_assertions) { req["file"].as_str().and_then(|f| std::fs::read(f).ok()) } else { None };
    let ok = wav.is_some();
    if let Some(wav) = wav {
        process_voice_wav(ctx.state.clone(), wav, false).await;
    }
    Json(serde_json::json!({ "ok": ok }))
}

async fn api_ask_danger(State(ctx): State<WebCtx>, Json(req): Json<serde_json::Value>) -> Json<serde_json::Value> {
    let Some(kind) = req["what"].as_str().and_then(crate::danger::Kind::named) else {
        return Json(serde_json::json!({ "ok": false }));
    };
    let on = !kind.asks();
    ctx.state.set_ask_danger(kind, on).await;
    Json(serde_json::json!({ "ok": true, "on": on }))
}

async fn api_ways_clear(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    crate::ways::clear();
    ctx.state.push_log("info", "🧠 مسحت كل الطرق المحفوظة.").await;
    Json(serde_json::json!({ "ok": true }))
}

/// The page with the newer version, in the browser of the user.
async fn api_update_open() -> Json<serde_json::Value> {
    use std::os::windows::process::CommandExt;
    let ok = std::process::Command::new("cmd").args(["/C", "start", "", crate::update::PAGE]).creation_flags(0x0800_0000).spawn().is_ok();
    Json(serde_json::json!({ "ok": ok }))
}

/// Ends the program and starts it again, with the new version if one is waiting.
async fn api_update_restart(ctx: State<WebCtx>) -> Json<serde_json::Value> {
    crate::update::again();
    api_quit(ctx).await
}

async fn api_update_seen() -> Json<serde_json::Value> {
    crate::update::seen();
    Json(serde_json::json!({ "ok": true }))
}

async fn api_translate(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let on = !ctx.state.translate.load(Ordering::Relaxed);
    ctx.state.set_translate(on).await;
    Json(serde_json::json!({ "ok": true, "translate": on }))
}

async fn api_free(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let on = !crate::ollama::FREE.load(Ordering::Relaxed);
    ctx.state.set_free(on).await;
    Json(serde_json::json!({ "ok": true, "free_model": on }))
}

async fn api_memory_toggle(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let on = !ctx.state.use_memory.load(Ordering::Relaxed);
    ctx.state.set_use_memory(on).await;
    Json(serde_json::json!({ "ok": true, "use_memory": on }))
}

#[derive(Deserialize)]
struct DeleteModelReq {
    model: String,
}

async fn api_models_delete(State(ctx): State<WebCtx>, Json(req): Json<DeleteModelReq>) -> Json<serde_json::Value> {
    match ctx.state.delete_model(req.model).await {
        Ok(()) => {
            ctx.state.invalidate_status_cache();
            Json(serde_json::json!({ "ok": true }))
        }
        Err(e) => Json(serde_json::json!({ "ok": false, "error": format!("تعذر حذف الموديل: {e}") })),
    }
}

async fn api_memory_clear(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    ctx.state.clear_memories().await;
    Json(serde_json::json!({ "ok": true }))
}

async fn api_logs_file(State(ctx): State<WebCtx>) -> Response {
    let text = ctx.state.file_log.read_tail(64 * 1024);
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response()
}

async fn api_logs_open(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let path = ctx.state.file_log.path().to_string_lossy().to_string();
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", &path])
        .spawn();
    Json(serde_json::json!({ "ok": true, "path": path }))
}

#[derive(Deserialize)]
struct PullModelReq {
    model: String,
}

async fn api_models_pull(
    State(ctx): State<WebCtx>,
    Json(req): Json<PullModelReq>,
) -> Json<serde_json::Value> {
    let model = req.model.trim().to_string();
    if model.is_empty() {
        return Json(serde_json::json!({ "ok": false, "error": "يرجى إدخال اسم الموديل" }));
    }
    if ctx.state.inner.read().await.download.active {
        return Json(serde_json::json!({ "ok": false, "error": "يوجد تحميل آخر قيد التنفيذ حالياً" }));
    }

    let state = ctx.state.clone();
    begin_model(&state, &model).await;
    tokio::spawn(async move { get_model(&state, &model).await });
    Json(serde_json::json!({ "ok": true }))
}

async fn begin_model(state: &Arc<AppState>, model: &str) {
    state.set_download_state(true, "ollama", model, 1, format!("جاري بدء تحميل {model}..."), None).await;
    state.push_log("info", format!("⬇️ بدء تحميل الموديل: {model}")).await;
}

async fn get_model(state: &Arc<AppState>, model: &str) -> Result<(), String> {
    let state_cb = state.clone();
    let model_cb = model.to_string();
    let rt = tokio::runtime::Handle::current();
    let on_progress = move |pct, msg| {
        let st = state_cb.clone();
        let m = model_cb.clone();
        rt.spawn(async move {
            st.set_download_state(true, "ollama", &m, pct, msg, None)
                .await;
        });
    };
    // Only the LFM3 live files come without Ollama
    let ready = if model.starts_with("live:lfm3") { Ok(()) } else { provide_ollama(state).await };
    let res = match (ready, model.strip_prefix("live:")) {
        (Err(e), _) => Err(e),
        (_, Some(id)) => crate::llama_rt::install_live_model(id, &state.ollama, on_progress).await,
        (_, None) => state.ollama.pull_model(model, on_progress).await,
    };

    match res {
        Ok(()) => {
            state.refresh_health().await;
            state
                .set_download_state(
                    false,
                    "ollama",
                    model,
                    100,
                    format!("تم تحميل {model} بنجاح وجاهز للاستخدام ✅"),
                    None,
                )
                .await;
            state
                .push_log("info", format!("✅ اكتمل تحميل الموديل: {model}"))
                .await;
            Ok(())
        }
        Err(e) => {
            let msg = format!("فشل تحميل {model}: {e}");
            state
                .set_download_state(false, "ollama", model, 0, msg.clone(), Some(e.to_string()))
                .await;
            state.push_log("error", format!("❌ {msg}")).await;
            Err(msg)
        }
    }
}

async fn api_setup_voice(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    if ctx.state.inner.read().await.download.active {
        return Json(serde_json::json!({ "ok": false, "error": "يوجد تحميل آخر قيد التنفيذ حالياً" }));
    }

    let state = ctx.state.clone();
    begin_voice_files(&state).await;
    tokio::spawn(async move { get_voice_files(&state).await });
    Json(serde_json::json!({ "ok": true }))
}

async fn begin_voice_files(state: &Arc<AppState>) {
    state.set_download_state(true, "voice", "whisper+piper", 1, "جاري فحص وتجهيز محركات الصوت العربي...", None).await;
    state.push_log("info", "🎙️ بدء فحص وتحميل محركات الصوت العربي (Whisper + Piper)...").await;
}

async fn get_voice_files(state: &Arc<AppState>) -> Result<(), String> {
    let state_cb = state.clone();
    let rt = tokio::runtime::Handle::current();
    let cfg = state.config.clone();
    let res = download_voice_runtimes(&cfg, move |pct, msg| {
        let st = state_cb.clone();
        rt.spawn(async move {
            st.set_download_state(true, "voice", "whisper+piper", pct, msg, None)
                .await;
        });
    })
    .await;

    match res {
        Ok(downloaded) => {
            state.ensure_whisper_started().await;
            let _ = state.stt.wait_ready(std::time::Duration::from_secs(15)).await;
            state.refresh_health().await;
            let msg = if downloaded {
                "تم تحميل وتفعيل محركات الصوت العربي بنجاح ✅"
            } else {
                "جميع محركات الصوت العربي مثبّتة وجاهزة بالفعل ✅"
            };
            state
                .set_download_state(false, "voice", "whisper+piper", 100, msg, None)
                .await;
            state.push_log("info", format!("✅ {msg}")).await;
            Ok(())
        }
        Err(e) => {
            let msg = format!("فشل تجهيز محركات الصوت العربي: {e}");
            state
                .set_download_state(
                    false,
                    "voice",
                    "whisper+piper",
                    0,
                    msg.clone(),
                    Some(e.to_string()),
                )
                .await;
            state.push_log("error", format!("❌ {msg}")).await;
            Err(msg)
        }
    }
}

/// "Run it on the card": Ollama starts again, this time with the card inside the processor.
async fn api_ollama_card(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let busy = ctx.state.running_flag.load(std::sync::atomic::Ordering::SeqCst) || ctx.state.inner.read().await.download.active;
    if busy {
        return Json(serde_json::json!({ "ok": false, "error": "فيه أمر أو تحميل شغال، جرب بعد ما يخلص" }));
    }
    let _ = tokio::task::spawn_blocking(crate::card::switch_on).await;
    let ok = crate::ensure_ollama_running(&ctx.state.config.ollama_url).await;
    ctx.state.refresh_health().await;
    let msg = if ok { "🔁 أعدت تشغيل Ollama عشان يستخدم كرت الشاشة. جرب أمر الحين." } else { "⚠️ أعدت تشغيل Ollama بس ما رد." };
    ctx.state.push_log("info", msg).await;
    Json(serde_json::json!({ "ok": ok, "error": if ok { "" } else { "Ollama ما اشتغل. أعد تشغيل الجهاز." } }))
}

async fn api_ollama_retry(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let ok = crate::ensure_ollama_running(&ctx.state.config.ollama_url).await;
    ctx.state.refresh_health().await;
    Json(serde_json::json!({ "ok": true, "ollama_ok": ok }))
}

#[derive(Deserialize)]
struct FpsReq {
    target_fps: f32,
    #[serde(default)]
    frames_per_step: Option<usize>,
}

async fn api_fps(State(ctx): State<WebCtx>, Json(req): Json<FpsReq>) -> Json<serde_json::Value> {
    ctx.state
        .set_fps(req.target_fps, req.frames_per_step)
        .await;
    let st = ctx.state.status().await;
    prefs::update(|p| {
        p.target_fps = Some(st.target_fps);
        p.frames_per_step = Some(st.frames_per_step);
    });
    Json(serde_json::json!({
        "ok": true,
        "target_fps": st.target_fps,
        "frames_per_step": st.frames_per_step
    }))
}

#[derive(Deserialize)]
struct ResolutionReq {
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    /// Part of the screen instead of a fixed size.
    #[serde(default)]
    percent: Option<u8>,
    #[serde(default)]
    target: Option<String>,
}

async fn api_resolution(
    State(ctx): State<WebCtx>,
    Json(req): Json<ResolutionReq>,
) -> Json<serde_json::Value> {
    if let Some(percent) = req.percent {
        ctx.state.set_picture_percent(percent, req.target.as_deref() == Some("game")).await;
    } else if req.width > 0 && req.height > 0 {
        ctx.state.set_resolution(req.width, req.height, req.target.as_deref()).await;
    }
    let st = ctx.state.status().await;
    if req.percent.is_none() {
        prefs::update(|p| {
            p.desktop_res = Some((st.desktop_res[0], st.desktop_res[1]));
            p.game_res = Some((st.game_res[0], st.game_res[1]));
        });
    }
    Json(serde_json::json!({
        "ok": true,
        "active_res": st.active_res,
        "desktop_res": st.desktop_res,
        "game_res": st.game_res
    }))
}

async fn api_tts_toggle(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let prev = ctx.state.tts_flag.load(Ordering::Relaxed);
    let next = !prev;
    ctx.state.tts_flag.store(next, Ordering::Relaxed);
    prefs::update(|p| p.enable_tts = Some(next));
    ctx.state
        .push_log(
            "info",
            if next {
                "🔊 تم تفعيل الرد الصوتي."
            } else {
                "🔇 تم كتم الرد الصوتي."
            },
        )
        .await;
    Json(serde_json::json!({ "ok": true, "tts_enabled": next }))
}

async fn api_ptt_toggle(State(ctx): State<WebCtx>) -> Json<serde_json::Value> {
    let is_rec = ctx.recorder.is_recording();

    if !is_rec {
        match ctx.recorder.start() {
            Ok(()) => {
                ctx.state.recording_flag.store(true, Ordering::Relaxed);
                ctx.state.push_log("info", "🎙️ جاري التسجيل الصوتي... اضغط مرة أخرى للإرسال.").await;
                Json(serde_json::json!({ "ok": true, "recording": true }))
            }
            Err(e) => {
                ctx.state.push_log("error", format!("تعذر فتح الميكروفون: {e}")).await;
                Json(serde_json::json!({ "ok": false, "error": e.to_string() }))
            }
        }
    } else {
        let wav_res = ctx.recorder.stop_and_wav();
        ctx.state.recording_flag.store(false, Ordering::Relaxed);
        match wav_res {
            Ok(wav) => {
                let state = ctx.state.clone();
                tokio::spawn(async move {
                    process_voice_wav(state, wav, false).await;
                });
                Json(serde_json::json!({ "ok": true, "recording": false }))
            }
            Err(e) => {
                ctx.state.push_log("warn", format!("تنبيه صوتي: {e}")).await;
                Json(serde_json::json!({ "ok": false, "error": e.to_string() }))
            }
        }
    }
}

pub fn is_voice_stop_command(text: &str) -> bool {
    let lower = text.to_lowercase();
    let stripped: String = lower
        .chars()
        .map(|c| {
            if matches!(
                c,
                '.' | ',' | '!' | '?' | '؟' | '،' | '…' | ':' | ';' | '"' | '\''
            ) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let norm = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    const STOP_PHRASES: &[&str] = &[
        "stop",
        "no stop",
        "stop it",
        "stop now",
        "stop stop",
        "stop stop stop",
        "just stop",
        "stop please",
        "stop everything",
        "stop the task",
        "please stop",
        "ok stop",
        "okay stop",
        "wait stop",
        "cancel",
        "abort",
        "توقف",
        "قف",
        "وقف",
        "لا وقف",
        "لا توقف",
        "خلاص",
        "خلاص وقف",
        "إيقاف",
        "ايقاف",
        "إلغاء",
        "الغاء",
        "بس وقف",
        "بس خلاص",
    ];
    // "No no no stop stop stop", however often
    let only = |w: &str| matches!(w, "no" | "stop" | "please" | "now" | "ok" | "okay" | "wait" | "just" | "لا" | "وقف" | "توقف" | "قف" | "خلاص" | "بس");
    let ends = |w: &str| matches!(w, "stop" | "وقف" | "توقف" | "قف");
    STOP_PHRASES.contains(&norm.as_str()) || norm.split(' ').all(only) && norm.split(' ').any(ends)
}

/// When "stop" was carried out before the end of the silence, and how long that recording was.
static STOPPED: std::sync::Mutex<Option<(std::time::Instant, usize)>> = std::sync::Mutex::new(None);

/// "Stop" said while something runs or waits: heard a quarter of a second after the word, not after a whole
/// second of silence. Anything else is left to `process_voice_wav`.
pub async fn stop_at_once(state: &Arc<AppState>, wav: Vec<u8>) {
    let live = state.llama_mode_flag.load(Ordering::Relaxed);
    let busy = state.running_flag.load(Ordering::Relaxed) || state.long_task_running() || !state.inner.read().await.task_queue.is_empty() || (live && state.direct_voice.load(Ordering::Relaxed));
    if !busy {
        return; // a short task has already ended with the first sound
    }
    let (n, sound) = (wav.len(), wav.clone());
    let hears = state.hear_language();
    let mut text = String::new();
    if crate::cohere::is_on() {
        let sound = sound.clone();
        if let Ok(Ok((t, _))) = tokio::task::spawn_blocking(move || crate::cohere::hear(&sound, hears != "en")).await {
            text = t;
        }
    } else if hears == "en" && crate::nemotron::is_on() {
        if let Ok(Ok((t, _))) = tokio::task::spawn_blocking(move || crate::nemotron::hear_all(&sound)).await {
            text = t;
        }
    }
    if text.is_empty() {
        text = state.stt.transcribe_in(wav, state.whisper_language()).await.map(|t| t.0).unwrap_or_default();
    }
    if is_voice_stop_command(&crate::intent::fix_heard(&text)) {
        *STOPPED.lock().unwrap() = Some((std::time::Instant::now(), n));
        state.push_log("user", format!("🗣️ {text}")).await;
        state.emergency_stop(&format!("أمر صوتي: {}", text.trim())).await;
    }
}

/// Speculative pre-silence STT job keyed by `voice::current_vad_gen()`.
struct SpeculativeJob {
    gen: u64,
    started: std::time::Instant,
    rx: tokio::sync::watch::Receiver<Option<(String, u128)>>,
}

static SPEC_CACHE: std::sync::Mutex<Option<SpeculativeJob>> = std::sync::Mutex::new(None);

fn matches_spec_gen(job_gen: u64, current_gen: u64, age: std::time::Duration) -> bool {
    job_gen == current_gen && age < std::time::Duration::from_secs(6)
}

/// Runs speech-to-text eagerly at ~380ms of trailing silence so the result is ready
/// (or nearly ready) by the time `vad_silence_ms` elapses. If the user resumes speaking,
/// `voice::current_vad_gen()` advances and the cached job is ignored.
pub async fn pretranscribe_speculative(state: Arc<AppState>, gen: u64, wav_16k: Vec<u8>) {
    if state.running_flag.load(Ordering::Relaxed)
        || state.llama_mode_flag.load(Ordering::Relaxed)
        || crate::voice::current_vad_gen() != gen
    {
        return;
    }
    let hears = state.hear_language();
    // Nemotron already streams English live while speaking.
    if hears == "en" && crate::nemotron::is_on() && !crate::cohere::is_on() {
        return;
    }
    let (tx, rx) = tokio::sync::watch::channel(None);
    *SPEC_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some(SpeculativeJob {
        gen,
        started: std::time::Instant::now(),
        rx,
    });

    let result = if crate::cohere::is_on() {
        tokio::task::spawn_blocking(move || crate::cohere::hear(&wav_16k, hears != "en"))
            .await
            .ok()
            .and_then(|r| r.ok())
    } else if state.stt.health_check().await {
        state
            .stt
            .transcribe_in(wav_16k, state.whisper_language())
            .await
            .ok()
    } else {
        None
    };

    if let Some((heard, ms)) = result {
        if crate::voice::current_vad_gen() == gen {
            if crate::intent::is_clear_command(&crate::intent::fix_heard(&heard)) {
                crate::voice::heard_clear(gen);
            }
            let _ = tx.send(Some((heard, ms)));
        }
    }
}

async fn take_speculative_result(gen: u64) -> Option<(String, u128)> {
    let mut rx = {
        let mut guard = SPEC_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let job = guard.take()?;
        if !matches_spec_gen(job.gen, gen, job.started.elapsed()) {
            return None;
        }
        job.rx
    };
    let wait_start = std::time::Instant::now();
    if let Some((heard, _)) = rx.borrow().clone() {
        return (!heard.trim().is_empty()).then_some((heard, wait_start.elapsed().as_millis()));
    }
    let changed = tokio::time::timeout(std::time::Duration::from_secs(15), rx.changed()).await;
    if matches!(changed, Ok(Ok(()))) {
        if let Some((heard, _)) = rx.borrow().clone() {
            return (!heard.trim().is_empty()).then_some((heard, wait_start.elapsed().as_millis()));
        }
    }
    None
}

pub async fn process_voice_wav(state: Arc<AppState>, wav_16k: Vec<u8>, from_vad: bool) {
    hear_voice_wav(state.clone(), wav_16k, from_vad).await;
    // Whatever it was, it is decided now: a voice that still waits may go on
    state.tts.resume();
}

async fn hear_voice_wav(state: Arc<AppState>, wav_16k: Vec<u8>, from_vad: bool) {
    // The rest of a "stop" that was already carried out: only silence was added since
    let done = STOPPED.lock().unwrap().take().filter(|(at, _)| at.elapsed() < std::time::Duration::from_secs(4));
    if from_vad && done.is_some_and(|(_, n)| wav_16k.len() <= n + state.config.vad_silence_ms as usize * 32 + 10_000) {
        return;
    }
    state.look_ahead();
    // Kept only while a yes or no is waited for
    let spare = state.asks_danger().then(|| wav_16k.clone());
    // Direct voice-to-action on Llama Omni (bypasses Whisper STT completely — 0ms STT!)
    let during_long = from_vad && state.long_task_running();
    if state.llama_mode_flag.load(Ordering::Relaxed) && state.llama_omni.health_check().await {
        let asking = state.is_asking();
        if during_long || asking {
            let schema = serde_json::json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"]
            });
            let prompt = "Write down exactly what is said in this recording. If nobody speaks, use an empty text.";
            let heard = state.llama_omni.look(prompt, &[], Some(&wav_16k), &schema).await;
            let text = heard.ok().and_then(|v| v["text"].as_str().map(str::to_string)).unwrap_or_default();
            if state.is_answer(&text) {
                state.push_log("user", format!("🗣️ {text}")).await;
                state.start_task(text, None).await;
                return;
            }
            if during_long {
                state.hear_during_long_task(text).await;
                return;
            }
        }
        let direct = state.direct_voice.load(Ordering::Relaxed) && crate::llama_rt::hears(&state.inner.read().await.llama_model);
        // Written down first and understood afterwards: doing both at once it reworded the command. "Open YouTube"
        // became "open youtube, so i will click the youtube icon in the taskbar".
        // It writes English in 0.2 s without mistakes; Arabic is left to Whisper, which knows it better.
        let english = state.hear_language() == "en";
        let ears = crate::cohere::is_on() || english && crate::nemotron::is_on() || !english && state.stt.health_check().await;
        if direct || !ears {
            let started = std::time::Instant::now();
            let schema = serde_json::json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"]
            });
            let prompt = "Write down exactly what is said in this recording. If nobody speaks, use an empty text.";
            match state.llama_omni.look(prompt, &[], Some(&wav_16k), &schema).await {
                Ok(v) => {
                    let heard = v["text"].as_str().unwrap_or_default().to_string();
                    act_on_heard(state, heard, started.elapsed().as_millis(), from_vad, during_long, spare).await;
                }
                Err(_) => state.start_voice_omni_task(wav_16k).await,
            }
            return;
        }
    }
    let lang = state.language().await;
    let hears = state.hear_language();
    // Reuse speculative pre-silence transcription if it matches this exact utterance generation.
    if from_vad {
        let cur_gen = crate::voice::current_vad_gen();
        if let Some((heard, wait_ms)) = take_speculative_result(cur_gen).await {
            act_on_heard(state, heard, wait_ms, from_vad, during_long, spare).await;
            return;
        }
    }
    if crate::cohere::is_on() {
        let sound = wav_16k.clone();
        // Told that it is Arabic it also writes the English words in between; the other way round it does not
        match tokio::task::spawn_blocking(move || crate::cohere::hear(&sound, hears != "en")).await {
            Ok(Ok((heard, ms))) if !heard.is_empty() => {
                act_on_heard(state, heard, ms, from_vad, during_long, spare).await;
                return;
            }
            Ok(Err(e)) => state.push_log("warn", format!("Cohere: {e}")).await,
            _ => {}
        }
    }
    if hears == "en" && crate::nemotron::is_on() {
        let sound = wav_16k.clone();
        match tokio::task::spawn_blocking(move || crate::nemotron::hear(&sound)).await {
            Ok(Ok((heard, ms))) if !heard.is_empty() => {
                act_on_heard(state, heard, ms, from_vad, during_long, spare).await;
                return;
            }
            Ok(Err(e)) => state.push_log("warn", format!("Nemotron: {e}")).await,
            _ => {} // nothing heard: Whisper knows lone words better
        }
    }
    if !state.stt.health_check().await {
        let starting = state.whisper_mgr.lock().unwrap().is_some();
        let msg = match (starting, lang) {
            (true, Language::Ar) => "محرك الصوت يجهز، جرّب بعد ثواني.",
            (true, Language::En) => "The voice engine is still starting. Try again in a few seconds.",
            (false, Language::Ar) => "ما أقدر أسمعك: ملفات الصوت غير محمّلة. حمّلها من صفحة الإعدادات.",
            (false, Language::En) => "I can't hear you: the voice files are missing. Download them from Settings.",
        };
        state.push_log("warn", msg).await;
        state.inner.write().await.last_reply = msg.to_string();
        if !from_vad {
            state.overlay.show_message("SkyRust", msg, lang.is_rtl(), 5000);
        }
        return;
    }
    if !from_vad {
        state.push_log("info", "🧠 جاري تحويل الصوت إلى نص...").await;
    }
    match state.stt.transcribe_in(wav_16k, state.whisper_language()).await {
        Ok((heard, stt_ms)) => act_on_heard(state, heard, stt_ms, from_vad, during_long, spare).await,
        Err(e) => {
            state
                .push_log("error", format!("خطأ في Whisper STT: {e}"))
                .await;
        }
    }
}

/// "نعم" to an open question while English is listened for comes out as something else: a short sound that is neither an
/// answer nor a command is heard once more, as Arabic.
async fn second_ear(state: &Arc<AppState>, heard: &str, sound: Option<Vec<u8>>) -> Option<String> {
    let sound = sound?;
    let other = sound.len() > 96_000 || is_whisper_hallucination(heard) || crate::intent::looks_like_command(heard) || crate::danger::yes_or_no(heard).is_some() || is_voice_stop_command(heard);
    if other || !state.asks_danger() || !state.stt.health_check().await {
        return None;
    }
    let text = state.stt.transcribe_in(sound, "ar").await.ok()?.0;
    state.push_log("info", format!("👂 مرة ثانية بالعربي: «{text}»")).await;
    crate::danger::yes_or_no(&text).is_some().then_some(text)
}

/// What was said, whoever wrote it down: an answer, "stop" or a new command.
async fn act_on_heard(state: Arc<AppState>, heard: String, stt_ms: u128, from_vad: bool, during_long: bool, sound: Option<Vec<u8>>) {
    let again = second_ear(&state, &heard, sound).await;
    let text = again.unwrap_or_else(|| crate::intent::fix_heard(&heard));
    if text != heard {
        state.push_log("info", format!("👂 سمعت «{heard}» وفهمتها «{text}»")).await;
    }
    state.inner.write().await.telemetry.stt_ms = stt_ms;
    // Before anything else, also before an open question
    if is_voice_stop_command(&text) {
        state.push_log("user", format!("🗣️ {text}")).await;
        state.emergency_stop(&format!("أمر صوتي: {}", text.trim())).await;
        return;
    }
    if from_vad && is_whisper_hallucination(&text) {
        return;
    }
    if state.is_answer(&text) {
        state.tts.interrupt();
        // That question writes the answer down itself
        if !crate::danger::is_open() {
            state.push_log("user", format!("🗣️ {text}")).await;
        }
        state.start_task(text, None).await;
        return;
    }
    if from_vad && crate::intent::is_filler_speech(&text) {
        return;
    }
    // Noise, a video or an unclear word leaves the question open; only a real command goes before it
    if state.asks_danger() && !crate::intent::looks_like_command(&text) {
        state.push_log("info", format!("👂 سمعت «{text}» والسؤال باقي. قل نعم أو لا.")).await;
        return;
    }
    if from_vad && crate::voice::is_echo(&text) {
        state.push_log("info", format!("🔁 سمعت صوتي من السماعات وتجاهلته: {text}")).await;
        return;
    }
    if !text.trim().is_empty() {
        state.tts.interrupt();
    }
    if during_long && state.long_task_running() {
        state.hear_during_long_task(text).await;
        return;
    }
    if text.trim().is_empty() {
        if !from_vad {
            state.push_log("warn", "لم يُسمع كلام واضح.").await;
        }
        return;
    }
    state.push_log("user", format!("🗣️ ({stt_ms}ms): {text}")).await;
    state.start_voice_command(text).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speculative_gen_invalidates_when_speech_resumes() {
        assert!(matches_spec_gen(7, 7, std::time::Duration::from_millis(900)));
        assert!(!matches_spec_gen(7, 8, std::time::Duration::from_millis(200)));
        assert!(!matches_spec_gen(7, 7, std::time::Duration::from_secs(7)));
    }

    #[test]
    fn foreign_pages_are_refused() {
        let ask = |path: &str, list: &[(&'static str, &str)]| {
            let mut h = axum::http::HeaderMap::new();
            for (k, v) in list {
                h.insert(*k, v.parse().unwrap());
            }
            is_own_request(path, &h)
        };
        // The window of the app, another copy of it, and the page itself
        assert!(ask("/api/stop", &[("host", "127.0.0.1:7860")]));
        assert!(ask("/api/stop", &[]));
        assert!(ask("/api/stop", &[("host", "127.0.0.1:7860"), ("origin", "http://127.0.0.1:7860"), ("sec-fetch-site", "same-origin")]));
        assert!(ask("/api/stop", &[("host", "localhost:7860"), ("origin", "http://localhost:7860")]));
        assert!(ask("/api/screen", &[("host", "127.0.0.1:7860"), ("sec-fetch-site", "same-origin")]));
        assert!(ask("/", &[("host", "127.0.0.1:7860"), ("sec-fetch-site", "cross-site")]));
        // Another site, a site in a sandbox, another program's page on this PC, a name that was pointed here
        assert!(!ask("/api/quit", &[("host", "127.0.0.1:7860"), ("origin", "https://evil.example")]));
        assert!(!ask("/api/quit", &[("host", "127.0.0.1:7860"), ("origin", "null")]));
        assert!(!ask("/api/quit", &[("host", "127.0.0.1:7860"), ("origin", "http://127.0.0.1:3000")]));
        assert!(!ask("/api/screen", &[("host", "127.0.0.1:7860"), ("sec-fetch-site", "cross-site")]));
        assert!(!ask("/api/screen", &[("host", "evil.example:7860")]));
        assert!(!ask("/", &[("host", "127.0.0.1.evil.example")]));
        assert!(!ask("/", &[("host", "evil.example:127.0.0.1")]));
    }

    #[test]
    fn test_voice_stop_command() {
        assert!(is_voice_stop_command("Stop."));
        assert!(is_voice_stop_command("No, stop!"));
        assert!(is_voice_stop_command("  okay stop  "));
        assert!(is_voice_stop_command("لا وقف"));
        assert!(is_voice_stop_command("خلاص وقف؟"));
        assert!(is_voice_stop_command("cancel"));
        assert!(is_voice_stop_command("No no no no no no no stop stop stop stop stop stop"));
        assert!(!is_voice_stop_command("no no no") && !is_voice_stop_command("okay") && !is_voice_stop_command(""));
        assert!(!is_voice_stop_command("stop the video on YouTube"));
        assert!(!is_voice_stop_command("open chrome"));
        assert!(!is_voice_stop_command("وقف الفيديو"));
    }
}
