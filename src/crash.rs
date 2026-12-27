//! Why the program went down, or a part of it: written to `logs/crash.log` before it is gone.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Diagnostics::Debug::{SetUnhandledExceptionFilter, EXCEPTION_POINTERS};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};

const FILE: &str = "logs/crash.log";
const MOST: u64 = 1024 * 1024;

fn append(file: &str, text: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = f.write_all(text.as_bytes());
        let _ = f.flush();
    }
}

/// A line in the usual log, for the parts of the program that do not have it at hand.
pub fn note(kind: &str, text: &str) {
    if !cfg!(test) {
        append("logs/latest.log", &format!("[{}] [{kind}] {}\n", crate::logger::stamp(), text.trim_end()));
    }
}

fn record(what: &str) {
    if std::fs::metadata(FILE).is_ok_and(|m| m.len() > MOST) {
        let _ = std::fs::rename(FILE, "logs/crash_old.log");
    }
    append(FILE, &format!("[{}] SkyRust {}: {what}\n", crate::logger::stamp(), env!("CARGO_PKG_VERSION")));
    note("CRASH", what);
}

/// The words of a panic: where, in which thread, and why.
fn words(thread: &str, place: &str, why: &str) -> String {
    let why: String = why.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(600).collect();
    format!("thread \"{thread}\" stopped at {place}: {why}")
}

/// What Windows calls the most frequent ends.
fn meaning(code: u32) -> &'static str {
    match code {
        0xC000_0005 => "it reached for memory that is not its own",
        0xC000_00FD => "the stack was full",
        0xC000_0374 => "the heap was damaged",
        0xC000_0409 => "a safety check stopped it",
        0xC000_001D => "the processor does not know this instruction",
        0xC000_0094 => "division by zero",
        0xC000_0017 => "there was no memory left",
        _ => "an error Windows reported",
    }
}

/// The file the code at this address belongs to: a driver or another library is often the one.
unsafe fn module_at(address: usize) -> String {
    let mut module = HMODULE::default();
    let how = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if GetModuleHandleExW(how, windows::core::PCWSTR(address as *const u16), &mut module).is_err() {
        return format!("{address:#x}");
    }
    let mut buf = [0u16; 400];
    let n = GetModuleFileNameW(module, &mut buf) as usize;
    let path = String::from_utf16_lossy(&buf[..n]);
    let name = path.rsplit('\\').next().unwrap_or("").to_string();
    format!("{name}+{:#x}", address - module.0 as usize)
}

unsafe extern "system" fn last_words(info: *const EXCEPTION_POINTERS) -> i32 {
    static ONCE: AtomicBool = AtomicBool::new(false);
    if !ONCE.swap(true, Ordering::SeqCst) {
        if let Some(r) = info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) {
            let code = r.ExceptionCode.0 as u32;
            record(&format!("closed by Windows, {} ({code:#010x}) in {}", meaning(code), module_at(r.ExceptionAddress as usize)));
        }
    }
    0 // Windows goes on as it would without us
}

/// From now on every crash leaves its reason behind.
pub fn watch() {
    let _ = std::fs::create_dir_all("logs");
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let why = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let place = info.location().map_or("an unknown place".to_string(), |l| format!("{}:{}", l.file(), l.line()));
        let thread = std::thread::current();
        record(&words(thread.name().unwrap_or("unnamed"), &place, &why));
        usual(info);
    }));
    unsafe {
        SetUnhandledExceptionFilter(Some(last_words));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_is_told_in_one_line() {
        assert_eq!(words("main", "src/gui.rs:12", "index 3\n  is out of range"), "thread \"main\" stopped at src/gui.rs:12: index 3 is out of range");
        assert_eq!(meaning(0xC000_0005), "it reached for memory that is not its own");
        let here = unsafe { module_at(the_reason_is_told_in_one_line as *const () as usize) };
        assert!(here.contains(".exe+0x"), "{here}");
    }
}
