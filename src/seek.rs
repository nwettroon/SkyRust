//! "Skip thirty five seconds", "رجع دقيقة ونص": how far a video goes on or back. The player's keys only know steps
//! of 10 and 5 seconds, so the number that was said is put together from them.

use crate::intent::words;

const ON: &[&str] = &[
    "skip", "skips", "skipping", "forward", "forwards", "ahead", "advance", "jump", "تخطي", "تخط", "اتخطي", "يتخطي", "تتخطي", "تخطيه", "تخطيها", "قدم", "قدمه", "قدمها", "تقدم",
    "يقدم", "قدام", "للامام", "تجاوز", "سكيب",
];
const BACK: &[&str] = &["back", "backward", "backwards", "rewind", "رجع", "رجعه", "رجعها", "رجعني", "ارجع", "ترجع", "يرجع", "ورا", "وراء", "للخلف", "للورا"];
const FILLER: &[&str] = &[
    "the", "a", "an", "and", "of", "by", "for", "me", "it", "this", "that", "my", "in", "on", "please", "now", "just", "again", "more", "video", "song", "youtube", "clip", "movie",
    "uh", "um", "mm", "ok", "okay", "yeah", "can", "could", "you", "i", "want", "to", "go", "move", "fast", "make", "do", "bit", "و", "في", "من", "علي", "لي", "ابي", "ابيك", "ابغاك", "ابغي",
    "سوي", "وسوي", "يسوي", "الحين", "طيب", "ممكن", "لو", "سمحت", "شوي", "بعد", "كمان", "الفيديو", "فيديو", "المقطع", "مقطع", "الاغنيه", "اليوتيوب", "يوتيوب", "مدته", "لمده", "بمقدار",
];

fn unit(w: &str) -> Option<(f32, bool)> {
    Some(match w {
        "second" | "seconds" | "sec" | "secs" | "s" | "ثانيه" | "ثواني" | "ثوان" | "ثاني" => (1.0, false),
        "minute" | "minutes" | "min" | "mins" | "دقيقه" | "دقايق" | "دقائق" => (60.0, false),
        "hour" | "hours" | "ساعه" | "ساعات" => (3600.0, false),
        "ثانيتين" => (2.0, true),
        "دقيقتين" => (120.0, true),
        "ساعتين" => (7200.0, true),
        _ => return None,
    })
}

fn number(w: &str) -> Option<f32> {
    if matches!(w, "a" | "an") {
        return None;
    }
    let more = |w: &str| {
        Some(match w {
            "eleven" | "احدعش" | "حدعش" => 11.0,
            "twelve" | "اثنعش" => 12.0,
            "thirteen" | "ثلطعش" | "ثلاثطعش" => 13.0,
            "fourteen" | "اربعطعش" => 14.0,
            "sixteen" | "سطعش" => 16.0,
            "seventeen" | "سبعطعش" => 17.0,
            "eighteen" | "ثمنطعش" => 18.0,
            "nineteen" | "تسعطعش" => 19.0,
            "forty" | "اربعين" => 40.0,
            "fifty" | "خمسين" => 50.0,
            "seventy" | "سبعين" => 70.0,
            "eighty" | "ثمانين" => 80.0,
            "ninety" | "تسعين" => 90.0,
            "hundred" | "ميه" | "مايه" => 100.0,
            _ => return None,
        })
    };
    let of = |w: &str| crate::plan::number(w).or_else(|| more(w));
    // "خمسه وثلاثين"
    of(w).or_else(|| w.strip_prefix('و').and_then(of))
}

/// What was said about time and how often: seconds (without the repeats), repeats, and the words that belong to neither.
fn read(goal: &str) -> (f32, Option<u32>, Vec<String>) {
    // "thirty-five", "35-second", "30s"
    let mut t: Vec<String> = Vec::new();
    for w in words(&goal.replace('-', " ")) {
        let digits = w.norm.chars().take_while(|c| c.is_ascii_digit()).count();
        let (n, rest) = w.norm.split_at(digits);
        if digits > 0 && unit(rest).is_some() {
            t.extend([n.to_string(), rest.to_string()]);
        } else {
            t.push(w.norm);
        }
    }
    let (mut total, mut now, mut last): (f32, Option<f32>, f32) = (0.0, None, 0.0);
    let (mut times, mut rest) = (None, Vec::new());
    for (i, w) in t.iter().enumerate() {
        let next = t.get(i + 1).map_or("", String::as_str);
        let w = w.as_str();
        if matches!(w, "twice" | "مرتين") {
            times = Some(2);
        } else if matches!(w, "times" | "time" | "مرات" | "مره") && now.is_some() {
            times = now.take().map(|n| n as u32).filter(|n| *n > 0);
        } else if w == "مره" || w == "ثانيه" && i > 0 && t[i - 1] == "مره" {
            // "مره ثانيه" is "again" and no second
        } else if let Some((s, dual)) = unit(w) {
            // "The second video" is not about time
            let bare = matches!(w, "second" | "ثانيه" | "ثاني") && now.is_none();
            if bare {
                rest.push(w.to_string());
                continue;
            }
            total += if dual { s } else { s * now.unwrap_or(1.0) };
            (now, last) = (None, if dual { s / 2.0 } else { s });
        } else if matches!(w, "half" | "نص" | "نصف" | "ونص" | "ونصف") {
            // "A minute and a half", but "half a minute" and "one and a half minutes"
            if now.is_none() && last > 0.0 && unit(next).is_none() {
                total += last / 2.0;
            } else {
                now = Some(now.unwrap_or(0.0) + 0.5);
            }
        } else if let Some(v) = number(w) {
            now = Some(match now {
                Some(n) if v == 100.0 && n < 10.0 => n * v,
                // "Thirty five", "خمسه وثلاثين", "one hundred twenty"
                Some(n) if n >= 20.0 && v < 20.0 || n < 10.0 && v >= 20.0 && w.starts_with('و') || n >= 100.0 && v < 100.0 => n + v,
                // "خمسه و ثلاثين"
                Some(n) if n < 10.0 && (20.0..100.0).contains(&v) && i > 0 && t[i - 1] == "و" => n + v,
                _ => v,
            });
        } else if matches!(w, "and" | "و" | "a" | "an") {
        } else {
            now = None;
            rest.push(w.to_string());
        }
    }
    if now.is_some() {
        // A number that belongs to nothing: "skip to 5"
        rest.push("#".into());
    }
    (total, times, rest)
}

/// How often something is to be done, when it was said.
pub fn times(goal: &str) -> Option<u32> {
    read(goal).1.map(|n| n.min(100))
}

/// "Close three tabs", "open 2 new tabs".
pub fn tabs(goal: &str) -> Option<u32> {
    let t = words(goal);
    let at = t.iter().position(|w| matches!(w.norm.as_str(), "tabs" | "تبويبات" | "تابات"))?;
    let of = |i: usize| t.get(i).and_then(|w| number(&w.norm)).map(|n| n as u32);
    let more = at.checked_sub(1).is_some_and(|b| matches!(t[b].norm.as_str(), "new" | "more" | "other"));
    at.checked_sub(if more { 2 } else { 1 }).and_then(of).filter(|n| (1..=20).contains(n))
}

/// The time named in a request, in seconds, with its repeats.
pub fn amount(goal: &str) -> Option<i32> {
    let (secs, times, _) = read(goal);
    let all = (secs * times.unwrap_or(1) as f32).round() as i32;
    (all > 0).then_some(all.min(6 * 3600))
}

/// A request that is only this: the seconds to go on, less than zero for back.
pub fn parse(goal: &str) -> Option<i32> {
    let (secs, times, rest) = read(goal);
    let has = |l: &[&str]| rest.iter().any(|w| l.contains(&w.as_str()));
    let (on, back) = (has(ON), has(BACK));
    if !(on || back) || !rest.iter().all(|w| [ON, BACK, FILLER].iter().any(|l| l.contains(&w.as_str()))) {
        return None;
    }
    // "Skip to minute two" is a place in the video and not a distance
    let said = words(goal);
    if said.windows(2).any(|w| w[0].norm == "to" && (number(&w[1].norm).is_some() || unit(&w[1].norm).is_some())) || has(&["الي"]) {
        return None;
    }
    let skips = has(&["skip", "skips", "skipping", "تخطي", "تخط", "اتخطي", "يتخطي", "تتخطي", "سكيب"]);
    let secs = match times {
        // "Skip three times": the step of the player, that often
        Some(n) if secs == 0.0 && skips => 10.0 * n as f32,
        n => secs * n.unwrap_or(1) as f32,
    };
    let secs = (secs.round() as i32).min(6 * 3600);
    (secs > 0).then_some(if back { -secs } else { secs })
}

/// The presses that come closest: tens, fives, and what is left over (-2..=2).
pub fn presses(secs: i32) -> (u32, u32, i32) {
    let n = secs.unsigned_abs();
    let near = (n + 2) / 5 * 5;
    (near / 10, near % 10 / 5, n as i32 - near as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_number_of_seconds() {
        for (said, want) in [
            ("Skip five seconds please", 5),
            ("Skip fifteen second please", 15),
            ("Mm skip ten seconds please", 10),
            ("skip 30 seconds", 30),
            ("skip thirty five seconds", 35),
            ("skip thirty-five seconds in the video", 35),
            ("skip 33 seconds", 33),
            ("skip 45s", 45),
            ("skip one minute and twenty seconds", 80),
            ("skip a minute and a half", 90),
            ("skip half a minute", 30),
            ("skip one hundred twenty seconds", 120),
            ("skip ten seconds three times", 30),
            ("Skip three time", 30),
            ("fast forward two minutes", 120),
            ("go back ten seconds", -10),
            ("rewind 25 seconds", -25),
            ("skip back 15 seconds", -15),
            ("تخطى 35 ثانية", 35),
            ("تخطى 35 ثاني", 35),
            ("سوي تخطي خمسة وثلاثين ثانية", 35),
            ("قدم الفيديو دقيقة ونص", 90),
            ("قدم دقيقتين", 120),
            ("رجع الفيديو ٢٠ ثانية", -20),
            ("تخطى عشر ثواني ثلاث مرات", 30),
            ("تخطى ثلاث مرات", 30),
        ] {
            assert_eq!(parse(said), Some(want), "{said}");
        }
    }

    #[test]
    fn not_about_the_time() {
        for said in [
            "skip this video", "skip the second video", "skip to minute two", "skip to 2 minutes", "go back", "go back two times", "رجع الصوت", "قدم الفيديو شوي", "wait ten seconds",
            "open youtube and skip ten seconds", "set a timer for ten seconds", "scroll down two times", "skip the ad", "تخطى مرة ثانية", "search for back pain in 10 minutes",
        ] {
            assert_eq!(parse(said), None, "{said}");
        }
        assert_eq!((times("go back 3 times"), times("next tab twice"), times("this time")), (Some(3), Some(2), None));
        assert_eq!((tabs("close three tabs"), tabs("open 2 new tabs"), tabs("close the tabs"), tabs("go to tab 3")), (Some(3), Some(2), None, None));
        assert_eq!(amount("please skip twenty seconds because it is boring"), Some(20));
    }

    #[test]
    fn put_together_from_the_keys() {
        assert_eq!((presses(35), presses(30), presses(5), presses(-20)), ((3, 1, 0), (3, 0, 0), (0, 1, 0), (2, 0, 0)));
        assert_eq!((presses(33), presses(37), presses(1)), ((3, 1, -2), (3, 1, 2), (0, 0, 1)));
        for n in 1..400 {
            let (tens, fives, left) = presses(n);
            assert_eq!((tens * 10 + fives * 5) as i32 + left, n);
        }
    }
}