//! What the app knows and shows: log, queue, questions, voice.

use super::*;

impl AppState {
    pub fn new(config: Config) -> Arc<Self> {
        let ollama = OllamaClient::new(config.ollama_url.clone());
        let llama_omni = LlamaOmniClient::new(llama_port());
        let stt = SttClient::new(config.whisper_port);
        let tts = TtsEngine::new(config.piper_bin.clone(), config.piper_model.clone());
        let overlay = OverlayHud::new(config.enable_overlay);
        let ai_cursor = AiCursorHud::new(config.virtual_cursor);
        let live_vision = LiveFrameBuffer::new();
        let file_log = SessionLogger::new("logs/latest.log");
        let cursor_speed = CursorSpeed::from_str_lossy(&config.cursor_speed);
        let target_fps = config.target_fps.clamp(0.2, 60.0);
        let frames_per_step = config.frames_per_step.clamp(1, 6);
        let kv_cache_tokens = normalize_kv_cache_tokens(config.kv_cache_tokens);
        let enable_tts = config.enable_tts;
        let model = config.model.clone();
        let (desktop_model, game_model) = (config.model.clone(), config.game_model.clone());
        let language = Language::from_str_lossy(&config.language);
        let desktop_res = (config.desktop_width, config.desktop_height);
        let game_res = (config.game_width, config.game_height);

        let mut logs = VecDeque::with_capacity(80);
        logs.push_back(LogEntry {
            time: crate::logger::now_hms(),
            level: "info".into(),
            message: "تم تشغيل SkyRust بنجاح — جاهز للأوامر الصوتية والنصية.".into(),
        });

        Arc::new(Self {
            config,
            inner: RwLock::new(InnerState {
                mode: AgentMode::Desktop,
                language,
                model,
                user_override_model: false,
                cursor_speed,
                target_fps,
                frames_per_step,
                kv_cache_tokens,
                model_limit: Default::default(),
                desktop_res,
                game_res,
                desktop_model,
                game_model,
                available_models: Vec::new(),
                model_sizes: Vec::new(),
                loaded_models: Vec::new(),
                plan_steps: Vec::new(),
                task_queue: VecDeque::new(),
                ollama_ok: false,
                whisper_ok: false,
                piper_ok: false,
                llama_ok: false,
                llama_model: list_llama_omni_models()
                    .into_iter()
                    .next()
                    .map(|m| m.id)
                    .unwrap_or_else(|| "lfm3-omni-2b-q8".to_string()),
                llama_voice: "male".to_string(),
                download: DownloadState::default(),
                active_goal: String::new(),
                last_reply: String::new(),
                telemetry: Telemetry {
                    capture_ms: 0,
                    llm_ms: 0,
                    action_ms: 0,
                    stt_ms: 0,
                    actual_fps: 0.0,
                    steps_done: 0,
                },
                logs,
                latest_jpeg: Vec::new(),
                last_click: None,
            }),
            stop_flag: AtomicBool::new(false),
            running_flag: AtomicBool::new(false),
            recording_flag: AtomicBool::new(false),
            always_listen_flag: AtomicBool::new(false),
            vad_hearing_flag: AtomicBool::new(false),
            tts_flag: AtomicBool::new(enable_tts),
            llama_mode_flag: AtomicBool::new(false),
            live_listens: AtomicBool::new(false),
            task_gen: std::sync::atomic::AtomicU64::new(0),
            next_queue_id: std::sync::atomic::AtomicU64::new(1),
            ollama,
            llama_omni,
            stt,
            tts,
            overlay,
            ai_cursor,
            live_vision,
            memory: RwLock::new(MemoryStore::load("memory.json")),
            file_log,
            whisper_mgr: std::sync::Mutex::new(None),
            llama_mgr: std::sync::Mutex::new(None),
            opened_window: std::sync::atomic::AtomicIsize::new(0),
            long_gen: std::sync::atomic::AtomicU64::new(0),
            step_failed: AtomicBool::new(false),
            pending_pick: std::sync::Mutex::new(None),
            last_click: std::sync::Mutex::new(None),
            focus: std::sync::Mutex::new(None),
            last_said: std::sync::Mutex::new(None),
            sure_name: std::sync::Mutex::new(None),
            last_tab: std::sync::Mutex::new(None),
            pending_uninstall: std::sync::Mutex::new(None),
            use_memory: AtomicBool::new(crate::prefs::Prefs::load().use_memory.unwrap_or(true)),
            live_helper: AtomicBool::new(crate::prefs::Prefs::load().live_helper.unwrap_or(true)),
            live_alone: AtomicBool::new({
                let p = crate::prefs::Prefs::load();
                crate::ollama::FREE.store(p.free_model.unwrap_or(false), Ordering::Relaxed);
                p.live_alone.unwrap_or(false)
            }),
            direct_voice: AtomicBool::new(crate::prefs::Prefs::load().direct_voice.unwrap_or(false)),
            translate: AtomicBool::new(crate::prefs::Prefs::load().translate.unwrap_or(true)),
            rest_look: {
                let p = crate::prefs::Prefs::load();
                for (kind, on) in crate::danger::Kind::ALL.into_iter().zip([p.ask_pay, p.ask_delete, p.ask_send]) {
                    kind.set_asks(on.unwrap_or(true));
                }
                AtomicBool::new(crate::prefs::Prefs::load().rest_look.unwrap_or(true))
            },
            eyes: std::sync::atomic::AtomicU8::new(crate::prefs::Prefs::load().eyes.unwrap_or(EYES_AUTO)),
            nemotron: AtomicBool::new(crate::prefs::Prefs::load().nemotron.unwrap_or(false)),
            cohere: AtomicBool::new(crate::prefs::Prefs::load().cohere.unwrap_or(false)),
            desktop_percent: std::sync::atomic::AtomicU8::new(crate::prefs::Prefs::load().desktop_percent.unwrap_or(0).min(100)),
            game_percent: std::sync::atomic::AtomicU8::new(crate::prefs::Prefs::load().game_percent.unwrap_or(0).min(100)),
            hears: std::sync::atomic::AtomicU8::new(Language::choice(&crate::prefs::Prefs::load().hear_language.unwrap_or(language.code().into()))),
            replies: std::sync::atomic::AtomicU8::new({
                let p = crate::prefs::Prefs::load();
                crate::borderless::ON.store(p.game_bar.unwrap_or(true), Ordering::Relaxed);
                Language::choice(&p.reply_language.unwrap_or(language.code().into()))
            }),
            last_goal: std::sync::Mutex::new((0, String::new())),
            talk: std::sync::Mutex::new(VecDeque::new()),
            lesson_gen: std::sync::atomic::AtomicU64::new(0),
            status_cache_gen: std::sync::atomic::AtomicU64::new(1),
            programs_cache: std::sync::Mutex::new(None),
            disk_cache: std::sync::Mutex::new(None),
            voice_join: std::sync::Mutex::new(VoiceJoin::default()),
        })
    }

    /// Said before a recording is written down: whether the user went on talking after it.
    pub fn more_follows(&self, cut: bool) {
        self.voice_join.lock().unwrap().cut = cut;
    }

    /// Runs what was held once nobody speaks any more and no rest came.
    pub(super) async fn run_when_silent(self: Arc<Self>, seq: u64) {
        let mut quiet = 0;
        while quiet < 16 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            quiet = if self.vad_hearing_flag.load(Ordering::Relaxed) { 0 } else { quiet + 1 };
        }
        let text = {
            let mut vj = self.voice_join.lock().unwrap();
            if vj.seq != seq {
                return;
            }
            vj.pending.take()
        };
        if let Some((text, _)) = text {
            self.start_task(text, None).await;
        }
    }

    /// Starts a spoken command, first waiting for the rest of it when it is clearly unfinished
    /// ("search for" ... "Minecraft").
    pub async fn start_voice_command(self: &Arc<Self>, text: String) {
        let (decision, seq, cut) = {
            let mut vj = self.voice_join.lock().unwrap();
            let cut = std::mem::take(&mut vj.cut);
            let fresh = |v: Option<(String, Instant)>| {
                v.filter(|(_, at)| at.elapsed() <= VOICE_JOIN_WINDOW)
                    .map(|(t, _)| t)
            };
            let previous = fresh(vj.previous.take());
            let pending = vj.pending.take().filter(|(_, until)| Instant::now() <= *until).map(|(t, _)| t);
            let mut d = crate::intent::join_voice(pending.as_deref(), previous.as_deref(), &text);
            if let (true, VoiceDecision::Run(t)) = (cut, &d) {
                d = VoiceDecision::Hold(t.clone());
            }
            match &d {
                VoiceDecision::Run(t) => vj.previous = Some((t.clone(), Instant::now())),
                // The rest of a speech that was cut can be just as long
                VoiceDecision::Hold(t) => vj.pending = Some((t.clone(), Instant::now() + if cut { Duration::from_secs(60) } else { VOICE_JOIN_WINDOW })),
            }
            vj.seq += 1;
            (d, vj.seq, cut)
        };
        let held = match decision {
            VoiceDecision::Run(full) => {
                if full != text.trim() {
                    self.push_log("info", format!("🧩 تم دمج الأمر الصوتي: {full}"))
                        .await;
                }
                self.start_task(full, None).await;
                return;
            }
            VoiceDecision::Hold(t) => t,
        };
        if cut {
            self.push_log("info", format!("⏳ كلامك طويل، أنتظر باقيه: {held}")).await;
            tokio::spawn(self.clone().run_when_silent(seq));
            return;
        }
        self.push_log("info", format!("⏳ الأمر ناقص، أنتظر تكملته: {held}"))
            .await;
        let st = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(VOICE_JOIN_WINDOW).await;
            // Still speaking, or something newer was heard: this fragment is handled elsewhere
            if st.vad_hearing_flag.load(Ordering::Relaxed) || st.recording_flag.load(Ordering::Relaxed)
            {
                return;
            }
            {
                let mut vj = st.voice_join.lock().unwrap();
                if vj.seq != seq || vj.pending.take().is_none() {
                    return;
                }
            }
            let lang = st.language().await;
            let ask = match lang {
                Language::Ar => format!("ما وصلني باقي الأمر بعد «{held}». أعد الأمر كاملاً."),
                Language::En => format!("I only heard \"{held}\". Please say the full command."),
            };
            st.push_log("warn", ask.clone()).await;
            st.present_reply(&ask, lang).await;
        });
    }

    pub fn forget_voice_fragments(&self) {
        let mut vj = self.voice_join.lock().unwrap();
        vj.pending = None;
        vj.previous = None;
    }

    pub async fn push_log(&self, level: &str, message: impl Into<String>) {
        let msg = message.into();
        tracing::info!("[{level}] {msg}");
        if level == "step" || msg.starts_with("🎯") || msg.contains("المقصود رقم") {
            note_did(msg.split_once(": ").map_or(msg.as_str(), |m| m.1));
        }
        self.file_log.log(&level.to_ascii_uppercase(), &msg);
        let mut guard = self.inner.write().await;
        if guard.logs.len() >= 60 {
            guard.logs.pop_front();
        }
        guard.logs.push_back(LogEntry {
            time: crate::logger::now_hms(),
            level: level.to_string(),
            message: msg,
        });
    }

    pub async fn language(&self) -> Language {
        self.inner.read().await.language
    }

    pub async fn set_language(&self, lang: Language) {
        {
            let mut guard = self.inner.write().await;
            guard.language = lang;
        }
        self.hears.store(Language::choice(lang.code()), Ordering::Relaxed);
        self.replies.store(Language::choice(lang.code()), Ordering::Relaxed);
        let msg = match lang {
            Language::Ar => "تم تحويل اللغة إلى العربية (استماع + ردود)",
            Language::En => "Switched language to English (listen + replies)",
        };
        self.push_log("info", format!("🌐 {msg}")).await;
        self.overlay.show_message("SkyRust", msg, lang.is_rtl(), 3000);
    }

    /// "both", "ar" or "en".
    pub fn hear_language(&self) -> &'static str {
        Language::choice_name(self.hears.load(Ordering::Relaxed))
    }

    /// Whisper finds out by itself which of several languages it hears.
    pub fn whisper_language(&self) -> &'static str {
        match self.hear_language() {
            "both" => "auto",
            one => one,
        }
    }

    pub async fn set_hear_language(self: &Arc<Self>, who: &str) {
        let c = Language::choice(who);
        self.hears.store(c, Ordering::Relaxed);
        crate::prefs::update(|p| p.hear_language = Some(Language::choice_name(c).into()));
        self.push_log("info", ["👂 أسمع عربي وإنجليزي مع بعض.", "👂 أسمع عربي فقط.", "👂 أسمع إنجليزي فقط."][c as usize]).await;
        self.follow_ears().await;
    }

    pub async fn set_reply_language(&self, who: &str) {
        let c = Language::choice(who);
        self.replies.store(c, Ordering::Relaxed);
        crate::prefs::update(|p| p.reply_language = Some(Language::choice_name(c).into()));
        if c > 0 {
            self.inner.write().await.language = if c == 1 { Language::Ar } else { Language::En };
        }
        self.push_log("info", ["💬 أرد بنفس اللغة اللي تكلمني فيها.", "💬 أرد بالعربي فقط.", "💬 أرد بالإنجليزي فقط."][c as usize]).await;
    }

    /// With both chosen, the answer comes in the language that was just spoken.
    pub(super) async fn follow_language(&self, said: &str) {
        if self.replies.load(Ordering::Relaxed) == 0 {
            if let Some(l) = crate::ollama::script_of(said) {
                self.inner.write().await.language = l;
            }
        }
    }

    /// Something the user wrote into the memory. "When I say X, press Y" becomes a lesson that is carried out.
    pub async fn write_memory(&self, text: String) -> Option<MemoryItem> {
        let text = text.trim().to_string();
        if let Some((on, how)) = crate::learn::parse_lesson(&text, "").filter(|l| crate::intent::parse_combo(&l.1).is_some()) {
            let mut m = self.memory.write().await;
            m.teach(&on, &how);
            return m.items().last().cloned();
        }
        self.add_memory(text).await
    }

    /// Moves its own pointer when the user chose that, never the user's.
    pub(super) fn hand(&self) -> InputController {
        InputController::with_cursor(self.ai_cursor.clone(), self.ai_cursor.is_enabled())
    }

    pub async fn present_reply(&self, text: &str, lang: Language) {
        if let Some(e) = crate::voice::trouble() {
            self.push_log("warn", format!("🔇 آخر رد ما انقرأ بالصوت: {e}")).await;
        }
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        self.overlay
            .show_message("SkyRust", clean, lang.is_rtl(), reading_ms(clean, self.config.overlay_duration_ms));
        if self.tts_flag.load(Ordering::Relaxed) {
            let (voice, llama_model) = {
                let guard = self.inner.read().await;
                (guard.llama_voice.clone(), guard.llama_model.clone())
            };
            let use_llama = self.llama_mode_flag.load(Ordering::Relaxed)
                && active_llama_tts_supported(&llama_model);
            if !self.tts.finish(clean) {
                self.tts.speak_with_engine(clean, lang, use_llama, &voice);
            }
        }
    }

    /// The next answer is shown and spoken while the model writes it.
    pub(super) fn reply_aloud(self: &Arc<Self>) {
        // The live model has its own way, and in a long command the questions come at the end
        if self.llama_mode_flag.load(Ordering::Relaxed) || asks_later(self) {
            crate::voice::watch(None);
            return;
        }
        let speaks = self.tts_flag.load(Ordering::Relaxed);
        let st = self.clone();
        crate::voice::watch(Some(crate::voice::Aloud::new(speaks.then(|| self.tts.clone()), move |text| {
            let rtl = crate::ollama::script_of(text) == Some(Language::Ar);
            st.overlay.show_message("SkyRust", text, rtl, 8000);
            if let Ok(mut inner) = st.inner.try_write() {
                inner.last_reply = text.to_string();
            }
        })));
    }

    pub async fn speak_if_enabled(&self, text: &str) {
        let lang = self.language().await;
        if self.tts_flag.load(Ordering::Relaxed) && !text.trim().is_empty() {
            let (voice, llama_model) = {
                let guard = self.inner.read().await;
                (guard.llama_voice.clone(), guard.llama_model.clone())
            };
            let use_llama = self.llama_mode_flag.load(Ordering::Relaxed)
                && active_llama_tts_supported(&llama_model);
            self.tts.speak_with_engine(text, lang, use_llama, &voice);
        }
    }

    pub async fn set_llama_voice(&self, voice: &str) -> &'static str {
        let v = normalize_llama_voice(voice);
        let (lang, llama_model) = {
            let mut guard = self.inner.write().await;
            guard.llama_voice = v.to_string();
            (guard.language, guard.llama_model.clone())
        };
        let label = if v == "female" { "أنثى" } else { "ذكر" };
        self.push_log("info", format!("🎙️ تم تغيير صوت LFM3-Omni إلى: {label}"))
            .await;
        if self.llama_mode_flag.load(Ordering::Relaxed)
            && self.tts_flag.load(Ordering::Relaxed)
            && active_llama_tts_supported(&llama_model)
        {
            let sample = match lang {
                Language::Ar => "مرحباً، هذا صوتي الجديد.",
                Language::En => "Hello, this is my new voice.",
            };
            self.tts.speak_with_engine(sample, lang, true, v);
        }
        v
    }

    pub async fn emergency_stop(&self, reason: &str) {
        self.tts.interrupt();
        self.stop_flag.store(true, Ordering::SeqCst);
        self.task_gen.fetch_add(1, Ordering::SeqCst);
        self.running_flag.store(false, Ordering::SeqCst);
        // Everything that was still to come goes too: the queue, steps waiting for "continue", open questions
        self.forget_voice_fragments();
        WAITING.lock().unwrap().take();
        self.pending_pick.lock().unwrap().take();
        self.pending_uninstall.lock().unwrap().take();
        MEANT.lock().unwrap().take();
        if cancel_power() {
            self.push_log("warn", "⏰ وقفت كل شي، ومعه الإطفاء المجدول. إذا تبيه قله من جديد.").await;
        }
        crate::danger::forget();
        LATER.lock().unwrap().clear();
        CURRENT.lock().unwrap().take();
        self.inner.write().await.task_queue.clear();
        let lang = self.language().await;
        note_did(&format!("you stopped, because of this: {reason}"));
        let msg = format!("🛑 إيقاف فوري: {reason}");
        self.push_log("warn", msg.clone()).await;
        self.overlay
            .show_message("SkyRust", &msg, lang.is_rtl(), 2800);
    }

    /// Whether "yes" or "no" would be an answer right now.
    pub fn is_asking(&self) -> bool {
        self.pending_pick.lock().unwrap().as_ref().is_some_and(|p| p.asked.elapsed() < PICK_WAIT)
            || self.pending_uninstall.lock().unwrap().as_ref().is_some_and(|p| p.0.elapsed() < PICK_WAIT)
            || MEANT.lock().unwrap().as_ref().is_some_and(|p| p.0.elapsed() < PICK_WAIT)
            || self.asks_how()
            || self.asks_danger()
    }

    /// Whether to pay, delete or send is asked right now.
    pub fn asks_danger(&self) -> bool {
        crate::danger::is_open() || CURRENT.lock().unwrap().as_ref().is_some_and(|c| matches!(c.trouble, Trouble::Danger(_)) && c.asked.elapsed() < PICK_WAIT)
    }

    /// A job of a long command did not work and the user was just asked what to do about it.
    pub(super) fn asks_how(&self) -> bool {
        CURRENT.lock().unwrap().as_ref().is_some_and(|c| matches!(c.trouble, Trouble::Wrong(_)) && c.asked.elapsed() < PICK_WAIT)
    }

    /// Whether this text answers the question that is open right now.
    pub fn is_answer(&self, text: &str) -> bool {
        let picks = self.pending_pick.lock().unwrap().as_ref().is_some_and(|p| p.asked.elapsed() < PICK_WAIT && p.reply(text).is_some());
        if self.asks_danger() {
            return crate::danger::yes_or_no(text).is_some() && !crate::voice::is_echo(text);
        }
        picks || (self.is_asking() && crate::intent::yes_or_no(text).is_some()) || (self.asks_how() && again_or_leave(text).is_some())
    }

    pub(super) fn note_click(&self, goal: &str) {
        if let Some(want) = crate::target::wanted(goal) {
            let page = crate::choices::page_key(&foreground_title());
            self.name_it(&want);
            *self.last_click.lock().unwrap() = Some(LastClick { at: Instant::now(), page, want });
        }
    }

    pub(super) fn name_it(&self, what: &str) {
        *self.focus.lock().unwrap() = Some((Instant::now(), what.to_string()));
    }

    /// "Press it" -> "click the dislike button", when something was named shortly before.
    pub(super) fn resolve_it(&self, goal: &str) -> Option<String> {
        use crate::page::It;
        let it = crate::page::refers(goal)?;
        let (at, what) = self.focus.lock().unwrap().clone()?;
        let link = ["link", "url", "رابط"].iter().any(|l| what.to_lowercase().contains(l));
        let fresh = Duration::from_secs(if it == It::Open { 90 } else { 180 });
        (at.elapsed() < fresh).then_some(())?;
        match it {
            It::Copy => link.then(|| "copy the link".to_string()),
            It::Mark => Some(format!("where is {what}")),
            _ => Some(format!("click {what}")),
        }
    }

    /// A command with several steps, a repeated one or a game is running.
    pub fn long_task_running(&self) -> bool {
        self.running_flag.load(Ordering::Relaxed)
            && self.long_gen.load(Ordering::SeqCst) == self.task_gen.load(Ordering::SeqCst)
    }

    /// Something was heard during a long task: only a clear order may end it.
    pub async fn hear_during_long_task(self: &Arc<Self>, text: String) {
        let text = text.trim().to_string();
        if crate::intent::stops_long_task(&text) {
            self.push_log("user", format!("🗣️ {text}")).await;
            self.emergency_stop(&format!("أمر صوتي: {text}")).await;
        } else if let Some(h) = crate::mend::hint(&text).filter(|_| crate::input::mouse_is_captured() && PLAYED.lock().unwrap().as_ref().is_some_and(|p| p.0.elapsed() < Duration::from_secs(20))) {
            // Help for the one who plays, no command that ends the game
            self.push_log("user", format!("🗣️ {text}")).await;
            self.push_log("info", format!("🎮 تلميح منك: {}", h.keys.join("+"))).await;
            *HINT.lock().unwrap() = Some(h);
        } else if crate::intent::looks_like_command(&text) {
            self.push_log("user", format!("🗣️ {text}")).await;
            self.start_voice_command(text).await;
        } else if !text.is_empty() {
            self.push_log("info", format!("👂 سمعت «{text}» وكملت المهمة. قل «وقف» إذا تبي توقفها.")).await;
        }
    }

    /// A sound was heard: the assistant stops talking and listens. A cough or the video itself used to end the
    /// task as well; now only words do, a new command or "stop".
    pub fn barge_in(&self) {
        self.tts.hold();
    }

    /// Off: ready commands run at once. On: the model alone decides, with the mouse and the keyboard.
    pub async fn set_free(&self, on: bool) {
        crate::ollama::FREE.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.free_model = Some(on));
        let msg = if on { "🧪 قائمة الأوامر مطفية: الموديل يفكر ويتحكم لحاله." } else { "📋 قائمة الأوامر شغالة." };
        self.push_log("info", msg).await;
    }

    pub async fn set_ask_danger(&self, kind: crate::danger::Kind, on: bool) {
        use crate::danger::Kind;
        kind.set_asks(on);
        crate::prefs::update(|p| {
            *match kind {
                Kind::Pay => &mut p.ask_pay,
                Kind::Delete => &mut p.ask_delete,
                Kind::Send => &mut p.ask_send,
            } = Some(on)
        });
        let what = match kind {
            Kind::Pay => "الدفع",
            Kind::Delete => "الحذف",
            Kind::Send => "الإرسال",
        };
        let msg = if on { format!("✋ أسألك قبل {what}.") } else { format!("⚠️ ما عاد أسألك قبل {what}.") };
        self.push_log("info", msg).await;
    }

    pub async fn set_rest_look(&self, on: bool) {
        self.rest_look.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.rest_look = Some(on));
        let msg = if on { "👁️ أحلل الشاشة وأنت ساكت، فتكون جاهزة قبل أمرك." } else { "👁️ ما أحلل الشاشة إلا لما تبدأ تتكلم." };
        self.push_log("info", msg).await;
    }

    pub async fn set_translate(&self, on: bool) {
        self.translate.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.translate = Some(on));
        let msg = if on { "🌐 كلامك العربي يتترجم للإنجليزي قبل ما يوصل للموديل." } else { "🌐 الترجمة مطفية: الموديل يوصله كلامك بالعربي." };
        self.push_log("info", msg).await;
    }

    pub async fn cycle_mode(self: &Arc<Self>) -> AgentMode {
        let (new_mode, lang, active_model) = {
            let mut guard = self.inner.write().await;
            guard.mode = guard.mode.next();
            self.apply_mode_model(&mut guard);
            guard.latest_jpeg.clear();
            (guard.mode, guard.language, guard.model.clone())
        };
        self.spawn_auto_unload(active_model);
        let label = new_mode.label_ar();
        let text = format!("تم التبديل إلى {label}");
        self.push_log("info", text.clone()).await;
        self.overlay
            .show_message("SkyRust", &text, lang.is_rtl(), 2500);
        self.speak_if_enabled(&text).await;
        new_mode
    }

    pub async fn set_mode(self: &Arc<Self>, mode: AgentMode) {
        let active_model = {
            let mut guard = self.inner.write().await;
            guard.mode = mode;
            self.apply_mode_model(&mut guard);
            guard.latest_jpeg.clear();
            guard.model.clone()
        };
        self.spawn_auto_unload(active_model.clone());
        self.push_log(
            "info",
            format!("الوضع الحالي: {} (الموديل: {active_model})", mode.label_ar()),
        )
        .await;
    }

    pub(super) fn spawn_auto_unload(self: &Arc<Self>, keep_model: String) {
        let st = self.clone();
        tokio::spawn(async move {
            if let Ok(n) = st.ollama.unload_all_except(Some(&keep_model)).await {
                if n > 0 {
                    st.push_log("info", format!("🧹 تم تفريغ {n} موديل غير مستخدم لتوفير VRAM والرام."))
                        .await;
                    st.refresh_health().await;
                }
            }
        });
    }

    pub async fn unload_all_models(&self) -> usize {
        let n = self.ollama.unload_all_except(None).await.unwrap_or(0);
        self.refresh_health().await;
        self.push_log(
            "info",
            format!("🧹 تم تفريغ جميع الموديلات من كرت الشاشة والرام ({n})."),
        )
        .await;
        n
    }

    pub async fn add_memory(&self, text: String) -> Option<MemoryItem> {
        let item = self.memory.write().await.add(text);
        if let Some(ref it) = item {
            self.push_log("info", format!("🧠 تم الحفظ في الذاكرة: {}", it.text))
                .await;
        }
        item
    }

    pub async fn set_use_memory(&self, on: bool) {
        self.use_memory.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.use_memory = Some(on));
        self.push_log("info", if on { "🧠 الذاكرة شغالة." } else { "🧠 الذاكرة موقوفة مؤقتًا، وكل شي فيها محفوظ." }).await;
    }

    pub async fn set_supertonic(&self, on: bool) {
        crate::prefs::update(|p| p.supertonic = Some(on));
        self.push_log("info", if on { "🔊 الرد بصوت Supertonic. يجهز خلال ثواني." } else { "🔊 رجع الرد بالصوت العادي." }).await;
        self.follow_voice().await;
    }

    pub fn invalidate_status_cache(&self) {
        self.status_cache_gen.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn cached_programs_status(&self) -> (String, bool, Vec<(isize, String)>) {
        let gen = self.status_cache_gen.load(Ordering::Relaxed);
        {
            let guard = self.programs_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((at, cgen, ref only, gone, ref list)) = *guard {
                if cgen == gen && at.elapsed() < PROGRAMS_CACHE_TTL {
                    return (only.clone(), gone, list.clone());
                }
            }
        }
        let all = crate::uia::programs();
        let (only_name, only_gone) = crate::only::status_from(&all);
        let only_short = if only_name.is_empty() {
            String::new()
        } else {
            short_title(&only_name)
        };
        let list = named_once(all);
        *self.programs_cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((
            Instant::now(),
            gen,
            only_short.clone(),
            only_gone,
            list.clone(),
        ));
        (only_short, only_gone, list)
    }

    pub(super) fn cached_disk_status(&self) -> DiskModelsSnapshot {
        let gen = self.status_cache_gen.load(Ordering::Relaxed);
        {
            let guard = self.disk_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((at, cgen, ref snap)) = *guard {
                if cgen == gen && at.elapsed() < DISK_CACHE_TTL {
                    return snap.clone();
                }
            }
        }
        let llama_models = list_llama_omni_models();
        let snap = DiskModelsSnapshot {
            nemotron_ready: crate::nemotron::installed(),
            cohere_ready: crate::cohere::installed(),
            supertonic_ready: crate::supertonic::installed(),
            llama_installed: !llama_models.is_empty(),
            llama_models,
        };
        *self.disk_cache.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((Instant::now(), gen, snap.clone()));
        snap
    }

    /// Supertonic runs only while it is chosen. A live model speaks itself, so it does not start with one.
    pub async fn follow_voice(&self) {
        self.invalidate_status_cache();
        let on = crate::prefs::Prefs::load().supertonic.unwrap_or(false) && crate::supertonic::installed();
        crate::supertonic::choose(on);
        let itself = self.llama_mode_flag.load(Ordering::Relaxed) && active_llama_tts_supported(&self.inner.read().await.llama_model);
        if itself {
            // Should it fail to speak, they are started for that one reply
            let _ = tokio::task::spawn_blocking(|| (crate::supertonic::stop(), crate::voice::stop_piper())).await;
            return;
        }
        if !on {
            let _ = tokio::task::spawn_blocking(crate::supertonic::stop).await;
            // Piper speaks Arabic then; it is loaded before the first reply
            let arabic = self.replies.load(Ordering::Relaxed) != Language::choice("en");
            if arabic && self.tts_flag.load(Ordering::Relaxed) && check_piper_ready(&self.config.piper_bin, &self.config.piper_model) {
                let (bin, model) = (self.config.piper_bin.clone(), self.config.piper_model.clone());
                let _ = tokio::task::spawn_blocking(move || crate::voice::start_piper(&bin, &model)).await;
            }
        } else if self.tts_flag.load(Ordering::Relaxed) {
            match tokio::task::spawn_blocking(crate::supertonic::start).await.unwrap_or_else(|e| Err(e.into())) {
                Ok(()) => {
                    let _ = tokio::task::spawn_blocking(crate::voice::stop_piper).await;
                    self.push_log("info", "🔊 صوت Supertonic جاهز.").await;
                }
                Err(e) => self.push_log("warn", format!("Supertonic ما اشتغل، يبقى الصوت العادي: {e}")).await,
            }
        }
    }

    /// Nemotron runs only while it is chosen and English is spoken: it takes 700 MB of memory.
    pub async fn follow_ears(&self) {
        self.invalidate_status_cache();
        // A live model that hears the user directly needs neither of them
        let live = self.llama_mode_flag.load(Ordering::Relaxed) && self.direct_voice.load(Ordering::Relaxed);
        if live && crate::llama_rt::hears(&self.inner.read().await.llama_model) {
            let _ = tokio::task::spawn_blocking(|| (crate::nemotron::stop(), crate::cohere::stop())).await;
            return;
        }
        if self.cohere.load(Ordering::Relaxed) {
            let _ = tokio::task::spawn_blocking(crate::nemotron::stop).await;
            match tokio::task::spawn_blocking(crate::cohere::start).await.unwrap_or_else(|e| Err(e.into())) {
                Ok(()) => self.push_log("info", "👂 Cohere جاهز ويسمعك.").await,
                Err(e) => self.push_log("warn", format!("Cohere ما اشتغل، يبقى Whisper: {e}")).await,
            }
            return;
        }
        let _ = tokio::task::spawn_blocking(crate::cohere::stop).await;
        if self.nemotron.load(Ordering::Relaxed) && self.hear_language() == "en" {
            if let Err(e) = tokio::task::spawn_blocking(crate::nemotron::start).await.unwrap_or_else(|e| Err(e.into())) {
                self.push_log("warn", format!("Nemotron ما اشتغل، يبقى Whisper: {e}")).await;
            }
        } else {
            let _ = tokio::task::spawn_blocking(crate::nemotron::stop).await;
        }
    }

    /// "whisper", "nemotron" (English only) or "cohere".
    pub async fn set_ears(&self, who: &str) {
        let (nemotron, cohere) = (who == "nemotron", who == "cohere");
        self.nemotron.store(nemotron, Ordering::Relaxed);
        self.cohere.store(cohere, Ordering::Relaxed);
        crate::prefs::update(|p| {
            p.nemotron = Some(nemotron);
            p.cohere = Some(cohere);
        });
        self.push_log("info", if cohere { "👂 يسمعك Cohere. يجهز خلال ثواني." } else if nemotron { "👂 الإنجليزي يسمعه Nemotron." } else { "👂 يسمعك Whisper." }).await;
        self.follow_ears().await;
    }

    pub async fn set_eyes(self: &Arc<Self>, eyes: u8) {
        let eyes = eyes.min(EYES_PICTURE);
        self.eyes.store(eyes, Ordering::Relaxed);
        crate::prefs::update(|p| p.eyes = Some(eyes));
        let msg = ["👁️ قراءة الشاشة: تلقائي.", "👁️ قراءة الشاشة: أسماء الأزرار من ويندوز فقط.", "👁️ قراءة الشاشة: الموديل يشوف الصورة بنفسه."][eyes as usize];
        self.push_log("info", msg).await;
    }

    /// The names of what is on the screen are read while the command is still being understood.
    pub fn look_ahead(&self) {
        if self.eyes.load(Ordering::Relaxed) != EYES_PICTURE && !crate::input::mouse_is_captured() {
            crate::uia::read_ahead();
        }
    }

    /// Hearing directly means acting too: the normal model takes no sound.
    pub async fn set_direct_voice(self: &Arc<Self>, on: bool) -> anyhow::Result<()> {
        self.direct_voice.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.direct_voice = Some(on));
        let msg = if on { "🎙️ صوت مباشر: الموديل يسمعك بدون تحويل لنص." } else { "🎙️ رجعت أكتب الكلام أول وبعدها أنفذ." };
        self.push_log("info", msg).await;
        if self.llama_mode_flag.load(Ordering::Relaxed) {
            let model = self.inner.read().await.llama_model.clone();
            self.set_llama_model(model).await?;
        }
        Ok(())
    }

    /// Restarts a running live model in its new role; Ollama's model leaves the card with it.
    pub async fn set_live_alone(self: &Arc<Self>, on: bool) -> anyhow::Result<()> {
        self.live_alone.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.live_alone = Some(on));
        let msg = if on { "⚡ موديل البث يشتغل لحاله: يسمع ويفهم وينفذ." } else { "⚡ موديل البث يسمع، والموديل العادي يفهم وينفذ." };
        self.push_log("info", msg).await;
        if self.llama_mode_flag.load(Ordering::Relaxed) {
            let model = self.inner.read().await.llama_model.clone();
            self.set_llama_model(model).await?;
        }
        Ok(())
    }

    /// Without its helper the live model also finds the places on the screen itself.
    pub async fn set_live_helper(self: &Arc<Self>, on: bool) {
        let before = live_eyes(self).await;
        self.live_helper.store(on, Ordering::Relaxed);
        crate::prefs::update(|p| p.live_helper = Some(on));
        self.push_log("info", if on { "👁️ LFM3-VL يحدد أماكن الضغط لموديل البث." } else { "⚡ LFM3-Omni لحاله، وLFM3-VL ما يشتغل معه." }).await;
        if on {
            wake_live_eyes(self);
        } else if let Some(eyes) = before {
            let _ = self.ollama.unload_model(&eyes).await;
        }
        self.refresh_health().await;
    }

    /// The voice and the ears that the live model replaces are put away, and come back when it stops.
    fn follow_live(self: &Arc<Self>) {
        let st = self.clone();
        tokio::spawn(async move { tokio::join!(st.follow_ears(), st.follow_voice()) });
    }

    /// The live model does the looking and clicking itself.
    pub(super) fn live_acts(&self) -> bool {
        self.llama_mode_flag.load(Ordering::Relaxed) && !self.live_listens.load(Ordering::Relaxed)
    }

    /// Both models share the graphics card: with 4096 tokens there is room left for a playing video.
    pub(super) fn ctx_beside_live(&self, kv: u32) -> u32 {
        let beside = self.llama_mode_flag.load(Ordering::Relaxed) && self.live_listens.load(Ordering::Relaxed);
        if beside { if kv == 0 { 4096 } else { kv.min(4096) } } else { kv }
    }

    /// Small live models hear better than Whisper but understood only half of 101 test requests,
    /// qwen3-vl 4b 92. With a normal model installed the live one is its ear. Returns its context size.
    pub(super) async fn choose_live_role(&self, live_model: &str, kv: u32) -> u32 {
        let g = self.inner.read().await;
        let helper = g.available_models.contains(&g.model) && g.model.starts_with("qwen3-vl");
        let acts = self.live_alone.load(Ordering::Relaxed) || self.direct_voice.load(Ordering::Relaxed);
        let listens = helper && live_model.starts_with("lfm3") && !acts;
        self.live_listens.store(listens, Ordering::Relaxed);
        crate::llama_rt::LISTENS_ONLY.store(listens, Ordering::Relaxed);
        if listens { 2048 } else { kv }
    }

    /// What the model should know from the memory for this command.
    pub(super) async fn recall(&self, goal: &str, mode: AgentMode) -> String {
        if !self.use_memory.load(Ordering::Relaxed) {
            return String::new();
        }
        self.memory.read().await.format_for_prompt(goal, mode == AgentMode::Game)
    }

    /// Removes a model from the disk; "live:<id>" names a live one.
    pub async fn delete_model(self: &Arc<Self>, model: String) -> anyhow::Result<()> {
        if let Some(id) = model.strip_prefix("live:") {
            if self.llama_mode_flag.load(Ordering::Relaxed) {
                self.set_llama_mode(false).await?;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            crate::llama_rt::delete_live_model(id)?;
        } else {
            self.ollama.delete_model(&model).await?;
        }
        self.push_log("info", format!("🗑️ انحذف الموديل من الجهاز: {model}")).await;
        self.refresh_health().await;
        Ok(())
    }

    pub async fn delete_memory(&self, id: u64) -> bool {
        let ok = self.memory.write().await.remove(id);
        if ok {
            self.push_log("info", "تم حذف عنصر من الذاكرة.").await;
        }
        ok
    }

    pub async fn clear_memories(&self) {
        self.memory.write().await.clear();
        self.push_log("info", "تم مسح الذاكرة الدائمة.").await;
    }

    pub async fn enqueue_task(self: &Arc<Self>, text: String, mode_override: Option<AgentMode>) {
        let clean = text.trim().to_string();
        if clean.is_empty() {
            return;
        }
        let answers = crate::danger::is_open() && crate::danger::yes_or_no(&clean).is_some();
        if answers || !self.running_flag.load(Ordering::Relaxed) {
            self.start_task(clean, mode_override).await;
            return;
        }
        let mode = match mode_override {
            Some(m) => m,
            None => self.inner.read().await.mode,
        };
        let id = self.next_queue_id.fetch_add(1, Ordering::SeqCst);
        {
            let mut guard = self.inner.write().await;
            guard.task_queue.push_back(QueuedTask {
                id,
                text: clean.clone(),
                mode,
            });
        }
        self.push_log("info", format!("📋 أُضيفت المهمة للطابور: {clean}"))
            .await;
    }

    pub async fn remove_queued_task(&self, id: u64) {
        let mut guard = self.inner.write().await;
        guard.task_queue.retain(|t| t.id != id);
    }

    pub async fn clear_queue(&self) {
        let mut guard = self.inner.write().await;
        guard.task_queue.clear();
        drop(guard);
        self.push_log("info", "تم مسح طابور المهام.").await;
    }

    pub(super) fn apply_mode_model(&self, guard: &mut InnerState) {
        if guard.user_override_model {
            return;
        }
        let preferred = match guard.mode {
            AgentMode::Game => &guard.game_model,
            AgentMode::Desktop | AgentMode::Ask => &guard.desktop_model,
        };
        if guard.available_models.is_empty()
            || guard.available_models.iter().any(|m| m == preferred)
        {
            guard.model = preferred.clone();
        } else if let Some(m) = guard.available_models.iter().find(|m| sees_images(m)) {
            // The chosen model is not on this computer: use one that is
            guard.model = m.clone();
        }
    }

    /// Chooses the model of one mode ("desktop" or "game") and remembers it.
    pub async fn assign_model(self: &Arc<Self>, model: String, role: &str) {
        let is_game = role == "game";
        let active = {
            let mut guard = self.inner.write().await;
            if is_game {
                guard.game_model = model.clone();
            } else {
                guard.desktop_model = model.clone();
            }
            guard.user_override_model = false;
            self.apply_mode_model(&mut guard);
            guard.model.clone()
        };
        crate::prefs::update(|p| {
            let slot = if is_game { &mut p.game_model } else { &mut p.model };
            *slot = Some(model.clone());
        });
        if self.llama_mode_flag.load(Ordering::Relaxed) {
            let _ = self.set_llama_mode(false).await;
        }
        self.spawn_auto_unload(active);
        let place = if is_game { "الألعاب" } else { "سطح المكتب" };
        self.push_log("info", format!("موديل {place}: {model}")).await;
    }

    /// The mode buttons of the window: the best measured model and settings for that kind of work.
    /// Whatever the user changes afterwards stays until the button is pressed again.
    pub async fn apply_preset(self: &Arc<Self>, mode: AgentMode) {
        let game = match mode {
            AgentMode::Game => true,
            AgentMode::Desktop => false,
            AgentMode::Ask => return,
        };
        // Trees broken in 45 s of the 3D test world: 4b 3-4, 2b 2-3, LFM3 live 0-1
        let role = if game { "game" } else { "desktop" };
        let wanted = [auto::MODEL, auto::SMALL_MODEL];
        let model = {
            let g = self.inner.read().await;
            wanted.iter().find(|m| g.available_models.iter().any(|a| a == *m)).map(|m| m.to_string())
        };
        match model {
            Some(m) => self.assign_model(m, role).await,
            None => {
                self.push_log("warn", format!("الأفضل لهذا الوضع موديل {}، تقدر تحمله من صفحة الموديلات.", wanted[0])).await;
            }
        }
        self.auto_picture().await;
    }

    /// Size of the pictures, speed and room for the model, as we suggest them.
    pub(super) async fn auto_picture(self: &Arc<Self>) {
        self.set_picture_percent(auto::DESKTOP_PERCENT, false).await;
        self.set_picture_percent(auto::GAME_PERCENT, true).await;
        self.set_fps(auto::FPS, Some(auto::FRAMES)).await;
        let _ = self.set_kv_cache(auto::KV_CACHE).await;
        crate::prefs::update(|p| {
            (p.target_fps, p.frames_per_step, p.kv_cache_tokens) = (Some(auto::FPS), Some(auto::FRAMES), Some(auto::KV_CACHE));
        });
    }

    /// The "automatic settings" button. What is not on this PC yet is chosen once it is downloaded.
    pub async fn auto_settings(self: &Arc<Self>) {
        self.auto_picture().await;
        self.set_hear_language("en").await;
        self.set_reply_language("en").await;
        self.set_translate(true).await;
        self.tts_flag.store(true, Ordering::Relaxed);
        crate::prefs::update(|p| p.enable_tts = Some(true));
        if crate::nemotron::installed() {
            self.set_ears("nemotron").await;
        }
        if crate::supertonic::installed() {
            self.set_supertonic(true).await;
        }
        self.push_log("info", "⚙️ تم ضبط الإعدادات التلقائية.").await;
    }

    pub async fn set_cursor_speed(&self, speed: CursorSpeed) {
        {
            let mut guard = self.inner.write().await;
            guard.cursor_speed = speed;
        }
        self.push_log("info", format!("⚡ تم تغيير سرعة حركة الماوس إلى: {speed:?}"))
            .await;
    }

    pub async fn set_fps(&self, target_fps: f32, frames_per_step: Option<usize>) {
        let fps = target_fps.clamp(0.2, 60.0);
        let frames = {
            let mut guard = self.inner.write().await;
            guard.target_fps = fps;
            if let Some(f) = frames_per_step {
                guard.frames_per_step = f.clamp(1, 6);
            }
            guard.frames_per_step
        };
        self.push_log(
            "info",
            format!("🎞️ تم ضبط معدل الإطارات: {fps:.1} FPS ({frames} إطار/قرار)"),
        )
        .await;
    }

    pub async fn set_kv_cache(self: &Arc<Self>, tokens: u32) -> anyhow::Result<u32> {
        let norm = normalize_kv_cache_tokens(tokens);
        let before = std::mem::replace(&mut self.inner.write().await.kv_cache_tokens, norm);
        if norm == 0 {
            self.push_log("info", "🧠 تم تعطيل KV-Cache (سيتم إعادة حساب كل خطوة).")
                .await;
        } else {
            self.push_log(
                "info",
                format!("🧠 تم ضبط حجم KV-Cache إلى {}K توكن/فتحة ({norm} توكن).", norm / 1024),
            )
            .await;
        }

        if self.llama_mode_flag.load(Ordering::Relaxed) {
            self.push_log(
                "info",
                "🔄 جاري إعادة تشغيل llama-server لتطبيق حجم KV-Cache الجديد...",
            )
            .await;
            let llama_model = self.inner.read().await.llama_model.clone();
            {
                let mut mgr = self.llama_mgr.lock().unwrap();
                *mgr = None;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            let live_ctx = self.choose_live_role(&llama_model, norm).await;
            {
                let mut mgr = self.llama_mgr.lock().unwrap();
                *mgr = Some(LlamaServerManager::start(llama_port(), &llama_model, live_ctx)?);
            }
            let ready = self.llama_omni.wait_ready(Duration::from_secs(45)).await;
            if !ready && before < norm {
                self.push_log("warn", format!("⚠️ حجم {}K ما كفى الكرت، أرجع لـ{}K.", norm / 1024, before / 1024)).await;
                return Box::pin(self.set_kv_cache(before)).await;
            }
            if !ready {
                *self.llama_mgr.lock().unwrap() = None;
                self.llama_mode_flag.store(false, Ordering::Relaxed);
                self.refresh_health().await;
                return Err(anyhow::anyhow!(
                    "تعذر إعادة جاهزية llama-server بحجم KV-Cache الجديد."
                ));
            }
            self.refresh_health().await;
            self.push_log("info", "✅ تم تطبيق حجم KV-Cache الجديد على llama-server بنجاح.")
                .await;
        } else if norm > 8192 {
            // Whether it fits is only known once the model is there with it
            let st = self.clone();
            tokio::spawn(async move { st.try_size(norm).await });
        }

        Ok(norm)
    }

    /// Loads the model with the size just chosen and says when the card is too small for it.
    async fn try_size(self: &Arc<Self>, size: u32) {
        let model = self.inner.read().await.model.clone();
        if self.ollama.load(&model, size).await.is_err() {
            return;
        }
        self.refresh_health().await;
        let g = self.inner.read().await;
        if g.kv_cache_tokens != size {
            return; // another one was chosen in the meantime
        }
        let loaded = g.loaded_models.iter().find(|m| m.name == model).cloned();
        drop(g);
        if let Some(m) = loaded.filter(|m| !m.fits()) {
            let gb = |mb: u64| mb as f32 / 1024.0;
            let text = format!("⚠️ حجم {}K أكبر من الكرت: {:.1} من {:.1} جيجا بس صارت عليه، وبيصير الرد أبطأ. اختر حجم أصغر.", size / 1024, gb(m.size_vram_mb), gb(m.size_mb));
            self.push_log("warn", text).await;
        }
    }

    pub async fn set_llama_model(self: &Arc<Self>, model_id: String) -> anyhow::Result<String> {
        let resolved = resolve_llama_model(&model_id)
            .ok_or_else(|| anyhow::anyhow!("موديل البث المباشر المطلوب غير متوفر على الجهاز."))?;
        let new_id = resolved.option.id.clone();
        let new_label = resolved.option.label.clone();
        let kv_tokens = {
            let mut guard = self.inner.write().await;
            guard.llama_model = new_id.clone();
            guard.kv_cache_tokens
        };
        self.push_log("info", format!("⚡ تم اختيار موديل البث المباشر: {new_label}"))
            .await;

        if self.llama_mode_flag.load(Ordering::Relaxed) {
            {
                let mut mgr = self.llama_mgr.lock().unwrap();
                *mgr = None;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _ = self.ollama.unload_all_except(None).await;
            let live_ctx = self.choose_live_role(&new_id, kv_tokens).await;
            {
                let mut mgr = self.llama_mgr.lock().unwrap();
                *mgr = Some(LlamaServerManager::start(
                    llama_port(),
                    &new_id,
                    live_ctx,
                )?);
            }
            let ready = self.llama_omni.wait_ready(Duration::from_secs(45)).await;
            if !ready {
                *self.llama_mgr.lock().unwrap() = None;
                self.llama_mode_flag.store(false, Ordering::Relaxed);
                self.follow_live();
                self.refresh_health().await;
                return Err(anyhow::anyhow!("تعذر تشغيل {new_label} خلال 45 ثانية."));
            }
            wake_live_eyes(self);
            self.follow_live();
            self.refresh_health().await;
            self.push_log("info", format!("✅ أصبح موديل البث المباشر جاهزاً: {new_label}"))
                .await;
        }

        Ok(new_id)
    }

    pub async fn set_model(self: &Arc<Self>, model: String) {
        let clean = model.trim().to_string();
        if clean.is_empty() {
            return;
        }
        {
            let mut guard = self.inner.write().await;
            guard.model = clean.clone();
            guard.user_override_model = true;
        }
        self.spawn_auto_unload(clean.clone());
        self.push_log("info", format!("تم تغيير الموديل إلى: {clean}"))
            .await;
    }

    pub async fn set_resolution(&self, width: u32, height: u32, target: Option<&str>) {
        let w = width.clamp(320, 2560);
        let h = height.clamp(180, 1440);
        let label = {
            let mut guard = self.inner.write().await;
            let is_game = match target {
                Some("game") => true,
                Some("desktop") | Some("ask") => false,
                _ => guard.mode == AgentMode::Game,
            };
            let percent = if is_game { &self.game_percent } else { &self.desktop_percent };
            percent.store(0, Ordering::Relaxed);
            crate::prefs::update(|p| *(if is_game { &mut p.game_percent } else { &mut p.desktop_percent }) = None);
            if is_game {
                guard.game_res = (w, h);
                guard.latest_jpeg.clear();
                "وضع الألعاب"
            } else {
                guard.desktop_res = (w, h);
                guard.latest_jpeg.clear();
                "سطح المكتب"
            }
        };
        self.push_log("info", format!("📐 تم تغيير دقة {label} إلى {w}×{h}"))
            .await;
    }

    /// The picture as a part of the screen: it follows when the user changes the resolution of Windows.
    pub async fn set_picture_percent(&self, percent: u8, game: bool) {
        let percent = percent.clamp(10, 100);
        let which = if game { &self.game_percent } else { &self.desktop_percent };
        which.store(percent, Ordering::Relaxed);
        crate::prefs::update(|p| *(if game { &mut p.game_percent } else { &mut p.desktop_percent }) = Some(percent));
        let size = {
            let mut guard = self.inner.write().await;
            guard.latest_jpeg.clear();
            let (desktop, game_size) = self.picture_sizes((guard.desktop_res, guard.game_res));
            if game { game_size } else { desktop }
        };
        let label = if game { "الألعاب" } else { "سطح المكتب" };
        self.push_log("info", format!("📐 صورة {label}: {percent}% من شاشتك، يعني {}×{}", size.0, size.1)).await;
    }

    /// Sizes of the pictures for the desktop and for games on the screen as it is now.
    pub(super) fn picture_sizes(&self, (desktop, game): ((u32, u32), (u32, u32))) -> ((u32, u32), (u32, u32)) {
        let (sw, sh) = crate::screen::screen_size();
        let screen = (sw.max(0) as u32, sh.max(0) as u32);
        (
            picture_size(self.desktop_percent.load(Ordering::Relaxed), desktop, screen),
            picture_size(self.game_percent.load(Ordering::Relaxed), game, screen),
        )
    }

    pub async fn active_capture_params(&self) -> (u32, u32, u8) {
        let mode = self.inner.read().await.mode;
        self.capture_params(mode).await
    }

    pub(super) async fn capture_params(&self, mode: AgentMode) -> (u32, u32, u8) {
        let guard = self.inner.read().await;
        let (desktop, game) = self.picture_sizes((guard.desktop_res, guard.game_res));
        let largest = if desktop.0 * desktop.1 > game.0 * game.1 { desktop } else { game };
        crate::ollama::make_room(largest, guard.frames_per_step);
        if mode == AgentMode::Game || guard.mode == AgentMode::Game {
            (game.0, game.1, self.config.game_jpeg_quality)
        } else {
            (desktop.0, desktop.1, self.config.desktop_jpeg_quality)
        }
    }

    pub async fn ensure_whisper_started(&self) {
        let already = {
            let guard = self.whisper_mgr.lock().unwrap();
            guard.is_some()
        };
        if already {
            return;
        }
        // An engine left over from a program that was killed may still hold the usual port
        let port = crate::voice::free_port(self.config.whisper_port);
        self.stt.set_port(port);
        match WhisperServerManager::start(
            &self.config.whisper_bin,
            &self.config.whisper_model,
            port,
            self.config.whisper_threads,
        ) {
            Ok(mgr) => {
                *self.whisper_mgr.lock().unwrap() = Some(mgr);
                self.push_log("info", "جاري تشغيل محرك الصوت العربي السريع (Whisper) على المعالج...")
                    .await;
            }
            Err(e) => {
                self.push_log(
                    "warn",
                    format!("محركات الصوت غير مثبّتة بعد ({e}). حمّلها من صفحة الإعدادات."),
                )
                .await;
            }
        }
    }

    pub async fn set_download_state(
        &self,
        active: bool,
        kind: &str,
        target: &str,
        percent: u8,
        message: impl Into<String>,
        error: Option<String>,
    ) {
        let mut guard = self.inner.write().await;
        guard.download = DownloadState {
            active,
            kind: kind.to_string(),
            target: target.to_string(),
            percent,
            message: message.into(),
            error,
            ..Default::default()
        };
        if !active {
            self.invalidate_status_cache();
        }
    }

    pub async fn refresh_health(&self) {
        let models_res = self.ollama.list_models_sized().await;
        let running_res = self.ollama.list_running_models().await.unwrap_or_default();
        let whisper_ok = self.stt.health_check().await;
        let piper_ok = check_piper_ready(&self.config.piper_bin, &self.config.piper_model);
        let llama_ok = self.llama_omni.health_check().await;
        let mut guard = self.inner.write().await;
        match models_res {
            Ok(list) => {
                guard.ollama_ok = true;
                (guard.available_models, guard.model_sizes) = list.into_iter().unzip();
                let missing = !guard.available_models.contains(&guard.model);
                if missing && !guard.available_models.is_empty() {
                    guard.user_override_model = false;
                    self.apply_mode_model(&mut guard);
                }
            }
            Err(_) => {
                guard.ollama_ok = false;
            }
        }
        let aside = crate::card::saw(&running_res);
        guard.loaded_models = running_res;
        let new = Some(guard.model.clone()).filter(|m| guard.ollama_ok && *m != guard.model_limit.0);
        guard.whisper_ok = whisper_ok;
        guard.piper_ok = piper_ok;
        guard.llama_ok = llama_ok;
        drop(guard);
        if let Some(model) = new {
            let most = self.ollama.context_limit(&model).await.unwrap_or(0);
            self.inner.write().await.model_limit = (model, most);
        }
        self.invalidate_status_cache();
        if aside {
            let text = format!("⚠️ الموديل على المعالج مو على {}، عشان كذا بطيء. اضغط «شغّله على الكرت» في صفحة الأوامر.", crate::card::unused());
            self.push_log("warn", text).await;
        }
    }

    pub async fn set_llama_mode(self: &Arc<Self>, enabled: bool) -> anyhow::Result<()> {
        if enabled {
            if !is_llama_omni_installed() {
                return Err(anyhow::anyhow!(
                    "محرك llama-server أو ملفات LFM3-Omni-2B GGUF غير مثبّتة."
                ));
            }
            // Free Ollama VRAM so llama-server gets full RTX 3070 speed
            let _ = self.ollama.unload_all_except(None).await;
            let (kv_tokens, llama_model) = {
                let guard = self.inner.read().await;
                (guard.kv_cache_tokens, guard.llama_model.clone())
            };
            let live_ctx = self.choose_live_role(&llama_model, kv_tokens).await;
            {
                let mut mgr = self.llama_mgr.lock().unwrap();
                if mgr.is_none() {
                    *mgr = Some(LlamaServerManager::start(
                        llama_port(),
                        &llama_model,
                        live_ctx,
                    )?);
                }
            }
            self.push_log(
                "info",
                format!("⚡ جاري تشغيل محرك البث المباشر (llama-server CUDA + {llama_model})..."),
            )
            .await;
            let ready = self.llama_omni.wait_ready(Duration::from_secs(45)).await;
            if !ready {
                *self.llama_mgr.lock().unwrap() = None;
                self.llama_mode_flag.store(false, Ordering::Relaxed);
                self.refresh_health().await;
                return Err(anyhow::anyhow!("تعذر جاهزية llama-server خلال 45 ثانية."));
            }
            self.llama_mode_flag.store(true, Ordering::Relaxed);
            // While it was starting, a command or a look at the screen may have brought the usual model back
            if self.live_acts() {
                let _ = self.ollama.unload_all_except(None).await;
            }
            self.follow_live();
            self.refresh_health().await;
            let label = resolve_llama_model(&llama_model).map(|m| m.option.label).unwrap_or(llama_model);
            self.push_log("info", format!("⚡ تم تفعيل البث المباشر: {label}")).await;
            wake_live_eyes(self);
            if self.live_listens.load(Ordering::Relaxed) {
                let model = self.inner.read().await.model.clone();
                self.push_log("info", format!("👂 موديل البث يسمع، و{model} يفهم وينفذ.")).await;
                // Loaded now, or the first command waits 4 s for it
                let st = self.clone();
                tokio::spawn(async move {
                    let hello = serde_json::json!([{ "role": "system", "content": crate::brain::PROMPT }, { "role": "user", "content": "hello" }]);
                    let _ = ask_mind(&st, hello, Some(&crate::brain::schema())).await;
                });
            }
            let lang = self.language().await;
            self.overlay.show_message(
                "SkyRust",
                if lang == Language::Ar {
                    "⚡ تم تفعيل البث المباشر (Llama Omni — صوت مباشر بدون Whisper + نطق 24kHz طبيعي)"
                } else {
                    "⚡ Live Omni mode enabled (llama-server — direct audio, zero Whisper + native 24kHz voice!)"
                },
                lang.is_rtl(),
                3200,
            );
            Ok(())
        } else {
            let eyes = live_eyes(self).await;
            self.llama_mode_flag.store(false, Ordering::Relaxed);
            *self.llama_mgr.lock().unwrap() = None;
            if let Some(eyes) = eyes {
                let _ = self.ollama.unload_model(&eyes).await;
            }
            self.follow_live();
            self.refresh_health().await;
            self.push_log("info", "تم إيقاف محرك البث المباشر والعودة إلى Ollama.")
                .await;
            Ok(())
        }
    }

    pub async fn status(&self) -> StatusSnapshot {
        // Compute cached Win32 / disk snapshots BEFORE acquiring async locks.
        let (only, only_gone, programs) = self.cached_programs_status();
        let disk = self.cached_disk_status();
        let memories = self.memory.read().await.items();
        let guard = self.inner.read().await;
        let (desktop_size, game_size) = self.picture_sizes((guard.desktop_res, guard.game_res));
        let active_res = if guard.mode == AgentMode::Game {
            [game_size.0, game_size.1]
        } else {
            [desktop_size.0, desktop_size.1]
        };
        StatusSnapshot {
            mode: guard.mode,
            mode_label: guard.mode.label_ar().to_string(),
            language: guard.language,
            running: self.running_flag.load(Ordering::Relaxed),
            recording: self.recording_flag.load(Ordering::Relaxed),
            always_listen: self.always_listen_flag.load(Ordering::Relaxed),
            vad_hearing: self.vad_hearing_flag.load(Ordering::Relaxed),
            tts_enabled: self.tts_flag.load(Ordering::Relaxed),
            overlay_enabled: self.overlay.is_enabled(),
            orb_enabled: crate::orb::is_enabled(),
            virtual_cursor: self.ai_cursor.is_enabled(),
            cursor_speed: guard.cursor_speed,
            target_fps: guard.target_fps,
            frames_per_step: guard.frames_per_step,
            kv_cache_tokens: guard.kv_cache_tokens,
            kv_limit: if guard.model_limit.0 == guard.model { guard.model_limit.1 } else { 0 },
            kv_shared: self.ctx_beside_live(guard.kv_cache_tokens) < guard.kv_cache_tokens,
            model: guard.model.clone(),
            desktop_model: guard.desktop_model.clone(),            game_model: guard.game_model.clone(),            available_models: guard.available_models.clone(),            model_sizes: guard.model_sizes.clone(),
            loaded_models: guard.loaded_models.clone(),
            plan_steps: guard.plan_steps.clone(),
            task_queue: guard.task_queue.iter().cloned().collect(),
            memories,
            use_memory: self.use_memory.load(Ordering::Relaxed),
            ways: crate::ways::count(),
            asks: crate::danger::Kind::ALL.map(|k| k.asks()),
            question: danger_question(),
            newer: crate::update::newer(),
            ready: crate::update::ready(),
            news: crate::update::news(),
            live_alone: self.live_alone.load(Ordering::Relaxed),
            live_helper: self.live_helper.load(Ordering::Relaxed),
            free_model: crate::ollama::is_free(),
            translate: self.translate.load(Ordering::Relaxed),
            direct_voice: self.direct_voice.load(Ordering::Relaxed),
            eyes: self.eyes.load(Ordering::Relaxed),
            only,
            only_gone,
            programs,
            rest_look: self.rest_look.load(Ordering::Relaxed),
            early: guard.available_models.iter().map(|m| early_mark(m)).collect(),
            nemotron: self.nemotron.load(Ordering::Relaxed),
            nemotron_ready: disk.nemotron_ready,
            cohere: self.cohere.load(Ordering::Relaxed),
            cohere_ready: disk.cohere_ready,
            supertonic: crate::supertonic::chosen(),
            supertonic_ready: disk.supertonic_ready,
            desktop_percent: self.desktop_percent.load(Ordering::Relaxed),
            game_percent: self.game_percent.load(Ordering::Relaxed),
            hear_language: self.hear_language().into(),
            reply_language: Language::choice_name(self.replies.load(Ordering::Relaxed)).into(),
            game_bar: crate::borderless::ON.load(Ordering::Relaxed),
            can_direct_voice: self.llama_mode_flag.load(Ordering::Relaxed) && crate::llama_rt::hears(&guard.llama_model),
            desktop_res: [desktop_size.0, desktop_size.1],
            game_res: [game_size.0, game_size.1],
            active_res,
            card_unused: crate::card::unused(),
            card_tried: crate::card::tried(),
            ollama_ok: guard.ollama_ok,
            whisper_ok: guard.whisper_ok,
            piper_ok: guard.piper_ok,
            llama_installed: disk.llama_installed,
            llama_ok: guard.llama_ok,
            llama_mode: self.llama_mode_flag.load(Ordering::Relaxed),
            llama_tts_supported: active_llama_tts_supported(&guard.llama_model),
            llama_model: guard.llama_model.clone(),
            llama_models: disk.llama_models,
            llama_voice: guard.llama_voice.clone(),
            download: guard.download.clone().measured(),
            active_goal: guard.active_goal.clone(),
            last_reply: guard.last_reply.clone(),
            telemetry: guard.telemetry.clone(),
            logs: guard.logs.iter().cloned().collect(),
        }
    }

    pub async fn start_task(self: &Arc<Self>, goal: String, mode_override: Option<AgentMode>) {
        let mut clean_goal = goal.trim().to_string();
        // The task is still there and waits for this one word
        if crate::danger::is_open() {
            if let Some(yes) = crate::danger::yes_or_no(&clean_goal) {
                self.push_log("user", format!("🗣️ {clean_goal}")).await;
                self.tts.interrupt();
                crate::danger::reply(yes);
                return;
            }
        }
        crate::danger::forget();
        let unhappy = crate::intent::wrong_click(&clean_goal) || crate::mend::tries_again(&clean_goal) || crate::mend::complains(&clean_goal);
        if crate::ways::doubt(&clean_goal, unhappy) {
            self.push_log("info", "🧠 نسيت الطريقة اللي حفظتها للأمر اللي قبل.").await;
        }
        let unhappy = crate::intent::wrong_click(&clean_goal) || crate::mend::tries_again(&clean_goal) || crate::mend::complains(&clean_goal);
        if crate::ways::doubt(&clean_goal, unhappy) {
            self.push_log("info", "🧠 نسيت الطريقة اللي حفظتها للأمر اللي قبل.").await;
        }
        // "اسمه LegacyLauncher": an answer does not change the language of the questions
        let answers = CURRENT.lock().unwrap().is_some();
        if !answers {
            self.follow_language(&clean_goal).await;
        }
        let meant = MEANT.lock().unwrap().take().filter(|m| m.0.elapsed() < PICK_WAIT);
        let mut current = CURRENT.lock().unwrap().take();
        let mut answered = false;
        let mut chained = None;
        // The question was whether it may leave the program that is closed
        let gone = meant.is_some() && crate::only::gone();
        match (meant, crate::intent::yes_or_no(&clean_goal)) {
            (Some((_, command)), Some(true)) if gone => {
                crate::only::choose(None);
                self.push_log("info", "🎯 أشتغل على الجهاز كامل").await;
                answered = current.is_some();
                clean_goal = command;
            }
            (Some(_), Some(false)) if gone => {
                let lang = self.language().await;
                let text = if lang == Language::Ar { "تمام. اختر تطبيق ثاني من صفحة الأوامر." } else { "Okay. Choose another program on the commands page." };
                self.push_log("ai", format!("🤖 {text}")).await;
                self.inner.write().await.last_reply = text.to_string();
                self.present_reply(text, lang).await;
                *CURRENT.lock().unwrap() = current;
                return;
            }
            (Some((_, command)), Some(true)) => {
                answered = current.is_some();
                if !answered && REST.swap(false, Ordering::SeqCst) {
                    chained = WAITING.lock().unwrap().take();
                }
                if let Some((_, name)) = command.split_once(' ').filter(|_| !is_agreed(&command)) {
                    crate::sound::used(name);
                }
                clean_goal = command;
            }
            (Some((_, command)), Some(false)) if is_agreed(&command) && current.is_none() => {
                let lang = self.language().await;
                let text = if lang == Language::Ar { "تمام، ما سويت شي." } else { "Okay, I did nothing." };
                WAITING.lock().unwrap().take();
                REST.store(false, Ordering::SeqCst);
                self.push_log("ai", format!("🤖 {text}")).await;
                self.inner.write().await.last_reply = text.to_string();
                self.present_reply(text, lang).await;
                return;
            }
            (Some(_), Some(false)) => {
                let lang = self.language().await;
                let text = if lang == Language::Ar { "تمام، ما سويت شي. وش اسمه؟" } else { "Okay, I did nothing. What is it called?" };
                self.push_log("ai", format!("🤖 {text}")).await;
                self.inner.write().await.last_reply = text.to_string();
                self.present_reply(text, lang).await;
                // The next words say how it is called
                if current.is_none() {
                    current = asked_at(self).await;
                }
                if let Some(mut c) = current {
                    c.trouble = Trouble::Wrong(text.to_string());
                    c.asked = Instant::now();
                    *CURRENT.lock().unwrap() = Some(c);
                }
                return;
            }
            _ => {}
        }
        if clean_goal.is_empty() {
            return;
        }
        self.look_ahead();

        // Direct explicit memory command ("تذكر أن ..." / "remember that ...")
        let looks_like_action = ["افتح", "ابحث", "شغل", "اضغط", "open ", "search ", "click "]
            .iter()
            .any(|v| clean_goal.to_lowercase().contains(v));
        if !looks_like_action {
            if let Some(fact) = extract_explicit_memory(&clean_goal) {
                self.add_memory(fact.clone()).await;
                let lang = self.language().await;
                let reply = match lang {
                    Language::Ar => format!("تمام، حفظت في الذاكرة: {fact}"),
                    Language::En => format!("Got it, saved to memory: {fact}"),
                };
                self.inner.write().await.last_reply = reply.clone();
                self.present_reply(&reply, lang).await;
                return;
            }
        }

        // Cancel any previous task cleanly
        let my_gen = self.task_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.stop_flag.store(false, Ordering::SeqCst);
        self.running_flag.store(true, Ordering::SeqCst);

        let mode = {
            let mut guard = self.inner.write().await;
            if let Some(m) = mode_override {
                guard.mode = m;
                self.apply_mode_model(&mut guard);
            }
            guard.active_goal = clean_goal.clone();
            guard.plan_steps.clear();
            guard.telemetry.steps_done = 0;
            guard.mode
        };

        self.push_log(
            "info",
            format!("▶️ مهمة جديدة [{}]: {clean_goal}", mode.label_ar()),
        )
        .await;

        let state = self.clone();
        crate::mark::hide();
        let remove = self.pending_uninstall.lock().unwrap().take().filter(|p| p.0.elapsed() < PICK_WAIT);
        if let (Some((_, program)), Some(yes)) = (remove, crate::intent::yes_or_no(&clean_goal)) {
            tokio::spawn(async move {
                let lang = state.language().await;
                let name = program.name.clone();
                let started = yes && tokio::task::spawn_blocking(move || crate::system::run_uninstaller(&program)).await.unwrap_or(false);
                let (ar, en) = if started {
                    (format!("فتحت أداة إزالة «{name}». كمّل منها."), format!("I opened the uninstaller of {name}. Finish it there."))
                } else if yes {
                    (format!("ما قدرت أفتح أداة إزالة «{name}»."), format!("I could not open the uninstaller of {name}."))
                } else {
                    (format!("تمام، ما حذفت «{name}»."), format!("Okay, {name} stays."))
                };
                answer(&state, lang, ar, en).await;
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        let pick = self.pending_pick.lock().unwrap().take().filter(|p| p.asked.elapsed() < PICK_WAIT);
        // "Which one?" while the numbers are up is no answer: it was read as number one
        let shown = pick.is_some() && crate::page::asks_which(&clean_goal);
        if let Some(pick) = pick.clone().filter(|_| shown) {
            tokio::spawn(async move {
                *CURRENT.lock().unwrap() = current;
                ask_pick(&state, state.language().await, pick).await;
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        let reply = pick.as_ref().and_then(|p| p.reply(&clean_goal));
        if let (Some(pick), Some(reply)) = (pick, reply) {
            tokio::spawn(async move {
                let (cancel, none) = (matches!(reply, Reply::Cancel), matches!(reply, Reply::No));
                answer_pick(&state, my_gen, pick, reply).await;
                if let Some(mut c) = current.filter(|_| !is_cancelled(&state, my_gen)) {
                    if none && !has_question(&state) {
                        c.trouble = Trouble::Wrong("None of the things found was the right one.".into());
                    }
                    if none || has_question(&state) {
                        c.asked = Instant::now();
                        *CURRENT.lock().unwrap() = Some(c);
                    } else {
                        resume(&state, my_gen, c, None, cancel).await;
                    }
                } else if none && !has_question(&state) && !is_cancelled(&state, my_gen) {
                    let later = asked_at(&state).await;
                    *CURRENT.lock().unwrap() = later.map(|l| Later { asked: Instant::now(), ..l });
                } else if !cancel && !none && !has_question(&state) && !is_cancelled(&state, my_gen) && REST.swap(false, Ordering::SeqCst) {
                    // "Number one" was only the answer: what was to come after it goes on
                    let rest = WAITING.lock().unwrap().take();
                    if let Some((_, whole, acts)) = rest {
                        state.push_log("info", format!("▶️ أكمل الباقي ({} خطوات).", acts.len())).await;
                        settle(&state, my_gen, Duration::from_secs(5)).await;
                        carry_out(&state, my_gen, false, &whole, (0, String::new()), acts).await;
                    }
                }
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        // A yes to a question of `ask_sure`, with more steps after it
        if let Some((_, whole, acts)) = chained.take_if(|_| is_agreed(&clean_goal)) {
            tokio::spawn(async move {
                if run_agreed(&state, my_gen, &clean_goal).await == Some(true) && !is_cancelled(&state, my_gen) {
                    carry_out(&state, my_gen, false, &whole, (0, String::new()), acts).await;
                }
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        if let Some((_, whole, mut acts)) = chained {
            let (verb, name) = clean_goal.split_once(' ').unwrap_or(("open", clean_goal.as_str()));
            let what = if name.starts_with("https://") {
                "open_site"
            } else if verb == "close" {
                "close_window"
            } else {
                "open_app"
            };
            acts.insert(0, crate::brain::Act { what: what.into(), text: name.to_string() });
            tokio::spawn(async move {
                carry_out(&state, my_gen, false, &whole, (0, String::new()), acts).await;
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        if current.is_none() && !says_go_on(&clean_goal) {
            current = asked_at(self).await;
        }
        REST.store(false, Ordering::SeqCst);
        // An answer to the question about one job of a long command
        let told = match current.as_ref().map(|c| (&c.trouble, c.asked.elapsed() < PICK_WAIT)) {
            // A whole new command is no answer
            Some((Trouble::Wrong(_), true)) => clean_goal.split_whitespace().count() <= 14 && crate::plan::jobs(&clean_goal).is_empty(),
            Some((Trouble::Page, _)) => says_go_on(&clean_goal),
            Some((Trouble::Danger(_), true)) => crate::danger::yes_or_no(&clean_goal).is_some(),
            _ => answered,
        };
        if let Some(c) = current.take_if(|_| told) {
            tokio::spawn(async move {
                // "Open YouTube and search for horses" was taken for how to do the job that had failed before it
                let why = if let (Trouble::Wrong(why), false) = (&c.trouble, answered) { Some(why.clone()) } else { None };
                if let Some(why) = why {
                    if !belongs(&state, my_gen, &c.job.1, &why, &clean_goal).await {
                        LATER.lock().unwrap().push_front(c);
                        state.follow_language(&clean_goal).await;
                        run_agent_loop(state, my_gen, mode, clean_goal, None).await;
                        return;
                    }
                    // "It is in the games folder" answers what was asked last
                    let asked_where = WHERE_IS.lock().unwrap().is_some() && again_or_leave(&clean_goal).is_none();
                    if let Some(ok) = if asked_where { told_where(&state, my_gen, &clean_goal).await } else { None } {
                        if ok {
                            resume(&state, my_gen, c, None, false).await;
                        } else {
                            *CURRENT.lock().unwrap() = Some(Later { asked: Instant::now(), ..c });
                        }
                        if state.task_gen.load(Ordering::SeqCst) == my_gen {
                            state.running_flag.store(false, Ordering::SeqCst);
                        }
                        return;
                    }
                }
                if crate::appwin::step_aside() {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                }
                let (retry, leave) = match &c.trouble {
                    _ if answered => (Some(clean_goal), false),
                    Trouble::Danger(_) => (None, crate::danger::yes_or_no(&clean_goal) != Some(true)),
                    Trouble::Wrong(why) => match again_or_leave(&clean_goal) {
                        Some(true) => (Some(c.job.1.clone()), false),
                        // Without that step, but the ones after it are still wanted
                        Some(false) if c.rest.is_some() && crate::mend::skips(&clean_goal) => (None, false),
                        Some(false) => (None, true),
                        None => {
                            // "Click on Talk instead" says all of it; put together with the job it looked for the old button again
                            let command = match crate::mend::whole_command(&clean_goal) {
                                Some(whole) => whole,
                                None => put_right(&state, my_gen, &c.job.1, why, &clean_goal).await,
                            };
                            (Some(command), false)
                        }
                    },
                    _ => (None, false),
                };
                resume(&state, my_gen, c, retry, leave).await;
                if state.task_gen.load(Ordering::SeqCst) == my_gen {
                    state.running_flag.store(false, Ordering::SeqCst);
                }
            });
            return;
        }
        // Something else was said: "continue" comes back to it
        if let Some(c) = current {
            LATER.lock().unwrap().push_front(c);
            self.follow_language(&clean_goal).await;
        }
        tokio::spawn(async move {
            run_agent_loop(state, my_gen, mode, clean_goal, None).await;
        });
    }

    /// Starts a direct voice-to-action task on `llama-server` (`LFM3-Omni-2B`),
    /// bypassing Whisper STT completely (0ms STT overhead!).
    pub async fn start_voice_omni_task(self: &Arc<Self>, wav_16k: Vec<u8>) {
        let my_gen = self.task_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.stop_flag.store(false, Ordering::SeqCst);
        self.running_flag.store(true, Ordering::SeqCst);

        let mode = {
            let mut guard = self.inner.write().await;
            guard.active_goal = "🎙️ أمر صوتي مباشر (Llama Omni)".to_string();
            guard.plan_steps.clear();
            guard.telemetry.steps_done = 0;
            guard.telemetry.stt_ms = 0;
            guard.mode
        };

        let live = self.inner.read().await.llama_model.clone();
        self.push_log("user", format!("⚡🎙️ صوت مباشر → {live} (بدون Whisper)")).await;

        let state = self.clone();
        tokio::spawn(async move {
            run_agent_loop(
                state,
                my_gen,
                mode,
                "Follow the user's spoken audio command.".to_string(),
                Some(wav_16k),
            )
            .await;
        });
    }
}

/// `percent` of the screen, or the fixed size; never larger than the screen, where there is nothing more to see.
pub(super) fn picture_size(percent: u8, fixed: (u32, u32), screen: (u32, u32)) -> (u32, u32) {
    if screen.0 == 0 || screen.1 == 0 {
        return fixed;
    }
    if percent > 0 {
        let part = |v: u32| (v * percent.min(100) as u32 + 50) / 100;
        return (part(screen.0).max(1), part(screen.1).max(1));
    }
    if fixed.0 > screen.0 || fixed.1 > screen.1 { screen } else { fixed }
}

#[cfg(test)]
mod picture_tests {
    #[test]
    fn a_playing_video_does_not_count_as_a_new_screen() {
        use super::{moving, really_changed};
        use std::collections::VecDeque;
        // 100 places, the first 20 are a video
        let look = |n: u8, rest: u8| -> Vec<u8> { (0..100).map(|i| if i < 20 { n * 30 } else { rest }).collect() };
        let looks: VecDeque<Vec<u8>> = (0..6).map(|n| look(n, 50)).collect();
        let moves = moving(&looks);
        assert_eq!(moves.iter().filter(|m| **m).count(), 20);
        assert_eq!(really_changed(&look(1, 50), &look(7, 50), &moves), 0.0);
        assert_eq!(really_changed(&look(1, 50), &look(7, 90), &moves), 100.0);
        // Nothing is left out before it was watched for a while, or if nearly everything moves
        assert_eq!(moving(&looks.iter().take(3).cloned().collect()).iter().filter(|m| **m).count(), 0);
        assert!(really_changed(&look(1, 50), &look(7, 50), &[true; 100]) > 0.0);
    }

    #[test]
    fn the_page_after_a_search_is_its_first_result() {
        let m = super::means_the_result;
        assert!(m("click Amazon", "Amazon") && m("click the first result", "cat food") && m("click the page", "Amazon"));
        for (said, what) in [("try again", Some(true)), ("جرب مرة ثانية", Some(true)), ("خلها", Some(false)), ("skip it", Some(false)), ("copy the one called minecraft", None)] {
            assert_eq!(super::again_or_leave(said), what, "{said}");
        }
        assert!(super::plays("open YouTube, and play the song 'Unethical'") && !super::plays("search youtube for how to play chess"));
        assert!(super::shows_result("open YouTube and play a song") && !super::shows_result("close the browser") && !super::shows_result("copy the file and open nothing"));
        assert!(super::opens_the_copy("open the copy") && super::opens_the_copy("افتح النسخة") && !super::opens_the_copy("open the copy machine manual") && !super::opens_the_copy("copy the file"));
        let opens = |g: &str| crate::files::folder_to_open(g).map(|f| f.0);
        for g in ["open File Explorer and open the Downloads folder", "افتح متصفح الملفات وافتح ملف التنزيلات", "open downloads", "go to the downloads folder"] {
            assert_eq!(opens(g), Some("التنزيلات"), "{g}");
        }
        assert_eq!(opens("open the pictures folder"), Some("الصور"));
        for g in ["open the pictures", "open the downloads folder and copy the first file", "open youtube", "open file explorer"] {
            assert_eq!(opens(g), None, "{g}");
        }
        assert!(super::says_first("search for amazon and open the first result") && !super::says_first("search for amazon and open the page"));
        assert!(m("click Amazon - Google search", "Amazon") && m("click the first search result for Amazon", "Amazon"));
        assert!(!m("click Amazon Jobs", "Amazon") && !m("click the second result", "Amazon") && !m("click Images", "Amazon"));
    }

    #[test]
    fn a_model_weak_at_arabic_does_not_translate() {
        let there: Vec<String> = ["holo-3.1-4b", "gui-owl-1.5:Q8_0", "qwen3-vl:4b-instruct"].map(String::from).to_vec();
        assert_eq!(super::translator("hf.co/x/GUI-Owl-1.5-4B:Q8_0", &there), "hf.co/x/GUI-Owl-1.5-4B:Q8_0");
        assert_eq!(super::translator("holo-3.1-4b", &there), "qwen3-vl:4b-instruct");
        assert_eq!(super::translator("holo-3.1-4b", &there[..1]), "holo-3.1-4b");
    }

    #[test]
    fn a_percentage_follows_the_screen() {
        let of = |p, screen| super::picture_size(p, (1600, 900), screen);
        assert_eq!((of(50, (2560, 1440)), of(50, (1920, 1080)), of(30, (2560, 1440))), ((1280, 720), (960, 540), (768, 432)));
        assert_eq!((of(0, (2560, 1440)), of(0, (1366, 768)), of(100, (1920, 1080))), ((1600, 900), (1366, 768), (1920, 1080)));
    }

    #[test]
    fn frames_from_the_model() {
        let v = serde_json::json!({ "things": [
            { "label": "cat", "bbox_2d": [100, 100, 300, 500] }, { "label": "cat", "bbox_2d": [105, 100, 300, 500] }, { "label": "all", "bbox_2d": [0, 0, 1000, 1000] },
            { "label": "dog", "bbox_2d": [500, 500, 700, 900] }, { "label": "nothing", "bbox_2d": [5, 5, 5, 5] }
        ] });
        let b = super::boxes_in(&v, [0, 0, 2000, 1000]);
        assert_eq!(b.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["cat", "dog"]);
        assert!((b[1].1[0] - 1000).abs() < 4 && (b[1].1[3] - 900).abs() < 4);
        assert_eq!(super::overlap([0, 0, 10, 10], [20, 0, 30, 10]), 0.0);
    }

    #[test]
    fn the_page_is_closed_and_not_the_browser() {
        let of = |n: &str, t: &str| super::names_page(&[n.to_string()], t, "chrome");
        assert!(of("youtube", "Lofi - YouTube - Google Chrome"));
        assert!(!of("chrome", "Lofi - YouTube - Google Chrome"));
        assert!(!of("browser", "Lofi - YouTube - Google Chrome"));
    }

    #[test]
    fn a_number_that_was_said_is_kept() {
        let of = |goal: &str, what: &[&str]| {
            let acts: Vec<_> = what.iter().map(|w| crate::brain::Act { what: w.to_string(), text: String::new() }).collect();
            (0..acts.len()).map(|i| super::rounds_said(goal, &acts, i)).collect::<Vec<_>>()
        };
        assert_eq!(of("go to the next tab three times", &["next_tab"]), [3]);
        assert_eq!(of("close three tabs please", &["close_tab"]), [3]);
        assert_eq!(of("press enter 4 times", &["press"]), [4]);
        assert_eq!(of("make it louder twice", &["pc_louder"]), [2]);
        assert_eq!(of("press enter 2 times", &["press", "press"]), [1, 1]);
        assert_eq!(of("go to the next tab", &["next_tab"]), [1]);
        let n = super::repeated(&[super::Action::Scroll { x: None, y: None, delta: -5 }], 3).unwrap();
        assert_eq!(n.len(), 5);
        assert!(super::repeated(&[super::Action::Click { x: 1, y: 1 }], 3).is_none());
        assert!(super::wait_after("scroll down") < super::Duration::from_secs(1));
        assert_eq!((super::bare_open("open any disk please").as_deref(), super::bare_open("open it and play")), (Some("any disk"), None));
        assert_eq!(super::name_in("Open the app that called Any Disk").as_deref(), Some("Any Disk"));
    }

    #[test]
    fn direct_arabic_commands_bypass_translation() {
        for cmd in ["افتح تبويب جديد", "ارفع الصوت", "افتح مجلد التنزيلات", "سكر المتصفح", "اكتم الصوت"] {
            assert!(super::is_direct_arabic_command(cmd), "expected direct Arabic fast-path for {cmd}");
        }
        // What is on the screen may be written in English: such a name has to be translated
        assert!(!super::is_direct_arabic_command("اضغط على الاعدادات"));
    }

    #[test]
    fn status_cache_invalidates_immediately() {
        let state = super::AppState::new(crate::config::Config::default());
        let g1 = state.status_cache_gen.load(std::sync::atomic::Ordering::Relaxed);
        state.invalidate_status_cache();
        let g2 = state.status_cache_gen.load(std::sync::atomic::Ordering::Relaxed);
        assert!(g2 > g1);
    }
}
