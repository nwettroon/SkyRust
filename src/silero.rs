//! Tells speech from other sound, with the small Silero model. Loudness alone cannot: beside music the end of a
//! sentence was never noticed, and the command waited until the longest recording was over. It runs on the `whisper.dll`
//! that is there for hearing anyway, in a second SkyRust process (`--hear-silero`), so a fault in it cannot take the app
//! down. Without it everything goes by loudness, as before.

use anyhow::{anyhow, ensure, Result};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

pub const FLAG: &str = "--hear-silero";
/// Silero VAD 6.2 for whisper.cpp, MIT licence (assets/silero/LICENSE).
const MODEL: &[u8] = include_bytes!("../assets/silero/ggml-silero-v6.2.0.bin");
const MODEL_NAME: &str = "ggml-silero-v6.2.0.bin";
/// The model judges 512 samples at a time, 32 ms.
const PIECE: usize = 512;

struct Part {
    id: u64,
    first: bool,
    samples: Vec<f32>,
}

/// What is known about one recording.
#[derive(Default)]
struct Judged {
    id: u64,
    seen_ms: u64,
    /// Where the last speech ended.
    voice_ms: u64,
    best: f32,
}

static WORK: Mutex<Option<mpsc::Sender<Part>>> = Mutex::new(None);
static JUDGED: Mutex<Judged> = Mutex::new(Judged { id: 0, seen_ms: 0, voice_ms: 0, best: 0.0 });
static NEXT: AtomicU64 = AtomicU64::new(1);
/// The folder of whisper.dll, and when starting was tried last.
static PLACE: Mutex<(Option<PathBuf>, Option<Instant>)> = Mutex::new((None, None));

pub fn set_place(whisper_dir: PathBuf) {
    PLACE.lock().unwrap().0 = Some(whisper_dir);
}

/// Loads it in the background, if it is not there yet. After a failure not again at once.
pub fn start_soon() {
    if WORK.lock().unwrap().is_some() {
        return;
    }
    let dir = {
        let mut place = PLACE.lock().unwrap();
        if place.1.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            return;
        }
        let Some(dir) = place.0.clone().filter(|d| d.join("whisper.dll").exists()) else { return };
        place.1 = Some(Instant::now());
        dir
    };
    std::thread::spawn(move || {
        if let Err(e) = work(&dir) {
            tracing::warn!("Silero: {e}");
        }
        WORK.lock().unwrap().take();
    });
}

/// Gives the recordings to the second process, one part after the other, for as long as it lives.
fn work(dir: &Path) -> Result<()> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg(FLAG).arg(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    let mut child = cmd.spawn()?;
    crate::voice::end_with_app(&child);
    let mut input = child.stdin.take().ok_or_else(|| anyhow!("no input"))?;
    let mut output = child.stdout.take().ok_or_else(|| anyhow!("no output"))?;
    let result = (|| {
        read_floats(&mut output)?; // it is ready
        let (tx, rx) = mpsc::channel::<Part>();
        *WORK.lock().unwrap() = Some(tx);
        for part in rx {
            input.write_all(&[part.first as u8])?;
            write_floats(&mut input, &part.samples)?;
            let chances = read_floats(&mut output)?;
            let mut j = JUDGED.lock().unwrap();
            if j.id != part.id {
                *j = Judged { id: part.id, ..Default::default() };
            }
            j.add(&chances);
        }
        Ok(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

impl Judged {
    fn add(&mut self, chances: &[f32]) {
        for c in chances {
            self.seen_ms += PIECE as u64 / 16;
            self.best = self.best.max(*c);
            // Once somebody speaks, less is enough to count as going on
            if *c >= if self.best >= 0.5 { 0.35 } else { 0.5 } {
                self.voice_ms = self.seen_ms;
            }
        }
    }

    /// How long nobody has spoken. Zero until speech was heard: then only the loudness counts.
    fn quiet_ms(&self) -> u64 {
        if self.best >= 0.5 { self.seen_ms - self.voice_ms } else { 0 }
    }

    fn no_speech(&self) -> bool {
        self.seen_ms >= 2_000 && self.best < 0.2
    }
}

/// One recording on its way to the model.
pub struct Listen {
    to: mpsc::Sender<Part>,
    id: u64,
    first: bool,
    rate: u32,
    rest: Vec<f32>,
}

impl Listen {
    /// `None` while it is not there.
    pub fn begin(rate: u32) -> Option<Listen> {
        let Some(to) = WORK.lock().unwrap().clone() else {
            start_soon();
            return None;
        };
        Some(Listen { to, id: NEXT.fetch_add(1, Ordering::Relaxed), first: true, rate, rest: Vec::new() })
    }

    /// Never waits: this is called where the microphone is read.
    pub fn feed(&mut self, samples: &[f32]) {
        self.rest.extend_from_slice(samples);
        // 160 ms are a whole number of samples at 44.1 kHz too, and five pieces for the model
        let block = (self.rate as usize * 4 / 25).max(1);
        while self.rest.len() >= block {
            let part: Vec<f32> = self.rest.drain(..block).collect();
            let mut samples = crate::voice::linear_resample(&part, self.rate, 16_000);
            samples.resize(5 * PIECE, 0.0);
            let _ = self.to.send(Part { id: self.id, first: std::mem::take(&mut self.first), samples });
        }
    }

    pub fn quiet_ms(&self) -> u64 {
        let j = JUDGED.lock().unwrap();
        if j.id == self.id { j.quiet_ms() } else { 0 }
    }

    /// Two seconds of sound, and nobody spoke in it.
    pub fn no_speech(&self) -> bool {
        let j = JUDGED.lock().unwrap();
        j.id == self.id && j.no_speech()
    }
}

fn write_floats(to: &mut impl Write, all: &[f32]) -> std::io::Result<()> {
    let mut b = (all.len() as u32).to_le_bytes().to_vec();
    b.extend(all.iter().flat_map(|s| s.to_le_bytes()));
    to.write_all(&b)?;
    to.flush()
}

fn read_floats(from: &mut impl Read) -> std::io::Result<Vec<f32>> {
    let mut n = [0; 4];
    from.read_exact(&mut n)?;
    let mut b = vec![0; (u32::from_le_bytes(n) as usize).min(1 << 20) * 4];
    from.read_exact(&mut b)?;
    Ok(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

/// The second process: loads the model, says so, then judges one part after the other.
pub fn serve() {
    let Some(dir) = std::env::args_os().skip_while(|a| a != FLAG).nth(1) else { return };
    let Ok(model) = (unsafe { Model::load(Path::new(&dir)) }) else { return };
    let (mut input, mut out) = (std::io::stdin().lock(), std::io::stdout().lock());
    if write_floats(&mut out, &[]).is_err() {
        return;
    }
    let mut first = [0];
    while input.read_exact(&mut first).is_ok() {
        let Ok(samples) = read_floats(&mut input) else { return };
        if write_floats(&mut out, &unsafe { model.judge(&samples, first[0] == 1) }).is_err() {
            return;
        }
    }
}

// include/whisper.h of whisper.cpp b5907
#[repr(C)]
struct Params {
    threads: i32,
    gpu: bool,
    device: i32,
}

struct Model {
    ctx: *mut u8,
    reset: unsafe extern "C" fn(*mut u8),
    detect: unsafe extern "C" fn(*mut u8, *const f32, i32) -> bool,
    count: unsafe extern "C" fn(*mut u8) -> i32,
    chances: unsafe extern "C" fn(*mut u8) -> *const f32,
}

impl Model {
    unsafe fn load(dir: &Path) -> Result<Model> {
        use windows::core::{HSTRING, PCSTR};
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};
        let file = dir.join(MODEL_NAME);
        if !std::fs::metadata(&file).is_ok_and(|m| m.len() == MODEL.len() as u64) {
            std::fs::write(&file, MODEL)?;
        }
        let open = |name: &str| LoadLibraryExW(&HSTRING::from(dir.join(name).as_os_str()), None, LOAD_WITH_ALTERED_SEARCH_PATH);
        let (whisper, ggml) = (open("whisper.dll")?, open("ggml.dll")?);
        macro_rules! get {
            ($lib:expr, $name:literal) => {
                std::mem::transmute(GetProcAddress($lib, PCSTR(concat!($name, "\0").as_ptr())).ok_or_else(|| anyhow!(concat!($name, " is missing")))?)
            };
        }
        // Otherwise it looks beside skyrust.exe
        let load_all: unsafe extern "C" fn(*const u8) = get!(ggml, "ggml_backend_load_all_from_path");
        load_all(std::ffi::CString::new(dir.to_string_lossy().as_ref())?.as_ptr().cast());
        let init: unsafe extern "C" fn(*const u8, Params) -> *mut u8 = get!(whisper, "whisper_vad_init_from_file_with_params");
        let path = std::ffi::CString::new(file.to_string_lossy().as_ref())?;
        let ctx = init(path.as_ptr().cast(), Params { threads: 1, gpu: false, device: 0 });
        ensure!(!ctx.is_null(), "the model did not load");
        Ok(Model {
            ctx,
            reset: get!(whisper, "whisper_vad_reset_state"),
            detect: get!(whisper, "whisper_vad_detect_speech_no_reset"),
            count: get!(whisper, "whisper_vad_n_probs"),
            chances: get!(whisper, "whisper_vad_probs"),
        })
    }

    unsafe fn judge(&self, samples: &[f32], first: bool) -> Vec<f32> {
        if first {
            (self.reset)(self.ctx);
        }
        if samples.is_empty() || !(self.detect)(self.ctx, samples.as_ptr(), samples.len() as i32) {
            return Vec::new();
        }
        let (n, p) = ((self.count)(self.ctx), (self.chances)(self.ctx));
        if n <= 0 || p.is_null() { Vec::new() } else { std::slice::from_raw_parts(p, n as usize).to_vec() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_speech_is_found_in_music() {
        let mut j = Judged::default();
        j.add(&[0.1; 30]);
        assert_eq!((j.quiet_ms(), j.no_speech()), (0, false));
        j.add(&[0.1; 40]);
        assert!(j.no_speech());
        // A quiet voice it is not sure about is left to the loudness
        j.add(&[0.3; 5]);
        assert_eq!((j.quiet_ms(), j.no_speech()), (0, false));
        j.add(&[0.9, 0.4, 0.4]);
        assert_eq!(j.quiet_ms(), 0);
        j.add(&[0.1; 32]);
        assert_eq!(j.quiet_ms(), 1024);
        j.add(&[0.7]);
        assert_eq!(j.quiet_ms(), 0);
    }

    #[test]
    fn sound_arrives_as_sent() {
        let mut b = Vec::new();
        write_floats(&mut b, &[0.5, -1.0]).unwrap();
        write_floats(&mut b, &[]).unwrap();
        let mut from = &b[..];
        assert_eq!(read_floats(&mut from).unwrap(), [0.5, -1.0]);
        assert!(read_floats(&mut from).unwrap().is_empty());
    }

    /// The real model on recordings: `SKYRUST_WAVS` names the files, `SKYRUST_WHISPER` the folder of whisper.dll.
    #[test]
    #[ignore]
    fn it_judges_recordings() {
        let model = unsafe { Model::load(Path::new(&std::env::var("SKYRUST_WHISPER").unwrap())).unwrap() };
        for f in std::env::var("SKYRUST_WAVS").unwrap().split(';') {
            let all: Vec<f32> = hound::WavReader::open(f).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 32_768.0).collect();
            let (mut j, mut first, mut ended, mut most) = (Judged::default(), true, None, Duration::ZERO);
            for part in all.chunks_exact(5 * PIECE) {
                let t = Instant::now();
                j.add(&unsafe { model.judge(part, std::mem::take(&mut first)) });
                most = most.max(t.elapsed());
                if ended.is_none() && j.quiet_ms() >= 1000 {
                    ended = Some(j.seen_ms);
                }
            }
            println!("## {} s, best {:.2}, ended at {ended:?} ms, last voice {} ms, nothing {}, slowest part {most:?} | {f}", all.len() / 16_000, j.best, j.voice_ms, j.no_speech());
        }
    }
}
