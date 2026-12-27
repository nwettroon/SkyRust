//! The language of the window. The window's own texts stand in the code in both languages; what the engine reports
//! (downloads, errors, the log) is written in Arabic and translated here when it is shown. The log file stays as it is.

#[cfg(not(test))]
static ENGLISH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
// Tests run side by side, each with a language of its own
#[cfg(test)]
thread_local!(static ENGLISH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

pub fn english() -> bool {
    #[cfg(not(test))]
    return ENGLISH.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    ENGLISH.with(|e| e.get())
}

pub fn set_english(on: bool) {
    #[cfg(not(test))]
    ENGLISH.store(on, std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    ENGLISH.with(|e| e.set(on));
}

/// One text in the language of the window.
pub fn t<'a>(ar: &'a str, en: &'a str) -> &'a str {
    if english() {
        en
    } else {
        ar
    }
}

pub fn is_arabic(s: &str) -> bool {
    s.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
}

/// A message of the engine, without emoji, in the language of the window.
pub fn shown(message: &str) -> String {
    if english() && is_arabic(message) {
        translated(message)
    } else {
        message.to_string()
    }
}

fn translated(message: &str) -> String {
    let found = MESSAGES
        .iter()
        .filter_map(|(ar, en)| Some((ar.len(), en, holes(ar, message)?)))
        // The one with the most words of its own fits best
        .max_by_key(|f| f.0);
    let Some((_, en, held)) = found else { return message.to_string() };
    let mut held = held.into_iter();
    let mut out = String::new();
    for (i, part) in en.split("{}").enumerate() {
        if i > 0 {
            let h = held.next().unwrap_or_default();
            out.push_str(&if is_arabic(h) && h != message { translated(h) } else { h.to_string() });
        }
        out.push_str(part);
    }
    out
}

/// What stands where the template has "{}"; `None` when the message is another one.
fn holes<'a>(template: &str, message: &'a str) -> Option<Vec<&'a str>> {
    let parts: Vec<&str> = template.split("{}").collect();
    let mut rest = message.strip_prefix(parts[0])?;
    let mut held = Vec::new();
    for (i, part) in parts.iter().enumerate().skip(1) {
        let last = i + 1 == parts.len();
        let at = if last && part.is_empty() {
            rest.len()
        } else if last {
            rest.len().checked_sub(part.len()).filter(|_| rest.ends_with(part))?
        } else {
            rest.find(part)?
        };
        held.push(&rest[..at]);
        rest = &rest[at + part.len()..];
    }
    rest.is_empty().then_some(held)
}

/// As the engine writes them, without emoji and arrows; "{}" stands for what changes.
const MESSAGES: &[(&str, &str)] = &[
    // Words that stand inside others
    ("سطح المكتب", "desktop"),
    ("الألعاب", "games"),
    ("وضع الألعاب", "games"),
    ("استشارة فقط", "questions only"),
    ("الجهاز كامل", "the whole computer"),
    ("«{}» بس", "\"{}\" only"),
    ("تحدث SkyRust إلى الإصدار {}.", "SkyRust was updated to version {}."),
    ("نزّلت الإصدار {}. يتركب لحاله إذا قفلت التطبيق.", "Downloaded version {}. It installs itself when you close SkyRust."),
    ("سمعت «{}» والسؤال باقي. قل نعم أو لا.", "Heard \"{}\". The question is still open, say yes or no."),
    ("أسألك قبل {}.", "I ask you before {}."),
    ("ما عاد أسألك قبل {}.", "I no longer ask you before {}."),
    ("الدفع", "paying"),
    ("الحذف", "deleting"),
    ("الإرسال", "sending"),
    ("التبويب", "the tab"),
    ("النافذة", "the window"),
    ("هو", "yes"),
    ("مو هو", "no"),
    ("إيه", "yes"),
    ("لا، أسأل", "no, I ask"),
    ("تم", "done"),
    ("غير موجود", "not found"),
    ("ولا واحد", "none"),
    ("انكسر", "broken"),
    ("ما انكسر", "not broken"),
    ("تشغيل", "play"),
    ("إيقاف مؤقت", "pause"),
    ("عن المشكلة في", "is about the problem in"),
    ("أمر جديد، مو عن", "is a new command, not about"),
    // Voice
    ("تم دمج الأمر الصوتي: {}", "Joined the spoken command: {}"),
    ("الأمر ناقص، أنتظر تكملته: {}", "The command is not finished, waiting for the rest: {}"),
    ("ما وصلني باقي الأمر بعد «{}». أعد الأمر كاملاً.", "I only heard \"{}\". Please say the full command."),
    ("أسمع عربي وإنجليزي مع بعض.", "Listening for Arabic and English together."),
    ("أسمع عربي فقط.", "Listening for Arabic only."),
    ("أسمع إنجليزي فقط.", "Listening for English only."),
    ("أرد بنفس اللغة اللي تكلمني فيها.", "I answer in the language you speak."),
    ("أرد بالعربي فقط.", "I answer in Arabic only."),
    ("أرد بالإنجليزي فقط.", "I answer in English only."),
    ("تم تحويل اللغة إلى العربية (استماع + ردود)", "Switched language to Arabic (listen + replies)"),
    ("آخر رد ما انقرأ بالصوت: {}", "The last reply was not spoken: {}"),
    ("تم تغيير صوت LFM3-Omni إلى: {}", "LFM3-Omni voice changed to: {}"),
    ("أمر صوتي: {}", "Spoken command: {}"),
    ("تلميح منك: {}", "A hint from you: {}"),
    ("تلميح منك: {}، وأكمل: {}", "A hint from you: {}, going on with: {}"),
    ("سمعت «{}» وكملت المهمة. قل «وقف» إذا تبي توقفها.", "Heard \"{}\" and went on. Say \"stop\" to stop the task."),
    ("الرد بصوت Supertonic. يجهز خلال ثواني.", "Replies use Supertonic. Ready in a few seconds."),
    ("رجع الرد بالصوت العادي.", "Replies use the standard voice again."),
    ("صوت Supertonic جاهز.", "The Supertonic voice is ready."),
    ("Supertonic ما اشتغل، يبقى الصوت العادي: {}", "Supertonic did not start, keeping the standard voice: {}"),
    ("Cohere جاهز ويسمعك.", "Cohere is ready and listening."),
    ("Cohere ما اشتغل، يبقى Whisper: {}", "Cohere did not start, keeping Whisper: {}"),
    ("Nemotron ما اشتغل، يبقى Whisper: {}", "Nemotron did not start, keeping Whisper: {}"),
    ("يسمعك Cohere. يجهز خلال ثواني.", "Cohere listens to you. Ready in a few seconds."),
    ("الإنجليزي يسمعه Nemotron.", "Nemotron listens for English."),
    ("يسمعك Whisper.", "Whisper listens to you."),
    ("جاري تشغيل محرك الصوت العربي السريع (Whisper) على المعالج...", "Starting the speech engine (Whisper) on the processor..."),
    ("محركات الصوت غير مثبّتة بعد ({}). حمّلها من صفحة الإعدادات.", "The voice files are not installed yet ({}). Download them in Settings."),
    ("موديل البث يسمع، و{} يفهم وينفذ.", "The live model listens, {} understands and acts."),
    ("صوت مباشر {} (بدون Whisper)", "Direct voice {} (without Whisper)"),
    ("موديل البث يسمع ويرد، و{} يحدد الأماكن على الشاشة.", "The live model listens and answers, {} finds the places on the screen."),
    ("الاستماع المستمر مفعّل تلقائياً.", "Continuous listening is on."),
    ("استمع الآن... (اترك F8 للإرسال)", "Listening... (let go of F8 to send)"),
    ("تم تفعيل الاستماع المستمر — تحدث مباشرة بدون ضغط أي زر!", "Continuous listening is on. Just speak, no button needed."),
    ("تم إيقاف الاستماع المستمر.", "Continuous listening is off."),
    ("تعذر تفعيل الاستماع المستمر: {}", "Could not turn on continuous listening: {}"),
    ("تم تفعيل الرد الصوتي.", "Spoken replies are on."),
    ("تم كتم الرد الصوتي.", "Spoken replies are off."),
    ("جاري التسجيل الصوتي... اضغط مرة أخرى للإرسال.", "Recording... press again to send."),
    ("تعذر فتح الميكروفون: {}", "Could not open the microphone: {}"),
    ("تنبيه صوتي: {}", "Voice: {}"),
    ("جاري تحويل الصوت إلى نص...", "Turning speech into text..."),
    ("خطأ في Whisper STT: {}", "Whisper error: {}"),
    ("سمعت «{}» وفهمتها «{}»", "Heard \"{}\", understood \"{}\""),
    ("سمعت صوتي من السماعات وتجاهلته: {}", "Heard my own voice from the speakers and ignored it: {}"),
    ("لم يُسمع كلام واضح.", "No clear speech was heard."),
    ("التسجيل قصير جداً", "The recording is too short"),
    ("لا يوجد ميكروفون افتراضي متصل", "No default microphone is connected"),
    // Models, memory, settings
    ("الوضع الحالي: {} (الموديل: {})", "Current mode: {} (model: {})"),
    ("تم تفريغ {} موديل غير مستخدم لتوفير VRAM والرام.", "Unloaded {} unused model(s) to free memory."),
    ("تم تفريغ جميع الموديلات من كرت الشاشة والرام ({}).", "Unloaded all models from the graphics card and RAM ({})."),
    ("تم الحفظ في الذاكرة: {}", "Saved to memory: {}"),
    ("الذاكرة شغالة.", "Memory is on."),
    ("الذاكرة موقوفة مؤقتًا، وكل شي فيها محفوظ.", "Memory is paused, everything in it is kept."),
    ("تم حذف عنصر من الذاكرة.", "One memory was deleted."),
    ("تم مسح الذاكرة الدائمة.", "The memory was cleared."),
    ("انحذف الموديل من الجهاز: {}", "The model was deleted from this computer: {}"),
    ("أُضيفت المهمة للطابور: {}", "Task added to the queue: {}"),
    ("تم مسح طابور المهام.", "The queue was cleared."),
    ("موديل {}: {}", "Model for {}: {}"),
    ("الأفضل لهذا الوضع موديل {}، تقدر تحمله من صفحة الموديلات.", "The best model for this mode is {}. You can download it on the Models page."),
    ("تم تغيير سرعة حركة الماوس إلى: {}", "Mouse speed changed to: {}"),
    ("تم ضبط معدل الإطارات: {} FPS ({} إطار/قرار)", "Frame rate: {} FPS ({} frame(s) per decision)"),
    ("تم تعطيل KV-Cache (سيتم إعادة حساب كل خطوة).", "KV cache is off (every step is computed anew)."),
    ("تم ضبط حجم KV-Cache إلى {}K توكن/فتحة ({} توكن).", "KV cache size: {}K tokens ({} tokens)."),
    ("جاري إعادة تشغيل llama-server لتطبيق حجم KV-Cache الجديد...", "Restarting the live engine for the new KV cache size..."),
    ("تعذر إعادة جاهزية llama-server بحجم KV-Cache الجديد.", "The live engine did not come back with the new KV cache size."),
    ("تم تطبيق حجم KV-Cache الجديد على llama-server بنجاح.", "The live engine uses the new KV cache size."),
    ("موديل البث المباشر المطلوب غير متوفر على الجهاز.", "This live model is not on this computer."),
    ("تم اختيار موديل البث المباشر: {}", "Live model chosen: {}"),
    ("تعذر تشغيل {} خلال 45 ثانية.", "{} did not start within 45 seconds."),
    ("أصبح موديل البث المباشر جاهزاً: {}", "The live model is ready: {}"),
    ("تم تغيير الموديل إلى: {}", "Model changed to: {}"),
    ("تم تغيير دقة {} إلى {}×{}", "Picture size for {}: {}×{}"),
    ("صورة {}: {}% من شاشتك، يعني {}×{}", "Picture for {}: {}% of your screen, that is {}×{}"),
    ("محرك llama-server أو ملفات LFM3-Omni-2B GGUF غير مثبّتة.", "The live engine or the LFM3-Omni-2B files are not installed."),
    ("جاري تشغيل محرك البث المباشر (llama-server CUDA + {})...", "Starting the live engine ({})..."),
    ("تعذر جاهزية llama-server خلال 45 ثانية.", "The live engine was not ready within 45 seconds."),
    ("تم تفعيل البث المباشر: {}", "Live mode is on: {}"),
    ("تم إيقاف محرك البث المباشر والعودة إلى Ollama.", "Live mode is off, back to Ollama."),
    ("أشتغل على {}", "Working on {}"),
    ("موديل جديد: أفحص إذا يقدر يحلل الشاشة قبل أمرك (مرة وحدة بس).", "New model: checking whether it can look at the screen before your command (only once)."),
    ("تم تفعيل النص العائم فوق الشاشة.", "Floating text is on."),
    ("تم إخفاء النص العائم فوق الشاشة.", "Floating text is off."),
    ("تم تفعيل المؤشر الثاني المستقل للذكاء الاصطناعي (AI).", "The second pointer is on."),
    ("تم التحويل لاستخدام الماوس الأساسي مباشرةً.", "Using the main mouse directly."),
    ("عرض حركة المؤشر الثاني السلسة (بدون لمس ماوسك).", "Showing how the second pointer moves (your mouse is not touched)."),
    ("الشريط يطلع فوق ماينكرافت: أحولها لشاشة كاملة بدون حدود.", "The bar shows above Minecraft: it is made full screen without borders."),
    ("أترك ماينكرافت مثل ما هي.", "Minecraft is left as it is."),
    ("تعذر تبديل محرك البث المباشر: {}", "Could not switch live mode: {}"),
    ("تعذر تبديل موديل البث المباشر: {}", "Could not switch the live model: {}"),
    ("تعذر تغيير حجم KV-Cache: {}", "Could not change the KV cache size: {}"),
    ("هذا التطبيق انقفل. اختر غيره.", "This program was closed. Choose another one."),
    ("قائمة الأوامر الجاهزة {}", "Ready-made commands {}"),
    ("تم ضبط الإعدادات التلقائية.", "The automatic settings are set."),
    // Downloads
    ("جاري قراءة بيانات الموديل...", "Reading the model's details..."),
    ("جاري تنزيل ملفات الموديل...", "Downloading the model..."),
    ("جاري التحقق من سلامة الملفات...", "Checking the files..."),
    ("جاري تثبيت الموديل في Ollama...", "Installing the model in Ollama..."),
    ("اكتمل التحميل بنجاح!", "Downloaded."),
    ("موديل غير معروف: {}", "Unknown model: {}"),
    ("تنزيل محرك البث", "Downloading the live engine"),
    ("جاري فك ضغط محرك البث...", "Unpacking the live engine..."),
    ("ما اكتمل تثبيت محرك البث", "The live engine was not installed completely"),
    ("هذا الموديل تابع لـ Ollama، احذفه من قائمة موديلاته.", "This model belongs to Ollama, delete it in its list."),
    ("llama-server.exe أو ملفات موديلات Omni GGUF غير موجودة.", "The live engine or its model files are missing."),
    ("فشل تشغيل llama-server: {}", "The live engine did not start: {}"),
    ("تمت المقاطعة الفورية (Barge-in)", "Interrupted"),
    ("تنزيل محرك {}", "Downloading the {} engine"),
    ("تنزيل {}", "Downloading {}"),
    ("تنزيل نموذج الصوت العربي ({})", "Downloading the speech model ({})"),
    ("تنزيل نموذج الصوت العربي السريع ({})", "Downloading the fast speech model ({})"),
    ("تنزيل الصوت العربي (Kareem)", "Downloading the Arabic voice (Kareem)"),
    ("تنزيل إعدادات الصوت العربي", "Downloading the voice settings"),
    ("جاري تنزيل {}: {}", "Downloading {}: {}"),
    ("اكتمل التحميل والتجهيز بنجاح!", "Downloaded and ready."),
    ("جاري تحميل {}", "Downloading {}"),
    ("جميع محركات الصوت العربي مثبّتة وجاهزة بالفعل", "The voice files are already installed"),
    ("جاري تنزيل محرك Whisper.cpp...", "Downloading Whisper.cpp..."),
    ("جاري فك ضغط {}...", "Unpacking {}..."),
    ("جاري تنزيل محرك النطق العربي Piper TTS...", "Downloading the Piper voice engine..."),
    ("تم تجهيز جميع محركات الصوت العربي بنجاح", "The voice files are ready"),
    ("تم تحميل وتفعيل محركات الصوت العربي بنجاح", "The voice files are downloaded and ready"),
    ("تعذر فك ضغط Ollama", "Could not unpack Ollama"),
    ("فشل التنزيل ({}) من {}", "The download failed ({}): {}"),
    ("فشل فك الضغط: {}", "Unpacking failed: {}"),
    ("Ollama مثبت لكنه ما اشتغل. اضغط تشغيل أو أعد تشغيل الجهاز.", "Ollama is installed but did not start. Press Start or restart the computer."),
    ("Ollama غير موجود، أثبته أول.", "Ollama is missing, installing it first."),
    ("تم تثبيت Ollama لكنه ما اشتغل. اضغط تشغيل.", "Ollama was installed but did not start. Press Start."),
    ("تم تثبيت Ollama وتشغيله.", "Ollama is installed and running."),
    ("Ollama جاهز ويشتغل.", "Ollama is ready and running."),
    ("فشل تثبيت Ollama: {}", "Ollama could not be installed: {}"),
    ("يوجد تحميل آخر قيد التنفيذ حالياً", "Another download is still running"),
    ("جاري بدء تنزيل {}...", "Starting the download of {}..."),
    ("جاري بدء تحميل {}...", "Starting the download of {}..."),
    ("تم تحميل {}", "{} is downloaded"),
    ("فشل تحميل {}: {}", "The download of {} failed: {}"),
    ("تعذر حذف الموديل: {}", "The model could not be deleted: {}"),
    ("يرجى إدخال اسم الموديل", "Enter the name of a model"),
    ("بدء تحميل الموديل: {}", "Downloading the model: {}"),
    ("تم تحميل {} بنجاح وجاهز للاستخدام", "{} is downloaded and ready to use"),
    ("اكتمل تحميل الموديل: {}", "Model downloaded: {}"),
    ("جاري فحص وتجهيز محركات الصوت العربي...", "Checking and preparing the voice files..."),
    ("بدء فحص وتحميل محركات الصوت العربي (Whisper + Piper)...", "Checking and downloading the voice files (Whisper + Piper)..."),
    ("فشل تجهيز محركات الصوت العربي: {}", "The voice files could not be prepared: {}"),
    ("فيه أمر أو تحميل شغال، جرب بعد ما يخلص", "A command or download is running, try again when it is done"),
    ("أعدت تشغيل Ollama عشان يستخدم كرت الشاشة. جرب أمر الحين.", "Ollama was restarted to use the graphics card. Try a command now."),
    ("أعدت تشغيل Ollama بس ما رد.", "Ollama was restarted but does not answer."),
    ("Ollama ما اشتغل. أعد تشغيل الجهاز.", "Ollama did not start. Restart the computer."),
    ("رسالة لـ«{}» في «{}»: {}", "Message for \"{}\" in \"{}\": {}"),
    ("أفتح محادثة: {}", "Opening the chat: {}"),
    // Tasks
    ("زر الإيقاف في الواجهة", "Stop button in the window"),
    ("إغلاق التطبيق بالكامل", "The app is closing"),
    ("أمر نصي من الطرفية", "Typed command"),
    ("تم الضغط على F9", "F9 was pressed"),
    ("إيقاف فوري: {}", "Stopped: {}"),
    ("مهمة جديدة [{}]: {}", "New task [{}]: {}"),
    ("بدء المهمة التالية من الطابور: {}", "Next task in the queue: {}"),
    ("أكمل الباقي ({} خطوات).", "Going on with the rest ({} steps)."),
    ("اكتملت المهمة.", "Task done."),
    ("نُفّذ الأمر وتغيرت الشاشة — توقفت بدل تكرار نفس الخطوة.", "Done, and the screen changed. Stopped instead of repeating the step."),
    ("«{}» قريبة من «{}».", "\"{}\" sounds like \"{}\"."),
    ("«{}» قريبة من «{}»، أفتحه.", "\"{}\" sounds like \"{}\", opening it."),
    ("إغلاق {}: {}", "Closing {}: {}"),
    ("نسخت الملف للحافظة: {}", "File copied to the clipboard: {}"),
    ("نسخ الملف: {}", "Copying the file: {}"),
    ("مهارة جديدة: {} | وين: {} | متى: {} | كيف: {}", "New skill: {} | where: {} | when: {} | how: {}"),
    ("تعلمت لحالي: {} | وين: {} | كيف: {}", "Learned by myself: {} | where: {} | how: {}"),
    ("تعلمت: {}", "Learned: {}"),
    ("متعلمها من قبل: {}", "Already known: {}"),
    ("ظهرت نافذة بعد {}ms.", "A window appeared after {}ms."),
    ("تحديد النص: «{}»", "Selecting the text: \"{}\""),
    ("من شريط المهام: {}", "From the taskbar: {}"),
    ("«{}» أيقونة ورا النوافذ، وما أظنك تقصدها.", "\"{}\" is an icon behind the windows, probably not what you mean."),
    ("تذكرت اختيارك السابق في هذي الصفحة.", "Remembered your last choice on this page."),
    ("حفظت اختيارك لـ«{}» في هذي الصفحة.", "Remembering your choice for \"{}\" on this page."),
    ("تم تحديد العنصر بالاسم: {}", "Found by name: {}"),
    ("تنفيذ مباشر: [{}] (ما ظهرت نافذة)", "Direct: [{}] (no window appeared)"),
    ("تنفيذ مباشر: [{}] ({}ms)", "Direct: [{}] ({}ms)"),
    ("تنفيذ مباشر: [{}]", "Direct: [{}]"),
    ("احترت بين {}: {}. أسألك بعد ما أخلص الباقي.", "Not sure between {}: {}. I ask you when the rest is done."),
    ("الاقتراحات: {}", "Suggestions: {}"),
    ("«{}» عند ({},{}) بنسبة تأكد {}%", "\"{}\" at ({},{}), {}% sure"),
    ("شفت {} صورة فيديو ({}ms)", "Saw {} video pictures ({}ms)"),
    ("أعيد آخر أمر ({}): {}", "Repeating the last command ({}): {}"),
    ("الموديل قرر ({}ms): {}.", "The model decided ({}ms): {}."),
    ("ترجمة ({}ms): {}", "Translation ({}ms): {}"),
    ("ما قدرت أترجم، أعطيت الموديل كلامك مثل ما هو.", "Could not translate, the model gets your words as they are."),
    ("كلامك {} «{}».", "What you said {} \"{}\"."),
    ("«{}» موقع: {} (ما له وجود)", "\"{}\" is a website: {} (does not exist)"),
    ("«{}» موقع: {}", "\"{}\" is a website: {}"),
    ("ما قدرت أرجع لصفحة المهمة {}.", "Could not go back to the page of job {}."),
    ("المهمة {}: {}", "Job {}: {}"),
    ("مهمة {}: {}", "Job {}: {}"),
    ("المهمة {} اكتملت.", "Job {} is done."),
    ("المهمة {} فيها مشكلة، أرجع لها في الآخر.{}", "Job {} has a problem, coming back to it at the end.{}"),
    ("الأمر فيه {} مهام، أسويها وحدة وحدة.", "The command has {} jobs, doing them one by one."),
    ("عنوان الصفحة يبين إن البحث صار.", "The page title shows that the search is done."),
    ("ما قدرت أفحص الشاشة: {}", "Could not check the screen: {}"),
    ("تأكدت من الشاشة إنها صارت ({}ms).", "Checked on the screen that it is done ({}ms)."),
    ("الشاشة ما تبين إنها كملت: {}", "The screen does not show it as done: {}"),
    ("هذا أمر لسطح المكتب، أنفذه خارج وضع الألعاب.", "This is a desktop command, done outside game mode."),
    ("تصحيح منك، أعيدها: {}", "A correction from you, doing it again: {}"),
    ("فتح الملف: {}", "Opening the file: {}"),
    ("فتح المجلد: {}", "Opening the folder: {}"),
    ("فتح: {}", "Opening: {}"),
    ("«{}» تعني: {}", "\"{}\" means: {}"),
    ("وافقت على اقتراحي: {}", "You agreed to my suggestion: {}"),
    ("السكرول في «{}» عند ({},{}) من {}، {} مرة.", "Scrolling in \"{}\" at ({},{}) from {}, {} time(s)."),
    ("{} ({} ثانية)", "{} ({} seconds)"),
    ("حللت الشاشة وأنت تتكلم ({}ms).", "Looked at the screen while you were speaking ({}ms)."),
    ("أدور «{}»: {} ({})", "Looking for \"{}\": {} ({})"),
    ("جودة الفيديو: {}", "Video quality: {}"),
    ("المقصود الفيديو نفسه: «{}»", "The video itself is meant: \"{}\""),
    ("أفتح: {}", "Opening: {}"),
    ("«{}» قصدك فيها «{}» اللي قلتها قبل.", "By \"{}\" you mean \"{}\" from before."),
    ("زر {} في الصفحة: {}", "Button {} on the page: {}"),
    ("أبدأ بـ«{}» وأفكر في الباقي.", "Starting with \"{}\" while thinking about the rest."),
    ("ضغطة وحدة: {}", "One click: {}"),
    ("نسيت خطوة، رجعت حسبتها.", "A step was forgotten, planned it again."),
    ("ما قدرت أحلل الكلام أول: {}", "Could not work out the command first: {}"),
    ("فهمت ({}ms): {}", "Understood ({}ms): {}"),
    ("اخترت هذي قبل، أفتحها.", "You chose this one before, opening it."),
    ("«{}» ما ضبطت، أكمل الباقي.", "\"{}\" did not work, going on with the rest."),
    ("«{}» هو «{}»؟ {}", "Is \"{}\" the same as \"{}\"? {}"),
    ("حفظت مكان «{}»: {}", "Remembered the place of \"{}\": {}"),
    ("«{}» من {} برنامج على الجهاز: {}", "\"{}\" among {} programs on this computer: {}"),
    ("شي غير متوقع قدام الخطوة: {}", "Something unexpected is in the way: {}"),
    ("«{}» من {}% إلى {}%", "\"{}\" from {}% to {}%"),
    ("طلع برا الصفحة ({})، أخليه يحسبها من جديد.", "It went outside the page ({}), planning it again."),
    ("قررت أرسم «{}» من: {}", "Drawing \"{}\" from: {}"),
    ("شفت {} زر، المقصود رقم {}: {}", "Saw {} buttons, number {} is meant: {}"),
    ("«{}» ما عاد في {}، لقيته في {}", "\"{}\" is no longer in {}, found it in {}"),
    ("جوابها يتغير أو ما يعرفه، يبحث عن: {}", "The answer changes or is not known, searching for: {}"),
    ("ما قدرت أقرأ النتيجة: {}", "Could not read the result: {}"),
    ("ما قدرت أرد: {}", "Could not answer: {}"),
    ("إعدادات الجهاز: {}", "Computer settings: {}"),
    ("أدور «{}» وأوجه الكاميرا عليه.", "Looking for \"{}\" and turning the camera to it."),
    ("قست حساسية الكاميرا: {}", "Measured the camera speed: {}"),
    ("[3D] مثل ما قلت لي: {}", "[3D] As you told me: {}"),
    ("[3D] تحت الموية، أسبح لفوق ({}).", "[3D] Under water, swimming up ({})."),
    ("تغيّر مكان الضربة {}%: {}", "The place that was hit changed by {}%: {}"),
    ("قسمت الأمر إلى {} خطوات.", "Split the command into {} steps."),
    ("تم تقسيم المهمة إلى {} خطوات مرتّبة (بالتوازي).", "Split the task into {} steps."),
    ("خطوة {} من {}: {}", "Step {} of {}: {}"),
    ("خطوة #{}: [{}] (cap {}ms | llm {}ms | act {}ms)", "Step #{}: [{}] (cap {}ms | llm {}ms | act {}ms)"),
    ("الانتقال للخطوة التالية: {}", "Going to the next step: {}"),
    ("أنتظر {} ثانية.", "Waiting {} seconds."),
    ("ألعب لين توقفني (F9 أو قل «وقف»).", "Playing until you stop me (F9 or say \"stop\")."),
    ("تكرر الأمر {} مرة.", "The command was repeated {} time(s)."),
    ("تحرك الماوس إلى الزاوية العلوية اليسرى (أمان)", "The mouse was moved to the top left corner (safety stop)"),
    ("وضع بث الفيديو المباشر ({} FPS / {} إطار) مفعّل للموديل {}", "Live video ({} FPS / {} frames) is on for {}"),
    ("اللعبة مو قدامي، أنتظر لين ترجع لها.", "The game is not in front, waiting until you go back to it."),
    ("الصفحة نزلت عن اللعبة، أرجع لها.", "The page moved away from the game, going back to it."),
    ("أركز على اللعبة: {}", "Focusing on the game: {}"),
    ("قريت طريقة اللعب: {}", "Read how to play: {}"),
    ("خطأ في التقاط الشاشة: {}", "Could not take the picture: {}"),
    ("خطأ داخلي في الالتقاط: {}", "Internal error while taking the picture: {}"),
    ("اللعبة ما تستجيب لأزرار الحركة، أجرب الثانية (WASD / الأسهم).", "The game does not react to the movement keys, trying the others (WASD / arrows)."),
    ("أطلع من القائمة (Esc).", "Leaving the menu (Esc)."),
    ("ضغط زر البداية: {}", "Pressing the start button: {}"),
    ("رد غير مفهوم من الموديل، أعيد المحاولة: {}", "The model's answer made no sense, trying again: {}"),
    ("خطأ في التواصل مع {}: {}", "Could not reach {}: {}"),
    ("قال بيسويها وما أرسل أي حركة، أطلبها منه مرة ثانية.", "It said it would, but sent no action. Asking again."),
    ("قرر إنها سوالف، ما ألمس الجهاز.", "It took this as small talk and leaves the computer alone."),
    ("ما كتب رد، أطلبه منه.", "It wrote no answer, asking for one."),
    ("اكتمل الرد بدون حاجة لإجراءات إضافية.", "Answered, nothing else to do."),
    ("تم منع تكرار: [{}]", "Blocked a repeat: [{}]"),
    ("تم الوصول إلى الحد الأقصى للخطوات.", "The largest number of steps was reached."),
    ("خليت ماينكرافت على الشاشة كاملة بدون حدود، عشان يطلع الشريط فوقها. F11 ترجعها نافذة عادية.", "Minecraft is now full screen without borders, so the bar shows above it. F11 makes it a normal window again."),
    ("رجعت ماينكرافت نافذة عادية.", "Minecraft is a normal window again."),
    ("ما قدرت أحول ماينكرافت لشاشة كاملة بدون حدود، فالشريط ما يطلع فوقها وهي بملء الشاشة.", "Minecraft could not be made borderless, so the bar does not show above it in full screen."),
    (
        "اللعبة تشتغل بملء شاشة حصري، وويندوز ما يسمح لأي شريط يظهر فوقها. خلها من إعدادات اللعبة Borderless أو Windowed Fullscreen.",
        "The game runs in exclusive full screen, where Windows lets no bar show above it. Set it to Borderless or Windowed Fullscreen in the game.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_of_the_engine_are_translated() {
        assert_eq!(shown("تم تحميل Cohere"), "تم تحميل Cohere");
        set_english(true);
        for (ar, en) in [
            ("تم تحميل Cohere", "Cohere is downloaded"),
            ("مهمة جديدة [سطح المكتب]: open YouTube", "New task [desktop]: open YouTube"),
            ("تنفيذ مباشر: [open_app(discord:)] (597ms)", "Direct: [open_app(discord:)] (597ms)"),
            ("أشتغل على «Discord» بس", "Working on \"Discord\" only"),
            ("تنزيل محرك Cohere", "Downloading the Cohere engine"),
            // What the user said is not ours to translate
            ("مهمة جديدة [سطح المكتب]: افتح يوتيوب", "New task [desktop]: افتح يوتيوب"),
            ("شي ما نعرفه", "شي ما نعرفه"),
            ("Done.", "Done."),
        ] {
            assert_eq!(shown(ar), en);
        }
    }

    #[test]
    fn both_languages_have_the_same_holes() {
        for (ar, en) in MESSAGES {
            assert_eq!(ar.matches("{}").count(), en.matches("{}").count(), "{ar}");
            assert!(!is_arabic(en) && crate::gui::clean(ar) == *ar, "{ar}");
        }
    }
}
