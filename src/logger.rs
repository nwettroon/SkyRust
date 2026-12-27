use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024; // 4 MB rotation

/// Persistent UTF-8 session & diagnostic logger (`logs/latest.log`).
/// Flushes every line immediately so full chat history, raw model JSON,
/// latencies, and screen diffs survive crashes or restarts.
#[derive(Clone)]
pub struct SessionLogger {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl SessionLogger {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(meta) = fs::metadata(&path) {
            if meta.len() > MAX_LOG_BYTES {
                let prev = path.with_file_name("prev.log");
                let _ = fs::rename(&path, prev);
            }
        }
        let logger = Self {
            path,
            lock: Arc::new(Mutex::new(())),
        };
        logger.write_raw(&format!(
            "\n========== SkyRust Session Started [{}] ==========\n",
            stamp()
        ));
        logger
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn log(&self, category: &str, msg: &str) {
        let line = format!("[{}] [{}] {}\n", stamp(), category, msg.trim_end());
        self.write_raw(&line);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn log_step(
        &self,
        step: usize,
        mode: &str,
        model: &str,
        capture_ms: u128,
        llm_ms: u128,
        action_ms: u128,
        diff: Option<f32>,
        raw_reply: &str,
        actions: &str,
        done: bool,
    ) {
        let diff_str = diff
            .map(|d| format!("{d:.2}"))
            .unwrap_or_else(|| "n/a".to_string());
        let compact_raw = raw_reply.replace('\n', " ").replace('\r', "");
        let line = format!(
            "[{}] [STEP #{step}] mode={mode} model={model} cap={capture_ms}ms llm={llm_ms}ms act={action_ms}ms diff={diff_str} done={done} actions=[{actions}] raw={compact_raw}\n",
            stamp()
        );
        self.write_raw(&line);
    }

    pub fn read_tail(&self, max_bytes: usize) -> String {
        let _guard = self.lock.lock().unwrap();
        let bytes = match fs::read(&self.path) {
            Ok(b) => b,
            Err(_) => return String::new(),
        };
        if bytes.len() <= max_bytes {
            return String::from_utf8_lossy(&bytes).to_string();
        }
        let mut start = bytes.len() - max_bytes;
        // Advance to a valid UTF-8 character boundary
        while start < bytes.len() && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
            start += 1;
        }
        String::from_utf8_lossy(&bytes[start..]).to_string()
    }

    fn write_raw(&self, text: &str) {
        let _guard = self.lock.lock().unwrap();
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = file.write_all(text.as_bytes());
            let _ = file.flush();
        }
    }
}

/// The clock of this PC, in its own time zone.
pub fn now_hms() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

pub fn stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_session_logger_writes_utf8() {
        let tmp = std::env::temp_dir().join(format!("skyrust_log_test_{}.log", std::process::id()));
        let _ = fs::remove_file(&tmp);

        let logger = SessionLogger::new(&tmp);
        logger.log("USER_CMD", "ايش اسمك؟");
        logger.log_step(
            1,
            "desktop",
            "qwen3-vl:4b-instruct",
            45,
            1100,
            0,
            None,
            r#"{"speak":"اسمي SkyRust","done":true,"actions":[]}"#,
            "",
            true,
        );

        let tail = logger.read_tail(4096);
        assert!(tail.contains("SkyRust Session Started"));
        assert!(tail.contains("ايش اسمك؟"));
        assert!(tail.contains("اسمي SkyRust"));
        let line = tail.lines().find(|l| l.contains("USER_CMD")).unwrap();
        assert!(line.starts_with("[20") && line.as_bytes()[5] == b'-' && line.as_bytes()[20] == b']', "{line}");
        let _ = fs::remove_file(&tmp);
    }
}
