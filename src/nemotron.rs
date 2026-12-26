//! English heard by NVIDIA's Nemotron streaming model, on the processor. It writes along while the user is
//! still talking, so the text is ready shortly after the last word. In the same 72 sentences it was right as
//! often as Whisper small, more often with noise, in 0.9 instead of 1.4 s. It misses a lone "pause": what it
//! leaves empty goes to Whisper.

use crate::voice::end_with_app;
use anyhow::{anyhow, ensure, Result};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const SERVER: &str = "sherpa-onnx-online-websocket-server.exe";
const ENGINE: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/sherpa-onnx-v2.0.4-win-x64-shared-MD-Release.tar.bz2";
const MODEL: &str = "https://huggingface.co/csukuangfj2/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25/resolve/52056fdc070914a48dcd68b31b44d6a6f5b85902";
/// With their sizes, so that half a download is noticed.
const FILES: [(&str, u64); 4] =
    [("tokens.txt", 8_952), ("joiner.int8.onnx", 1_735_862), ("decoder.int8.onnx", 7_257_753), ("encoder.int8.onnx", 652_916_849)];

static SERVER_RUNS: Mutex<Option<Child>> = Mutex::new(None);
/// 0 while it is switched off.
static PORT: AtomicU16 = AtomicU16::new(0);
/// The recording that was written along, found again by the length of its WAV file.
static ALONG: Mutex<Option<(usize, Live)>> = Mutex::new(None);

fn dir() -> PathBuf {
    std::env::var("USERPROFILE").map_or_else(|_| "runtime".into(), PathBuf::from).join(".skyrust").join("nemotron")
}

pub fn installed() -> bool {
    let d = dir();
    d.join(SERVER).exists() && d.join("onnxruntime.dll").exists() && FILES.iter().all(|(f, n)| std::fs::metadata(d.join(f)).is_ok_and(|m| m.len() == *n))
}

pub fn is_on() -> bool {
    PORT.load(Ordering::Relaxed) != 0
}

pub fn start() -> Result<()> {
    let mut running = SERVER_RUNS.lock().unwrap();
    if running.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
        return Ok(());
    }
    ensure!(installed(), "Nemotron is not downloaded");
    let port = crate::voice::free_port(8420);
    let mut cmd = Command::new(dir().join(SERVER));
    // Bare names: the folder may contain letters the engine cannot open
    cmd.current_dir(dir())
        .args(["--num-work-threads=1", "--num-threads=4", "--tokens=tokens.txt", "--encoder=encoder.int8.onnx"])
        .args(["--decoder=decoder.int8.onnx", "--joiner=joiner.int8.onnx", "--log-file=server.log"])
        .arg(format!("--port={port}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    let child = cmd.spawn()?;
    end_with_app(&child);
    *running = Some(child);
    PORT.store(port, Ordering::Relaxed);
    Ok(())
}

pub fn stop() {
    PORT.store(0, Ordering::Relaxed);
    ALONG.lock().unwrap().take();
    if let Some(mut c) = SERVER_RUNS.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

#[cfg(test)]
pub fn urls() -> Vec<String> {
    FILES.iter().map(|f| format!("{MODEL}/{}", f.0)).chain([ENGINE.to_string()]).collect()
}

pub async fn download<F: FnMut(u8, String)>(mut on_progress: F) -> Result<()> {
    let d = dir();
    std::fs::create_dir_all(&d)?;
    let client = reqwest::Client::builder().read_timeout(Duration::from_secs(120)).build()?;
    let engine = !d.join(SERVER).exists() || !d.join("onnxruntime.dll").exists();
    let missing = FILES.iter().filter(|(f, size)| !std::fs::metadata(d.join(f)).is_ok_and(|m| m.len() == *size));
    let files: u64 = missing.map(|f| f.1).sum();
    crate::meter::start(files + if engine { crate::meter::size_of(&client, &[ENGINE.to_string()]).await } else { 0 });
    if !d.join(SERVER).exists() || !d.join("onnxruntime.dll").exists() {
        let pack = d.join("engine.tar.bz2");
        crate::voice::download_file_with_progress(&client, ENGINE, &pack, 1, 5, &mut on_progress, "تنزيل محرك Nemotron").await?;
        let at = d.clone();
        let ok = tokio::task::spawn_blocking(move || {
            let mut cmd = Command::new("tar.exe"); // part of Windows 10 and later
            cmd.current_dir(at).args(["-xjf", "engine.tar.bz2", "--strip-components=2"]);
            cmd.arg(format!("*/bin/{SERVER}")).arg("*/bin/onnxruntime*.dll");
            #[cfg(windows)]
            std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
            cmd.status()
        })
        .await??;
        let _ = std::fs::remove_file(&pack);
        ensure!(ok.success() && d.join(SERVER).exists(), "تعذر فك ضغط محرك Nemotron");
    }
    for (file, size) in FILES {
        let to = d.join(file);
        if std::fs::metadata(&to).is_ok_and(|m| m.len() == size) {
            continue;
        }
        let (from, span) = if size > 100_000_000 { (10, 89) } else { (7, 1) };
        crate::voice::download_file_with_progress(&client, &format!("{MODEL}/{file}"), &to, from, span, &mut on_progress, "تنزيل Nemotron").await?;
        ensure!(std::fs::metadata(&to)?.len() == size, "الملف {file} نزل ناقص");
    }
    Ok(())
}

/// One recording on its way to the engine, over a WebSocket.
pub struct Live {
    out: TcpStream,
    heard: mpsc::Receiver<String>,
    /// What it wrote until now.
    now: Arc<Mutex<String>>,
    rate: u32,
    rest: Vec<f32>,
}

impl Live {
    /// `None` when Nemotron is off or not ready yet.
    pub fn begin(rate: u32) -> Option<Live> {
        let port = PORT.load(Ordering::Relaxed);
        if port == 0 {
            return None;
        }
        let at = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let mut out = TcpStream::connect_timeout(&at, Duration::from_millis(300)).ok()?;
        let _ = out.set_nodelay(true);
        let _ = out.set_write_timeout(Some(Duration::from_secs(2)));
        let _ = out.set_read_timeout(Some(Duration::from_secs(20)));
        write!(
            out,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
        .ok()?;
        let input = out.try_clone().ok()?;
        let (tx, heard) = mpsc::channel();
        let now = Arc::new(Mutex::new(String::new()));
        let shown = now.clone();
        std::thread::spawn(move || {
            let _ = tx.send(listen(input, &shown).unwrap_or_default());
        });
        Some(Live { out, heard, now, rate, rest: Vec::new() })
    }

    pub fn so_far(&self) -> String {
        self.now.lock().unwrap().clone()
    }

    /// Sound as it comes in. Sent in blocks of 0.3 s, which also keeps the sampling points in step.
    pub fn feed(&mut self, samples: &[f32]) -> bool {
        self.rest.extend_from_slice(samples);
        let block = (self.rate as usize * 3 / 10).max(1);
        while self.rest.len() >= block {
            let part: Vec<f32> = self.rest.drain(..block).collect();
            if self.send(&part).is_err() {
                return false;
            }
        }
        true
    }

    fn send(&mut self, part: &[f32]) -> Result<()> {
        let bytes: Vec<u8> = crate::voice::linear_resample(part, self.rate, 16_000).iter().flat_map(|s| s.to_le_bytes()).collect();
        self.out.write_all(&frame(2, &bytes))?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<String> {
        let rest = std::mem::take(&mut self.rest);
        if !rest.is_empty() {
            self.send(&rest)?;
        }
        self.out.write_all(&frame(1, b"Done"))?;
        self.heard.recv_timeout(Duration::from_secs(10)).map_err(|_| anyhow!("Nemotron did not answer"))
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.out.shutdown(std::net::Shutdown::Both); // ends the listening thread as well
    }
}

/// A WebSocket message to a server: with a mask, here one that changes nothing.
fn frame(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut f = vec![0x80 | kind];
    match data.len() {
        n if n < 126 => f.push(0x80 | n as u8),
        n if n <= 0xFFFF => {
            f.push(0x80 | 126);
            f.extend((n as u16).to_be_bytes());
        }
        n => {
            f.push(0x80 | 127);
            f.extend((n as u64).to_be_bytes());
        }
    }
    f.extend([0; 4]);
    f.extend(data);
    f
}

/// Collects what the engine writes until it says it is done. After a pause it starts a new piece.
fn listen(input: TcpStream, now: &Mutex<String>) -> Result<String> {
    let mut input = std::io::BufReader::new(input);
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        ensure!(head.len() < 8192, "no WebSocket");
        let mut b = [0];
        input.read_exact(&mut b)?;
        head.push(b[0]);
    }
    let mut pieces: BTreeMap<u64, String> = BTreeMap::new();
    loop {
        let mut h = [0u8; 2];
        if input.read_exact(&mut h).is_err() {
            break;
        }
        let len = match h[1] & 0x7F {
            126 => {
                let mut b = [0; 2];
                input.read_exact(&mut b)?;
                u16::from_be_bytes(b) as u64
            }
            127 => {
                let mut b = [0; 8];
                input.read_exact(&mut b)?;
                u64::from_be_bytes(b)
            }
            n => n as u64,
        };
        ensure!(len < 1 << 24, "message too long");
        let mut data = vec![0; len as usize];
        input.read_exact(&mut data)?;
        if h[0] & 0x0F == 8 || data.starts_with(b"Done") {
            break;
        }
        note(&mut pieces, &data);
        *now.lock().unwrap() = pieces.values().cloned().collect::<Vec<_>>().join(" ");
    }
    Ok(pieces.into_values().collect::<Vec<_>>().join(" "))
}

fn note(pieces: &mut BTreeMap<u64, String>, data: &[u8]) {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(data) else { return };
    let text = v["text"].as_str().unwrap_or("").trim();
    if !text.is_empty() {
        pieces.insert(v["segment"].as_u64().unwrap_or(0), text.to_string());
    }
}

/// The recording is over; its text is fetched by `hear`.
pub fn keep(wav_len: usize, live: Live) {
    *ALONG.lock().unwrap() = Some((wav_len, live));
}

/// What is said in a 16 kHz recording, and how long the user waited for it.
pub fn hear(wav: &[u8]) -> Result<(String, u128)> {
    let started = Instant::now();
    let along = ALONG.lock().unwrap().take().filter(|(n, _)| *n == wav.len());
    if let Some(Ok(text)) = along.map(|(_, live)| live.finish()) {
        return Ok((text, started.elapsed().as_millis()));
    }
    hear_all(wav)
}

/// The same for a recording that was not written along.
pub fn hear_all(wav: &[u8]) -> Result<(String, u128)> {
    let started = Instant::now();
    let mut live = Live::begin(16_000).ok_or_else(|| anyhow!("Nemotron is not ready"))?;
    let samples: Vec<f32> = hound::WavReader::new(wav)?.samples::<i16>().filter_map(Result::ok).map(|s| s as f32 / 32_768.0).collect();
    ensure!(live.feed(&samples), "Nemotron stopped listening");
    Ok((live.finish()?, started.elapsed().as_millis()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_have_the_right_length() {
        assert_eq!(frame(1, b"Done"), [0x81, 0x84, 0, 0, 0, 0, b'D', b'o', b'n', b'e']);
        assert_eq!(frame(2, &[0; 300])[..4], [0x82, 0xFE, 1, 44]);
        assert_eq!(frame(2, &[0; 70_000]).len(), 2 + 8 + 4 + 70_000);
    }

    #[test]
    fn a_pause_does_not_lose_the_first_piece() {
        let mut p = BTreeMap::new();
        for m in [r#"{"text":"Mute","segment":0}"#, r#"{"text":"Mute the video","segment":0}"#, r#"{"text":"","segment":1}"#, r#"{"text":"now","segment":1}"#, "x"] {
            note(&mut p, m.as_bytes());
        }
        assert_eq!(p.into_values().collect::<Vec<_>>().join(" "), "Mute the video now");
    }

    /// The engine really runs, and hears a recording at the speed it was spoken. `SKYRUST_WAVS` names the files.
    #[test]
    #[ignore]
    fn it_writes_along() {
        start().unwrap();
        while Live::begin(16_000).is_none() {
            std::thread::sleep(Duration::from_millis(300));
        }
        for f in std::env::var("SKYRUST_WAVS").unwrap().split(';') {
            let wav = std::fs::read(f).unwrap();
            let samples: Vec<f32> = hound::WavReader::new(&wav[..]).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 32_768.0).collect();
            let (whole, at_once) = hear(&wav).unwrap();
            let mut live = Live::begin(16_000).unwrap();
            for part in samples.chunks(640) {
                assert!(live.feed(part));
                std::thread::sleep(Duration::from_millis(40));
            }
            keep(wav.len(), live);
            let (along, ms) = hear(&wav).unwrap();
            println!("## along {ms} ms, at once {at_once} ms | {along} | {whole}");
        }
        stop();
    }
}
