//! Arabic, its dialects and English heard by Cohere Transcribe Arabic, on the processor. The engine is a DLL that
//! runs in a second SkyRust process (`--hear-cohere`), so a fault in it cannot take the app down.

use crate::voice::end_with_app;
use anyhow::{anyhow, bail, ensure, Result};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

pub const FLAG: &str = "--hear-cohere";
const DLL: &str = "transcribe.dll";
const ENGINE: &str = "https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0/transcribe-native-0.6.0-windows-x86_64-cpu-vulkan.tar.gz";
const MODEL: &str = "cohere-transcribe-arabic-07-2026-Q4_K_M.gguf";
const MODEL_AT: &str = "https://huggingface.co/handy-computer/cohere-transcribe-arabic-07-2026-gguf/resolve/11a54d6895f94cce78d0ece142b8e552e7822539";
const MODEL_SIZE: u64 = 1558162848;

struct Helper {
    child: Child,
    input: ChildStdin,
    heard: mpsc::Receiver<Result<String, String>>,
}

static HELPER: Mutex<Option<Helper>> = Mutex::new(None);
/// The model is loaded and listens.
static READY: AtomicBool = AtomicBool::new(false);

fn dir() -> PathBuf {
    std::env::var("USERPROFILE").map_or_else(|_| "runtime".into(), PathBuf::from).join(".skyrust").join("cohere")
}

pub fn installed() -> bool {
    let d = dir();
    d.join(DLL).exists() && d.join("ggml-base.dll").exists() && std::fs::metadata(d.join(MODEL)).is_ok_and(|m| m.len() == MODEL_SIZE)
}

pub fn is_on() -> bool {
    READY.load(Ordering::Relaxed)
}

/// Comes back when the model is loaded.
pub fn start() -> Result<()> {
    let mut running = HELPER.lock().unwrap();
    if is_on() && running.as_mut().is_some_and(|h| matches!(h.child.try_wait(), Ok(None))) {
        return Ok(());
    }
    end(&mut running);
    ensure!(installed(), "Cohere is not downloaded");
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg(FLAG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    let mut child = cmd.spawn()?;
    end_with_app(&child);
    let input = child.stdin.take().ok_or_else(|| anyhow!("no input"))?;
    let mut output = child.stdout.take().ok_or_else(|| anyhow!("no output"))?;
    let (tx, heard) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(answer) = read_answer(&mut output) {
            if tx.send(answer).is_err() {
                break;
            }
        }
        READY.store(false, Ordering::Relaxed);
    });
    let helper = Helper { child, input, heard };
    let first = helper.heard.recv_timeout(Duration::from_secs(90));
    *running = Some(helper);
    match first {
        Ok(Ok(_)) => {
            READY.store(true, Ordering::Relaxed);
            Ok(())
        }
        other => {
            end(&mut running);
            match other {
                Ok(Err(e)) => bail!(e),
                _ => bail!("the engine did not start"),
            }
        }
    }
}

pub fn stop() {
    end(&mut HELPER.lock().unwrap());
}

fn end(running: &mut Option<Helper>) {
    READY.store(false, Ordering::Relaxed);
    if let Some(mut h) = running.take() {
        let _ = h.child.kill();
        let _ = h.child.wait();
    }
}

/// What is said in a 16 kHz recording, and how long it took.
pub fn hear(wav: &[u8], arabic: bool) -> Result<(String, u128)> {
    let started = Instant::now();
    let samples: Vec<f32> = hound::WavReader::new(wav)?.samples::<i16>().filter_map(Result::ok).map(|s| s as f32 / 32_768.0).collect();
    ensure!(!samples.is_empty(), "empty recording");
    let mut running = HELPER.lock().unwrap();
    let h = running.as_mut().ok_or_else(|| anyhow!("Cohere is not ready"))?;
    let answer = write_sound(&mut h.input, arabic, &samples).map_err(|e| e.to_string()).and_then(|()| h.heard.recv_timeout(Duration::from_secs(30)).map_err(|_| "no answer".to_string()));
    match answer {
        Ok(Ok(text)) => Ok((text.trim().to_string(), started.elapsed().as_millis())),
        Ok(Err(e)) => bail!(e),
        // A late answer would be taken for the next recording's
        Err(e) => {
            end(&mut running);
            bail!(e)
        }
    }
}

fn write_sound(to: &mut impl Write, arabic: bool, samples: &[f32]) -> std::io::Result<()> {
    let mut b = vec![arabic as u8];
    b.extend((samples.len() as u32).to_le_bytes());
    b.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    to.write_all(&b)?;
    to.flush()
}

fn read_sound(from: &mut impl Read) -> std::io::Result<(bool, Vec<f32>)> {
    let mut head = [0; 5];
    from.read_exact(&mut head)?;
    let n = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    let mut b = vec![0; n.min(16_000 * 600) * 4];
    from.read_exact(&mut b)?;
    Ok((head[0] == 1, b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()))
}

fn write_answer(to: &mut impl Write, answer: &Result<String, String>) -> std::io::Result<()> {
    let (ok, text) = match answer {
        Ok(t) => (1, t),
        Err(e) => (0, e),
    };
    let mut b = vec![ok];
    b.extend((text.len() as u32).to_le_bytes());
    b.extend(text.as_bytes());
    to.write_all(&b)?;
    to.flush()
}

fn read_answer(from: &mut impl Read) -> std::io::Result<Result<String, String>> {
    let mut head = [0; 5];
    from.read_exact(&mut head)?;
    let mut b = vec![0; (u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize).min(1 << 20)];
    from.read_exact(&mut b)?;
    let text = String::from_utf8_lossy(&b).into_owned();
    Ok(if head[0] == 1 { Ok(text) } else { Err(text) })
}

#[cfg(test)]
pub fn urls() -> Vec<String> {
    vec![ENGINE.into(), format!("{MODEL_AT}/{MODEL}")]
}

pub async fn download<F: FnMut(u8, String)>(mut on_progress: F) -> Result<()> {
    let d = dir();
    std::fs::create_dir_all(&d)?;
    let client = reqwest::Client::builder().read_timeout(Duration::from_secs(120)).build()?;
    let mut urls = vec![format!("{MODEL_AT}/{MODEL}")];
    if !d.join(DLL).exists() || !d.join("ggml-base.dll").exists() {
        urls.push(ENGINE.into());
    }
    crate::meter::start(crate::meter::size_of(&client, &urls).await);
    if !d.join(DLL).exists() || !d.join("ggml-base.dll").exists() {
        let pack = d.join("engine.tar.gz");
        crate::voice::download_file_with_progress(&client, ENGINE, &pack, 1, 3, &mut on_progress, "تنزيل محرك Cohere").await?;
        let at = d.clone();
        let ok = tokio::task::spawn_blocking(move || {
            let mut cmd = Command::new("tar.exe"); // part of Windows 10 and later
            // It works on the processor: the graphics card is for the models that see
            cmd.current_dir(at).args(["-xzf", "engine.tar.gz", "--strip-components=1", "--exclude=*vulkan.dll"]);
            #[cfg(windows)]
            std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
            cmd.status()
        })
        .await??;
        let _ = std::fs::remove_file(&pack);
        ensure!(ok.success() && d.join(DLL).exists(), "تعذر فك ضغط محرك Cohere");
    }
    let to = d.join(MODEL);
    if !std::fs::metadata(&to).is_ok_and(|m| m.len() == MODEL_SIZE) {
        crate::voice::download_file_with_progress(&client, &format!("{MODEL_AT}/{MODEL}"), &to, 4, 95, &mut on_progress, "تنزيل Cohere").await?;
        ensure!(std::fs::metadata(&to)?.len() == MODEL_SIZE, "الموديل نزل ناقص");
    }
    Ok(())
}

/// The second process: loads the model, says so, then answers one recording after the other.
pub fn serve() {
    let mut out = std::io::stdout().lock();
    let engine = match unsafe { Engine::load(&dir()) } {
        Ok(e) => e,
        Err(e) => {
            let _ = write_answer(&mut out, &Err(e.to_string()));
            return;
        }
    };
    if write_answer(&mut out, &Ok(String::new())).is_err() {
        return;
    }
    let mut input = std::io::stdin().lock();
    while let Ok((arabic, samples)) = read_sound(&mut input) {
        let text = unsafe { engine.hear(&samples, arabic) }.map_err(|e| e.to_string());
        if write_answer(&mut out, &text).is_err() {
            break;
        }
    }
}

// include/transcribe.h of transcribe.cpp 0.6.0
#[repr(C)]
struct BackendParams {
    size: u64,
    dir: *const i8,
    allowed: u32,
}

#[repr(C)]
struct LoadParams {
    size: u64,
    backend: i32,
    device: *mut u8,
    no_mmap: bool,
    metadata_only: bool,
}

#[repr(C)]
struct SessionParams {
    size: u64,
    threads: i32,
    kv: i32,
    n_ctx: i32,
}

#[repr(C)]
struct RunParams {
    size: u64,
    task: i32,
    timestamps: i32,
    pnc: i32,
    itn: i32,
    diarize: i32,
    language: *const i8,
    target_language: *const i8,
    keep_special_tags: bool,
    family: *const u8,
    spec_k_drafts: i32,
    vocabulary: *const *const i8,
    n_vocabulary: i32,
    prompt: *const i8,
    prefix: *const i8,
    transcript_style: i32,
}

type Init<T> = unsafe extern "C" fn(*mut T);

struct Engine {
    session: *mut u8,
    run_init: Init<RunParams>,
    run: unsafe extern "C" fn(*mut u8, *const f32, i32, *const RunParams) -> i32,
    text: unsafe extern "C" fn(*const u8) -> *const i8,
    status: unsafe extern "C" fn(i32) -> *const i8,
}

/// The library fills in its defaults and the size it expects; another size means another version.
unsafe fn defaults<T>(init: Init<T>, size: impl Fn(&T) -> u64) -> Result<T> {
    // Room to spare, should the library's struct be larger than ours
    let mut room = [0u64; 64];
    init(room.as_mut_ptr().cast());
    let p: T = std::ptr::read(room.as_ptr().cast());
    ensure!(size(&p) == std::mem::size_of::<T>() as u64, "the Cohere engine is of another version");
    Ok(p)
}

unsafe fn c_text(p: *const i8) -> String {
    if p.is_null() {
        return String::new();
    }
    std::ffi::CStr::from_ptr(p.cast()).to_string_lossy().into_owned()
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
        let status: unsafe extern "C" fn(i32) -> *const i8 = get!("transcribe_status_string");
        let check = |code: i32, what: &str| if code == 0 { Ok(()) } else { Err(anyhow!("{what}: {}", c_text(status(code)))) };

        let init: Init<BackendParams> = get!("transcribe_backend_init_params_init");
        let backends: unsafe extern "C" fn(*const BackendParams) -> i32 = get!("transcribe_init_backends_ex");
        let mut p = defaults(init, |p: &BackendParams| p.size)?;
        p.allowed = 1; // the processor
        check(backends(&p), "engine")?;

        let init: Init<LoadParams> = get!("transcribe_model_load_params_init");
        let mut load = defaults(init, |p: &LoadParams| p.size)?;
        load.backend = 1; // the processor
        let init: Init<SessionParams> = get!("transcribe_session_params_init");
        let mut session_params = defaults(init, |p: &SessionParams| p.size)?;
        session_params.threads = std::thread::available_parallelism().map_or(4, |n| (n.get() / 2).clamp(2, 6)) as i32;
        let open: unsafe extern "C" fn(*const i8, *const LoadParams, *const SessionParams, *mut *mut u8) -> i32 = get!("transcribe_open");
        let path = std::ffi::CString::new(dir.join(MODEL).to_string_lossy().into_owned())?;
        let mut session = std::ptr::null_mut();
        check(open(path.as_ptr().cast(), &load, &session_params, &mut session), "model")?;

        let run_init: Init<RunParams> = get!("transcribe_run_params_init");
        defaults(run_init, |p: &RunParams| p.size)?;
        Ok(Engine { session, run_init, run: get!("transcribe_run"), text: get!("transcribe_full_text"), status })
    }

    unsafe fn hear(&self, samples: &[f32], arabic: bool) -> Result<String> {
        let mut p = defaults(self.run_init, |p: &RunParams| p.size)?;
        p.timestamps = 0;
        p.language = if arabic { c"ar" } else { c"en" }.as_ptr().cast();
        let code = (self.run)(self.session, samples.as_ptr(), samples.len() as i32, &p);
        ensure!(code == 0, "{}", c_text((self.status)(code)));
        Ok(c_text((self.text)(self.session)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_and_answers_arrive_as_sent() {
        let mut b = Vec::new();
        write_sound(&mut b, true, &[0.5, -1.0]).unwrap();
        assert_eq!(read_sound(&mut &b[..]).unwrap(), (true, vec![0.5, -1.0]));
        for a in [Ok("افتح YouTube".to_string()), Ok(String::new()), Err("no".to_string())] {
            let mut b = Vec::new();
            write_answer(&mut b, &a).unwrap();
            assert_eq!(read_answer(&mut &b[..]).unwrap(), a);
        }
    }
}