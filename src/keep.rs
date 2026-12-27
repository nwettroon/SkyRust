//! Saving the program's own files so that nothing is lost when it, or the computer, goes down in the middle: a memory file
//! that is half written cannot be read, and the next save would write over it with an empty one.

use serde::de::DeserializeOwned;
use std::io::{Error, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Beside the file, with another ending: "memory.json.bak".
fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(ending);
    path.with_file_name(name)
}

/// Written whole into another file, and only then put in the place of the old one.
fn replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let tmp = beside(path, &format!(".{}-{}.tmp", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed)));
    let done = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        let mut tries = 0;
        loop {
            match std::fs::rename(&tmp, path) {
                // A virus scanner or a backup holds the file for a moment
                Err(_) if tries < 5 => std::thread::sleep(std::time::Duration::from_millis(20)),
                r => return r,
            }
            tries += 1;
        }
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Saves the file and a second one like it. They are written one after the other, so one of them is always whole; both say
/// the same, so what the user deleted is in neither.
pub fn save(path: impl AsRef<Path>, text: &str) -> std::io::Result<()> {
    let path = path.as_ref();
    if text.trim().is_empty() {
        return Err(Error::new(ErrorKind::InvalidInput, "nothing to save"));
    }
    replace(path, text.as_bytes())?;
    replace(&beside(path, ".bak"), text.as_bytes())
}

/// Saves it and says in the log when that did not work.
pub fn save_or_say(path: impl AsRef<Path>, text: &str) {
    let path = path.as_ref();
    if let Err(e) = save(path, text) {
        tracing::warn!("could not save {}: {e}", path.display());
        crate::crash::note("SAVE", &format!("could not save {}: {e}", path.display()));
    }
}

/// Reads the file, or the second one when it is broken. A broken one is kept under another name for a look at it.
pub fn load<T: DeserializeOwned>(path: impl AsRef<Path>) -> Option<T> {
    let path = path.as_ref();
    let read = |p: &Path| std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(s.trim_start_matches('\u{FEFF}')).ok());
    if let Some(v) = read(path) {
        return Some(v);
    }
    // No file at all is a fresh start, or the user took it away
    if !path.exists() {
        return None;
    }
    let _ = std::fs::copy(path, beside(path, ".broken"));
    let second = read(&beside(path, ".bak"));
    crate::crash::note("SAVE", &format!("{} could not be read, {}", path.display(), if second.is_some() { "the second one was taken" } else { "and there is no second one" }));
    second
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_half_written_file_costs_nothing() {
        let dir = std::env::temp_dir().join(format!("skyrust_keep_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("memory.json");
        assert_eq!(load::<Vec<String>>(&file), None);
        save(&file, "[\"a\"]").unwrap();
        save(&file, "[\"a\",\"b\"]").unwrap();
        assert_eq!(load::<Vec<String>>(&file).unwrap().len(), 2);
        // The computer went off in the middle
        std::fs::write(&file, "[\"a\",").unwrap();
        assert_eq!(load::<Vec<String>>(&file).unwrap(), ["a", "b"]);
        assert!(beside(&file, ".broken").exists());
        // Nothing is ever put in the place of something
        assert!(save(&file, "  ").is_err());
        // What was deleted is not in the second file either
        save(&file, "[]").unwrap();
        assert_eq!(std::fs::read_to_string(beside(&file, ".bak")).unwrap(), "[]");
        assert!(std::fs::read_dir(&dir).unwrap().all(|f| !f.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
