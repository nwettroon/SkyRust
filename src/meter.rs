//! How far the running download is: all its files together, so the bar never starts again with the next file.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Meter {
    /// Name, loaded, size
    files: Vec<(String, u64, u64)>,
    /// All files together, when that was asked before the start.
    expected: u64,
    seen: VecDeque<(Instant, u64)>,
}

static METER: Mutex<Meter> = Mutex::new(Meter { files: Vec::new(), expected: 0, seen: VecDeque::new() });
const WATCHED: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Now {
    pub done: u64,
    pub total: u64,
    /// Bytes in a second
    pub speed: u64,
}

impl Meter {
    fn file(&mut self, name: &str, done: u64, size: u64, at: Instant) {
        match self.files.iter_mut().find(|f| f.0 == name) {
            Some(f) => (f.1, f.2) = (done, size),
            None => self.files.push((name.to_string(), done, size)),
        }
        let all = self.files.iter().map(|f| f.1).sum();
        // A few points a second are enough
        if self.seen.back().is_none_or(|s| at.duration_since(s.0) >= Duration::from_millis(250)) {
            self.seen.push_back((at, all));
        }
        while self.seen.front().is_some_and(|s| at.duration_since(s.0) > WATCHED) {
            self.seen.pop_front();
        }
    }

    fn now(&self, at: Instant) -> Now {
        let done: u64 = self.files.iter().map(|f| f.1).sum();
        let known: u64 = self.files.iter().map(|f| f.2).sum();
        let speed = self.seen.front().map_or(0, |(t, had)| {
            let secs = at.duration_since(*t).as_secs_f64();
            if secs < 1.0 { 0 } else { (done.saturating_sub(*had) as f64 / secs) as u64 }
        });
        Now { done, total: known.max(self.expected), speed }
    }
}

/// A new download begins; `expected`: its size in bytes, 0 when nobody knows.
pub fn start(expected: u64) {
    *METER.lock().unwrap_or_else(|e| e.into_inner()) = Meter { expected, ..Default::default() };
}

pub fn file(name: &str, done: u64, size: u64) {
    METER.lock().unwrap_or_else(|e| e.into_inner()).file(name, done, size, Instant::now());
}

pub fn now() -> Now {
    METER.lock().unwrap_or_else(|e| e.into_inner()).now(Instant::now())
}

/// The size of these files together, asked without loading them. 0 when one does not say.
pub async fn size_of(client: &reqwest::Client, urls: &[String]) -> u64 {
    start(0); // the numbers of the last download are over
    let mut all = 0;
    for u in urls {
        let answer = client.head(u).timeout(Duration::from_secs(10)).send().await.ok().filter(|r| r.status().is_success());
        // A HEAD answer has no body, so only the header itself says it
        let size = answer.and_then(|r| r.headers().get("content-length")?.to_str().ok()?.parse::<u64>().ok());
        let Some(size) = size else { return 0 };
        all += size;
    }
    all
}

/// Where the list of the parts of an Ollama model is.
fn parts_at(model: &str) -> Option<String> {
    let (name, tag) = model.rsplit_once(':').filter(|(_, t)| !t.contains('/')).unwrap_or((model, "latest"));
    let parts: Vec<&str> = name.split('/').collect();
    match parts.as_slice() {
        ["hf.co" | "huggingface.co", user, repo] => Some(format!("https://huggingface.co/v2/{user}/{repo}/manifests/{tag}")),
        [one] => Some(format!("https://registry.ollama.ai/v2/library/{one}/manifests/{tag}")),
        [user, one] => Some(format!("https://registry.ollama.ai/v2/{user}/{one}/manifests/{tag}")),
        _ => None,
    }
}

pub async fn size_of_model(client: &reqwest::Client, model: &str) -> u64 {
    start(0);
    let ask = async {
        let r = client
            .get(parts_at(model)?)
            .header("Accept", "application/vnd.docker.distribution.manifest.v2+json")
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .ok()?;
        let v: serde_json::Value = r.json().await.ok()?;
        Some(v["layers"].as_array()?.iter().filter_map(|l| l["size"].as_u64()).sum())
    };
    ask.await.unwrap_or(0)
}

#[test]
fn the_files_of_a_download_count_together() {
    let t = Instant::now();
    let after = |ms| t + Duration::from_millis(ms);
    let mut m = Meter { expected: 1000, ..Default::default() };
    m.file("a", 0, 200, t);
    m.file("a", 200, 200, after(1000));
    m.file("b", 100, 700, after(2000));
    assert_eq!(m.now(after(2000)), Now { done: 300, total: 1000, speed: 150 });
    // More than was expected: what the files say themselves counts
    m.file("c", 0, 500, after(2500));
    assert_eq!(m.now(after(2500)).total, 1400);
    assert_eq!(Meter::default().now(t), Now::default());
}

#[test]
fn the_parts_of_a_model_are_found() {
    let at = |m| parts_at(m).unwrap();
    assert_eq!(at("qwen3-vl:4b-instruct"), "https://registry.ollama.ai/v2/library/qwen3-vl/manifests/4b-instruct");
    assert_eq!(at("ahmadwaqar/smolvlm2-agentic-gui"), "https://registry.ollama.ai/v2/ahmadwaqar/smolvlm2-agentic-gui/manifests/latest");
    assert_eq!(at("hf.co/a/B-GGUF:Q4_K_M"), "https://huggingface.co/v2/a/B-GGUF/manifests/Q4_K_M");
}