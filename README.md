<p align="center"><img src="docs/logo.png" width="96" alt="SkyRust logo"></p>

<h1 align="center">SkyRust</h1>

<p align="center">
  <b>Talk to your Windows PC, and it does it.</b><br>
  A local AI agent that sees the screen and uses the mouse and keyboard. Written in Rust. No cloud, no account.
</p>

<p align="center">
  <a href="../../releases/latest"><b>Download</b></a> ·
  <a href="README.ar.md">العربية</a> ·
  <a href="#build-it-yourself">Build it yourself</a> ·
  <a href="#what-it-gets-wrong">What it gets wrong</a>
</p>

<p align="center"><img src="docs/demo.png" width="860" alt="SkyRust searches YouTube, looks at the screen and writes a note"></p>

## What you can say

| Say or type | What happens |
|---|---|
| "search YouTube for relaxing piano music" | Opens the results |
| "open notepad and write doctor at five" | Two steps, done in order |
| "set the computer volume to 30" | Volume, brightness, Bluetooth, settings |
| "what do you see on my screen" | Looks and tells you |
| "send a message to Sara that I am late" | Finds the chat, checks that it is hers, asks you, then sends |
| "split the screen between Chrome and Discord" | Puts open windows side by side, in corners, or all in a grid |
| "make the browser 30 percent wider" | Any size: a little, a lot, a percentage, or 900 by 600 |
| "sort my desktop icons" | By type, name, date or size. "Put them back" undoes it, for windows too |
| "which one do you mean?" | Marks on the screen what it was talking about |
| "skip 35 seconds" | Moves the video by exactly that much |
| "remind me in ten minutes", "zip the folder Photos" | Timers, folders, files, screenshots, free space, shutting down. Asks before anything that cannot simply be undone |
| "show me the desktop" | Minimise, maximise, close windows |
| "tell me a joke" | Talks with you |

It understands **English and Arabic**, by voice or text. It can also play some 3D games, draw in Paint, and learn steps you teach it.

## Why it is different

- **It stays on your PC.** The model runs through [Ollama](https://ollama.com) on your own graphics card. After the first download it works offline (web searches of course need the internet).
- **It checks before it acts.** A message goes out only when the open chat shows the right name. If SkyRust is not sure, it writes the message and asks you.
- **It asks first.** Before paying, deleting or sending it stops and waits for your yes, by button or voice. You choose in Settings which of the three it asks about.
- **It gets faster.** What worked once is done the same way again without thinking about every step, and it stops as soon as the screen looks different.
- **It keeps itself up to date.** A new version is downloaded and checked in the background, and installed when you close the app.
- **It is light.** One Rust program of about 30 MB, no Electron, no browser engine, and the window takes no graphics memory away from the model.
- **You can always stop it.** Press `F9`, say "stop", or push the mouse into the top left corner.

## Get started

1. Download the ZIP from [Releases](../../releases/latest), unpack it, and open `skyrust.exe`.
2. Choose your language.
3. Choose a model. Everything else is downloaded by itself:

| Model | Graphics card | Good for |
|---|---|---|
| **Qwen3-VL 4B** | 6 GB or more | Most PCs, fewer mistakes |
| **Qwen3-VL 2B** | 4 GB | Weaker PCs, faster |

You need Windows 10 or 11 (64-bit) and about 6 GB of free space.

> **Windows shows a warning?** The program is not signed yet, so SmartScreen may say "Windows protected your PC", and Smart App Control may block it. If you would rather not run an unsigned program, build it from the source below.

<p align="center">
  <img src="docs/setup.png" width="420" alt="Choosing a model">
  <img src="docs/settings.png" width="420" alt="Settings">
</p>

## Keys

| Key | |
|---|---|
| `F8` | Hold and speak |
| `F9` | Stop everything |
| `F10` | Change between desktop, games and questions only |

## What it gets wrong

Small local models make mistakes. We asked both for 171 commands in English and Arabic and counted how many were understood correctly:

| | Qwen3-VL 4B | Qwen3-VL 2B |
|---|---|---|
| Understood | 164 of 171 | 154 of 171 |

Four models of about 4B get a way of working of their own, close to how they were trained. It only runs while that model is the chosen one:

| Q4 versions | Clicked right, of 100 | Whole tasks, of 14 | New tasks, of 8 | Time for a task |
|---|---|---|---|---|
| **Qwen3-VL 4B Instruct** | 74 | 14 | 7 | 7 s |
| **Holo 3.1 4B** | 75 | 14 | 7 | 12 s |
| **Qwen 3.5 4B** | 74 | 13 | 7 | 7 s |
| **GUI-Owl 1.5 4B** | 71 | 11 | 7 | 7 s |

The clicks and tasks were on made-up pages, on one RTX 3070. The tasks ran in a test program next to SkyRust, and part of the form was adjusted on the 14 tasks, not on the 8 new ones.

These are our own lists, written while building SkyRust, and they do not cover every click in every program. So keep an eye on it, and do not use it for anything that cannot be undone. The question before paying, deleting and sending is a help, not a guarantee: it goes by the words on the button.

## How it works

```
your voice ──► speech to text ──► exact command? ──► done at once
                                        │ no
                                        ▼
                         local model makes a list of steps
                                        ▼
                    the program checks them against your words
                                        ▼
                 buttons from Windows + a picture of the screen
                                        ▼
                               mouse and keyboard
```

Known commands never wait for the model. For the rest, the names of buttons come from Windows itself (UI Automation), and the picture is used where there are no names.

| Where | What |
|---|---|
| `src/agent.rs`, `src/agent/` | Carries out tasks |
| `src/brain.rs`, `src/brain.txt` | Turns words into steps |
| `src/sense.rs`, `src/message.rs` | Checks what the model said |
| `src/uia.rs`, `src/target.rs` | Finds things on the screen |
| `src/danger.rs` | Asks before paying, deleting and sending |
| `src/ways.rs`, `src/agent/replay.rs` | Remembers ways that worked |
| `src/own.rs`, `src/holo.rs` | What each 4B model is asked in its own way |
| `src/chores.rs` | Files, timers and shutting down |
| `src/tile.rs`, `src/desk.rs` | Arranges windows and desktop icons |
| `src/gui.rs`, `src/intro.rs` | The window and the introduction |
| `src/voice.rs`, `src/nemotron.rs`, `src/supertonic.rs` | Hearing and speaking |

## Build it yourself

You need [Rust](https://rustup.rs) with the Visual Studio C++ build tools.

```powershell
cargo build --release
.\target\release\skyrust.exe
```

`cargo test` runs the tests, which need neither a model nor a graphics card.

## Built with

[Ollama](https://ollama.com), [Qwen3-VL](https://github.com/QwenLM/Qwen3-VL), [whisper.cpp](https://github.com/ggml-org/whisper.cpp), [Piper](https://github.com/rhasspy/piper), [Silero VAD](https://github.com/snakers4/silero-vad), Nemotron, Supertonic and [iced](https://github.com/iced-rs/iced). They have licences of their own.

Found a problem? [Open an issue](../../issues) and write what you said and what happened.
