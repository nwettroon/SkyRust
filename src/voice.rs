use crate::ollama::Language;
use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use reqwest::multipart::{Form, Part};
use rodio::{Decoder, OutputStream, Sink};
use serde::Deserialize;
use std::io::{Cursor, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Where a voice file really is: beside the app, or in the per-user folder shared by every copy of
/// SkyRust on this PC. A portable copy therefore reuses voice files that are already installed.
fn runtime_file(rel_or_abs: &str, subdir: &str) -> std::path::PathBuf {
    let own = Path::new(rel_or_abs);
    if own.exists() {
        return own.to_path_buf();
    }
    let shared = std::env::var("USERPROFILE")
        .ok()
        .zip(own.file_name())
        .map(|(home, name)| Path::new(&home).join(".skyrust").join(subdir).join(name));
    match shared {
        Some(s) if s.exists() => s,
        _ => own.to_path_buf(),
    }
}

/// Copies a runtime folder to `%USERPROFILE%\.skyrust\<subdir>` if its path
/// contains non-ASCII characters (some C/C++ libraries like espeak-ng/libtashkeel
/// fail on non-ASCII Windows paths).
fn ensure_ascii_runtime_file(rel_or_abs: &str, subdir: &str) -> Result<String> {
    let found = runtime_file(rel_or_abs, subdir);
    let p = found.as_path();
    if !p.exists() {
        return Err(anyhow!("File not found: {rel_or_abs}"));
    }
    let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let abs_str = abs.to_string_lossy().to_string();
    // Strip Windows verbatim prefix `\\?\`
    let clean_abs = abs_str.strip_prefix(r"\\?\").unwrap_or(&abs_str);
    if clean_abs.is_ascii() {
        return Ok(clean_abs.to_string());
    }

    let profile = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Temp".to_string());
    let target_dir = Path::new(&profile).join(".skyrust").join(subdir);
    let file_name = p
        .file_name()
        .ok_or_else(|| anyhow!("Invalid file path: {rel_or_abs}"))?;
    let target_file = target_dir.join(file_name);

    if !target_file.exists() {
        if let Some(src_dir) = p.parent() {
            copy_dir_all(src_dir, &target_dir)?;
        }
    }
    Ok(target_file.to_string_lossy().to_string())
}

/// The folder with whisper.dll, once it is installed.
pub fn whisper_dir(bin: &str) -> Option<std::path::PathBuf> {
    Path::new(&ensure_ascii_runtime_file(bin, "whisper").ok()?).parent().map(Path::to_path_buf)
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &dst_path)?;
        } else {
            let need_copy = match (entry.metadata(), std::fs::metadata(&dst_path)) {
                (Ok(sm), Ok(dm)) => sm.len() != dm.len(),
                _ => true,
            };
            if need_copy {
                std::fs::copy(entry.path(), dst_path)?;
            }
        }
    }
    Ok(())
}

/// The first port from `first` on that nobody uses.
pub fn free_port(first: u16) -> u16 {
    (first..first.saturating_add(20)).find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()).unwrap_or(first)
}

/// Windows ends this helper program together with SkyRust, however SkyRust ends. Killed ones used to
/// leave their speech engine running for ever.
pub(crate) fn end_with_app(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::*;
    static JOB: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, None) else { return 0 };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = std::mem::size_of_val(&info) as u32;
        let _ = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const _, size);
        job.0 as isize
    });
    if job != 0 {
        let _ = unsafe { AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(child.as_raw_handle() as *mut _)) };
    }
}

/// How much of Whisper's 30 seconds is worked through, in its own units of 1/50 s. A command takes
/// two or three seconds; the rest is silence that took most of the time (2.0 s, now 0.8 s).
fn audio_context(wav_bytes: usize) -> usize {
    let seconds = wav_bytes.saturating_sub(44) as f32 / 32_000.0;
    // Below 640 short Arabic commands lost their last word
    ((seconds * 50.0) as usize + 100).clamp(640, 1500)
}

/// Manages the local whisper-server.exe process so Arabic STT stays loaded on CPU
/// with zero GPU VRAM overhead.
pub struct WhisperServerManager {
    child: Option<Child>,
}

impl WhisperServerManager {
    pub fn start(bin_rel: &str, model_rel: &str, port: u16, threads: usize) -> Result<Self> {
        let bin_str = ensure_ascii_runtime_file(bin_rel, "whisper")?;
        let model_str = ensure_ascii_runtime_file(model_rel, "whisper")?;
        let bin_path = Path::new(&bin_str);

        let mut cmd = Command::new(bin_path);
        if let Some(parent) = bin_path.parent() {
            cmd.current_dir(parent);
        }
        cmd.args([
            "-m",
            &model_str,
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "-t",
            &threads.max(1).to_string(),
            "-l",
            "ar",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let child = cmd
            .spawn()
            .map_err(|e| anyhow!("Failed to spawn whisper-server: {e}"))?;
        end_with_app(&child);
        Ok(Self { child: Some(child) })
    }
}

impl Drop for WhisperServerManager {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[derive(Clone)]
pub struct SttClient {
    http: reqwest::Client,
    port: Arc<std::sync::atomic::AtomicU16>,
}

#[derive(Debug, Deserialize)]
struct WhisperResp {
    #[serde(default)]
    text: String,
}

impl SttClient {
    pub fn new(port: u16) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(45))
            .build()
            .unwrap_or_default();
        Self {
            http,
            port: Arc::new(port.into()),
        }
    }

    pub fn set_port(&self, port: u16) {
        self.port.store(port, Ordering::Relaxed);
    }

    fn url(&self, page: &str) -> String {
        format!("http://127.0.0.1:{}/{page}", self.port.load(Ordering::Relaxed))
    }

    pub async fn health_check(&self) -> bool {
        self.http
            .get(self.url(""))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok()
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

    #[allow(dead_code)]
    pub async fn transcribe_wav(&self, wav_16k_bytes: Vec<u8>, lang: Language) -> Result<(String, u128)> {
        self.transcribe_in(wav_16k_bytes, lang.code()).await
    }

    /// `lang`: "ar", "en" or "auto".
    pub async fn transcribe_in(&self, wav_16k_bytes: Vec<u8>, lang: &str) -> Result<(String, u128)> {
        let start = Instant::now();
        let context = audio_context(wav_16k_bytes.len());
        let part = Part::bytes(wav_16k_bytes)
            .file_name("audio.wav")
            .mime_str("audio/wav")?;

        let form = Form::new()
            .part("file", part)
            .text("language", lang.to_string())
            .text("response_format", "json")
            .text("audio_ctx", context.to_string())
            .text("temperature", "0.0");

        let resp = self.http.post(self.url("inference")).multipart(form).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(anyhow!("Whisper HTTP {status}: {body}"));
        }
        let parsed: WhisperResp = resp.json().await?;
        let text = parsed.text.trim().to_string();
        Ok((text, start.elapsed().as_millis()))
    }
}

/// Pure-Rust WAV resampler: converts any mono/stereo PCM WAV (e.g. Piper 22050 Hz)
/// to 16 kHz mono 16-bit PCM WAV required by whisper.cpp.
pub fn resample_wav_to_16k_mono(wav_bytes: &[u8]) -> Result<Vec<u8>> {
    let mut reader = WavReader::new(Cursor::new(wav_bytes))?;
    let spec = reader.spec();
    let channels = spec.channels.max(1) as usize;
    let src_rate = spec.sample_rate;

    let mono: Vec<f32> = match spec.sample_format {
        SampleFormat::Int => {
            let max_val = (1i64 << (spec.bits_per_sample - 1)) as f32;
            let raw: Vec<i32> = reader.samples::<i32>().filter_map(Result::ok).collect();
            raw.chunks(channels)
                .map(|ch| ch.iter().map(|&s| s as f32 / max_val).sum::<f32>() / ch.len() as f32)
                .collect()
        }
        SampleFormat::Float => {
            let raw: Vec<f32> = reader.samples::<f32>().filter_map(Result::ok).collect();
            raw.chunks(channels)
                .map(|ch| ch.iter().sum::<f32>() / ch.len() as f32)
                .collect()
        }
    };

    encode_16k_mono_wav(&mono, src_rate)
}

pub fn encode_16k_mono_wav(mono_samples: &[f32], src_rate: u32) -> Result<Vec<u8>> {
    let target_rate = 16_000u32;
    let resampled = linear_resample(mono_samples, src_rate, target_rate);

    let spec = WavSpec {
        channels: 1,
        sample_rate: target_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };

    let mut out = Cursor::new(Vec::new());
    {
        let mut writer = WavWriter::new(&mut out, spec)?;
        for s in resampled {
            let clamped = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            writer.write_sample(clamped)?;
        }
        writer.finalize()?;
    }
    Ok(out.into_inner())
}

pub(crate) fn linear_resample(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return input.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((input.len() as f64) / ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        if idx + 1 < input.len() {
            out.push(input[idx] * (1.0 - frac) + input[idx + 1] * frac);
        } else if idx < input.len() {
            out.push(input[idx]);
        }
    }
    out
}

/// Computes Root-Mean-Square energy for simple energy-based VAD.
pub fn compute_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|&s| s * s).sum();
    (sum_sq / samples.len() as f32).sqrt()
}

/// Filters common Whisper silence hallucinations in Arabic and English during
/// continuous hands-free listening.
pub fn is_whisper_hallucination(text: &str) -> bool {
    let clean = text.trim();
    if clean.is_empty() {
        return true;
    }
    let alnum_count = clean.chars().filter(|c| c.is_alphanumeric()).count();
    if alnum_count < 2 {
        return true;
    }
    let lower = clean.to_lowercase();
    if (lower.starts_with('[') && lower.ends_with(']'))
        || (lower.starts_with('(') && lower.ends_with(')'))
    {
        return true;
    }
    const NOISE_PHRASES: &[&str] = &[
        "blank_audio",
        "thank you.",
        "thank you",
        "thanks for watching",
        "thanks for watching.",
        "subtitles by",
        "subscribe",
        "you",
        "شكرا للمشاهدة",
        "شكراً للمشاهدة",
        "اشتركوا في القناة",
        "اشترك في القناة",
        "ترجمة",
        "موسيقى",
    ];
    let stripped = lower
        .trim_matches(|c: char| c.is_ascii_punctuation() || c == '،' || c == '؟' || c == '…');
    NOISE_PHRASES.iter().any(|&p| stripped == p)
        || lower.contains("[blank_audio]")
        || lower.contains("شكرا للمشاهدة")
        || lower.contains("شكراً للمشاهدة")
        || lower.contains("thanks for watching")
}

/// Thread-safe handle to a dedicated audio-capture thread supporting both manual
/// Push-to-Talk (`F8` / UI button) and continuous hands-free VAD listening.
#[derive(Clone)]
pub struct AudioRecorder {
    cmd_tx: mpsc::Sender<RecorderCmd>,
    recording: Arc<AtomicBool>,
    always_listen: Arc<AtomicBool>,
    vad_hearing: Arc<AtomicBool>,
}

enum RecorderCmd {
    Start(mpsc::Sender<Result<()>>),
    Stop(mpsc::Sender<Result<Vec<u8>>>),
    SetAlwaysListen {
        enabled: bool,
        threshold: f32,
        reply: mpsc::Sender<Result<()>>,
    },
}

/// Generation counter incremented whenever a new utterance starts or resumes after a brief pause.
/// Used to discard stale speculative pre-silence transcriptions cleanly.
static LAST_VAD_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SPEC_TX: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<(u64, Vec<u8>)>> =
    std::sync::OnceLock::new();

/// One recording from the open microphone.
pub struct Utterance {
    pub wav: Vec<u8>,
    /// The user was still talking when it became too long: the rest follows.
    pub cut: bool,
}

/// Whisper takes in 30 s at once, and up to 0.9 s from before the first loud sound are added to this.
const LONGEST_SPEECH_MS: u64 = 28_000;
/// This much silence is enough after a command that needs nothing more.
const SHORT_SILENCE_MS: u64 = 600;
/// The utterance whose early transcription turned out to be such a command.
static CLEAR_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn heard_clear(gen: u64) {
    CLEAR_GEN.store(gen, Ordering::SeqCst);
}

/// Whether the recording ends here, and if so whether in the middle of the speech. `clear` is only asked when it matters.
fn ends(silent_ms: u64, speech_ms: u64, usual_ms: u64, clear: impl FnOnce() -> bool) -> Option<bool> {
    if silent_ms >= usual_ms || (SHORT_SILENCE_MS..usual_ms).contains(&silent_ms) && clear() {
        return Some(false);
    }
    (speech_ms >= LONGEST_SPEECH_MS).then_some(true)
}

#[test]
fn long_speech_is_not_cut_and_clear_commands_do_not_wait() {
    assert_eq!(ends(0, 12_000, 1000, || true), None);
    assert_eq!(ends(0, LONGEST_SPEECH_MS, 1000, || true), Some(true));
    assert_eq!(ends(1000, 3000, 1000, || false), Some(false));
    assert_eq!(ends(640, 3000, 1000, || true), Some(false));
    assert_eq!(ends(640, 3000, 1000, || false), None);
    assert_eq!(ends(560, 3000, 1000, || true), None);
}

pub fn current_vad_gen() -> u64 {
    LAST_VAD_GEN.load(Ordering::SeqCst)
}

pub fn set_speculative_sender(tx: tokio::sync::mpsc::UnboundedSender<(u64, Vec<u8>)>) {
    let _ = SPEC_TX.set(tx);
}

impl AudioRecorder {
    pub fn new(
        vad_tx: Option<tokio::sync::mpsc::UnboundedSender<Utterance>>,
        barge_in_tx: Option<tokio::sync::mpsc::UnboundedSender<()>>,
        // Something short was said: it may be "stop", which does not wait for the end of the silence
        short_tx: Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>,
        vad_silence_ms: u64,
    ) -> Self {
        let vad_silence_ms = vad_silence_ms.clamp(400, 3000);
        let (cmd_tx, cmd_rx) = mpsc::channel::<RecorderCmd>();
        let recording = Arc::new(AtomicBool::new(false));
        let always_listen = Arc::new(AtomicBool::new(false));
        let vad_hearing = Arc::new(AtomicBool::new(false));

        let rec_flag = recording.clone();
        let al_flag = always_listen.clone();
        let vh_flag = vad_hearing.clone();

        thread::Builder::new()
            .name("skyrust-mic".to_string())
            .spawn(move || {
                let mut stream: Option<cpal::Stream> = None;
                let buffer: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
                let mut sample_rate: u32 = 48_000;

                let mut ptt_active = false;
                let mut al_enabled = false;
                let mut vad_threshold: f32 = 0.018;

                // VAD state machine buffers
                let mut preroll: Vec<f32> = Vec::new();
                let mut utterance: Vec<f32> = Vec::new();
                let mut in_speech = false;
                let mut loud_frames: u32 = 0;
                let mut over = Over::new();
                // How loud the room is while nobody speaks
                let mut room: f32 = 0.0;
                let mut level = vad_threshold;
                let mut silent_ms: u64 = 0;
                let mut speech_ms: u64 = 0;
                let mut short_sent = false;
                let mut spec_sent = false;
                let mut padded = false;
                let mut speech_gen: u64 = 0;
                // Nemotron listens along while the user is still talking
                let mut along: Option<crate::nemotron::Live> = None;
                // Silero listens along and tells speech from music
                let mut ear: Option<crate::silero::Listen> = None;
                let mut told = 0;

                loop {
                    HEARING.store(in_speech && al_enabled && !ptt_active, Ordering::Relaxed);
                    if ptt_active {
                        let new = buffer.lock().unwrap().get(told..).map(<[f32]>::to_vec).unwrap_or_default();
                        told += new.len();
                        if along.as_mut().is_some_and(|l| !l.feed(&new)) {
                            along = None;
                        }
                    }
                    let cmd_opt = match cmd_rx.recv_timeout(Duration::from_millis(40)) {
                        Ok(c) => Some(c),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };

                    if let Some(cmd) = cmd_opt {
                        match cmd {
                            RecorderCmd::Start(reply) => {
                                ptt_active = true;
                                in_speech = false;
                                loud_frames = 0;
                                silent_ms = 0;
                                speech_ms = 0;
                                preroll.clear();
                                utterance.clear();
                                vh_flag.store(false, Ordering::Relaxed);

                                if stream.is_none() {
                                    match start_cpal_stream(&buffer) {
                                        Ok((s, sr)) => {
                                            sample_rate = sr;
                                            stream = Some(s);
                                            rec_flag.store(true, Ordering::Relaxed);
                                            let _ = reply.send(Ok(()));
                                        }
                                        Err(e) => {
                                            ptt_active = false;
                                            let _ = reply.send(Err(e));
                                        }
                                    }
                                } else {
                                    buffer.lock().unwrap().clear();
                                    rec_flag.store(true, Ordering::Relaxed);
                                    let _ = reply.send(Ok(()));
                                }
                                told = 0;
                                along = if ptt_active { crate::nemotron::Live::begin(sample_rate) } else { None };
                            }
                            RecorderCmd::Stop(reply) => {
                                ptt_active = false;
                                rec_flag.store(false, Ordering::Relaxed);
                                let samples = {
                                    let mut guard = buffer.lock().unwrap();
                                    std::mem::take(&mut *guard)
                                };
                                if !al_enabled {
                                    stream.take();
                                }
                                let res = if samples.len() < (sample_rate as usize / 5) {
                                    Err(anyhow!("التسجيل قصير جداً"))
                                } else {
                                    encode_16k_mono_wav(&samples, sample_rate)
                                };
                                if let (Some(mut l), Ok(wav)) = (along.take(), &res) {
                                    if l.feed(samples.get(told..).unwrap_or(&[])) {
                                        crate::nemotron::keep(wav.len(), l);
                                    }
                                }
                                let _ = reply.send(res);
                            }
                            RecorderCmd::SetAlwaysListen {
                                enabled,
                                threshold,
                                reply,
                            } => {
                                vad_threshold = threshold.clamp(0.004, 0.2);
                                if enabled {
                                    let open_res = if stream.is_none() {
                                        start_cpal_stream(&buffer).map(|(s, sr)| {
                                            sample_rate = sr;
                                            stream = Some(s);
                                        })
                                    } else {
                                        Ok(())
                                    };
                                    match open_res {
                                        Ok(()) => {
                                            al_enabled = true;
                                            crate::silero::start_soon();
                                            al_flag.store(true, Ordering::Relaxed);
                                            preroll.clear();
                                            utterance.clear();
                                            in_speech = false;
                                            loud_frames = 0;
                                            silent_ms = 0;
                                            speech_ms = 0;
                                            room = 0.0;
                                            level = vad_threshold;
                                            let _ = reply.send(Ok(()));
                                        }
                                        Err(e) => {
                                            al_enabled = false;
                                            al_flag.store(false, Ordering::Relaxed);
                                            let _ = reply.send(Err(e));
                                        }
                                    }
                                } else {
                                    al_enabled = false;
                                    al_flag.store(false, Ordering::Relaxed);
                                    vh_flag.store(false, Ordering::Relaxed);
                                    in_speech = false;
                                    preroll.clear();
                                    utterance.clear();
                                    if !ptt_active {
                                        stream.take();
                                        buffer.lock().unwrap().clear();
                                    }
                                    let _ = reply.send(Ok(()));
                                }
                            }
                        }
                    }

                    // Continuous hands-free VAD tick
                    if al_enabled && !ptt_active {
                        let chunk = {
                            let mut guard = buffer.lock().unwrap();
                            std::mem::take(&mut *guard)
                        };
                        if chunk.is_empty() {
                            continue;
                        }
                        let rms = compute_rms(&chunk);
                        let chunk_ms =
                            ((chunk.len() as u64 * 1000) / sample_rate.max(1) as u64).max(1);
                        if own_voice() && !in_speech {
                            // The words before it counts as speech are kept: they used to be thrown away
                            preroll.extend_from_slice(&chunk);
                            let keep = sample_rate as usize * over.keep_ms(level) / 1000;
                            if preroll.len() > keep {
                                preroll.drain(..preroll.len() - keep);
                            }
                            loud_frames = 0;
                            if over.hears(rms, level) {
                                if let Some(btx) = &barge_in_tx {
                                    let _ = btx.send(());
                                }
                                in_speech = true;
                                speech_gen = LAST_VAD_GEN.fetch_add(1, Ordering::SeqCst) + 1;
                                short_sent = false;
                                spec_sent = false;
                                vh_flag.store(true, Ordering::Relaxed);
                                utterance = std::mem::take(&mut preroll);
                                ear = listen_along(sample_rate, &utterance);
                                along = crate::nemotron::Live::begin(sample_rate).and_then(|mut l| l.feed(&utterance).then_some(l));
                                silent_ms = 0;
                                speech_ms = chunk_ms;
                            } else {
                                vh_flag.store(false, Ordering::Relaxed);
                            }
                            continue;
                        }
                        over.loud = 0.0;

                        // A softly spoken "open" lies before the first loud sound: "Open NVIDIA app" arrived as "video app"
                        let preroll_cap = ((sample_rate as usize) * 900) / 1000;

                        if !in_speech {
                            preroll.extend_from_slice(&chunk);
                            if preroll.len() > preroll_cap {
                                let drain = preroll.len() - preroll_cap;
                                preroll.drain(..drain);
                            }
                            if loud_frames == 0 {
                                room = next_room(room, rms);
                                level = speech_level(room, vad_threshold);
                            }
                            if rms >= level {
                                loud_frames += 1;
                                if loud_frames >= 3 {
                                    if let Some(btx) = &barge_in_tx {
                                        let _ = btx.send(());
                                    }
                                    in_speech = true;
                                    speech_gen = LAST_VAD_GEN.fetch_add(1, Ordering::SeqCst) + 1;
                                    short_sent = false;
                                    spec_sent = false;
                                    vh_flag.store(true, Ordering::Relaxed);
                                    utterance.clear();
                                    utterance.extend_from_slice(&preroll);
                                    ear = listen_along(sample_rate, &utterance);
                                    along = crate::nemotron::Live::begin(sample_rate).and_then(|mut l| l.feed(&utterance).then_some(l));
                                    preroll.clear();
                                    silent_ms = 0;
                                    speech_ms = chunk_ms;
                                }
                            } else {
                                loud_frames = 0;
                            }
                        } else {
                            utterance.extend_from_slice(&chunk);
                            if along.as_mut().is_some_and(|l| !l.feed(&chunk)) {
                                along = None;
                            }
                            if let Some(e) = &mut ear {
                                e.feed(&chunk);
                            }
                            speech_ms += chunk_ms;
                            if rms < level * 0.72 {
                                silent_ms += chunk_ms;
                            } else {
                                if silent_ms > 0 {
                                    // User resumed speaking: invalidate any speculative transcription.
                                    speech_gen = LAST_VAD_GEN.fetch_add(1, Ordering::SeqCst) + 1;
                                }
                                silent_ms = 0;
                                short_sent = false;
                                spec_sent = false;
                                padded = false;
                            }
                            if silent_ms >= 250 && !short_sent && speech_ms - silent_ms.min(speech_ms) <= 1500 {
                                short_sent = true;
                                if let (Some(tx), Ok(wav)) = (&short_tx, encode_16k_mono_wav(&utterance, sample_rate)) {
                                    let _ = tx.send(wav);
                                }
                            }
                            // Speculative pre-silence STT for non-streaming backends (Arabic Whisper/Cohere):
                            // begins transcribing at 380ms of silence so text is ready when vad_silence_ms ends.
                            if silent_ms >= 380
                                && !spec_sent
                                && along.is_none()
                                && vad_silence_ms >= 600
                                && utterance.len() >= (sample_rate as usize * 350) / 1000
                            {
                                spec_sent = true;
                                if let (Some(stx), Ok(wav)) =
                                    (SPEC_TX.get(), encode_16k_mono_wav(&utterance, sample_rate))
                                {
                                    let _ = stx.send((speech_gen, wav));
                                }
                            }

                            // The engine writes in blocks of half a second: some silence brings out the last word at once
                            if silent_ms >= 380 && !padded {
                                padded = true;
                                if along.as_mut().is_some_and(|l| !l.feed(&vec![0.0; sample_rate as usize * 6 / 10])) {
                                    along = None;
                                }
                            }
                            // Only music or a fan: nothing to write down, and the own voice may go on
                            if ear.as_ref().is_some_and(|e| e.no_speech()) {
                                (in_speech, padded, loud_frames, silent_ms, speech_ms) = (false, false, 0, 0, 0);
                                (ear, along) = (None, None);
                                utterance.clear();
                                vh_flag.store(false, Ordering::Relaxed);
                                HOLD.store(0, Ordering::Relaxed);
                                continue;
                            }
                            // Music goes on after the last word, so its loudness does not end the recording
                            let quiet = ear.as_ref().map_or(0, |e| e.quiet_ms());
                            let silent_for = if quiet >= vad_silence_ms { quiet } else { silent_ms };
                            let clear = || {
                                CLEAR_GEN.load(Ordering::SeqCst) == speech_gen
                                    || along.as_ref().is_some_and(|l| crate::intent::is_clear_command(&crate::intent::fix_heard(&l.so_far())))
                            };
                            if let Some(cut) = ends(silent_for, speech_ms, vad_silence_ms, clear) {
                                in_speech = false;
                                padded = false;
                                loud_frames = 0;
                                vh_flag.store(false, Ordering::Relaxed);
                                let captured = std::mem::take(&mut utterance);
                                let min_samples = (sample_rate as usize * 300) / 1000;
                                if captured.len() >= min_samples {
                                    if let (Some(tx), Ok(wav)) =
                                        (&vad_tx, encode_16k_mono_wav(&captured, sample_rate))
                                    {
                                        if let Some(l) = along.take() {
                                            crate::nemotron::keep(wav.len(), l);
                                        }
                                        let _ = tx.send(Utterance { wav, cut });
                                    }
                                }
                                silent_ms = 0;
                                speech_ms = 0;
                            }
                        }
                    }
                }
            })
            .ok();

        Self {
            cmd_tx,
            recording,
            always_listen,
            vad_hearing,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.recording.load(Ordering::Relaxed)
    }

    pub fn is_always_listening(&self) -> bool {
        self.always_listen.load(Ordering::Relaxed)
    }

    pub fn is_vad_hearing(&self) -> bool {
        self.vad_hearing.load(Ordering::Relaxed)
    }

    pub fn start(&self) -> Result<()> {
        let (tx, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecorderCmd::Start(tx))
            .map_err(|_| anyhow!("Audio recorder thread stopped"))?;
        rx.recv().map_err(|_| anyhow!("Audio recorder reply dropped"))?
    }

    pub fn stop_and_wav(&self) -> Result<Vec<u8>> {
        let (tx, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecorderCmd::Stop(tx))
            .map_err(|_| anyhow!("Audio recorder thread stopped"))?;
        rx.recv().map_err(|_| anyhow!("Audio recorder reply dropped"))?
    }

    pub fn set_always_listen(&self, enabled: bool, threshold: f32) -> Result<()> {
        let (tx, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecorderCmd::SetAlwaysListen {
                enabled,
                threshold,
                reply: tx,
            })
            .map_err(|_| anyhow!("Audio recorder thread stopped"))?;
        rx.recv().map_err(|_| anyhow!("Audio recorder reply dropped"))?
    }
}

fn listen_along(rate: u32, begun: &[f32]) -> Option<crate::silero::Listen> {
    let mut ear = crate::silero::Listen::begin(rate)?;
    ear.feed(begun);
    Some(ear)
}

/// Follows the room slowly upwards and quickly downwards, so that a word does not count as the room.
fn next_room(room: f32, rms: f32) -> f32 {
    if room == 0.0 {
        return rms;
    }
    let by = if rms < room { 0.2 } else { 0.02 };
    room + (rms - room) * by
}

/// From where on a sound is speech: a quiet room lets quiet words through, a loud one asks for more.
fn speech_level(room: f32, usual: f32) -> f32 {
    (room * 3.0).clamp(usual * 0.45, usual * 2.0)
}

fn start_cpal_stream(buffer: &Arc<Mutex<Vec<f32>>>) -> Result<(cpal::Stream, u32)> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| anyhow!("لا يوجد ميكروفون افتراضي متصل"))?;
    let config = device.default_input_config()?;
    let channels = config.channels() as usize;
    let sample_rate = config.sample_rate().0;

    buffer.lock().unwrap().clear();

    let err_fn = |err| tracing::warn!("Mic stream error: {err}");
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => {
            let b = buffer.clone();
            device.build_input_stream(
                &config.into(),
                move |data: &[f32], _| {
                    let mut guard = b.lock().unwrap();
                    for frame in data.chunks(channels) {
                        let avg = frame.iter().sum::<f32>() / frame.len().max(1) as f32;
                        guard.push(avg);
                    }
                },
                err_fn,
                None,
            )?
        }
        cpal::SampleFormat::I16 => {
            let b = buffer.clone();
            device.build_input_stream(
                &config.into(),
                move |data: &[i16], _| {
                    let mut guard = b.lock().unwrap();
                    for frame in data.chunks(channels) {
                        let avg = frame.iter().map(|&s| s as f32 / 32768.0).sum::<f32>()
                            / frame.len().max(1) as f32;
                        guard.push(avg);
                    }
                },
                err_fn,
                None,
            )?
        }
        cpal::SampleFormat::U16 => {
            let b = buffer.clone();
            device.build_input_stream(
                &config.into(),
                move |data: &[u16], _| {
                    let mut guard = b.lock().unwrap();
                    for frame in data.chunks(channels) {
                        let avg = frame
                            .iter()
                            .map(|&s| (s as f32 - 32768.0) / 32768.0)
                            .sum::<f32>()
                            / frame.len().max(1) as f32;
                        guard.push(avg);
                    }
                },
                err_fn,
                None,
            )?
        }
        other => return Err(anyhow!("Unsupported mic sample format: {other:?}")),
    };

    stream.play()?;
    Ok((stream, sample_rate))
}

/// Since when the voice waits because somebody seems to speak (milliseconds, 0 = it does not). A cough or a sound of
/// the video only makes it pause; words end it.
static HOLD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// What was read out last and when: the microphone hears it too.
static SPOKEN: Mutex<Option<(Instant, String)>> = Mutex::new(None);
/// Why the voice stayed silent, until somebody writes it into the log.
static TROUBLE: Mutex<Option<String>> = Mutex::new(None);

/// When the assistant's voice last came out of the speakers. Making the sound takes a second or more before that, and
/// the microphone used to be half deaf all that time.
static SOUNDING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Somebody is speaking to the open microphone.
static HEARING: AtomicBool = AtomicBool::new(false);

fn own_voice() -> bool {
    let at = SOUNDING.load(Ordering::Relaxed);
    at > 0 && clock().saturating_sub(at) < 200
}

/// Tells the user from the assistant's own voice while it speaks. How much of it the microphone picks up is learned:
/// a lot with speakers, nothing with headphones, and then the user is heard as well as at any other time.
struct Over {
    echo: f32,
    loud: f32,
}

impl Over {
    fn new() -> Self {
        Over { echo: 0.034, loud: 0.0 }
    }

    fn level(&self, usual: f32) -> f32 {
        (self.echo * 1.6).min(0.12).max(usual)
    }

    /// True once somebody speaks. The short gaps between syllables do not start the count again.
    fn hears(&mut self, rms: f32, usual: f32) -> bool {
        if rms < self.level(usual) {
            self.echo = (self.echo * 0.985).max(rms);
            self.loud = (self.loud - 0.5).max(0.0);
            return false;
        }
        self.echo += (rms - self.echo) * 0.05;
        self.loud += 1.0;
        if self.loud < 4.0 {
            return false;
        }
        self.loud = 0.0;
        true
    }

    /// How much from before that moment belongs to the user: with speakers most of it is the assistant.
    fn keep_ms(&self, usual: f32) -> usize {
        if self.level(usual) <= usual * 1.2 { 900 } else { 400 }
    }
}

fn clock() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

pub fn trouble() -> Option<String> {
    TROUBLE.lock().unwrap().take()
}

/// Whether these words are only the assistant's own voice out of the speakers.
pub fn is_echo(heard: &str) -> bool {
    let spoken = SPOKEN.lock().unwrap().clone().filter(|s| s.0.elapsed() < Duration::from_secs(4));
    spoken.is_some_and(|(_, said)| mostly_in(heard, &said))
}

fn mostly_in(heard: &str, said: &str) -> bool {
    let list = |t: &str| crate::intent::words(t).into_iter().map(|w| w.norm).collect::<Vec<_>>();
    let (h, s) = (list(heard), list(said));
    h.len() >= 4 && h.iter().filter(|w| s.contains(w)).count() * 5 >= h.len() * 4
}

/// How much to turn a voice down so that all are as loud as LFM3-Omni: the voice of Windows was 3 dB louder
/// and Piper 7. Never louder than it was made.
fn evened(wav: &[u8]) -> f32 {
    let Some(at) = wav.windows(4).position(|w| w == b"data") else { return 1.0 };
    let loud: Vec<f64> = wav[(at + 8).min(wav.len())..]
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0)
        .filter(|v| v.abs() > 0.01)
        .collect();
    if loud.is_empty() {
        return 1.0;
    }
    let level = (loud.iter().map(|v| v * v).sum::<f64>() / loud.len() as f64).sqrt();
    (0.082 / level).clamp(0.2, 1.0) as f32
}

#[test]
fn replies_are_evened() {
    let wav = |v: i16| [b"RIFF----WAVEdata----".to_vec(), v.to_le_bytes().repeat(100)].concat();
    assert!((evened(&wav(16384)) - 0.2).abs() < 0.001 && evened(&wav(1500)) == 1.0 && evened(b"") == 1.0);
}

/// A reply in parts to be spoken one after the other, none of them only a word or two. The first one is short, since
/// nothing is heard before it is made: a sentence of 180 letters took 2.5 s, its first clause 1.
fn sentences(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut part = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        part.push(c);
        let long = part.trim().chars().count();
        let (sentence, clause) = if out.is_empty() { (20, 20) } else { (40, 60) };
        let ends = match c {
            '.' | '!' | '?' | '؟' | '\n' => long >= sentence,
            ',' | ';' | ':' | '،' | '؛' | '—' => long >= clause,
            _ => false,
        };
        if ends && chars.peek().is_none_or(|n| n.is_whitespace()) {
            out.push(std::mem::take(&mut part).trim().to_string());
        }
    }
    let rest = part.trim();
    match out.last_mut() {
        Some(last) if !rest.is_empty() && rest.chars().count() < 20 => *last = format!("{last} {rest}"),
        _ if !rest.is_empty() => out.push(rest.to_string()),
        _ => {}
    }
    out
}

#[test]
fn replies_are_cut_at_sentences() {
    assert_eq!(sentences("Done."), ["Done."]);
    let long = "Yes, I can see a list of songs on the left side. The first one is Unethical by Faouzia, version 2.5 of it. Okay?";
    assert_eq!(sentences(long), ["Yes, I can see a list of songs on the left side.", "The first one is Unethical by Faouzia, version 2.5 of it. Okay?"]);
}

#[test]
fn the_first_words_do_not_wait_for_the_rest() {
    let long = "I am looking at a Windows desktop filled with many icons, and there's an open Task Manager window showing system performance metrics.";
    assert_eq!(sentences(long)[0], "I am looking at a Windows desktop filled with many icons,");
    // While it is still being written, the first part is the same as in the end, or not known yet
    for (at, _) in long.char_indices() {
        let now = sentences(&long[..at]);
        assert!(now.len() < 2 || now[0] == sentences(long)[0], "{now:?}");
    }
    assert_eq!(sentences("It costs 1,000 dollars at 3.5 percent").len(), 1);
}

/// A reply that is spoken while the model still writes it.
struct Live {
    text: Mutex<(String, bool, Instant)>,
    dead: AtomicBool,
}

static LIVE: Mutex<Option<Arc<Live>>> = Mutex::new(None);
/// Who wants to see the next reply while it is written.
static WATCH: Mutex<Option<Aloud>> = Mutex::new(None);

impl Live {
    fn new(text: &str) -> Self {
        Live { text: Mutex::new((text.to_string(), false, Instant::now())), dead: AtomicBool::new(false) }
    }

    fn write(&self, text: &str, done: bool) {
        *self.text.lock().unwrap() = (text.trim().to_string(), done, Instant::now());
    }

    /// Gives out every part as soon as it can no longer change, until the reply is complete.
    fn parts(&self, stop: &AtomicBool, mut each: impl FnMut(String) -> bool) {
        let mut n = 0;
        loop {
            let (text, done, at) = self.text.lock().unwrap().clone();
            let mut all = sentences(&text);
            if !done {
                all.pop();
            }
            for part in all.into_iter().skip(n) {
                if stop.load(Ordering::Relaxed) || self.dead.load(Ordering::Relaxed) || !each(part) {
                    return;
                }
                n += 1;
            }
            if done || stop.load(Ordering::Relaxed) || self.dead.load(Ordering::Relaxed) {
                return;
            }
            // Nobody finished it
            if at.elapsed() > Duration::from_secs(8) {
                self.dead.store(true, Ordering::Relaxed);
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
    }
}

/// Shows a reply while it is written, and starts to speak it when there is a voice for that.
pub struct Aloud {
    show: Box<dyn Fn(&str) + Send + Sync>,
    tts: Option<TtsEngine>,
    live: Option<Arc<Live>>,
    shown: Option<Instant>,
}

impl Aloud {
    pub fn new(tts: Option<TtsEngine>, show: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Aloud { show: Box::new(show), tts, live: None, shown: None }
    }

    pub fn read(&mut self, so_far: &str) {
        let text = so_far.trim();
        // A wish to search, thoughts or a form are nothing for the user
        if text.is_empty() || "SEARCH:".starts_with(text) || text.starts_with("SEARCH") || text.starts_with(['<', '{', '[', '`']) {
            return;
        }
        if crate::agent::leaks_prompt(text) {
            if let Some(l) = &self.live {
                l.dead.store(true, Ordering::Relaxed);
            }
            return;
        }
        if self.shown.is_none_or(|t| t.elapsed() > Duration::from_millis(80)) {
            self.shown = Some(Instant::now());
            (self.show)(text);
        }
        match (&self.live, &self.tts) {
            (Some(l), _) => l.write(text, false),
            (None, Some(tts)) if sentences(text).len() > 1 => {
                let live = Arc::new(Live::new(text));
                *LIVE.lock().unwrap() = Some(live.clone());
                let lang = crate::ollama::script_of(text).unwrap_or(Language::En);
                let _ = tts.tx.send(TtsJob { text: text.to_string(), lang, use_llama_tts: false, llama_voice: String::new(), live: Some(live.clone()) });
                self.live = Some(live);
            }
            _ => {}
        }
    }
}

pub fn watch(who: Option<Aloud>) {
    *WATCH.lock().unwrap() = who;
}

pub fn take_watch() -> Option<Aloud> {
    WATCH.lock().unwrap().take()
}

/// When the voice was last heard, in milliseconds since `now`.
#[cfg(debug_assertions)]
pub fn sounding() -> (u64, u64) {
    (SOUNDING.load(Ordering::Relaxed), clock())
}

#[test]
fn a_reply_is_spoken_whole_while_it_is_written() {
    let text = "I am looking at a Windows desktop filled with many icons, and there's an open Task Manager window. It shows the processor at 43 percent. Do you want me to close it?";
    let live = Arc::new(Live::new(""));
    let writer = live.clone();
    let job = thread::spawn(move || {
        for (at, _) in text.char_indices().step_by(3) {
            writer.write(&text[..at], false);
            thread::sleep(Duration::from_millis(1));
        }
        writer.write(text, true);
    });
    let mut said = Vec::new();
    live.parts(&AtomicBool::new(false), |p| {
        said.push(p);
        true
    });
    job.join().unwrap();
    assert_eq!(said, sentences(text));
}
struct TtsJob {
    text: String,
    lang: Language,
    use_llama_tts: bool,
    llama_voice: String,
    live: Option<Arc<Live>>,
}

#[derive(Clone)]
pub struct TtsEngine {
    tx: mpsc::Sender<TtsJob>,
    speaking: Arc<AtomicBool>,
    interrupt: Arc<AtomicBool>,
}

impl TtsEngine {
    pub fn new(piper_bin: String, piper_model: String) -> Self {
        let (tx, rx) = mpsc::channel::<TtsJob>();
        let speaking = Arc::new(AtomicBool::new(false));
        let interrupt = Arc::new(AtomicBool::new(false));
        let sp_clone = speaking.clone();
        let int_clone = interrupt.clone();

        thread::Builder::new()
            .name("skyrust-tts".to_string())
            .spawn(move || {
                let llama_rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .ok();
                let llama_client =
                    crate::llama_rt::LlamaOmniClient::new(crate::llama_rt::llama_port());

                while let Ok(mut item) = rx.recv() {
                    // Drain stale queued utterances so speech never falls behind
                    while let Ok(newer) = rx.try_recv() {
                        item = newer;
                    }
                    let clean = item.text.trim().to_string();
                    if clean.is_empty() {
                        continue;
                    }
                    // A voice only reads its own letters
                    let lang = crate::ollama::script_of(&clean).unwrap_or(item.lang);
                    int_clone.store(false, Ordering::Relaxed);
                    sp_clone.store(true, Ordering::Relaxed);
                    *SPOKEN.lock().unwrap() = Some((Instant::now() + Duration::from_secs(60), clean.clone()));

                    let mut spoke_with_llama = false;
                    if item.use_llama_tts {
                        let synth = || {
                            llama_rt
                                .as_ref()
                                .ok_or_else(|| anyhow!("Llama TTS runtime unavailable"))
                                .and_then(|rt| rt.block_on(llama_client.synthesize_tts_wav(&clean, lang, &item.llama_voice)))
                        };
                        let synth_res = synth().or_else(|_| synth());
                        match synth_res {
                            Ok(wav) => {
                                if int_clone.load(Ordering::Relaxed) {
                                    spoke_with_llama = true;
                                } else {
                                    match play_wav_bytes_interruptible(wav, &int_clone) {
                                        Ok(()) => spoke_with_llama = true,
                                        Err(e) => {
                                            tracing::warn!(
                                                "Llama Omni TTS playback failed ({e}), falling back to local TTS"
                                            );
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                // Another voice is better than none: only text on the screen looked like a fault
                                tracing::warn!("Llama Omni TTS failed twice, using the voice of this PC: {e}");
                            }
                        }
                    }

                    if !spoke_with_llama && !int_clone.load(Ordering::Relaxed) {
                        let usual = |text: &str| match lang {
                            Language::Ar => synthesize_piper_wav(&piper_bin, &piper_model, text).or_else(|e| {
                                tracing::warn!("Piper TTS failed ({e}), using the voice of Windows");
                                windows_voice_wav(text, Language::Ar)
                            }),
                            Language::En => windows_voice_wav(text, Language::En).or_else(|_| windows_voice_wav(text, Language::En)),
                        };
                        let play = |wav: Vec<u8>| {
                            play_wav_bytes_interruptible(wav.clone(), &int_clone).or_else(|_| {
                                // The speakers were just changed or taken by something else
                                thread::sleep(Duration::from_millis(400));
                                play_wav_bytes_interruptible(wav, &int_clone)
                            })
                        };
                        let supertonic = crate::supertonic::chosen();
                        let played: Result<()> = {
                            let (made, parts) = mpsc::channel::<Result<Vec<u8>>>();
                            let (text, stop, usual) = (&clean, &int_clone, &usual);
                            // The next sentence is made while this one is heard
                            thread::scope(|s| {
                                let live = item.live.clone();
                                let ended = item.live.clone();
                                s.spawn(move || {
                                    let whole = live.unwrap_or_else(|| {
                                        let l = Live::new(text);
                                        l.write(text, true);
                                        Arc::new(l)
                                    });
                                    whole.parts(stop, |part| {
                                        if let Some(s) = SPOKEN.lock().unwrap().as_mut() {
                                            s.1 = whole.text.lock().unwrap().0.clone();
                                        }
                                        let wav = if supertonic {
                                            crate::supertonic::say(&part, lang == Language::Ar).or_else(|e| {
                                                tracing::warn!("Supertonic failed ({e}), using the usual voice");
                                                usual(&part)
                                            })
                                        } else {
                                            usual(&part)
                                        };
                                        made.send(wav).is_ok()
                                    });
                                });
                                for wav in parts {
                                    let over = ended.as_ref().is_some_and(|l| l.dead.load(Ordering::Relaxed));
                                    if !stop.load(Ordering::Relaxed) && !over {
                                        wav.and_then(&play)?;
                                    }
                                }
                                Ok(())
                            })
                        };
                        if let Err(e) = played {
                            tracing::warn!("no voice: {e}");
                            *TROUBLE.lock().unwrap() = Some(e.to_string());
                        }
                    }
                    if let Some(s) = SPOKEN.lock().unwrap().as_mut() {
                        s.0 = Instant::now();
                    }
                    // Brief interruptible cooldown so mic room echo finishes before VAD resumes
                    for _ in 0..18 {
                        if int_clone.load(Ordering::Relaxed) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(25));
                    }
                    sp_clone.store(false, Ordering::Relaxed);
                }
            })
            .ok();

        Self {
            tx,
            speaking,
            interrupt,
        }
    }

    pub fn interrupt(&self) {
        self.drop_live();
        self.interrupt.store(true, Ordering::SeqCst);
        self.speaking.store(false, Ordering::Relaxed);
        HOLD.store(0, Ordering::Relaxed);
    }

    /// Waits until it is known whether somebody really spoke.
    pub fn hold(&self) {
        if self.speaking.load(Ordering::Relaxed) {
            HOLD.store(clock(), Ordering::Relaxed);
        }
    }

    /// It was nothing: the voice goes on where it stopped.
    pub fn resume(&self) {
        HOLD.store(0, Ordering::Relaxed);
    }

    #[allow(dead_code)]
    pub fn speak(&self, text: &str, lang: Language) {
        self.speak_with_engine(text, lang, false, "male");
    }

    pub fn speak_with_engine(
        &self,
        text: &str,
        lang: Language,
        use_llama_tts: bool,
        llama_voice: &str,
    ) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            let _ = self.tx.send(TtsJob {
                text: trimmed.to_string(),
                lang,
                use_llama_tts,
                llama_voice: llama_voice.to_string(),
                live: None,
            });
        }
    }

    /// The reply that is being spoken is complete. False when none is, or when it became another one.
    pub fn finish(&self, text: &str) -> bool {
        let Some(live) = LIVE.lock().unwrap().take() else { return false };
        let begun = live.text.lock().unwrap().0.clone();
        if !live.dead.load(Ordering::Relaxed) && text.trim().starts_with(begun.trim()) {
            live.write(text, true);
            return true;
        }
        live.dead.store(true, Ordering::Relaxed);
        self.interrupt.store(true, Ordering::SeqCst);
        false
    }

    /// The reply will never be completed.
    pub fn drop_live(&self) {
        watch(None);
        if let Some(live) = LIVE.lock().unwrap().take() {
            live.dead.store(true, Ordering::Relaxed);
            self.interrupt.store(true, Ordering::SeqCst);
        }
    }

    pub fn speaking_flag(&self) -> Arc<AtomicBool> {
        self.speaking.clone()
    }
}

/// Piper with the voice already loaded: starting it for every reply took 1.1 s, a sentence alone takes 0.4.
struct Piper {
    child: Child,
    input: std::process::ChildStdin,
    /// The file each sentence was written to.
    made: mpsc::Receiver<String>,
    voice: (String, String),
}

static PIPER: Mutex<Option<Piper>> = Mutex::new(None);

impl Drop for Piper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Piper {
    fn start(bin: &str, model: &str) -> Result<Self> {
        let bin_path = ensure_ascii_runtime_file(bin, "piper")?;
        let model_path = ensure_ascii_runtime_file(model, "piper")?;
        let mut cmd = Command::new(bin_path);
        // It is told only names, never the path: that may contain letters it cannot open
        cmd.current_dir(std::env::temp_dir())
            .args(["--model", &model_path, "--json-input", "--output_dir", ".", "--quiet"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let mut child = cmd.spawn().map_err(|e| anyhow!("Failed to spawn piper: {e}"))?;
        end_with_app(&child);
        let input = child.stdin.take().ok_or_else(|| anyhow!("no input"))?;
        let output = child.stdout.take().ok_or_else(|| anyhow!("no output"))?;
        let (tx, made) = mpsc::channel();
        thread::spawn(move || {
            for line in std::io::BufRead::lines(std::io::BufReader::new(output)).map_while(|l| l.ok()) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Piper { child, input, made, voice: (bin.into(), model.into()) })
    }

    fn say(&mut self, text: &str) -> Result<Vec<u8>> {
        let name = format!("skyrust_tts_{}.wav", std::process::id());
        let file = std::env::temp_dir().join(&name);
        let _ = std::fs::remove_file(&file);
        let line = serde_json::json!({ "text": text.split_whitespace().collect::<Vec<_>>().join(" "), "output_file": name });
        writeln!(self.input, "{line}")?;
        self.input.flush()?;
        self.made.recv_timeout(Duration::from_secs(30)).map_err(|_| anyhow!("Piper did not answer"))?;
        let bytes = std::fs::read(&file)?;
        let _ = std::fs::remove_file(&file);
        if bytes.len() < 100 {
            return Err(anyhow!("Piper produced empty WAV"));
        }
        Ok(bytes)
    }
}

/// Loads the voice before it is needed.
pub fn start_piper(bin: &str, model: &str) -> Result<()> {
    let mut running = PIPER.lock().unwrap_or_else(|e| e.into_inner());
    if running.is_none() {
        *running = Some(Piper::start(bin, model)?);
    }
    Ok(())
}

pub fn stop_piper() {
    PIPER.lock().unwrap_or_else(|e| e.into_inner()).take();
}

pub fn synthesize_piper_wav(piper_bin: &str, piper_model: &str, text: &str) -> Result<Vec<u8>> {
    let mut running = PIPER.lock().unwrap_or_else(|e| e.into_inner());
    let mut last = anyhow!("Piper did not start");
    // It may have ended since the last sentence
    for _ in 0..2 {
        if running.as_ref().is_none_or(|p| p.voice.0 != piper_bin || p.voice.1 != piper_model) {
            *running = Some(Piper::start(piper_bin, piper_model)?);
        }
        match running.as_mut().map(|p| p.say(text)) {
            Some(Ok(wav)) => return Ok(wav),
            Some(Err(e)) => last = e,
            None => {}
        }
        *running = None; // a late answer would be taken for the next sentence
    }
    Err(last)
}

/// Really speaks with the installed voice, twice, and once more after the program was ended.
#[test]
#[ignore]
fn piper_stays_loaded() {
    let (bin, model) = ("runtime/piper/piper.exe", "runtime/piper/ar_JO-kareem-medium.onnx");
    let long = synthesize_piper_wav(bin, model, "فتحت لك المتصفح\nوشغلت الفيديو \"الأول\".").unwrap();
    let id = PIPER.lock().unwrap().as_ref().unwrap().child.id();
    let started = Instant::now();
    let short = synthesize_piper_wav(bin, model, "تم.").unwrap();
    println!("## {} ms", started.elapsed().as_millis());
    assert!(long.len() > short.len() && Decoder::new_wav(Cursor::new(short)).is_ok());
    assert_eq!(PIPER.lock().unwrap().as_ref().unwrap().child.id(), id);
    let _ = PIPER.lock().unwrap().as_mut().unwrap().child.kill();
    assert!(synthesize_piper_wav(bin, model, "تم.").is_ok());
    stop_piper();
}

pub fn play_wav_bytes_interruptible(wav_bytes: Vec<u8>, cancel: &AtomicBool) -> Result<()> {
    let (_stream, handle) = OutputStream::try_default()?;
    let sink = Sink::try_new(&handle)?;
    let mute = cfg!(debug_assertions) && std::env::var_os("SKYRUST_MUTE").is_some();
    sink.set_volume(if mute { 0.0 } else { evened(&wav_bytes) });
    let source = Decoder::new_wav(Cursor::new(wav_bytes))?;
    // The user is in the middle of a sentence: nobody talks into it
    if HEARING.load(Ordering::Relaxed) {
        HOLD.store(clock(), Ordering::Relaxed);
        sink.pause();
    }
    sink.append(source);
    while !sink.empty() {
        if !sink.is_paused() {
            SOUNDING.store(clock(), Ordering::Relaxed);
        }
        if cancel.load(Ordering::Relaxed) {
            sink.stop();
            break;
        }
        // Longer than the longest recording means that nobody will decide it any more
        let since = HOLD.load(Ordering::Relaxed);
        let wait = since > 0 && clock().saturating_sub(since) < LONGEST_SPEECH_MS + 2_000;
        if wait != sink.is_paused() {
            if wait { sink.pause() } else { sink.play() }
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

#[allow(dead_code)]
fn synthesize_and_play(piper_bin: &str, piper_model: &str, text: &str) -> Result<()> {
    let wav_bytes = synthesize_piper_wav(piper_bin, piper_model, text)?;
    play_wav_bytes(wav_bytes)
}

#[allow(dead_code)]
pub fn play_wav_bytes(wav_bytes: Vec<u8>) -> Result<()> {
    play_wav_bytes_interruptible(wav_bytes, &AtomicBool::new(false))
}

/// The voice of Windows, asked directly. It used to go through a PowerShell script, where the curly apostrophe of
/// "I’m" ended the text: every fifth answer stayed silent.
pub fn windows_voice_wav(text: &str, lang: Language) -> Result<Vec<u8>> {
    use windows::Media::SpeechSynthesis::SpeechSynthesizer;
    use windows::Storage::Streams::DataReader;
    let synth = SpeechSynthesizer::new()?;
    for v in SpeechSynthesizer::AllVoices()? {
        if v.Language()?.to_string().to_lowercase().starts_with(lang.code()) {
            synth.SetVoice(&v)?;
            break;
        }
    }
    let stream = synth.SynthesizeTextToStreamAsync(&windows::core::HSTRING::from(text))?.get()?;
    let size = stream.Size()? as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.get()?;
    let mut bytes = vec![0u8; size as usize];
    reader.ReadBytes(&mut bytes)?;
    if bytes.len() < 100 {
        return Err(anyhow!("Windows gave no sound for this text"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod voice_tests {
    use super::*;

    #[test]
    fn curly_apostrophes_are_spoken() {
        let length = |t: &str| {
            let wav = windows_voice_wav(t, Language::En).unwrap();
            assert!(Decoder::new_wav(Cursor::new(wav.clone())).is_ok());
            wav.len()
        };
        assert!(length("I’m here, and I don’t stop “talking” at $quotes.") > length("I am here."));
    }

    #[test]
    fn the_user_is_heard_over_the_own_voice() {
        // Headphones: the microphone hears nothing of the voice, so a normal voice is enough, gaps included
        let mut o = Over::new();
        assert!((0..150).all(|_| !o.hears(0.002, 0.012)));
        assert_eq!(o.keep_ms(0.012), 900);
        let words = [0.03, 0.04, 0.006, 0.03, 0.007, 0.05, 0.04];
        assert!(words.iter().any(|r| o.hears(*r, 0.012)));
        // One click of the mouse is nobody
        let mut o = Over::new();
        assert!(![0.2, 0.002, 0.002, 0.002, 0.2, 0.002, 0.002, 0.002].iter().any(|r| o.hears(*r, 0.012)));
        // Speakers: the voice itself does not interrupt itself, somebody louder does
        let mut o = Over::new();
        assert!((0..200).all(|i| !o.hears(if i % 7 < 5 { 0.045 } else { 0.01 }, 0.012)));
        assert_eq!(o.keep_ms(0.012), 400);
        assert!((0..6).any(|_| o.hears(0.12, 0.012)));
    }

    #[test]
    fn the_own_voice_is_no_command() {
        let said = "I'm opening the task manager for you now.";
        assert!(mostly_in("opening the task manager for you", said));
        assert!(!mostly_in("close the task manager", said));
        assert!(!mostly_in("play some music on youtube", said));
    }
}

/// Checks whether Piper binary and Arabic voice ONNX model exist and look valid.
pub fn check_piper_ready(piper_bin: &str, piper_model: &str) -> bool {
    let bin_ok = runtime_file(piper_bin, "piper").exists();
    let model_ok = std::fs::metadata(runtime_file(piper_model, "piper"))
        .map(|m| m.len() > 1_000_000)
        .unwrap_or(false);
    bin_ok && model_ok
}

/// Removes multi-codepoint keys from `phoneme_id_map` in `ar_JO-kareem-medium.onnx.json`
/// so Piper 2023.11.14-2 loads the Arabic voice without crashing.
pub fn patch_piper_phoneme_json(json_path: &Path) -> Result<usize> {
    let raw = std::fs::read_to_string(json_path)?;
    let mut val: serde_json::Value = serde_json::from_str(&raw)?;
    let mut removed = 0usize;
    if let Some(map) = val.get_mut("phoneme_id_map").and_then(|v| v.as_object_mut()) {
        let bad_keys: Vec<String> = map
            .keys()
            .filter(|k| k.chars().count() > 1)
            .cloned()
            .collect();
        removed = bad_keys.len();
        for k in bad_keys {
            map.remove(&k);
        }
    }
    if removed > 0 {
        let updated = serde_json::to_string_pretty(&val)?;
        std::fs::write(json_path, updated)?;
    }
    Ok(removed)
}

const WHISPER_ZIP: &str = "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip";
const WHISPER_TURBO: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin";
const WHISPER_SMALL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin";
const PIPER_ZIP: &str = "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_windows_amd64.zip";
const PIPER_VOICE: &str = "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/ar/ar_JO/kareem/medium/ar_JO-kareem-medium.onnx";
const PIPER_VOICE_JSON: &str = "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/ar/ar_JO/kareem/medium/ar_JO-kareem-medium.onnx.json";

#[cfg(test)]
pub fn urls() -> Vec<String> {
    [WHISPER_ZIP, WHISPER_TURBO, WHISPER_SMALL, PIPER_ZIP, PIPER_VOICE, PIPER_VOICE_JSON, crate::trusted::OLLAMA].map(String::from).to_vec()
}

/// Downloads and extracts any missing Arabic voice runtimes (Whisper.cpp + small Arabic model
/// + Piper TTS + ar_JO-kareem-medium voice) with smooth progress updates.
pub async fn download_voice_runtimes<F>(
    cfg: &crate::config::Config,
    mut on_progress: F,
) -> Result<bool>
where
    F: FnMut(u8, String),
{
    let whisper_bin = Path::new(&cfg.whisper_bin);
    let whisper_model = Path::new(&cfg.whisper_model);
    let piper_bin = Path::new(&cfg.piper_bin);
    let piper_model = Path::new(&cfg.piper_model);

    let need_whisper_bin = !runtime_file(&cfg.whisper_bin, "whisper").exists();
    let need_whisper_model = std::fs::metadata(runtime_file(&cfg.whisper_model, "whisper"))
        .map(|m| m.len() < 100_000_000)
        .unwrap_or(true);
    let need_piper_bin = !runtime_file(&cfg.piper_bin, "piper").exists();
    let need_piper_model = std::fs::metadata(runtime_file(&cfg.piper_model, "piper"))
        .map(|m| m.len() < 50_000_000)
        .unwrap_or(true);

    if !need_whisper_bin && !need_whisper_model && !need_piper_bin && !need_piper_model {
        on_progress(100, "جميع محركات الصوت العربي مثبّتة وجاهزة بالفعل ✅".to_string());
        return Ok(false);
    }

    let client = reqwest::Client::builder()
        .read_timeout(Duration::from_secs(120))
        .build()?;

    let whisper_dir = whisper_bin.parent().unwrap_or_else(|| Path::new("runtime/whisper"));
    let piper_dir = piper_bin.parent().unwrap_or_else(|| Path::new("runtime/piper"));
    std::fs::create_dir_all(whisper_dir)?;
    std::fs::create_dir_all(piper_dir)?;

    let turbo = cfg.whisper_model.contains("large-v3-turbo");
    let urls: Vec<String> = [
        (need_whisper_bin, WHISPER_ZIP),
        (need_whisper_model && turbo, WHISPER_TURBO),
        (need_whisper_model && !turbo, WHISPER_SMALL),
        (need_piper_bin, PIPER_ZIP),
        (need_piper_model, PIPER_VOICE),
    ]
    .into_iter()
    .filter(|u| u.0)
    .map(|u| u.1.to_string())
    .collect();
    crate::meter::start(crate::meter::size_of(&client, &urls).await);

    if need_whisper_bin {
        let zip_path = whisper_dir.join("whisper-bin-x64.zip");
        on_progress(2, "جاري تنزيل محرك Whisper.cpp...".to_string());
        download_file_with_progress(
            &client,
            WHISPER_ZIP,
            &zip_path,
            2,
            14,
            &mut on_progress,
            "تنزيل Whisper.cpp",
        )
        .await?;
        on_progress(17, "جاري فك ضغط Whisper.cpp...".to_string());
        extract_zip_flatten(&zip_path, whisper_dir, "whisper-server.exe")?;
        let _ = std::fs::remove_file(&zip_path);
    }

    if need_whisper_model {
        let (url, label) = if cfg.whisper_model.contains("large-v3-turbo") {
            (
                WHISPER_TURBO,
                "تنزيل نموذج الصوت العربي (large-v3-turbo)",
            )
        } else {
            (
                WHISPER_SMALL,
                "تنزيل نموذج الصوت العربي السريع (small)",
            )
        };
        download_file_with_progress(&client, url, whisper_model, 18, 42, &mut on_progress, label)
            .await?;
    }

    if need_piper_bin {
        let zip_path = piper_dir.join("piper_windows_amd64.zip");
        on_progress(62, "جاري تنزيل محرك النطق العربي Piper TTS...".to_string());
        download_file_with_progress(
            &client,
            PIPER_ZIP,
            &zip_path,
            62,
            14,
            &mut on_progress,
            "تنزيل Piper TTS",
        )
        .await?;
        on_progress(77, "جاري فك ضغط Piper TTS...".to_string());
        extract_zip_flatten(&zip_path, piper_dir, "piper.exe")?;
        let _ = std::fs::remove_file(&zip_path);
    }

    if need_piper_model {
        download_file_with_progress(
            &client,
            PIPER_VOICE,
            piper_model,
            78,
            18,
            &mut on_progress,
            "تنزيل الصوت العربي (Kareem)",
        )
        .await?;
        let json_path = Path::new(&format!("{}.json", cfg.piper_model)).to_path_buf();
        download_file_with_progress(
            &client,
            PIPER_VOICE_JSON,
            &json_path,
            96,
            2,
            &mut on_progress,
            "تنزيل إعدادات الصوت العربي",
        )
        .await?;
        let _ = patch_piper_phoneme_json(&json_path);
    }

    on_progress(100, "تم تجهيز جميع محركات الصوت العربي بنجاح ✅".to_string());
    Ok(true)
}

/// Installs the official Ollama build for this user, without an installer or admin rights.
pub async fn download_ollama<F>(mut on_progress: F) -> Result<()>
where
    F: FnMut(u8, String),
{
    let exe = crate::bundled_ollama();
    let dir = exe.parent().ok_or_else(|| anyhow!("no install folder"))?.to_path_buf();
    std::fs::create_dir_all(&dir)?;
    let zip = dir.join("ollama.zip");
    let client = reqwest::Client::builder()
        .read_timeout(Duration::from_secs(120))
        .build()?;
    crate::meter::start(0);
    let got = download_file_with_progress(
        &client,
        // Another address, for a mirror or a test
        &std::env::var("SKYRUST_OLLAMA_ZIP")
            .unwrap_or_else(|_| crate::trusted::OLLAMA.into()),
        &zip,
        1,
        91,
        &mut on_progress,
        "تنزيل Ollama",
    )
    .await;
    if let Err(e) = got {
        let _ = std::fs::remove_file(&zip);
        return Err(e);
    }
    on_progress(93, "جاري فك ضغط Ollama...".to_string());
    let status = tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new("tar.exe"); // part of Windows 10 and later
        cmd.args(["-xf", "ollama.zip"]).current_dir(&dir);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.status()
    })
    .await??;
    let _ = std::fs::remove_file(&zip);
    if !status.success() || !exe.exists() {
        return Err(anyhow!("تعذر فك ضغط Ollama"));
    }
    Ok(())
}

pub(crate) async fn download_file_with_progress<F>(
    client: &reqwest::Client,
    url: &str,
    dst: &Path,
    base_pct: u8,
    span_pct: u8,
    on_progress: &mut F,
    label: &str,
) -> Result<()>
where
    F: FnMut(u8, String),
{
    let mut resp = client.get(url).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow!("فشل التنزيل ({}) من {url}", resp.status()));
    }
    let total = resp.content_length().unwrap_or(0);
    let mut check = crate::trusted::Check::new(url);
    let tmp = dst.with_extension("part");
    let mut file = std::fs::File::create(&tmp)?;
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 255;

    while let Some(chunk) = resp.chunk().await? {
        file.write_all(&chunk)?;
        check.add(&chunk);
        downloaded += chunk.len() as u64;
        crate::meter::file(url, downloaded, total);
        if total > 0 {
            let frac = (downloaded as f64 / total as f64).min(1.0);
            let pct = base_pct.saturating_add((frac * span_pct as f64) as u8).min(99);
            if pct != last_pct {
                last_pct = pct;
                on_progress(pct, label.to_string());
            }
        }
    }
    file.flush()?;
    drop(file);
    if let Err(e) = check.is_right(url) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, dst)?;
    Ok(())
}

pub(crate) fn extract_zip_flatten(zip_path: &Path, target_dir: &Path, marker_exe: &str) -> Result<()> {
    let zip_abs = std::fs::canonicalize(zip_path)?;
    let dst_abs = std::fs::canonicalize(target_dir)?;
    let zip_clean = zip_abs.to_string_lossy().replace(r"\\?\", "");
    let dst_clean = dst_abs.to_string_lossy().replace(r"\\?\", "");

    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$tmp = Join-Path '{dst_clean}' '_extract_tmp'
if (Test-Path $tmp) {{ Remove-Item $tmp -Recurse -Force }}
Expand-Archive -Path '{zip_clean}' -DestinationPath $tmp -Force
$m = Get-ChildItem -Path $tmp -Recurse -Filter '{marker_exe}' | Select-Object -First 1
if ($m) {{
    Copy-Item -Path (Join-Path $m.DirectoryName '*') -Destination '{dst_clean}' -Recurse -Force
}} else {{
    Copy-Item -Path (Join-Path $tmp '*') -Destination '{dst_clean}' -Recurse -Force
}}
Remove-Item $tmp -Recurse -Force"#
    );

    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-Command", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let out = cmd.output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!("فشل فك الضغط: {err}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_patch_piper_phoneme_json() {
        let tmp = std::env::temp_dir().join(format!("skyrust_phoneme_test_{}.json", std::process::id()));
        let sample = r#"{
            "phoneme_id_map": {
                "a": [1],
                "aɪ": [161],
                "b": [2],
                "oʊ": [165]
            }
        }"#;
        std::fs::write(&tmp, sample).unwrap();
        let removed = patch_piper_phoneme_json(&tmp).unwrap();
        assert_eq!(removed, 2);
        let after: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&tmp).unwrap()).unwrap();
        let map = after["phoneme_id_map"].as_object().unwrap();
        assert_eq!(map.len(), 2);
        assert!(map.contains_key("a"));
        assert!(map.contains_key("b"));
        assert!(!map.contains_key("aɪ"));
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn short_commands_skip_the_silence() {
        assert_eq!(audio_context(44 + 32_000 * 2), 640);
        assert_eq!(audio_context(44 + 32_000 * 12), 700);
        assert_eq!(audio_context(44 + 32_000 * 60), 1500);
    }

    #[test]
    fn speech_stands_out_from_the_room() {
        let settle = |rms: f32| (0..200).fold(0.0, |r, _| next_room(r, rms));
        assert!(speech_level(settle(0.001), 0.018) < 0.009);
        assert!(speech_level(settle(0.009), 0.018) > 0.025);
        assert!(speech_level(settle(0.5), 0.018) <= 0.0361);
        // One loud word leaves the room as it was
        let quiet = settle(0.001);
        assert!(speech_level(next_room(quiet, 0.1), 0.018) < 0.012);
    }

    #[test]
    fn test_compute_rms() {
        assert_eq!(compute_rms(&[]), 0.0);
        assert_eq!(compute_rms(&[0.0, 0.0, 0.0]), 0.0);
        let r = compute_rms(&[0.5, -0.5, 0.5, -0.5]);
        assert!((r - 0.5).abs() < 1e-5);
    }

    #[test]
    fn test_whisper_hallucination_filter() {
        assert!(is_whisper_hallucination(""));
        assert!(is_whisper_hallucination("   .  "));
        assert!(is_whisper_hallucination("[BLANK_AUDIO]"));
        assert!(is_whisper_hallucination("(music)"));
        assert!(is_whisper_hallucination("Thank you."));
        assert!(is_whisper_hallucination("Thanks for watching"));
        assert!(is_whisper_hallucination("شكراً للمشاهدة"));
        assert!(!is_whisper_hallucination("افتح المتصفح"));
        assert!(!is_whisper_hallucination("Open Chrome"));
    }
}
