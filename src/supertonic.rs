//! Replies spoken by Supertonic 3, Arabic and English, on the processor. Like Cohere the engine is a DLL that runs in
//! a second SkyRust process (`--speak-supertonic`), so a fault in it cannot take the app down.

use anyhow::{anyhow, bail, ensure, Result};
use std::ffi::{c_char, c_void, CString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

pub const FLAG: &str = "--speak-supertonic";
const DLL: &str = "sherpa-onnx-c-api.dll";
const ENGINE: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/sherpa-onnx-v2.0.4-win-x64-shared-MD-Release.tar.bz2";
const MODEL: &str = "https://huggingface.co/csukuangfj2/sherpa-onnx-supertonic-3-tts-int8-2026-05-11/resolve/cca5a0e6c96e1d2c720986bf7e75fcc81dee3ae4";
/// With their sizes, so that half a download is noticed.
const FILES: [(&str, u64); 7] = [
    ("tts.json", 8_253),
    ("unicode_indexer.bin", 262_144),
    ("voice.bin", 517_168),
    ("duration_predictor.int8.onnx", 3_700_147),
    ("vocoder.int8.onnx", 25_991_073),
    ("text_encoder.int8.onnx", 36_416_150),
    ("vector_estimator.int8.onnx", 78_400_833),
];

struct Helper {
    child: Child,
    input: ChildStdin,
    made: mpsc::Receiver<Result<Vec<u8>, String>>,
}

static HELPER: Mutex<Option<Helper>> = Mutex::new(None);
/// The user chose this voice.
static CHOSEN: AtomicBool = AtomicBool::new(false);

fn dir() -> PathBuf {
    std::env::var("USERPROFILE").map_or_else(|_| "runtime".into(), PathBuf::from).join(".skyrust").join("supertonic")
}

fn has_engine(d: &Path) -> bool {
    d.join(DLL).exists() && d.join("onnxruntime.dll").exists()
}

fn missing(d: &Path) -> Vec<(&'static str, u64)> {
    FILES.into_iter().filter(|(f, size)| !std::fs::metadata(d.join(f)).is_ok_and(|m| m.len() == *size)).collect()
}

pub fn installed() -> bool {
    let d = dir();
    has_engine(&d) && missing(&d).is_empty()
}

pub fn choose(on: bool) {
    CHOSEN.store(on, Ordering::Relaxed);
}

pub fn chosen() -> bool {
    CHOSEN.load(Ordering::Relaxed)
}

/// Comes back when the model is loaded.
pub fn start() -> Result<()> {
    ready(&mut HELPER.lock().unwrap_or_else(|e| e.into_inner()))
}

pub fn stop() {
    end(&mut HELPER.lock().unwrap_or_else(|e| e.into_inner()));
}

fn end(running: &mut Option<Helper>) {
    if let Some(mut h) = running.take() {
        let _ = h.child.kill();
        let _ = h.child.wait();
    }
}

fn ready(running: &mut Option<Helper>) -> Result<()> {
    if running.as_mut().is_some_and(|h| matches!(h.child.try_wait(), Ok(None))) {
        return Ok(());
    }
    end(running);
    ensure!(installed(), "Supertonic is not downloaded");
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg(FLAG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    let mut child = cmd.spawn()?;
    crate::voice::end_with_app(&child);
    let input = child.stdin.take().ok_or_else(|| anyhow!("no input"))?;
    let mut output = child.stdout.take().ok_or_else(|| anyhow!("no output"))?;
    let (tx, made) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok((ok, bytes)) = read_part(&mut output) {
            let answer = if ok { Ok(bytes) } else { Err(String::from_utf8_lossy(&bytes).into_owned()) };
            if tx.send(answer).is_err() {
                break;
            }
        }
    });
    *running = Some(Helper { child, input, made });
    let first = running.as_ref().map(|h| h.made.recv_timeout(Duration::from_secs(40)));
    match first {
        Some(Ok(Ok(_))) => Ok(()),
        other => {
            end(running);
            match other {
                Some(Ok(Err(e))) => bail!(e),
                _ => bail!("the engine did not start"),
            }
        }
    }
}

/// The text as a WAV file.
pub fn say(text: &str, arabic: bool) -> Result<Vec<u8>> {
    let mut running = HELPER.lock().unwrap_or_else(|e| e.into_inner());
    ready(&mut running)?;
    let h = running.as_mut().ok_or_else(|| anyhow!("Supertonic is not ready"))?;
    let answer = write_part(&mut h.input, arabic, text.as_bytes())
        .map_err(|e| e.to_string())
        .and_then(|()| h.made.recv_timeout(Duration::from_secs(30)).map_err(|_| "no answer".to_string()));
    match answer {
        Ok(Ok(wav)) => Ok(wav),
        Ok(Err(e)) => bail!(e),
        // A late answer would be taken for the next sentence
        Err(e) => {
            end(&mut running);
            bail!(e)
        }
    }
}

/// A yes or no (the language, or whether it worked), then the bytes.
fn write_part(to: &mut impl Write, flag: bool, bytes: &[u8]) -> std::io::Result<()> {
    let mut b = vec![flag as u8];
    b.extend((bytes.len() as u32).to_le_bytes());
    b.extend(bytes);
    to.write_all(&b)?;
    to.flush()
}

fn read_part(from: &mut impl Read) -> std::io::Result<(bool, Vec<u8>)> {
    let mut head = [0; 5];
    from.read_exact(&mut head)?;
    let mut b = vec![0; (u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize).min(1 << 27)];
    from.read_exact(&mut b)?;
    Ok((head[0] == 1, b))
}

#[cfg(test)]
pub fn urls() -> Vec<String> {
    FILES.iter().map(|f| format!("{MODEL}/{}", f.0)).chain([ENGINE.to_string()]).collect()
}

pub async fn download<F: FnMut(u8, String)>(mut on_progress: F) -> Result<()> {
    let d = dir();
    std::fs::create_dir_all(&d)?;
    let client = reqwest::Client::builder().read_timeout(Duration::from_secs(120)).build()?;
    let files = missing(&d);
    let engine = if has_engine(&d) { 0 } else { crate::meter::size_of(&client, &[ENGINE.to_string()]).await };
    crate::meter::start(files.iter().map(|f| f.1).sum::<u64>() + engine);
    if !has_engine(&d) {
        let pack = d.join("engine.tar.bz2");
        crate::voice::download_file_with_progress(&client, ENGINE, &pack, 1, 15, &mut on_progress, "تنزيل محرك Supertonic").await?;
        let at = d.clone();
        let ok = tokio::task::spawn_blocking(move || {
            let mut cmd = Command::new("tar.exe"); // part of Windows 10 and later
            cmd.current_dir(at).args(["-xjf", "engine.tar.bz2", "--strip-components=2", "*/lib/*.dll"]);
            #[cfg(windows)]
            std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
            cmd.status()
        })
        .await??;
        let _ = std::fs::remove_file(&pack);
        ensure!(ok.success() && has_engine(&d), "تعذر فك ضغط محرك Supertonic");
    }
    for (file, size) in files {
        let to = d.join(file);
        crate::voice::download_file_with_progress(&client, &format!("{MODEL}/{file}"), &to, 16, 83, &mut on_progress, "تنزيل Supertonic").await?;
        ensure!(std::fs::metadata(&to)?.len() == size, "الملف {file} نزل ناقص");
    }
    Ok(())
}

/// The second process: loads the model, says so, then speaks one text after the other.
pub fn serve() {
    let mut out = std::io::stdout().lock();
    let engine = match unsafe { Engine::load(&dir()) } {
        Ok(e) => e,
        Err(e) => {
            let _ = write_part(&mut out, false, e.to_string().as_bytes());
            return;
        }
    };
    if write_part(&mut out, true, &[]).is_err() {
        return;
    }
    let mut input = std::io::stdin().lock();
    while let Ok((arabic, text)) = read_part(&mut input) {
        let made = unsafe { engine.say(&String::from_utf8_lossy(&text), arabic) };
        let sent = match made {
            Ok(wav) => write_part(&mut out, true, &wav),
            Err(e) => write_part(&mut out, false, e.to_string().as_bytes()),
        };
        if sent.is_err() {
            break;
        }
    }
}

type Text = *const c_char;

// include/sherpa-onnx/c-api/c-api.h of sherpa-onnx 2.0.4. Only Supertonic's part is filled in; the others stay zero.
#[repr(C)]
struct ModelConfig {
    vits: Vits,
    threads: i32,
    debug: i32,
    provider: Text,
    matcha: Matcha,
    kokoro: Kokoro,
    kitten: Kitten,
    zipvoice: Zipvoice,
    pocket: Pocket,
    supertonic: [Text; 7],
}

#[repr(C)]
struct Vits {
    paths: [Text; 4],
    scales: [f32; 3],
    dict: Text,
}

#[repr(C)]
struct Matcha {
    paths: [Text; 5],
    scales: [f32; 2],
    dict: Text,
}

#[repr(C)]
struct Kokoro {
    paths: [Text; 4],
    scale: f32,
    rest: [Text; 3],
}

#[repr(C)]
struct Kitten {
    paths: [Text; 4],
    scale: f32,
    lexicon: Text,
}

#[repr(C)]
struct Zipvoice {
    paths: [Text; 6],
    scales: [f32; 4],
}

#[repr(C)]
struct Pocket {
    paths: [Text; 7],
    cache: i32,
}

#[repr(C)]
struct Config {
    model: ModelConfig,
    rule_fsts: Text,
    max_sentences: i32,
    rule_fars: Text,
    silence_scale: f32,
}

#[repr(C)]
struct Saying {
    silence_scale: f32,
    speed: f32,
    voice: i32,
    reference: *const f32,
    reference_len: i32,
    reference_rate: i32,
    reference_text: Text,
    steps: i32,
    extra: Text,
    codepoints: *const i32,
    codepoints_lens: *const i32,
    codepoints_sentences: i32,
    tokens: *const Text,
    tokens_lens: *const i32,
    tokens_sentences: i32,
}

#[repr(C)]
struct Audio {
    samples: *const f32,
    n: i32,
    rate: i32,
}

struct Engine {
    tts: *const c_void,
    say: unsafe extern "C" fn(*const c_void, Text, *const Saying, *const c_void, *mut c_void) -> *const Audio,
    free: unsafe extern "C" fn(*const Audio),
}

impl Engine {
    unsafe fn load(dir: &Path) -> Result<Engine> {
        use windows::core::{HSTRING, PCSTR};
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};
        let lib = LoadLibraryExW(&HSTRING::from(dir.join(DLL).as_os_str()), None, LOAD_WITH_ALTERED_SEARCH_PATH)?;
        macro_rules! get {
            ($name:literal) => {
                std::mem::transmute(GetProcAddress(lib, PCSTR(concat!($name, "\0").as_ptr())).ok_or_else(|| anyhow!(concat!($name, " is missing")))?)
            };
        }
        let names = [
            "duration_predictor.int8.onnx",
            "text_encoder.int8.onnx",
            "vector_estimator.int8.onnx",
            "vocoder.int8.onnx",
            "tts.json",
            "unicode_indexer.bin",
            "voice.bin",
        ];
        let mut paths = Vec::new();
        for n in names {
            paths.push(CString::new(dir.join(n).to_string_lossy().into_owned())?);
        }
        // The library copies what it is given
        let mut c: Config = std::mem::zeroed();
        // More of them only wait for each other: with 6 a part took twice as long as with 3
        let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 4).clamp(1, 3)) as i32;
        c.model.threads = std::env::var("SKYRUST_VOICE_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(threads);
        c.model.provider = c"cpu".as_ptr();
        c.model.supertonic = std::array::from_fn(|i| paths[i].as_ptr());
        c.max_sentences = 1;
        c.silence_scale = 0.2;
        let make: unsafe extern "C" fn(*const Config) -> *const c_void = get!("SherpaOnnxCreateOfflineTts");
        let tts = make(&c);
        ensure!(!tts.is_null(), "the voice did not load");
        Ok(Engine { tts, say: get!("SherpaOnnxOfflineTtsGenerateWithConfig"), free: get!("SherpaOnnxDestroyOfflineTtsGeneratedAudio") })
    }

    unsafe fn say(&self, text: &str, arabic: bool) -> Result<Vec<u8>> {
        let number = |name: &str, usual: i32| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(usual);
        let text = CString::new(text.replace('\0', " "))?;
        let mut s: Saying = std::mem::zeroed();
        s.silence_scale = 0.2;
        s.speed = 1.0;
        s.voice = number("SKYRUST_VOICE", VOICE);
        s.steps = number("SKYRUST_VOICE_STEPS", STEPS);
        s.extra = if arabic { c"{\"lang\":\"ar\"}" } else { c"{\"lang\":\"en\"}" }.as_ptr();
        let made = (self.say)(self.tts, text.as_ptr(), &s, std::ptr::null(), std::ptr::null_mut());
        ensure!(!made.is_null(), "no sound for this text");
        let audio = &*made;
        let wav = if audio.n > 0 && !audio.samples.is_null() {
            to_wav(std::slice::from_raw_parts(audio.samples, audio.n as usize), audio.rate as u32)
        } else {
            Err(anyhow!("no sound for this text"))
        };
        (self.free)(made);
        wav
    }
}

/// Which of the ten voices (0-4 are women, 5-9 men), and how carefully it is made: with 8 steps a short sentence
/// takes 1.1 s instead of 0.85.
const VOICE: i32 = 5;
const STEPS: i32 = 5;

fn to_wav(samples: &[f32], rate: u32) -> Result<Vec<u8>> {
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut to = std::io::Cursor::new(Vec::new());
    let mut w = hound::WavWriter::new(&mut to, spec)?;
    for s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16)?;
    }
    w.finalize()?;
    Ok(to.into_inner())
}

#[test]
fn parts_arrive_as_sent() {
    let mut b = Vec::new();
    write_part(&mut b, true, "أهلا hi".as_bytes()).unwrap();
    write_part(&mut b, false, &[]).unwrap();
    let mut from = &b[..];
    assert_eq!(read_part(&mut from).unwrap(), (true, "أهلا hi".as_bytes().to_vec()));
    assert_eq!(read_part(&mut from).unwrap(), (false, vec![]));
    assert_eq!(hound::WavReader::new(&to_wav(&[0.5, -2.0], 24_000).unwrap()[..]).unwrap().into_samples::<i16>().map(|s| s.unwrap()).collect::<Vec<_>>(), [16383, -32767]);
}