//! What somebody sees at the first start: a small moving screen that shows what can be asked for. Every scene is drawn
//! from the time that has passed since it began, with ordinary widgets, so it costs nothing once it is closed.

use crate::gui::{amount, across, bold, dot, filled, glyph, logo, signed, small, solid, start, tight, txt, Msg, SUGGESTED};
use crate::gui::{ACCENT, BG, BRIGHT, CARD, DANGER, GOOD, I_CHECK, I_DOWNLOAD, I_MIC, LINE, MUTED, PANEL, SOFT, TEXT, WARN};
use crate::say::{english, t};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{column, container, pin, row, space, text, Column, Row, Stack};
use iced::{Background, Border, Color, Element, Length};
use std::time::Instant;

type E<'a> = Element<'a, Msg>;

/// Size of the small screen.
const W: f32 = 620.0;
const H: f32 = 290.0;

pub const SCENES: usize = 6;

/// What is said in each scene. Tried with both suggested models in both languages: every one was understood.
pub fn command(scene: usize) -> &'static str {
    match scene {
        0 => t("ابحث في اليوتيوب عن موسيقى هادئة", "search YouTube for relaxing piano music"),
        1 => t("افتح المفكرة واكتب موعد الدكتور الساعة خمس", "open notepad and write doctor at five"),
        2 => t("خل صوت الجهاز 30", "set the computer volume to 30"),
        3 => t("وش تشوف على الشاشة", "what do you see on my screen"),
        4 => t("روح لسطح المكتب", "show me the desktop"),
        _ => t("قل لي نكتة", "tell me a joke"),
    }
}

fn about(scene: usize) -> (&'static str, &'static str) {
    match scene {
        0 => (t("يبحث ويفتح لك", "Searches and opens"), t("مواقع، فيديوهات، وتبويبات بكلمة وحدة.", "Websites, videos and tabs, with one sentence.")),
        1 => (t("يفتح البرامج ويكتب عنك", "Opens programs and types"), t("خطوتين في أمر واحد، وهو يرتبها.", "Two steps in one command, done in order.")),
        2 => (t("يتحكم بالجهاز", "Controls the computer"), t("الصوت، الإضاءة، البلوتوث، والإعدادات.", "Volume, brightness, Bluetooth and settings.")),
        3 => (t("يشوف الشاشة ويشرح لك", "Sees your screen"), t("اسأله عن أي شي قدامك.", "Ask about anything in front of you.")),
        4 => (t("يرتب نوافذك", "Handles your windows"), t("صغّر، كبّر، سكّر، أو روح لسطح المكتب.", "Minimise, maximise, close, or go to the desktop.")),
        _ => (t("ويسولف معك", "And it talks"), t("اسأله، أو خذ رأيه، أو اضحك معه.", "Ask it something, get an opinion, or have a laugh.")),
    }
}

/// How long a scene lasts, in seconds.
const LASTS: f32 = 7.0;

pub struct Intro {
    /// `SCENES` is the last page.
    pub scene: usize,
    pub began: Instant,
    /// Seconds since the scene began.
    pub at: f32,
    /// Goes on by itself until somebody chooses a scene.
    pub alone: bool,
    /// The command that was tried for real.
    pub tried: Option<usize>,
    /// Before the scenes: which model shall it be?
    pub choosing: bool,
    pub chosen: Option<&'static str>,
    /// When something was last seen to be downloaded.
    pub quiet: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Have {
    Here,
    Coming(u8),
    Missing,
}

/// One of the things that are downloaded at the first start.
pub struct Part {
    pub name: String,
    pub what: &'static str,
    pub mb: u32,
    pub state: Have,
}

impl Intro {
    pub fn new() -> Self {
        Self { scene: 0, began: Instant::now(), at: 0.0, alone: true, tried: None, choosing: true, chosen: None, quiet: Instant::now() }
    }

    pub fn go(&mut self, scene: usize) {
        (self.scene, self.began, self.at) = (scene.min(SCENES), Instant::now(), 0.0);
    }

    pub fn frame(&mut self) {
        self.at = self.began.elapsed().as_secs_f32();
        if !self.choosing && self.at > LASTS && self.scene < SCENES {
            self.go(if self.alone { self.scene + 1 } else { self.scene });
        }
    }
}

// ---------- time ----------

/// How far something is that begins at `from` and takes `takes` seconds: 0 to 1, fast first and then softly.
fn ease(at: f32, from: f32, takes: f32) -> f32 {
    let x = ((at - from) / takes).clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

fn mix(a: f32, b: f32, x: f32) -> f32 {
    a + (b - a) * x
}

fn see(c: Color, alpha: f32) -> Color {
    Color { a: c.a * alpha.clamp(0.0, 1.0), ..c }
}

/// The part of a text that is written by now.
fn typed(s: &str, at: f32, from: f32, takes: f32) -> String {
    let n = s.chars().count();
    let shown = (((at - from) / takes).clamp(0.0, 1.0) * n as f32).round() as usize;
    s.chars().take(shown).collect()
}

// ---------- shapes ----------

fn put<'a>(x: f32, y: f32, what: impl Into<E<'a>>) -> E<'a> {
    pin(what).x(x).y(y).into()
}

fn block<'a>(w: f32, h: f32, color: Color, radius: f32) -> E<'a> {
    container(text("")).width(w.max(0.0)).height(h.max(0.0)).style(move |_| filled(color, radius, false)).into()
}

/// A window with its bar on top, `seen` from 0 to 1. It rises a little while it appears.
fn window<'a>(x: f32, y: f32, w: f32, h: f32, seen: f32, inside: Vec<E<'a>>) -> E<'a> {
    let mut parts = vec![put(0.0, 0.0, block(w, 24.0, see(CARD, seen), 0.0))];
    for (i, c) in [DANGER, WARN, GOOD].into_iter().enumerate() {
        parts.push(put(11.0 + 14.0 * i as f32, 8.0, block(8.0, 8.0, see(c, seen), 4.0)));
    }
    parts.extend(inside);
    let body = container(Stack::with_children(parts).width(w).height(h)).clip(true).style(move |_| container::Style {
        background: Some(Background::Color(see(PANEL, seen))),
        border: Border { color: see(LINE, seen), width: 1.0, radius: 10.0.into() },
        ..Default::default()
    });
    put(x, y + 22.0 * (1.0 - seen), body)
}

/// Lines that stand for text.
fn lines<'a>(x: f32, y: f32, widths: &[f32], seen: f32) -> Vec<E<'a>> {
    widths.iter().enumerate().map(|(i, w)| put(x, y + 13.0 * i as f32, block(*w, 6.0, see(LINE, seen), 3.0))).collect()
}

/// The pointer of SkyRust: it glides from one place to the other, and a ring shows the click.
fn pointer<'a>(at: f32, from: (f32, f32), to: (f32, f32), leaves: f32) -> Vec<E<'a>> {
    let seen = ease(at, leaves - 0.3, 0.3);
    let way = ease(at, leaves, 0.9);
    let (x, y) = (mix(from.0, to.0, way), mix(from.1, to.1, way));
    let ring = ease(at, leaves + 0.95, 0.5);
    let mut out = Vec::new();
    if ring > 0.0 && ring < 1.0 {
        let r = 6.0 + 20.0 * ring;
        let circle = container(text("")).width(r * 2.0).height(r * 2.0).style(move |_| container::Style {
            border: Border { color: see(BRIGHT, 1.0 - ring), width: 2.5, radius: r.into() },
            ..Default::default()
        });
        out.push(put(x - r, y - r, circle));
    }
    out.push(put(x - 6.0, y - 6.0, block(16.0, 16.0, see(Color::WHITE, seen), 8.0)));
    out.push(put(x - 3.0, y - 3.0, block(10.0, 10.0, see(ACCENT, seen), 5.0)));
    out
}

/// What the user says, at the top, with a small wave while it is spoken.
fn spoken<'a>(scene: usize, at: f32) -> E<'a> {
    let seen = ease(at, 0.15, 0.35);
    let said = typed(command(scene), at, 0.4, 1.1);
    let speaking = at > 0.3 && at < 1.7;
    let bars = (0..4).map(|i| {
        let high = if speaking { 5.0 + 9.0 * (at * 9.0 + i as f32 * 1.3).sin().abs() } else { 4.0 };
        container(block(3.0, high, see(BRIGHT, seen), 1.5)).height(16).align_y(Vertical::Center).into()
    });
    let inner = tight(vec![
        glyph(I_MIC, 14.0, see(BRIGHT, seen)),
        Row::with_children(bars).spacing(3).into(),
        txt(&said, 15.0, see(TEXT, seen)).into(),
    ]);
    let pill = container(inner).padding([8, 18]).style(move |_| container::Style {
        background: Some(Background::Color(see(BG, seen * 0.95))),
        border: Border { color: see(ACCENT, seen), width: 1.0, radius: 20.0.into() },
        ..Default::default()
    });
    put(0.0, 14.0, container(pill).width(W).align_x(Horizontal::Center))
}

/// The answer of SkyRust, at the bottom.
fn answer<'a>(said: &str, at: f32, from: f32) -> E<'a> {
    let seen = ease(at, from, 0.35);
    let pill = container(txt(&typed(said, at, from + 0.2, 1.4), 14.5, see(TEXT, seen))).padding([9, 18]).style(move |_| filled(see(ACCENT, seen), 18.0, false));
    put(0.0, H - 54.0 + 14.0 * (1.0 - seen), container(pill).width(W).align_x(Horizontal::Center))
}

// ---------- scenes ----------

const THUMBS: [Color; 3] = [Color::from_rgb(0.36, 0.30, 0.62), Color::from_rgb(0.16, 0.46, 0.52), Color::from_rgb(0.62, 0.36, 0.30)];

fn search<'a>(at: f32) -> Vec<E<'a>> {
    let open = ease(at, 1.8, 0.5);
    let query = typed(t("موسيقى هادئة", "relaxing piano music"), at, 2.4, 0.9);
    let bar = container(txt(&query, 11.5, see(TEXT, open))).width(250).height(22).padding([2, 12]).align_x(start()).style(move |_| filled(see(BG, open), 11.0, false));
    let mut inside = vec![put(125.0, 32.0, bar)];
    for (i, c) in THUMBS.into_iter().enumerate() {
        let seen = ease(at, 3.5 + 0.18 * i as f32, 0.45);
        let (x, y) = (22.0 + 156.0 * i as f32, 68.0 + 14.0 * (1.0 - seen));
        let chosen = i == 0 && at > 5.6;
        let picture = container(glyph("\u{E768}", if chosen { 26.0 } else { 18.0 }, see(Color::WHITE, seen))).center_x(144).center_y(82).style(move |_| container::Style {
            background: Some(Background::Color(see(c, seen))),
            border: Border { color: if chosen { BRIGHT } else { Color::TRANSPARENT }, width: 2.0, radius: 8.0.into() },
            ..Default::default()
        });
        inside.push(put(x, y, picture));
        inside.extend(lines(x, y + 92.0, &[120.0, 76.0], seen));
    }
    let mut out = vec![window(60.0, 68.0, 500.0, 204.0, open, inside)];
    out.extend(pointer(at, (520.0, 250.0), (150.0, 172.0), 4.5));
    out
}

fn write<'a>(at: f32) -> Vec<E<'a>> {
    let open = ease(at, 1.8, 0.5);
    let said = typed(t("موعد الدكتور الساعة خمس", "doctor at five"), at, 2.8, 1.6);
    let caret = block(2.0, 24.0, see(BRIGHT, if (at * 2.2) as i32 % 2 == 0 || at < 4.4 { open } else { 0.0 }), 1.0);
    let line = container(tight(vec![txt(&said, 21.0, see(TEXT, open)).into(), caret])).width(380).align_x(start());
    let mut inside = vec![put(20.0, 48.0, line)];
    inside.extend((0..3).map(|i| put(20.0, 86.0 + 34.0 * i as f32, block(380.0, 1.0, see(CARD, open), 0.0))));
    vec![window(100.0, 70.0, 420.0, 196.0, open, inside)]
}

fn volume<'a>(at: f32) -> Vec<E<'a>> {
    let seen = ease(at, 1.6, 0.4);
    let now = mix(80.0, 30.0, ease(at, 2.4, 1.6));
    let long = 330.0;
    let panel = container(text("")).width(460).height(136).style(move |_| container::Style {
        background: Some(Background::Color(see(PANEL, seen))),
        border: Border { color: see(LINE, seen), width: 1.0, radius: 16.0.into() },
        ..Default::default()
    });
    let mut out = vec![put(80.0, 98.0, panel), put(106.0, 142.0, glyph("\u{E767}", 28.0, see(BRIGHT, seen)))];
    out.push(put(154.0, 153.0, block(long, 8.0, see(LINE, seen), 4.0)));
    out.push(put(154.0, 153.0, block(long * now / 100.0, 8.0, see(ACCENT, seen), 4.0)));
    out.push(put(154.0 + long * now / 100.0 - 10.0, 147.0, block(20.0, 20.0, see(Color::WHITE, seen), 10.0)));
    out.push(put(154.0, 112.0, text(format!("{now:.0}%")).size(20).color(see(TEXT, seen))));
    // The sound itself gets smaller with it
    for i in 0..22 {
        let high = (6.0 + 34.0 * (at * 5.0 + i as f32 * 0.8).sin().abs()) * now / 100.0;
        out.push(put(154.0 + 15.3 * i as f32, 204.0 - high / 2.0, block(5.0, high, see(BRIGHT, seen * 0.55), 2.5)));
    }
    out
}

fn look<'a>(at: f32) -> Vec<E<'a>> {
    let there = ease(at, 0.0, 0.5);
    let mut inside = lines(24.0, 40.0, &[150.0, 96.0], there);
    for (i, high) in [46.0, 70.0, 54.0, 112.0, 84.0, 62.0].into_iter().enumerate() {
        let h = high * ease(at, 0.3 + 0.1 * i as f32, 0.6);
        let best = i == 3 && at > 3.4;
        inside.push(put(40.0 + 62.0 * i as f32, 176.0 - h, block(38.0, h, see(if best { GOOD } else { ACCENT }, there * if best { 1.0 } else { 0.7 }), 5.0)));
    }
    let scan = ((at - 1.9) / 1.4).clamp(0.0, 1.0);
    if scan > 0.0 && scan < 1.0 {
        let y = 24.0 + 165.0 * scan;
        inside.push(put(0.0, y - 26.0, block(420.0, 26.0, see(BRIGHT, 0.12), 0.0)));
        inside.push(put(0.0, y, block(420.0, 2.0, BRIGHT, 0.0)));
    }
    vec![
        window(100.0, 62.0, 420.0, 190.0, there, inside),
        answer(t("رسم بياني فيه ستة أشهر، والرابع هو الأعلى.", "A chart of six months. The fourth is the highest."), at, 3.5),
    ]
}

fn desktop<'a>(at: f32) -> Vec<E<'a>> {
    let mut out = Vec::new();
    for i in 0..8 {
        let seen = 0.35 + 0.65 * ease(at, 2.6 + 0.07 * i as f32, 0.4);
        let (x, y) = (74.0 + 130.0 * (i % 4) as f32, 84.0 + 92.0 * (i / 4) as f32);
        out.push(put(x + 18.0, y, block(46.0, 46.0, see([ACCENT, THUMBS[0], THUMBS[1], THUMBS[2]][(i * 3 + i / 4) % 4], seen), 12.0)));
        out.push(put(x + 12.0, y + 56.0, block(58.0, 6.0, see(LINE, seen), 3.0)));
    }
    for (i, (x, y, w, h)) in [(56.0, 74.0, 300.0, 170.0), (270.0, 92.0, 290.0, 160.0), (160.0, 118.0, 320.0, 150.0)].into_iter().enumerate() {
        // The last one opened goes first
        let gone = ease(at, 1.9 + 0.22 * (2 - i) as f32, 0.55);
        if gone < 1.0 {
            out.push(window(x, y + 190.0 * gone, w, h, (1.0 - gone) * ease(at, 0.1 * i as f32, 0.4), lines(20.0, 44.0, &[180.0, 220.0, 140.0, 200.0], 1.0 - gone)));
        }
    }
    out
}

fn chat<'a>(at: f32) -> Vec<E<'a>> {
    let mut out = Vec::new();
    let talk = |who: &str, said: &str, color: Color, seen: f32, mine: bool| {
        let own = if english() == mine { Horizontal::Right } else { Horizontal::Left };
        let b = container(column![txt(who, 11.0, see(MUTED, seen)), txt(said, 15.0, see(TEXT, seen))].spacing(3).align_x(start())).padding([10, 16]).style(move |_| filled(see(color, seen), 14.0, false));
        container(b).width(480).align_x(own)
    };
    let first = ease(at, 1.8, 0.4);
    out.push(put(70.0, 78.0 + 12.0 * (1.0 - first), talk(t("أنت", "You"), command(5), CARD, first, true)));
    let thinking = at > 2.4 && at < 3.3;
    if thinking {
        for i in 0..3 {
            let up = 4.0 * (at * 9.0 - i as f32 * 0.9).sin().max(0.0);
            let x = if english() { 84.0 } else { 500.0 };
            out.push(put(x + 14.0 * i as f32, 172.0 - up, block(8.0, 8.0, BRIGHT, 4.0)));
        }
    }
    let joke = [(t("ليش الكمبيوتر راح للدكتور؟", "Why did the computer go to the doctor?"), 3.3), (t("لأن عنده فيروس!", "It had a virus!"), 4.6)];
    for (i, (said, from)) in joke.into_iter().enumerate() {
        let seen = ease(at, from, 0.4);
        if seen > 0.0 {
            out.push(put(70.0, 148.0 + 64.0 * i as f32 + 12.0 * (1.0 - seen), talk("SkyRust", said, ACCENT, seen, false)));
        }
    }
    out
}

/// The small screen with one scene at one moment.
fn screen<'a>(scene: usize, at: f32) -> E<'a> {
    let mut parts = vec![block(W, H, Color::TRANSPARENT, 0.0)];
    parts.extend(match scene {
        0 => search(at),
        1 => write(at),
        2 => volume(at),
        3 => look(at),
        4 => desktop(at),
        _ => chat(at),
    });
    parts.push(spoken(scene, at));
    // Everything goes dark for a moment before the next scene
    let end = ease(at, LASTS - 0.35, 0.35);
    if end > 0.0 {
        parts.push(block(W, H, see(PANEL, end), 16.0));
    }
    let ground = iced::gradient::Linear::new(iced::Degrees(150.0)).add_stop(0.0, SOFT).add_stop(1.0, PANEL);
    container(Stack::with_children(parts).width(W).height(H))
        .clip(true)
        .style(move |_| container::Style {
            background: Some(ground.into()),
            border: Border { color: LINE, width: 1.0, radius: 16.0.into() },
            ..Default::default()
        })
        .into()
}

/// What the pages know about the engine.
pub struct Now<'a> {
    pub connected: bool,
    pub has_model: bool,
    pub running: bool,
    pub goal: &'a str,
    pub reply: &'a str,
    /// The model that is used now.
    pub model: &'a str,
    pub parts: Vec<Part>,
    /// Which of the suggested models are on this PC.
    pub here: [bool; 2],
    /// What went wrong last.
    pub wrong: &'a str,
}

fn dots<'a>(scene: usize) -> E<'a> {
    tight(
        (0..=SCENES)
            .map(|i| {
                let on = i == scene;
                iced::widget::button(block(if on { 26.0 } else { 9.0 }, 9.0, if on { ACCENT } else { LINE }, 4.5))
                    .padding(4)
                    .style(|_, _| iced::widget::button::Style::default())
                    .on_press(Msg::Scene(i))
                    .into()
            })
            .collect(),
    )
}

pub fn view<'a>(intro: &Intro, now: Now<'a>) -> E<'a> {
    let top = across(vec![
        tight(vec![logo(34.0), bold("SkyRust", 18.0).into()]),
        space::horizontal().into(),
        // The scenes can be watched while everything is on its way
        match now.parts.iter().find_map(|p| match p.state {
            Have::Coming(n) if !intro.choosing => Some((n, &p.name)),
            _ => None,
        }) {
            Some((n, name)) => tight(vec![
                txt(&format!("{} {name}  {n}%", t("يتحمّل", "Downloading")), 13.0, MUTED).into(),
                container(iced::widget::progress_bar(0.0..=100.0, n as f32).girth(5)).width(110).into(),
            ]),
            None => space::horizontal().width(0).into(),
        },
        solid(t("تخطي", "Skip"), CARD, Some(Msg::IntroEnd(None))),
    ]);
    let page = if intro.choosing {
        setup(intro, &now)
    } else if intro.scene < SCENES { scene_page(intro, &now) } else { last_page(intro.at, &now) };
    let all = column![container(top).width(W + 40.0), page].spacing(16).align_x(Horizontal::Center);
    container(all).padding([18, 20]).center(Length::Fill).into()
}

/// Which model? Nothing works without one, so this comes before the scenes. The rest is downloaded without asking.
fn setup<'a>(intro: &Intro, now: &Now<'a>) -> E<'a> {
    let at = intro.at;
    let head = |name: &str, about: &str| column![bold(name, 25.0), txt(about, 14.5, MUTED)].spacing(6).align_x(Horizontal::Center);
    let Some(_) = intro.chosen else {
        let fits = crate::card::fitting_model();
        let rest: u32 = now.parts.iter().enumerate().filter(|(i, p)| *i != 1 && p.state != Have::Here).map(|(_, p)| p.mb).sum();
        let offer = |i: usize, name: &'static str, about: &'static str, card: &'static str, mb: u32| {
            let seen = ease(at, 0.15 + 0.15 * i as f32, 0.5);
            let id = SUGGESTED[i];
            let tag = if id == fits { t("الأنسب لجهازك", "Best for this PC") } else { " " };
            let all = if now.here[i] { rest } else { rest + mb };
            // Ollama takes a moment to start: until then nobody knows what is here already
            let size = if now.parts[0].state != Have::Here && at < 8.0 {
                t("أشوف وش عندك على الجهاز...", "Looking at what you have...").to_string()
            } else if all == 0 { t("كل شي محمّل على جهازك", "Everything is on your PC").to_string() } else { format!("{} {}", t("التحميل كامل:", "Download in all:"), amount((all as u64) << 20)) };
            let inside = column![
                txt(tag, 12.5, see(GOOD, seen)),
                bold(name, 21.0).color(see(TEXT, seen)),
                txt(about, 14.0, see(TEXT, seen)),
                txt(card, 13.0, see(MUTED, seen)),
                space::vertical().height(4),
                txt(&size, 13.0, see(BRIGHT, seen)),
            ]
            .spacing(7)
            .width(Length::Fill)
            .align_x(start());
            iced::widget::button(inside)
                .width(300)
                .padding([20, 22])
                .style(move |_, st| {
                    let over = matches!(st, iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed);
                    iced::widget::button::Style {
                        background: Some(Background::Color(see(if over { SOFT } else { PANEL }, seen))),
                        text_color: TEXT,
                        border: Border { color: see(if over || id == fits { ACCENT } else { LINE }, seen), width: 1.5, radius: 14.0.into() },
                        ..Default::default()
                    }
                })
                .on_press_maybe(now.connected.then_some(Msg::Choose(id)))
                .into()
        };
        let cards = tight(vec![
            offer(0, "Qwen3-VL 4B", t("الأذكى: يغلط أقل في الأوامر", "The smarter one: fewer mistakes"), t("كرت شاشة 6 جيجا وأكثر", "Graphics card with 6 GB or more"), 3174),
            offer(1, "Qwen3-VL 2B", t("الأخف والأسرع: للأجهزة الضعيفة", "Lighter and faster: for weaker PCs"), t("كرت شاشة 4 جيجا", "Graphics card with 4 GB"), 1843),
        ]);
        let later = if now.has_model { format!("{} {}", t("أكمل بموديلي الحالي:", "Keep my model:"), now.model.rsplit('/').next().unwrap_or(now.model)) } else { t("بعدين، وريني التجارب", "Later, show me the examples").to_string() };
        return column![
            head(t("اختر الموديل", "Choose the model"), t("هو العقل اللي يفهم أوامرك، ويشتغل على جهازك.", "It is the mind that understands you, and it runs on your PC.")),
            cards,
            txt(t("اضغط على واحد، والباقي يتحمّل لحاله: السماع، وصوت الرد، وكل اللي يحتاجه.", "Press one. The rest comes by itself: hearing, the voice, and all that it needs."), 13.5, MUTED),
            solid(&later, CARD, Some(Msg::Scenes)),
        ]
        .spacing(24)
        .align_x(Horizontal::Center)
        .into();
    };
    let done = now.parts.iter().all(|p| p.state == Have::Here);
    let coming = now.parts.iter().any(|p| matches!(p.state, Have::Coming(_)));
    // Between two downloads nothing is seen for a moment
    let stuck = !done && !coming && (!now.wrong.is_empty() || intro.quiet.elapsed().as_secs() > 12);
    let mut list = Column::new().spacing(13).width(Length::Fill);
    for p in &now.parts {
        let (sign, color): (E<'a>, Color) = match p.state {
            Have::Here => (glyph(I_CHECK, 14.0, GOOD), TEXT),
            // It breathes while it is on its way
            Have::Coming(_) => (dot(see(BRIGHT, 0.55 + 0.45 * (at * 4.0).sin().abs())), TEXT),
            Have::Missing => (dot(LINE), MUTED),
        };
        let end: E<'a> = match p.state {
            Have::Here => txt(t("جاهز", "Ready"), 13.0, GOOD).into(),
            Have::Coming(n) => tight(vec![container(iced::widget::progress_bar(0.0..=100.0, n as f32).girth(7)).width(130).into(), txt(&format!("{n}%"), 13.0, TEXT).into()]),
            Have::Missing => txt(&amount((p.mb as u64) << 20), 13.0, MUTED).into(),
        };
        list = list.push(across(vec![
            container(sign).center_x(18).into(),
            container(txt(&p.name, 14.5, color)).width(130).align_x(start()).into(),
            txt(p.what, 13.0, MUTED).into(),
            space::horizontal().into(),
            end,
        ]));
    }
    let (name, about) = if done {
        (t("كل شي جاهز", "Everything is ready"), t("شوف وش يقدر يسوي.", "Now see what it can do."))
    } else if stuck {
        (t("وقف التحميل", "The download stopped"), t("تأكد من الإنترنت وجرّب مرة ثانية. يكمل من اللي ناقص.", "Check the internet and try again. It goes on with what is missing."))
    } else {
        (t("نجهّز لك كل شي", "Getting everything ready"), t("تقدر تشوف التجارب، والتحميل مستمر.", "You can watch the examples meanwhile."))
    };
    let mut buttons = Vec::new();
    if let (true, Some(model)) = (stuck, intro.chosen) {
        buttons.push(solid(t("جرّب مرة ثانية", "Try again"), ACCENT, now.connected.then_some(Msg::Choose(model))));
    }
    buttons.push(solid(if done { t("التالي", "Next") } else { t("شوف التجارب", "Watch the examples") }, if stuck { CARD } else { ACCENT }, Some(Msg::Scenes)));
    let mut all = column![head(name, about), container(list).padding([20, 22]).width(W).style(|_| filled(PANEL, 14.0, true))].spacing(22).align_x(Horizontal::Center);
    if stuck && !now.wrong.is_empty() {
        let why: String = crate::say::shown(&crate::gui::clean(now.wrong)).chars().take(110).collect();
        all = all.push(txt(&why, 13.0, WARN));
    }
    all.push(tight(buttons)).into()
}

fn scene_page<'a>(intro: &Intro, now: &Now<'a>) -> E<'a> {
    let (name, says) = about(intro.scene);
    let tried = intro.tried == Some(intro.scene) && now.goal == command(intro.scene);
    let below = if tried && now.running {
        (t("ينفذها الحين...", "Doing it now..."), BRIGHT)
    } else if tried && !now.reply.is_empty() {
        (now.reply, GOOD)
    } else if now.connected && !now.has_model {
        (t("تقدر تجربها بنفسك بعد ما تحمّل موديل.", "You can try it yourself once a model is downloaded."), MUTED)
    } else {
        (says, MUTED)
    };
    let words: String = below.0.chars().take(110).collect();
    let try_it = signed("\u{E768}", t("جرّبها الحين", "Try it now"), CARD, (now.connected && now.has_model && !now.running).then(|| Msg::Try(intro.scene)));
    column![
        screen(intro.scene, intro.at),
        column![bold(name, 22.0), txt(&words, 14.0, below.1)].spacing(5).align_x(Horizontal::Center),
        container(across(vec![
            dots(intro.scene),
            space::horizontal().into(),
            try_it,
            solid(t("التالي", "Next"), ACCENT, Some(Msg::Scene(intro.scene + 1))),
        ]))
        .width(W),
    ]
    .spacing(18)
    .align_x(Horizontal::Center)
    .into()
}

fn last_page<'a>(at: f32, now: &Now<'a>) -> E<'a> {
    let big = 60.0 + 12.0 * ease(at, 0.0, 0.6) + 2.0 * (at * 2.0).sin();
    let mut tips = Column::new().spacing(12).width(Length::Fill);
    for (i, (key, what)) in [
        ("F8", t("اضغط وتكلم، واتركه لما تخلص", "Hold it and speak, let go when you are done")),
        ("F9", t("يوقف كل شي على طول", "Stops everything at once")),
        ("F10", t("يبدل بين سطح المكتب والألعاب", "Changes between desktop and games")),
    ]
    .into_iter()
    .enumerate()
    {
        let seen = ease(at, 0.3 + 0.15 * i as f32, 0.5);
        let cap = container(txt(key, 13.0, see(TEXT, seen))).center_x(46).padding([5, 0]).style(move |_| filled(see(LINE, seen), 7.0, false));
        tips = tips.push(across(vec![cap.into(), txt(what, 15.0, see(TEXT, seen)).into()]));
    }
    let model = if now.has_model {
        tight(vec![glyph(I_CHECK, 13.0, GOOD), txt(t("الموديل جاهز", "The model is ready"), 14.0, GOOD).into()])
    } else {
        tight(vec![dot(WARN), txt(t("باقي خطوة: حمّل موديل", "One step left: download a model"), 14.0, WARN).into()])
    };
    let mut buttons = vec![solid(t("شوفها من جديد", "Watch again"), CARD, Some(Msg::Scene(0)))];
    buttons.push(if now.has_model {
        solid(t("ابدأ", "Start"), ACCENT, Some(Msg::IntroEnd(None)))
    } else {
        signed(I_DOWNLOAD, t("اختيار موديل", "Choose a model"), ACCENT, Some(Msg::IntroEnd(Some(crate::gui::Page::Models))))
    });
    column![
        container(logo(big)).center_y(82),
        bold(t("كل شي جاهز، كلّمه!", "All set. Just talk to it!"), 25.0),
        model,
        container(tips).padding(20).width(430).style(|_| filled(PANEL, 14.0, true)),
        small(t("تقدر تشوف المقدمة مرة ثانية من الإعدادات.", "You can watch this again from Settings.")).width(Length::Shrink),
        row![dots(SCENES), tight(buttons)].spacing(24).align_y(Vertical::Center),
    ]
    .spacing(16)
    .align_x(Horizontal::Center)
    .into()
}

/// The first page, in both languages because nobody knows yet which one is read. `at`: seconds since the start.
pub fn welcome<'a>(at: f32) -> E<'a> {
    use iced::widget::button;
    let words = |s: &'static str, size: f32, color: Color, from: f32| txt(s, size, see(color, ease(at, from, 0.5)));
    let pick = |name, about, on: bool, from: f32| {
        let seen = ease(at, from, 0.5);
        button(column![bold(name, 22.0).color(see(TEXT, seen)), txt(about, 13.0, see(MUTED, seen))].spacing(6).width(Length::Fill).align_x(Horizontal::Center))
            .width(210)
            .padding([24, 16])
            .style(move |_, st| {
                let over = matches!(st, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(Background::Color(see(if over { SOFT } else { CARD }, seen))),
                    text_color: TEXT,
                    border: Border { color: see(if over { ACCENT } else { LINE }, seen), width: 1.0, radius: 12.0.into() },
                    ..Default::default()
                }
            })
            .on_press(Msg::English(on))
    };
    let big = 72.0 * ease(at, 0.0, 0.7) + 1.5 * (at * 2.0).sin();
    let inner = column![
        container(logo(big.max(4.0))).center_y(80),
        words("SkyRust", 30.0, TEXT, 0.3).font(crate::gui::BOLD),
        space::vertical().height(4),
        words("اختر لغة التطبيق", 17.0, TEXT, 0.5),
        words("Choose your language", 17.0, TEXT, 0.5),
        space::vertical().height(10),
        Row::new().spacing(16).push(pick("English", "Continue in English", true, 0.7)).push(pick("العربية", "المتابعة بالعربية", false, 0.8)),
        space::vertical().height(10),
        words("تقدر تغيرها بعدين من الإعدادات", 13.0, MUTED, 1.0),
        words("You can change it later in Settings", 13.0, MUTED, 1.0),
    ]
    .spacing(6)
    .align_x(Horizontal::Center);
    let panel = container(inner).padding([34, 48]).style(|_| filled(PANEL, 18.0, true));
    container(panel).center(Length::Fill).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_moves_the_scenes() {
        assert_eq!((ease(0.0, 1.0, 1.0), ease(5.0, 1.0, 1.0)), (0.0, 1.0));
        assert!(ease(1.5, 1.0, 1.0) > 0.5);
        assert_eq!((typed("abcd", 0.0, 1.0, 1.0), typed("abcd", 1.5, 1.0, 1.0), typed("موعد", 9.0, 1.0, 1.0)), ("".into(), "ab".into(), "موعد".into()));
        let mut i = Intro::new();
        i.go(99);
        assert_eq!(i.scene, SCENES);
    }

    /// "Try it now" must not depend on how well a model understands: these are known, or were tried with both models.
    #[test]
    fn every_scene_has_its_command() {
        for en in [false, true] {
            crate::say::set_english(en);
            for s in 0..SCENES {
                assert_eq!(crate::say::is_arabic(command(s)), !en);
                assert!(!about(s).0.is_empty() && crate::agent::is_exact(command(s)) == (s < 3), "{}", command(s));
            }
        }
    }
}
