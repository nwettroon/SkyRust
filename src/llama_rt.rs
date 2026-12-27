use crate::ollama::{
    build_system_prompt, normalize_action_coords, parse_model_response_with_size, AgentMode,
    Language, ModelResponse,
};
use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

static LLAMA_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(8081);

pub fn llama_port() -> u16 {
    LLAMA_PORT.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_llama_port(port: u16) {
    LLAMA_PORT.store(port, std::sync::atomic::Ordering::Relaxed);
}
pub const DEFAULT_KV_CACHE_TOKENS: u32 = 8192;

static LLAMA_REQ_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

fn llama_req_lock() -> &'static tokio::sync::Mutex<()> {
    LLAMA_REQ_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// The largest memory of a model that can be chosen.
pub const MOST: u32 = 131_072;

/// A chosen size as it is asked for.
pub fn size(tokens: u32) -> u32 {
    tokens.clamp(2048, MOST)
}

pub fn normalize_kv_cache_tokens(tokens: u32) -> u32 {
    if tokens == 0 {
        0
    } else {
        size(tokens)
    }
}

/// Computes `(total_ctx_size, cache_ram_mib)` for `llama-server` (`--parallel 1`).
/// Requests are serialized with `LLAMA_REQ_LOCK` so `/tts` and `/v1/chat/completions` never collide.
/// The live model is only the ear of the normal model, see `choose_live_role`.
pub static LISTENS_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Live models that take sound itself, so a command can go to them without being written down.
pub fn hears(model_id: &str) -> bool {
    let id = model_id.to_lowercase();
    id.starts_with("lfm3-omni") || id.contains("omni") || id.contains("gemma")
}

pub fn llama_ctx_and_ram(kv_cache_tokens: u32) -> (u32, u32) {
    let norm = normalize_kv_cache_tokens(kv_cache_tokens);
    let total_ctx = if norm == 0 { 4096 } else { norm };
    let cache_ram_mib = if norm == 0 { 0 } else { 256 };
    (total_ctx, cache_ram_mib)
}

pub fn llama_base_dir() -> PathBuf {
    let profile = std::env::var("USERPROFILE").unwrap_or_else(|_| r"C:\Users\Public".to_string());
    Path::new(&profile).join(".skyrust").join("llama")
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LlamaModelOption {
    pub id: String,
    pub label: String,
    pub supports_tts: bool,
    pub max_ctx: u32,
}

pub struct ResolvedLlamaModel {
    pub bin: PathBuf,
    pub model: PathBuf,
    pub mmproj: PathBuf,
    pub option: LlamaModelOption,
    pub disable_reasoning: bool,
}

/// Parses `(model_digest, projector_digest)` from an Ollama OCI manifest JSON string.
pub fn parse_ollama_manifest_digests(manifest_json: &str) -> Option<(String, String)> {
    let val: serde_json::Value = serde_json::from_str(manifest_json).ok()?;
    let layers = val.get("layers")?.as_array()?;
    let mut model_digest: Option<String> = None;
    let mut proj_digest: Option<String> = None;
    for layer in layers {
        let mt = layer.get("mediaType").and_then(|v| v.as_str()).unwrap_or("");
        let dg = layer.get("digest").and_then(|v| v.as_str()).unwrap_or("");
        if dg.is_empty() {
            continue;
        }
        if mt == "application/vnd.ollama.image.model" {
            model_digest = Some(dg.to_string());
        } else if mt == "application/vnd.ollama.image.projector" {
            proj_digest = Some(dg.to_string());
        }
    }
    Some((model_digest?, proj_digest?))
}

fn resolve_ollama_manifest_gguf(rel_manifest: &str) -> Option<(PathBuf, PathBuf)> {
    let profile = std::env::var("USERPROFILE").unwrap_or_else(|_| r"C:\Users\Public".to_string());
    let ollama_models = Path::new(&profile).join(".ollama").join("models");
    let manifest_path = ollama_models.join("manifests").join(rel_manifest);
    let raw = std::fs::read_to_string(manifest_path).ok()?;
    let (model_dg, proj_dg) = parse_ollama_manifest_digests(&raw)?;
    let blobs = ollama_models.join("blobs");
    let model_path = blobs.join(model_dg.replace(':', "-"));
    let proj_path = blobs.join(proj_dg.replace(':', "-"));
    if model_path.exists() && proj_path.exists() {
        Some((model_path, proj_path))
    } else {
        None
    }
}

fn all_resolved_llama_models() -> Vec<ResolvedLlamaModel> {
    let base = llama_base_dir();
    let bin = base.join("llama-server.exe");
    if !bin.exists() {
        return Vec::new();
    }
    let models = base.join("models");
    let mut out = Vec::new();

    let lfm_mm = models.join("mmproj-LFM3-Omni-2B-Q8_0.gguf");
    let lfm_q8 = models.join("LFM3-Omni-2B-Q8_0.gguf");
    if lfm_q8.exists() && lfm_mm.exists() {
        out.push(ResolvedLlamaModel {
            bin: bin.clone(),
            model: lfm_q8,
            mmproj: lfm_mm.clone(),
            option: LlamaModelOption {
                id: "lfm3-omni-2b-q8".to_string(),
                label: "⚡ LFM3-Omni-2B (Q8_0 — سريع + نطق 24kHz)".to_string(),
                supports_tts: true,
                max_ctx: MOST,
            },
            disable_reasoning: true,
        });
    }

    let lfm_q4 = models.join("LFM3-Omni-2B-Q4_K_M.gguf");
    if lfm_q4.exists() && lfm_mm.exists() {
        out.push(ResolvedLlamaModel {
            bin: bin.clone(),
            model: lfm_q4,
            mmproj: lfm_mm,
            option: LlamaModelOption {
                id: "lfm3-omni-2b-q4".to_string(),
                label: "⚡ LFM3-Omni-2B (Q4_K_M — أخف VRAM + نطق 24kHz)".to_string(),
                supports_tts: true,
                max_ctx: MOST,
            },
            disable_reasoning: true,
        });
    }

    if let Some((qwen_m, qwen_mm)) =
        resolve_ollama_manifest_gguf("hf.co/mradermacher/Qwen2.5-Omni-7B-GGUF/Q4_K_M")
    {
        out.push(ResolvedLlamaModel {
            bin,
            model: qwen_m,
            mmproj: qwen_mm,
            option: LlamaModelOption {
                id: "qwen2.5-omni-7b-q4".to_string(),
                label: "⚡ Qwen2.5-Omni-7B (Q4_K_M — أذكى + فيديو وصوت)".to_string(),
                supports_tts: false,
                max_ctx: 8192,
            },
            disable_reasoning: false,
        });
    }

    if let Some((model, mmproj)) = resolve_ollama_manifest_gguf("registry.ollama.ai/library/gemma4/e2b-it-qat") {
        out.push(ResolvedLlamaModel {
            bin: base.join("llama-server.exe"),
            model,
            mmproj,
            option: LlamaModelOption {
                id: "gemma4-e2b-qat".to_string(),
                label: "⚡ Gemma 4 E2B (QAT — أخف من E4B)".to_string(),
                supports_tts: false,
                max_ctx: 8192,
            },
            disable_reasoning: true,
        });
    }

    if let Some((model, mmproj)) =
        resolve_ollama_manifest_gguf("registry.ollama.ai/library/gemma4/e4b-it-qat")
    {
        out.push(ResolvedLlamaModel {
            bin: base.join("llama-server.exe"),
            model,
            mmproj,
            option: LlamaModelOption {
                id: "gemma4-e4b-qat".to_string(),
                label: "⚡ Gemma 4 E4B (QAT — للأسئلة والشرح)".to_string(),
                supports_tts: false,
                max_ctx: 8192,
            },
            disable_reasoning: true,
        });
    }

    out
}

/// Official llama.cpp build this app was checked with.
const ENGINE_URL: &str = "https://github.com/ggml-org/llama.cpp/releases/download/b13638";
const LFM_URL: &str = "https://huggingface.co/LiquidAI/LFM3-Omni-2B-GGUF/resolve/d508b88f08a5b4286f2d2805a6a8d69a0ff44c72";
pub const QWEN_OMNI: &str = "hf.co/mradermacher/Qwen2.5-Omni-7B-GGUF:Q4_K_M";

#[cfg(test)]
pub fn urls() -> Vec<String> {
    let zips = ["cudart-llama-bin-win-cuda-12.4-x64.zip", "llama-b13638-bin-win-cuda-12.4-x64.zip", "llama-b13638-bin-win-vulkan-x64.zip"];
    let files = ["mmproj-LFM3-Omni-2B-Q8_0.gguf", "LFM3-Omni-2B-Q8_0.gguf", "LFM3-Omni-2B-Q4_K_M.gguf"];
    zips.iter().map(|z| format!("{ENGINE_URL}/{z}")).chain(files.iter().map(|f| format!("{LFM_URL}/{f}"))).collect()
}

/// Everything one live model needs: the engine (first time only) and its files.
pub async fn install_live_model<F>(
    id: &str,
    ollama: &crate::ollama::OllamaClient,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(u8, String) + Send,
{
    use crate::voice::{download_file_with_progress, extract_zip_flatten};
    let files: &[&str] = match id {
        "lfm3-omni-2b-q8" => &["mmproj-LFM3-Omni-2B-Q8_0.gguf", "LFM3-Omni-2B-Q8_0.gguf"],
        "lfm3-omni-2b-q4" => &["mmproj-LFM3-Omni-2B-Q8_0.gguf", "LFM3-Omni-2B-Q4_K_M.gguf"],
        "qwen2.5-omni-7b-q4" => &[],
        _ => return Err(anyhow!("موديل غير معروف: {id}")),
    };
    let base = llama_base_dir();
    let models = base.join("models");
    std::fs::create_dir_all(&models)?;
    let client = reqwest::Client::builder()
        .read_timeout(Duration::from_secs(120))
        .build()?;

    let mut from = 1u8;
    let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let no_engine = !base.join("llama-server.exe").exists();
    // Without an NVIDIA card the small Vulkan build runs on AMD and Intel
    let zips: &[&str] = if Path::new(&windir).join(r"System32\nvcuda.dll").exists() {
        &["cudart-llama-bin-win-cuda-12.4-x64.zip", "llama-b13638-bin-win-cuda-12.4-x64.zip"]
    } else {
        &["llama-b13638-bin-win-vulkan-x64.zip"]
    };
    let mut urls: Vec<String> = zips.iter().filter(|_| no_engine).map(|z| format!("{ENGINE_URL}/{z}")).collect();
    urls.extend(files.iter().filter(|f| !models.join(f).exists()).map(|f| format!("{LFM_URL}/{f}")));
    crate::meter::start(crate::meter::size_of(&client, &urls).await);
    if no_engine {
        // The program itself comes last, so a broken download is never taken for a finished one
        for (i, name) in zips.iter().enumerate() {
            let zip = base.join(name);
            let at = 1 + i as u8 * 17;
            download_file_with_progress(
                &client,
                &format!("{ENGINE_URL}/{name}"),
                &zip,
                at,
                15,
                &mut on_progress,
                "تنزيل محرك البث",
            )
            .await?;
            on_progress(at + 16, "جاري فك ضغط محرك البث...".into());
            let (z, dir) = (zip.clone(), base.clone());
            let marker = if name.starts_with("cudart") { "cudart64_12.dll" } else { "llama-server.exe" };
            let unpacked = tokio::task::spawn_blocking(move || extract_zip_flatten(&z, &dir, marker)).await?;
            let _ = std::fs::remove_file(&zip);
            unpacked?;
        }
        if !base.join("llama-server.exe").exists() {
            return Err(anyhow!("ما اكتمل تثبيت محرك البث"));
        }
        from = 36;
    }

    if files.is_empty() {
        let span = 99 - from;
        return ollama
            .pull_model(QWEN_OMNI, move |pct, msg| {
                on_progress(from + (pct as u32 * span as u32 / 100) as u8, msg)
            })
            .await;
    }
    let share = (99 - from) / files.len() as u8;
    for (i, name) in files.iter().enumerate() {
        let dst = models.join(name);
        if !dst.exists() {
            let at = from + i as u8 * share;
            download_file_with_progress(&client, &format!("{LFM_URL}/{name}"), &dst, at, share, &mut on_progress, name)
                .await?;
        }
    }
    Ok(())
}

/// Removes the files of a live model that SkyRust downloaded itself. The engine stays.
pub fn delete_live_model(id: &str) -> Result<()> {
    let models = llama_base_dir().join("models");
    let name = match id {
        "lfm3-omni-2b-q8" => "LFM3-Omni-2B-Q8_0.gguf",
        "lfm3-omni-2b-q4" => "LFM3-Omni-2B-Q4_K_M.gguf",
        _ => return Err(anyhow!("هذا الموديل تابع لـ Ollama، احذفه من قائمة موديلاته.")),
    };
    std::fs::remove_file(models.join(name))?;
    // Both sizes share the part that sees and hears
    let other = ["LFM3-Omni-2B-Q8_0.gguf", "LFM3-Omni-2B-Q4_K_M.gguf"].iter().any(|f| models.join(f).exists());
    if !other {
        let _ = std::fs::remove_file(models.join("mmproj-LFM3-Omni-2B-Q8_0.gguf"));
    }
    Ok(())
}

pub fn list_llama_omni_models() -> Vec<LlamaModelOption> {
    all_resolved_llama_models()
        .into_iter()
        .map(|r| r.option)
        .collect()
}

pub fn resolve_llama_model(model_id: &str) -> Option<ResolvedLlamaModel> {
    let all = all_resolved_llama_models();
    if all.is_empty() {
        return None;
    }
    let trimmed = model_id.trim();
    if !trimmed.is_empty() {
        if let Some(found) = all
            .iter()
            .position(|r| r.option.id.eq_ignore_ascii_case(trimmed))
        {
            return Some(all.into_iter().nth(found)?);
        }
    }
    all.into_iter().next()
}

pub fn is_llama_omni_installed() -> bool {
    !list_llama_omni_models().is_empty()
}

/// Manages the local CUDA `llama-server.exe` process hosting Omni video+audio GGUF models
/// (`LFM3-Omni-2B` or `Qwen2.5-Omni-7B`) for direct audio+vision SSE streaming with GPU KV-cache reuse.
pub struct LlamaServerManager {
    child: Option<Child>,
}

impl LlamaServerManager {
    pub fn start(port: u16, model_id: &str, kv_cache_tokens: u32) -> Result<Self> {
        let resolved = resolve_llama_model(model_id).ok_or_else(|| {
            anyhow!("llama-server.exe أو ملفات موديلات Omni GGUF غير موجودة.")
        })?;
        LIVE_PIXELS.store(crate::px::answers_in_pixels(&resolved.option.id), std::sync::atomic::Ordering::Relaxed);
        let (raw_ctx, cache_ram_mib) = llama_ctx_and_ram(kv_cache_tokens);
        let total_ctx = raw_ctx.min(resolved.option.max_ctx);

        let mut cmd = Command::new(&resolved.bin);
        if let Some(parent) = resolved.bin.parent() {
            cmd.current_dir(parent);
        }
        let mut args = vec![
            "-m".to_string(),
            resolved.model.to_string_lossy().to_string(),
            "-mm".to_string(),
            resolved.mmproj.to_string_lossy().to_string(),
            "--host".to_string(),
            "127.0.0.1".to_string(),
            "--port".to_string(),
            port.to_string(),
        ];
        if resolved.disable_reasoning {
            args.push("--reasoning".to_string());
            args.push("off".to_string());
        }
        args.extend([
            "--temp".to_string(),
            "0".to_string(),
            "--ctx-size".to_string(),
            total_ctx.to_string(),
            "--parallel".to_string(),
            "1".to_string(),
            "--cache-ram".to_string(),
            cache_ram_mib.to_string(),
        ]);
        // With everything on the card the 7B left 350 MB of 8 GB: a playing video then made one answer
        // take over 40 s. This way 1.4 GB stay free, with the same accuracy, for 0.8 s more per answer.
        let layers: &[&str] = if resolved.option.id.starts_with("qwen2.5-omni-7b") {
            &["-ngl", "24", "-ub", "256", "-fa", "on", "-ctk", "q8_0", "-ctv", "q8_0"]
        } else {
            &["-ngl", "99"]
        };
        args.extend(layers.iter().map(|a| a.to_string()));
        if LISTENS_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
            // 1.4 GB of the card instead of 2.4, written down just as fast (0.18 s); only speaking
            // takes 1.2 s instead of 0.5. Next to qwen3-vl 4b a playing video needs that room.
            args.extend(["-ub", "256", "--no-mmproj-offload"].map(str::to_string));
        }
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let child = cmd
            .spawn()
            .map_err(|e| anyhow!("فشل تشغيل llama-server: {e}"))?;
        crate::voice::end_with_app(&child);
        Ok(Self { child: Some(child) })
    }
}

impl Drop for LlamaServerManager {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Whether the running live model points in pixels of its picture.
static LIVE_PIXELS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn live_in_pixels() -> bool {
    LIVE_PIXELS.load(std::sync::atomic::Ordering::Relaxed)
}

#[derive(Clone)]
pub struct LlamaOmniClient {
    http: reqwest::Client,
    base_url: String,
}

impl LlamaOmniClient {
    pub fn new(port: u16) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_default();
        Self {
            http,
            base_url: format!("http://127.0.0.1:{port}"),
        }
    }

    pub async fn health_check(&self) -> bool {
        let url = format!("{}/health", self.base_url);
        match self
            .http
            .get(&url)
            .timeout(Duration::from_secs(2))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(v) = resp.json::<serde_json::Value>().await {
                    return v.get("status").and_then(|s| s.as_str()) == Some("ok");
                }
                true
            }
            _ => false,
        }
    }

    pub async fn wait_ready(&self, max_wait: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < max_wait {
            if self.health_check().await {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
        false
    }

    /// Streams a multimodal step (`image_url` frames + optional raw 16 kHz WAV `input_audio`)
    /// to `llama-server` with GPU `cache_prompt: true`, SSE streaming, instant barge-in cancellation,
    /// and early mid-stream action dispatch via `early_action_tx`.
    /// Returns `(ModelResponse, ttft_ms, total_ms, emitted_actions_count)`.
    #[allow(clippy::too_many_arguments)]
    pub async fn step_stream(
        &self,
        mode: AgentMode,
        lang: Language,
        goal: &str,
        memory_ctx: &str,
        recent_history: &[String],
        screenshots_b64: &[String],
        audio_wav_16k: Option<&[u8]>,
        cursor_norm: (i32, i32),
        cache_prompt: bool,
        stop_flag: &std::sync::atomic::AtomicBool,
        early_action_tx: Option<&tokio::sync::mpsc::UnboundedSender<crate::input::Action>>,
        img_size: (u32, u32),
    ) -> Result<(ModelResponse, u128, u128, usize)> {
        let start = Instant::now();
        let pixels = mode != AgentMode::Ask && live_in_pixels() && img_size.0 > 0;
        let picture = img_size;
        let mut system_prompt = build_system_prompt(mode, lang).to_string();
        if pixels {
            system_prompt = crate::px::prompt(&system_prompt, picture);
        }
        // Once converted, every position is on the grid, whatever its size
        let img_size = if pixels { (0, 0) } else { img_size };
        let on_grid = |raw: &str| if pixels { crate::px::to_grid(raw, picture) } else { raw.to_string() };

        let history_block = if recent_history.is_empty() {
            "None yet.".to_string()
        } else {
            recent_history
                .iter()
                .rev()
                .take(5)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        };

        let history_block = if pixels { crate::px::to_pixels(&history_block, picture) } else { history_block };

        let free = mode == AgentMode::Desktop && audio_wav_16k.is_none() && crate::ollama::is_free();
        let mut prompt_text = if audio_wav_16k.is_some() {
            "Listen carefully to the user's spoken audio command and look at the live screen. Briefly state what the user asked in 'thought' and control the computer naturally using mouse and keyboard. Respond with JSON only.".to_string()
        } else {
            if free { crate::ollama::free_words(goal, memory_ctx) } else { format!("Goal: {goal}") }
        };
        if !memory_ctx.is_empty() && !free {
            prompt_text.push_str(&format!("\nUser Memory:\n{memory_ctx}"));
        }
        // Desktop screens are mostly static, and the small model reads this caption aloud as a reply
        if screenshots_b64.len() > 1 && mode == AgentMode::Game {
            prompt_text.push_str(&format!(
                "\nLIVE VIDEO STREAM: {} consecutive frames (oldest to newest) showing real-time screen changes.",
                screenshots_b64.len()
            ));
        }
        if mode == AgentMode::Game {
            let at = format!("({},{})", cursor_norm.0, cursor_norm.1);
            prompt_text.push_str(&if pixels {
                format!("\nCursor: {}", crate::px::to_pixels(&at, picture))
            } else {
                format!("\nCursor(0..1000): {at}")
            });
        }
        // With a recording there is no goal above it
        if mode != AgentMode::Game && audio_wav_16k.is_none() {
            prompt_text.push_str(crate::ollama::FROM_THE_USER);
        }
        prompt_text.push_str(&format!("\nRecent actions:\n{history_block}"));

        // Picture first: LFM3 points noticeably better than with the text in front
        let mut content_parts: Vec<serde_json::Value> = screenshots_b64
            .iter()
            .map(|b64| {
                json!({
                    "type": "image_url",
                    "image_url": { "url": format!("data:image/jpeg;base64,{b64}") }
                })
            })
            .collect();
        content_parts.push(json!({ "type": "text", "text": prompt_text }));

        if let Some(wav) = audio_wav_16k {
            content_parts.push(json!({
                "type": "input_audio",
                "input_audio": {
                    "data": BASE64.encode(wav),
                    "format": "wav"
                }
            }));
        }

        // A fixed form made small models cut their spoken answers short
        let format = if mode == AgentMode::Ask {
            json!({ "type": "json_object" })
        } else {
            let mut schema = crate::ollama::response_schema(mode);
            if pixels {
                schema = crate::px::schema(schema, picture);
            }
            json!({ "type": "json_schema", "json_schema": { "name": "step", "strict": true, "schema": schema } })
        };
        let payload = json!({
            "model": "lfm3-omni",
            "stream": true,
            "cache_prompt": cache_prompt,
            "temperature": crate::ollama::temperature(0.0),
            "max_tokens": 320,
            "response_format": format,
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": content_parts }
            ]
        });

        let _llama_guard = llama_req_lock().lock().await;
        let url = format!("{}/v1/chat/completions", self.base_url);
        let mut resp = self.http.post(&url).json(&payload).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(anyhow!("llama-server HTTP {status}: {body}"));
        }

        let mut buf = String::new();
        let mut accumulated = String::new();
        let mut ttft_ms: Option<u128> = None;
        let mut emitted_count = 0usize;

        while let Some(chunk) = resp.chunk().await? {
            if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(anyhow!("تمت المقاطعة الفورية (Barge-in)"));
            }
            buf.push_str(&String::from_utf8_lossy(&chunk));
            let mut appended = false;
            while let Some(pos) = buf.find('\n') {
                let line = buf[..pos].trim().to_string();
                buf.drain(..=pos);
                if let Some(delta) = parse_sse_line(&line) {
                    if ttft_ms.is_none() {
                        ttft_ms = Some(start.elapsed().as_millis());
                    }
                    accumulated.push_str(&delta);
                    appended = true;
                }
            }
            if appended {
                if let Some(tx) = early_action_tx {
                    let newly = extract_streaming_actions(&on_grid(&accumulated), emitted_count);
                    for act in newly {
                        emitted_count += 1;
                        let _ = tx.send(normalize_action_coords(act, img_size));
                    }
                }
            }
        }
        // Flush trailing line if server closed without trailing newline
        if let Some(delta) = parse_sse_line(buf.trim()) {
            if ttft_ms.is_none() {
                ttft_ms = Some(start.elapsed().as_millis());
            }
            accumulated.push_str(&delta);
        }

        let total_ms = start.elapsed().as_millis();
        let ttft = ttft_ms.unwrap_or(total_ms);
        let accumulated = on_grid(&accumulated);
        let mut parsed = parse_model_response_with_size(&accumulated, img_size)?;
        parsed.raw_json = accumulated;
        Ok((parsed, ttft, total_ms, emitted_count))
    }

    /// Plain text in, plain text (or JSON of the given form) out.
    pub async fn say(&self, messages: &serde_json::Value, form: Option<&serde_json::Value>) -> Result<String> {
        // Pictures come the way Ollama takes them
        let mut messages = messages.clone();
        for m in messages.as_array_mut().into_iter().flatten() {
            let Some(serde_json::Value::Array(images)) = m.as_object_mut().and_then(|o| o.remove("images")) else { continue };
            let mut parts: Vec<serde_json::Value> = images
                .iter()
                .filter_map(|i| i.as_str())
                .map(|b| json!({ "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{b}") } }))
                .collect();
            parts.push(json!({ "type": "text", "text": m["content"] }));
            m["content"] = json!(parts);
        }
        let mut body = json!({
            "model": "lfm3-omni",
            "stream": false,
            "temperature": if form.is_some() { 0.0 } else { 0.6 },
            "max_tokens": if form.is_some_and(|f| !f["properties"]["things"].is_null()) { 700 } else if form.is_some() { 180 } else { 400 },
            "messages": messages
        });
        if let Some(f) = form {
            body["response_format"] = json!({ "type": "json_schema", "json_schema": { "name": "say", "strict": true, "schema": f } });
        }
        let _llama_guard = llama_req_lock().lock().await;
        let url = format!("{}/v1/chat/completions", self.base_url);
        let resp = self.http.post(&url).json(&body).send().await?.error_for_status()?;
        let v: serde_json::Value = resp.json().await?;
        Ok(v["choices"][0]["message"]["content"].as_str().unwrap_or_default().trim().to_string())
    }

    /// Asks one short question about pictures (or a recording) and returns the JSON answer.
    pub async fn look(
        &self,
        prompt: &str,
        images: &[String],
        audio_wav_16k: Option<&[u8]>,
        schema: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let mut parts: Vec<serde_json::Value> = images
            .iter()
            .map(|b| json!({ "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{b}") } }))
            .collect();
        parts.push(json!({ "type": "text", "text": prompt }));
        if let Some(wav) = audio_wav_16k {
            parts.push(json!({ "type": "input_audio", "input_audio": { "data": BASE64.encode(wav), "format": "wav" } }));
        }
        let body = json!({
            "model": "lfm3-omni",
            "stream": false,
            "temperature": 0.0,
            "max_tokens": 120,
            "response_format": { "type": "json_schema", "json_schema": { "name": "look", "strict": true, "schema": schema } },
            "messages": [{ "role": "user", "content": parts }]
        });
        let _llama_guard = llama_req_lock().lock().await;
        let url = format!("{}/v1/chat/completions", self.base_url);
        let resp = self.http.post(&url).json(&body).send().await?.error_for_status()?;
        let v: serde_json::Value = resp.json().await?;
        let text = v["choices"][0]["message"]["content"].as_str().unwrap_or_default();
        Ok(serde_json::from_str(text.trim())?)
    }

    /// How sure the model is (0..1) that the answer to a yes/no question about a picture is "yes".
    pub async fn yes_chance(&self, question: &str, image: &str) -> Result<f64> {
        let body = json!({
            "model": "lfm3-omni",
            "stream": false,
            "temperature": 0.0,
            "max_tokens": 1,
            "logprobs": true,
            "top_logprobs": 8,
            "messages": [{ "role": "user", "content": [
                { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{image}") } },
                { "type": "text", "text": question }
            ] }]
        });
        let _llama_guard = llama_req_lock().lock().await;
        let url = format!("{}/v1/chat/completions", self.base_url);
        let resp = self.http.post(&url).json(&body).send().await?.error_for_status()?;
        let v: serde_json::Value = resp.json().await?;
        let c = &v["choices"][0];
        crate::ollama::yes_share(&c["logprobs"]["content"][0], c["message"]["content"].as_str().unwrap_or_default())
            .ok_or_else(|| anyhow!("no yes/no answer"))
    }
    /// Synthesizes native 24 kHz PCM WAV speech via `llama-server`'s `POST /tts` endpoint
    /// using `LFM3-Omni-2B` + `mmproj` (`LiquidCodec`).
    pub async fn synthesize_tts_wav(
        &self,
        text: &str,
        lang: Language,
        voice: &str,
    ) -> Result<Vec<u8>> {
        let _llama_guard = llama_req_lock().lock().await;
        let payload = build_llama_tts_payload(text, lang, voice);
        let url = format!("{}/tts", self.base_url);
        let resp = self
            .http
            .post(&url)
            .json(&payload)
            // A long reply takes 5 s, more while a game keeps the processor busy
            .timeout(Duration::from_secs(40))
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(anyhow!("llama-server /tts HTTP {status}: {body}"));
        }
        let bytes = resp.bytes().await?;
        if bytes.len() < 44 || &bytes[..4] != b"RIFF" {
            return Err(anyhow!(
                "llama-server /tts returned invalid WAV ({} bytes)",
                bytes.len()
            ));
        }
        Ok(bytes.to_vec())
    }
}

pub fn normalize_llama_voice(voice: &str) -> &'static str {
    if voice.trim().eq_ignore_ascii_case("female") {
        "female"
    } else {
        "male"
    }
}

pub fn build_llama_tts_payload(text: &str, lang: Language, voice: &str) -> serde_json::Value {
    json!({
        "prompt": text.trim(),
        "voice": normalize_llama_voice(voice),
        // Without a fixed seed every reply got another voice: 98 to 163 Hz for the same "male".
        // With this one replies stay between 103 and 123.
        "seed": 7,
        "language": match lang {
            Language::Ar => "ar",
            Language::En => "en",
        }
    })
}

/// Incrementally extracts completed action objects from the FIRST top-level `"actions": [...]`
/// array inside a partially streamed JSON response, skipping any already emitted objects.
pub fn extract_streaming_actions(accumulated: &str, already_emitted: usize) -> Vec<crate::input::Action> {
    let bytes = accumulated.as_bytes();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escape = false;
    let mut arr_start: Option<usize> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => {
                if depth == 1 && accumulated[i..].starts_with("\"actions\"") {
                    let mut j = i + "\"actions\"".len();
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b':' {
                        j += 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j < bytes.len() && bytes[j] == b'[' {
                            arr_start = Some(j + 1);
                            break;
                        }
                    }
                }
                in_str = true;
            }
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }

    let Some(start) = arr_start else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut k = start;
    let mut arr_depth = 0usize;
    let mut obj_start: Option<usize> = None;
    let mut in_str = false;
    let mut escape = false;
    let mut seen_idx = 0usize;

    while k < bytes.len() {
        let b = bytes[k];
        if in_str {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
            k += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => {
                if arr_depth == 0 {
                    obj_start = Some(k);
                }
                arr_depth += 1;
            }
            b'}' => {
                if arr_depth > 0 {
                    arr_depth -= 1;
                    if arr_depth == 0 {
                        if let Some(os) = obj_start.take() {
                            if seen_idx >= already_emitted {
                                if let Ok(mut val) =
                                    serde_json::from_str::<serde_json::Value>(&accumulated[os..=k])
                                {
                                    if val.get("type").and_then(|t| t.as_str()) == Some("scroll") {
                                        if let Some(dir) = val
                                            .get("direction")
                                            .and_then(|d| d.as_str())
                                            .map(|s| s.to_ascii_lowercase())
                                        {
                                            let cur = val
                                                .get("delta")
                                                .and_then(|d| d.as_i64())
                                                .unwrap_or(3)
                                                .abs()
                                                .max(1);
                                            let fixed = if dir == "up" { cur } else { -cur };
                                            val["delta"] = serde_json::json!(fixed);
                                        }
                                    }
                                    crate::ollama::fix_typing(&mut val);
                                    if let Ok(act) = serde_json::from_value::<crate::input::Action>(val) {
                                        out.push(act);
                                    }
                                }
                            }
                            seen_idx += 1;
                        }
                    }
                }
            }
            b']' if arr_depth == 0 => break,
            _ => {}
        }
        k += 1;
    }

    out
}

/// Extracts `choices[0].delta.content` from a single OpenAI-compatible SSE `data:` line.
pub fn parse_sse_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let payload = trimmed.strip_prefix("data:")?.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(payload).ok()?;
    let delta = val
        .get("choices")?
        .as_array()?
        .first()?
        .get("delta")?
        .get("content")?
        .as_str()?;
    if delta.is_empty() {
        None
    } else {
        Some(delta.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_sse_chunks() {
        let lines = [
            r#"data: {"choices":[{"delta":{"role":"assistant"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"{\"thought\":\"ok\","}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"\"actions\":[{\"type\":\"scroll\",\"delta\":4}]}"}}]}"#,
            "data: [DONE]",
            "",
        ];
        let mut out = String::new();
        for l in lines {
            if let Some(d) = parse_sse_line(l) {
                out.push_str(&d);
            }
        }
        assert_eq!(out, r#"{"thought":"ok","actions":[{"type":"scroll","delta":4}]}"#);
        let parsed = parse_model_response_with_size(&out, (0, 0)).unwrap();
        assert_eq!(parsed.actions.len(), 1);
        assert_eq!(parsed.actions[0].summary(), "scroll(4)");
    }

    #[test]
    fn test_build_llama_tts_payload() {
        let ar_male = build_llama_tts_payload("  مرحباً  ", Language::Ar, "male");
        assert_eq!(ar_male["prompt"], "مرحباً");
        assert_eq!(ar_male["voice"], "male");
        assert_eq!(ar_male["language"], "ar");

        let en_female = build_llama_tts_payload("Hello!", Language::En, "FEMALE");
        assert_eq!(en_female["prompt"], "Hello!");
        assert_eq!(en_female["voice"], "female");
        assert_eq!(en_female["language"], "en");

        // Unknown voices safely fall back to "male"
        assert_eq!(normalize_llama_voice("robot"), "male");
        assert_eq!(normalize_llama_voice(" female "), "female");
    }

    #[test]
    fn only_omni_models_hear() {
        assert!(["lfm3-omni-2b-q8", "Qwen2.5-Omni-7B-GGUF:Q4_K_M", "gemma4:e4b-it-qat"].iter().all(|m| hears(m)));
        assert!(!hears("qwen3-vl:4b-instruct") && !hears(""));
    }

    #[test]
    fn test_kv_cache_sizing() {
        assert_eq!(normalize_kv_cache_tokens(0), 0);
        assert_eq!(llama_ctx_and_ram(0), (4096, 0));

        assert_eq!(normalize_kv_cache_tokens(1024), 2048);
        assert_eq!(llama_ctx_and_ram(1024), (2048, 256));

        assert_eq!(llama_ctx_and_ram(4096), (4096, 256));
        assert_eq!(llama_ctx_and_ram(8192), (8192, 256));
        assert_eq!(llama_ctx_and_ram(16384), (16384, 256));

        assert_eq!(normalize_kv_cache_tokens(999_999), 131_072);
        assert_eq!(llama_ctx_and_ram(65536), (65536, 256));
    }

    #[test]
    fn test_extract_streaming_actions() {
        let partial1 = r#"{"thought":"hi {ok}","actions":[{"type":"click","x":100,"y":200},{"type":"scr"#;
        let a1 = extract_streaming_actions(partial1, 0);
        assert_eq!(a1.len(), 1);
        assert_eq!(a1[0].summary(), "click(100,200)");

        let partial2 = r#"{"thought":"hi {ok}","actions":[{"type":"click","x":100,"y":200},{"type":"scroll","direction":"up","delta":-3}],"actions":[{"type":"key_press","key":"k"}]}"#;
        let a2 = extract_streaming_actions(partial2, 1);
        assert_eq!(a2.len(), 1);
        assert_eq!(a2[0].summary(), "scroll(3)");
    }

    #[test]
    fn test_list_and_resolve_llama_models() {
        let sample = r#"{
            "schemaVersion": 2,
            "layers": [
                {"mediaType": "application/vnd.ollama.image.model", "digest": "sha256:abc123"},
                {"mediaType": "application/vnd.ollama.image.template", "digest": "sha256:def456"},
                {"mediaType": "application/vnd.ollama.image.projector", "digest": "sha256:789ghi"}
            ]
        }"#;
        let (m, p) = parse_ollama_manifest_digests(sample).unwrap();
        assert_eq!(m, "sha256:abc123");
        assert_eq!(p, "sha256:789ghi");
        assert!(parse_ollama_manifest_digests(r#"{"layers":[]}"#).is_none());
    }
}
