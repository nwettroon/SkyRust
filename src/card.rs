//! The graphics cards of whatever PC this is. Ollama leaves a card that is built into the processor (Intel, most AMD
//! laptops) aside unless it is told to use it: the model then sat in the RAM and was slow.

use crate::ollama::LoadedModelInfo;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub name: String,
    pub built_in: bool,
    /// Memory that belongs to the card alone.
    pub own_mb: u64,
}

impl Card {
    /// A card with a memory of its own. The made-up cards of remote control and virtual screens have none.
    fn separate(&self) -> bool {
        !self.built_in && self.own_mb >= 1024
    }
}

/// The switch of Ollama for cards inside the processor.
pub const SWITCH: &str = "OLLAMA_IGPU_ENABLE";

/// Vulkan runs on Intel, AMD and the rest. New versions of Ollama use it by themselves, older ones only when told.
const VULKAN: &str = "OLLAMA_VULKAN";

/// Real cards only, not what Windows draws with by itself.
pub fn cards() -> &'static [Card] {
    known().as_deref().unwrap_or_default()
}

/// Which of the two suggested models fits this PC: the small one where the card surely has too little memory.
pub fn fitting_model() -> &'static str {
    use crate::config::auto;
    match known().as_ref().map(|all| all.iter().filter(|c| c.separate()).map(|c| c.own_mb).max()) {
        Some(most) if most.unwrap_or(0) < 5000 => auto::SMALL_MODEL,
        _ => auto::MODEL,
    }
}

/// `None`: Windows did not say which cards there are.
fn known() -> &'static Option<Vec<Card>> {
    static KNOWN: OnceLock<Option<Vec<Card>>> = OnceLock::new();
    KNOWN.get_or_init(|| ask_windows().ok())
}

fn ask_windows() -> windows::core::Result<Vec<Card>> {
    use windows::Win32::Graphics::DXCore::*;
    let mut out: Vec<Card> = Vec::new();
    unsafe {
        let factory: IDXCoreAdapterFactory = DXCoreCreateAdapterFactory()?;
        let list: IDXCoreAdapterList = factory.CreateAdapterList(&[DXCORE_ADAPTER_ATTRIBUTE_D3D11_GRAPHICS])?;
        for i in 0..list.GetAdapterCount() {
            let Ok(a) = list.GetAdapter::<IDXCoreAdapter>(i) else { continue };
            let yes = |what: DXCoreAdapterProperty| {
                let mut b = 0u8;
                a.IsPropertySupported(what) && a.GetProperty(what, 1, &mut b as *mut u8 as *mut _).is_ok() && b != 0
            };
            if !yes(IsHardware) {
                continue;
            }
            let mut name = vec![0u8; a.GetPropertySize(DriverDescription).unwrap_or(0)];
            if !name.is_empty() {
                let _ = a.GetProperty(DriverDescription, name.len(), name.as_mut_ptr() as *mut _);
            }
            let name = String::from_utf8_lossy(&name).trim_matches(['\0', ' ']).to_string();
            let mut own = 0u64;
            if a.IsPropertySupported(DedicatedAdapterMemory) {
                let _ = a.GetProperty(DedicatedAdapterMemory, 8, &mut own as *mut u64 as *mut _);
            }
            let card = Card { name, built_in: yes(IsIntegrated), own_mb: own / 1_048_576 };
            if !out.contains(&card) {
                out.push(card);
            }
        }
    }
    Ok(out)
}

/// Beside a separate card the one in the processor would only slow the model down. When the cards are not known
/// the switch does no harm.
fn needs_switch(cards: &[Card]) -> bool {
    !cards.iter().any(Card::separate)
}

/// What Ollama is started with on this PC.
pub fn settings_for_ollama() -> Vec<(&'static str, &'static str)> {
    if needs_switch(cards()) { vec![(SWITCH, "1"), (VULKAN, "1")] } else { Vec::new() }
}

static STARTED: AtomicBool = AtomicBool::new(false);

pub fn started_here() {
    STARTED.store(true, Relaxed);
}

/// For the log: what was found, and who started Ollama.
pub fn report() -> String {
    let found = match known() {
        None => "Windows did not say".to_string(),
        Some(all) => all.iter().map(|c| format!("{} ({}, {} MB)", c.name, if c.built_in { "built in" } else { "separate" }, c.own_mb)).collect::<Vec<_>>().join(", "),
    };
    let who = match (STARTED.load(Relaxed), needs_switch(cards())) {
        (true, true) => "started here with the built-in card on",
        (true, false) => "started here",
        (false, _) => "was running already, or is not there",
    };
    format!("cards: {found} | Ollama: {who}")
}

/// A model is loaded, and nothing of it is on a card. `None`: none is loaded, so nothing can be said.
pub fn left_aside(loaded: &[LoadedModelInfo]) -> Option<bool> {
    let here: Vec<_> = loaded.iter().filter(|m| m.size_mb > 0).collect();
    (!here.is_empty()).then(|| here.iter().all(|m| m.size_vram_mb == 0))
}

static ASIDE: AtomicBool = AtomicBool::new(false);
static TRIED: AtomicBool = AtomicBool::new(false);

/// True when it has just turned out that the model is not on the card.
pub fn saw(loaded: &[LoadedModelInfo]) -> bool {
    let Some(aside) = left_aside(loaded) else { return false };
    let before = ASIDE.swap(aside, Relaxed);
    aside && !before && !unused().is_empty()
}

/// The card that could carry the model but does not; empty when all is well.
pub fn unused() -> String {
    if !ASIDE.load(Relaxed) {
        return String::new();
    }
    match known() {
        None => "كرت الشاشة".into(),
        Some(all) => main_card(all).map(|c| c.name.clone()).unwrap_or_default(),
    }
}

/// The card a model belongs on: never a made-up one while there is a real one.
fn main_card(all: &[Card]) -> Option<&Card> {
    all.iter().find(|c| c.separate()).or(all.iter().find(|c| c.built_in)).or(all.first())
}

pub fn tried() -> bool {
    TRIED.load(Relaxed)
}

/// The user pressed the button: Ollama is ended, to be started again with the switch on. It is kept for this Windows
/// user, so that it also holds when Ollama starts by itself with the PC.
pub fn switch_on() {
    use std::os::windows::process::CommandExt;
    let run = |program: &str, args: &[&str]| {
        let _ = std::process::Command::new(program).args(args).creation_flags(0x0800_0000).output();
    };
    // Also beside a separate card: the model is not on it, perhaps it is too old for Ollama
    for name in [SWITCH, VULKAN] {
        std::env::set_var(name, "1");
        run("setx.exe", &[name, "1"]);
    }
    run("taskkill.exe", &["/F", "/T", "/IM", "ollama app.exe"]);
    run("taskkill.exe", &["/F", "/T", "/IM", "ollama.exe"]);
    TRIED.store(true, Relaxed);
    ASIDE.store(false, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(name: &str, built_in: bool) -> Card {
        Card { name: name.into(), built_in, own_mb: if built_in { 128 } else { 8192 } }
    }

    #[test]
    fn a_made_up_card_is_no_card() {
        let screen = Card { name: "Virtual Display Adapter".into(), built_in: false, own_mb: 0 };
        let amd = Card { name: "AMD Radeon(TM) 780M".into(), built_in: true, own_mb: 4096 };
        let all = [screen, amd];
        assert!(needs_switch(&all) && needs_switch(&all[..1]));
        assert_eq!(main_card(&all).unwrap().name, "AMD Radeon(TM) 780M");
        let both = [card("Intel(R) UHD Graphics", true), card("AMD Radeon RX 7600", false)];
        assert_eq!(main_card(&both).unwrap().name, "AMD Radeon RX 7600");
    }

    #[test]
    fn the_switch_is_for_pcs_without_a_card_of_their_own() {
        assert!(needs_switch(&[card("Intel(R) Iris(R) Xe Graphics", true)]));
        assert!(needs_switch(&[card("AMD Radeon(TM) 780M", true)]) && needs_switch(&[]));
        assert!(!needs_switch(&[card("Intel(R) UHD Graphics", true), card("NVIDIA GeForce RTX 4060", false)]));
        assert!(!needs_switch(&[card("Intel(R) Arc(TM) A770", false)]) && !needs_switch(&[card("AMD Radeon RX 7600", false)]));
    }

    #[test]
    fn a_model_in_the_ram_is_noticed() {
        let m = |size_mb, size_vram_mb| LoadedModelInfo { name: "m".into(), size_mb, size_vram_mb };
        assert_eq!(left_aside(&[]), None);
        assert_eq!(left_aside(&[m(3000, 0)]), Some(true));
        assert_eq!(left_aside(&[m(3000, 1200)]), Some(false));
        assert_eq!(left_aside(&[m(0, 0)]), None);
    }

    #[test]
    fn windows_names_the_cards() {
        let all = ask_windows().unwrap();
        println!("{all:?}");
        assert!(all.iter().all(|c| !c.name.is_empty() && !c.name.contains("Basic Render")));
    }
}
