//! Did the page really scroll? That something on the screen changed does not say so: a video plays beside a page that
//! stands at its end. So the picture after it is looked through for pieces of the one before that are now higher or
//! lower, all by the same distance.

/// A picture in grey, four points beside each other made into one: only up and down matters here.
pub struct Grey {
    w: usize,
    h: usize,
    p: Vec<u8>,
}

const ACROSS: usize = 4;
/// A piece is 32 x 16 points of the picture.
const TW: usize = 8;
const TH: usize = 16;
/// Less than this is no scrolling but a hover effect or a redrawn line.
const LEAST: usize = 5;

impl Grey {
    pub fn read(jpeg: &[u8]) -> Option<Self> {
        Some(Self::of(&image::load_from_memory(jpeg).ok()?.to_luma8()))
    }

    pub fn of(img: &image::GrayImage) -> Self {
        let (full, h) = (img.width() as usize, img.height() as usize);
        let w = full / ACROSS;
        let p = (0..h * w)
            .map(|i| {
                let at = i / w * full + i % w * ACROSS;
                (img.as_raw()[at..at + ACROSS].iter().map(|v| *v as u32).sum::<u32>() / ACROSS as u32) as u8
            })
            .collect();
        Grey { w, h, p }
    }

    fn row(&self, x: usize, y: usize) -> &[u8] {
        &self.p[y * self.w + x..y * self.w + x + TW]
    }

    /// How far the points of a piece are from their middle value: nothing to recognise on a plain area.
    fn contrast(&self, x: usize, y: usize) -> u32 {
        let sum: u32 = (y..y + TH).flat_map(|r| self.row(x, r)).map(|v| *v as u32).sum();
        let mid = (sum / (TW * TH) as u32) as u8;
        (y..y + TH).flat_map(|r| self.row(x, r)).map(|v| v.abs_diff(mid) as u32).sum()
    }

    /// The difference between a piece here and one in the other picture; stops when it is over the limit.
    fn differs(&self, (x, y): (usize, usize), other: &Grey, oy: usize, limit: u32) -> bool {
        let mut sum = 0;
        for r in 0..TH {
            sum += self.row(x, y + r).iter().zip(other.row(x, oy + r)).map(|(a, b)| a.abs_diff(*b) as u32).sum::<u32>();
            if sum > limit {
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seen {
    Moved,
    Still,
    /// Most of it is new and nothing of the old is left: scrolled by a whole screen, or another page.
    New,
    Unclear,
}

/// `up` = the wheel was turned up, so the page came down. `later` is a second look after it: what still moves by itself
/// then is left out.
pub fn scrolled(before: &Grey, after: &Grey, later: Option<&Grey>, up: bool) -> Seen {
    let same_size = |g: &Grey| (g.w, g.h) == (before.w, before.h);
    if !same_size(after) || !later.is_none_or(same_size) || before.h < TH * 4 || before.w < TW * 4 {
        return Seen::Unclear;
    }
    let area = (TW * TH) as u32;
    let mut votes = vec![0usize; before.h];
    let mut columns = vec![Vec::new(); before.h];
    let (mut still, mut changed) = (0usize, 0usize);
    for y in (0..=before.h - TH).step_by(TH) {
        for x in (0..=before.w - TW).step_by(TW) {
            let contrast = after.contrast(x, y);
            let known = contrast >= area * 6;
            if !known && before.contrast(x, y) < area * 6 {
                continue;
            }
            let limit = (contrast * 3 / 10).max(area * 4);
            if later.is_some_and(|l| after.differs((x, y), l, y, area * 2)) {
                continue;
            }
            if !after.differs((x, y), before, y, (contrast / 4).max(area * 3)) {
                still += 1;
                continue;
            }
            changed += 1;
            if !known {
                continue;
            }
            for d in LEAST..before.h - TH {
                let from = if up { y.checked_sub(d) } else { (y + d + TH <= before.h).then_some(y + d) };
                let Some(from) = from else { break };
                if !after.differs((x, y), before, from, limit) {
                    votes[d] += 1;
                    if !columns[d].contains(&x) {
                        columns[d].push(x);
                    }
                }
            }
        }
    }
    // The distance is seldom a whole number of points in a picture made smaller
    let most = (LEAST..before.h - 1).map(|d| (votes[d].max(votes[d + 1]), columns[d].len().max(columns[d + 1].len()))).max().unwrap_or_default();
    if most.0 >= 6 && most.1 >= 3 && most.0 * 5 >= changed {
        return Seen::Moved;
    }
    // Nearly all there is to see stands where it stood
    if still >= 12 && changed * 12 <= still {
        Seen::Still
    } else if changed >= 12 && changed > still {
        Seen::New
    } else {
        Seen::Unclear
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma};

    /// Lines of something like writing, different on every line. `top` = how far it is scrolled down.
    fn page(top: i32, end: i32) -> GrayImage {
        let top = top.min(end);
        GrayImage::from_fn(1280, 720, |x, y| {
            let line = (y as i32 + top) / 24;
            let inside = (y as i32 + top) % 24;
            let mut word = ((x / 7) as u64 ^ ((line as u64) << 20)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            word = (word ^ (word >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let ink = word >> 61 > 3;
            let long = 300 + (line as u32 * 7919) % 700;
            Luma([if (5..17).contains(&inside) && ink && (80..long).contains(&x) { 30 } else { 250 }])
        })
    }

    fn video(img: &mut GrayImage, [l, t, r, b]: [u32; 4], time: u32) {
        for y in t..b {
            for x in l..r {
                let v = ((x / 40 * 3571) ^ (y / 40 * 9973) ^ (time * 7717)) % 230;
                img.put_pixel(x, y, Luma([v as u8]));
            }
        }
    }

    /// The way the screen comes: smaller, and as a JPEG.
    fn seen(img: &GrayImage) -> Grey {
        let small = image::imageops::resize(img, 1024, 576, image::imageops::FilterType::Triangle);
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 70).encode_image(&image::DynamicImage::ImageLuma8(small).to_rgb8()).unwrap();
        Grey::read(&out).unwrap()
    }

    #[test]
    fn a_page_that_moved() {
        for by in [9, 101, 333] {
            assert_eq!(scrolled(&seen(&page(600, 9999)), &seen(&page(600 + by, 9999)), None, false), Seen::Moved, "down {by}");
        }
        assert_eq!(scrolled(&seen(&page(600, 9999)), &seen(&page(540, 9999)), None, true), Seen::Moved);
    }

    #[test]
    fn a_page_at_its_end() {
        let p = seen(&page(600, 600));
        assert_eq!(scrolled(&p, &seen(&page(850, 600)), None, false), Seen::Still);
    }

    #[test]
    fn a_video_plays_and_the_page_stands_still() {
        let at = |top, time| {
            let mut p = page(top, 9999);
            video(&mut p, [700, 80, 1240, 420], time);
            seen(&p)
        };
        assert_eq!(scrolled(&at(600, 1), &at(600, 2), Some(&at(600, 3)), false), Seen::Still);
        // Nobody can say yet without the second look, but never that it scrolled
        assert_ne!(scrolled(&at(600, 1), &at(600, 2), None, false), Seen::Moved);
        assert_eq!(scrolled(&at(600, 1), &at(800, 2), Some(&at(800, 3)), false), Seen::Moved);
    }

    #[test]
    fn only_one_list_moved() {
        let at = |top| {
            let mut p = page(0, 0);
            let list = page(top, 9999);
            for y in 100..700 {
                for x in 900..1200 {
                    p.put_pixel(x, y, *list.get_pixel(x - 800, y));
                }
            }
            seen(&p)
        };
        assert_eq!(scrolled(&at(600), &at(700), None, false), Seen::Moved);
    }

    #[test]
    fn what_cannot_be_told() {
        let empty = seen(&GrayImage::from_pixel(1280, 720, Luma([250])));
        assert_eq!(scrolled(&empty, &empty, None, false), Seen::Unclear);
        // Another page altogether
        assert_eq!(scrolled(&seen(&page(0, 9999)), &seen(&page(5000, 9999)), None, false), Seen::New);
        // The other way round
        assert_ne!(scrolled(&seen(&page(600, 9999)), &seen(&page(700, 9999)), None, true), Seen::Moved);
        // A window came up over a part of it
        let mut over = page(600, 9999);
        video(&mut over, [200, 150, 900, 600], 5);
        assert_ne!(scrolled(&seen(&page(600, 9999)), &seen(&over), None, false), Seen::Moved);
    }

    /// Pictures of real pages: SKYRUST_PAGES = a folder with <name>.0.png, .1.png, .2.png and list.txt ("name up|down yes|no|?").
    #[test]
    #[ignore]
    fn on_pictures_of_pages() {
        let dir = std::path::PathBuf::from(std::env::var("SKYRUST_PAGES").unwrap());
        let mut wrong = 0;
        for line in std::fs::read_to_string(dir.join("list.txt")).unwrap().lines() {
            let [name, way, want] = line.split_whitespace().collect::<Vec<_>>()[..] else { continue };
            let look = |n: u32| seen(&image::open(dir.join(format!("{name}.{n}.png"))).unwrap().to_luma8());
            let (a, b, c) = (look(0), look(1), look(2));
            let at = std::time::Instant::now();
            let first = scrolled(&a, &b, None, way == "up");
            let took = at.elapsed().as_millis();
            let last = if first == Seen::Moved { first } else { scrolled(&a, &b, Some(&c), way == "up") };
            let said = match last { Seen::Moved => "yes", Seen::Still => "no", _ => "?" };
            // "?" is never wrong: then it goes by the whole picture, as before
            let bad = said != "?" && said != want;
            wrong += bad as u32;
            println!("{} {name}: {said}, wanted {want} ({took} ms)", if bad { "WRONG" } else if said == want { "ok   " } else { "open " });
        }
        assert_eq!(wrong, 0);
    }
}