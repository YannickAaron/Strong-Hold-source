//! His files, converted once: every room with what hangs in it, its people already cut out behind the furniture, all in
//! one picture sheet (`interiors.z`: zlib, RGBA) with a table (`interiors.txt`).
use crate::source::Files;
use image::RgbaImage;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;

/// A picture on the sheet: x, y (from the top left), width, height; `at` = its bottom left corner in the room's picture
/// (px right / up from that one's bottom left corner, which is the footprint's left corner on the front corner's height).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Art { pub rect: [u32; 4], pub at: [i32; 2] }

/// Somebody at work: 40 frames of the work, then 24 of a break.
pub struct Man { pub chore: String, pub frames: Vec<Art> }

#[derive(Default)]
pub struct Room {
    pub art: Art,
    /// Battlements before the opening, a patch of roof, a piece outside the footprint.
    pub front: Option<Art>,
    pub roof: Option<Art>,
    pub outside: Option<Art>,
    pub men: Vec<Man>,
    /// Fires: foot x, y in the room's picture, height.
    pub fires: Vec<[f32; 3]>,
}

pub struct Pack { pub rooms: HashMap<String, Room>, pub size: [u32; 2], pub pixels: Vec<u8> }

const WIDTH: u32 = 4096;
const MAX_HEIGHT: u32 = 8192;
/// A cell of his sheets of people, 8 in a row.
const MAN: [u32; 2] = [112, 104];
const FRAMES: u32 = 64;

fn png(f: &Files, name: &str) -> Result<Option<RgbaImage>, String> {
    let Some(b) = f.get(name) else { return Ok(None) };
    image::load_from_memory_with_format(b, image::ImageFormat::Png).map(|i| Some(i.to_rgba8())).map_err(|e| format!("{name}: {e}"))
}
/// The rows of a table: words.
fn rows<'a>(f: &'a Files, name: &str) -> Vec<Vec<&'a str>> {
    f.get(name).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("").lines().map(|l| l.split_whitespace().collect()).filter(|r: &Vec<_>| !r.is_empty()).collect()
}
fn num<T: std::str::FromStr>(row: &[&str], k: usize) -> Option<T> { row.get(k)?.parse().ok() }

/// The pictures on their way to the sheet.
#[derive(Default)]
struct Sheet(Vec<RgbaImage>);

impl Sheet {
    /// Adds the visible part of `img`, whose bottom left corner is at `at` in the room; its place comes with `pack`,
    /// until then `rect[0]` is its number. None: nothing to see.
    fn add(&mut self, img: &RgbaImage, at: [i32; 2]) -> Option<Art> {
        let (mut lo, mut hi) = ([u32::MAX; 2], [0; 2]);
        for (x, y, p) in img.enumerate_pixels() {
            if p[3] > 0 { (lo, hi) = ([lo[0].min(x), lo[1].min(y)], [hi[0].max(x + 1), hi[1].max(y + 1)]); }
        }
        if hi == [0; 2] { return None; }
        let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
        self.0.push(image::imageops::crop_imm(img, lo[0], lo[1], w, h).to_image());
        Some(Art { rect: [self.0.len() as u32 - 1, 0, w, h], at: [at[0] + lo[0] as i32, at[1] + (img.height() - hi[1]) as i32] })
    }

    /// Rows of pictures, the tallest first, with a gap so that none bleeds into its neighbour.
    fn pack(self) -> Result<(Vec<[u32; 2]>, [u32; 2], Vec<u8>), String> {
        let mut order: Vec<usize> = (0..self.0.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(self.0[i].height()));
        let (mut places, mut x, mut y, mut row) = (vec![[0; 2]; self.0.len()], 1, 1, 0);
        for i in order {
            let (w, h) = self.0[i].dimensions();
            if x + w + 1 > WIDTH { (x, y, row) = (1, y + row + 2, 0); }
            places[i] = [x, y];
            (x, row) = (x + w + 2, row.max(h));
        }
        let height = y + row + 1;
        if height > MAX_HEIGHT { return Err("its pictures don't fit on one sheet".into()); }
        let mut sheet = RgbaImage::new(WIDTH, height);
        for (img, &[x, y]) in self.0.iter().zip(&places) { image::imageops::replace(&mut sheet, img, x as i64, y as i64); }
        bleed(&mut sheet);
        Ok((places, [WIDTH, height], sheet.into_raw()))
    }
}

/// Gives invisible pixels next to visible ones their colour: scaled, the edges would get a dark rim.
fn bleed(img: &mut RgbaImage) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let src = img.clone().into_raw();
    let px: &mut [u8] = img;
    for i in 0..w * h {
        if src[i * 4 + 3] != 0 { continue; }
        let (x, y) = (i % w, i / w);
        let near = [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)];
        if let Some(j) = near.into_iter().flatten().find(|j| src[j * 4 + 3] != 0) { px.copy_within(j * 4..j * 4 + 3, i * 4); }
    }
}

/// `img` where nothing in the room stands before it: `depth` tells how near the room is at each px (red, from the bottom
/// left like the room), `far` how near `img` is.
fn behind(img: &mut RgbaImage, at: [i32; 2], depth: &RgbaImage, far: u8) {
    let (h, dh) = (img.height() as i32, depth.height() as i32);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (x, y) = (at[0] + x as i32, dh - 1 - (at[1] + h - 1 - y as i32));
        if x >= 0 && y >= 0 && x < depth.width() as i32 && y < dh && depth.get_pixel(x as u32, y as u32)[0] < far { p[3] = 0; }
    }
}

pub fn build(f: &Files) -> Result<Pack, String> {
    let (mut sheet, mut rooms) = (Sheet::default(), HashMap::new());
    let mut people: HashMap<String, Option<RgbaImage>> = HashMap::new();
    let mut names: Vec<&str> = f.keys().filter_map(|k| k.strip_suffix("_depth.png")).filter(|n| f.contains_key(&format!("{n}.png"))).collect();
    names.sort();
    for n in names {
        let (Some(mut pic), Some(depth)) = (png(f, &format!("{n}.png"))?, png(f, &format!("{n}_depth.png"))?) else { continue };
        // cloths and lamps, each on a picture like the room's (lamps: some on several, one below the other), hanging still
        let cloths = (0..).map(|k| format!("{n}_cloth{k}.png")).take_while(|c| f.contains_key(c));
        for layer in cloths.chain([format!("{n}_swing.png")]) {
            let Some(l) = png(f, &layer)? else { continue };
            let h = pic.height();
            for y in (0..l.height()).step_by(h as usize) {
                image::imageops::overlay(&mut pic, &*image::imageops::crop_imm(&l, 0, y, l.width(), h.min(l.height() - y)), 0, 0);
            }
        }
        let Some(art) = sheet.add(&pic, [0, 0]) else { continue };
        let mut room = Room { art, ..Default::default() };
        room.front = png(f, &format!("{n}_front.png"))?.and_then(|i| sheet.add(&i, [0, 0]));
        room.roof = png(f, &format!("{n}_roof.png"))?.and_then(|i| sheet.add(&i, [0, 0]));
        if let (Some(i), Some(r)) = (png(f, &format!("{n}_out.png"))?, rows(f, &format!("{n}_out.txt")).first()) {
            if let (Some(x), Some(y)) = (num(r, 0), num(r, 1)) { room.outside = sheet.add(&i, [x, y]); }
        }
        for r in rows(f, &format!("{n}_council.txt")) {
            let ("work", Some(who), Some(x), Some(y), Some(far), Some(turn)) = (r[0], r.get(1), num(&r, 2), num(&r, 3), num(&r, 4), num::<u32>(&r, 5)) else { continue };
            let file = format!("work_{who}_{turn}.png");
            if !people.contains_key(&file) { people.insert(file.clone(), png(f, &file)?); }
            let Some(s) = people[&file].as_ref().filter(|s| s.dimensions() == (MAN[0] * 8, MAN[1] * FRAMES / 8)) else { continue };
            let frames = (0..FRAMES).map(|k| {
                let mut i = image::imageops::crop_imm(s, k % 8 * MAN[0], k / 8 * MAN[1], MAN[0], MAN[1]).to_image();
                behind(&mut i, [x, y], &depth, far);
                sheet.add(&i, [x, y]).unwrap_or_default()
            }).collect();
            room.men.push(Man { chore: who.split('_').next().unwrap().trim_end_matches(['0', '1']).into(), frames });
        }
        for r in rows(f, &format!("{n}_flames.txt")) {
            let v: Vec<f32> = r.iter().filter_map(|t| t.parse().ok()).collect();
            let &[x, y, h, ref tops @ ..] = &v[..] else { continue };
            // shortcut: under a beam or a pot the fire gets smaller, his is cut off there; clip it if one looks wrong
            room.fires.push([x, y, tops.iter().fold(h, |h, t| h.min(t / 0.91))]);
        }
        rooms.insert(n.to_string(), room);
    }
    if rooms.is_empty() { return Err("no rooms in this version of Building Interiors".into()); }
    let (places, size, pixels) = sheet.pack()?;
    for r in rooms.values_mut() {
        let arts = [Some(&mut r.art), r.front.as_mut(), r.roof.as_mut(), r.outside.as_mut()].into_iter().flatten().chain(r.men.iter_mut().flat_map(|m| &mut m.frames));
        for a in arts.filter(|a| a.rect[2] > 0) { [a.rect[0], a.rect[1]] = places[a.rect[0] as usize]; }
    }
    Ok(Pack { rooms, size, pixels })
}

const TABLE: &str = "interiors.txt";
const SHEET: &str = "interiors.z";

impl Pack {
    fn table(&self) -> String {
        let mut s = format!("interiors 1 {} {}\n", self.size[0], self.size[1]);
        let art = |k: &str, a: &Art| { let ([x, y, w, h], [l, b]) = (a.rect, a.at); format!("{k} {x} {y} {w} {h} {l} {b}\n") };
        let mut names: Vec<_> = self.rooms.keys().collect();
        names.sort();
        for n in names {
            let r = &self.rooms[n];
            s += &format!("room {n}\n");
            s += &art("art", &r.art);
            for (k, a) in [("front", &r.front), ("roof", &r.roof), ("outside", &r.outside)] { if let Some(a) = a { s += &art(k, a); } }
            for m in &r.men {
                s += &format!("man {}\n", m.chore);
                for a in &m.frames { s += &art("f", a); }
            }
            for [x, y, h] in &r.fires { s += &format!("fire {x} {y} {h}\n"); }
        }
        s
    }

    /// Into `dir`: complete or not at all.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let new = dir.with_extension("new");
        let write = || -> std::io::Result<()> {
            let _ = std::fs::remove_dir_all(&new);
            std::fs::create_dir_all(&new)?;
            let mut z = flate2::write::ZlibEncoder::new(std::fs::File::create(new.join(SHEET))?, flate2::Compression::fast());
            z.write_all(&self.pixels)?;
            z.finish()?;
            std::fs::write(new.join(TABLE), self.table())?;
            if dir.exists() { std::fs::remove_dir_all(dir)?; }
            std::fs::rename(&new, dir)
        };
        write().map_err(|e| format!("{}: {e}", dir.display()))
    }

    pub fn installed(dir: &Path) -> bool { dir.join(TABLE).is_file() && dir.join(SHEET).is_file() }

    pub fn load(dir: &Path) -> Result<Pack, String> {
        let text = std::fs::read_to_string(dir.join(TABLE)).map_err(|e| e.to_string())?;
        let bad = |l: &str| format!("{}: {l}", dir.join(TABLE).display());
        let mut lines = text.lines();
        let head: Vec<&str> = lines.next().unwrap_or("").split(' ').collect();
        let ["interiors", "1", w, h] = head[..] else { return Err(bad("another version")) };
        let size: [u32; 2] = [w.parse().unwrap_or(0), h.parse().unwrap_or(0)];
        if size[0] != WIDTH || !(1..=MAX_HEIGHT).contains(&size[1]) { return Err(bad("size")); }
        let mut rooms: HashMap<String, Room> = HashMap::new();
        let mut name = String::new();
        for l in lines {
            let v: Vec<&str> = l.split(' ').collect();
            let art = || -> Option<Art> {
                let a = Art { rect: [num(&v, 1)?, num(&v, 2)?, num(&v, 3)?, num(&v, 4)?], at: [num(&v, 5)?, num(&v, 6)?] };
                let inside = |p: usize| a.rect[p].checked_add(a.rect[p + 2]).is_some_and(|e| e <= size[p]);
                (inside(0) && inside(1)).then_some(a)
            };
            if v[0] == "room" { name = v.get(1).ok_or_else(|| bad(l))?.to_string(); rooms.insert(name.clone(), Room::default()); continue; }
            let r = rooms.get_mut(&name).ok_or_else(|| bad(l))?;
            let ok = match v[0] {
                "art" => art().map(|a| r.art = a),
                "front" => art().map(|a| r.front = Some(a)),
                "roof" => art().map(|a| r.roof = Some(a)),
                "outside" => art().map(|a| r.outside = Some(a)),
                "man" => v.get(1).map(|c| r.men.push(Man { chore: c.to_string(), frames: vec![] })),
                "f" => art().and_then(|a| Some(r.men.last_mut()?.frames.push(a))),
                "fire" => (|| Some(r.fires.push([num(&v, 1)?, num(&v, 2)?, num(&v, 3)?])))(),
                _ => None,
            };
            ok.ok_or_else(|| bad(l))?;
        }
        if rooms.values().any(|r| r.men.iter().any(|m| m.frames.len() != FRAMES as usize)) { return Err(bad("people")); }
        let len = (size[0] * size[1] * 4) as usize;
        let mut pixels = Vec::with_capacity(len);
        let f = std::fs::File::open(dir.join(SHEET)).map_err(|e| e.to_string())?;
        flate2::read::ZlibDecoder::new(std::io::BufReader::new(f)).take(len as u64 + 1).read_to_end(&mut pixels).map_err(|e| e.to_string())?;
        if pixels.len() != len { return Err(format!("{}: damaged", dir.join(SHEET).display())); }
        Ok(Pack { rooms, size, pixels })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn file(img: &RgbaImage) -> Vec<u8> {
        let mut b = std::io::Cursor::new(vec![]);
        img.write_to(&mut b, image::ImageFormat::Png).unwrap();
        b.into_inner()
    }
    fn plain(w: u32, h: u32, c: [u8; 4]) -> RgbaImage { RgbaImage::from_pixel(w, h, image::Rgba(c)) }

    /// A barracks room of 320 x 40 with a lamp, a man half behind a cupboard and a fire, as his files are built.
    pub(crate) fn sample() -> Files {
        let mut room = plain(320, 40, [9, 9, 9, 255]);
        for x in 0..320 { room.put_pixel(x, 0, image::Rgba([0; 4])); } // nothing in the top row
        let mut lamp = plain(320, 80, [0; 4]);
        lamp.put_pixel(5, 45, image::Rgba([200, 1, 1, 255])); // the second of two layers: 5, 5 from the room's top left
        let depth = RgbaImage::from_fn(320, 40, |x, _| image::Rgba([if x < 50 { 10 } else { 255 }, 0, 0, 255])); // a cupboard at the left
        let mut man = plain(896, 832, [0; 4]);
        for k in 0..64 { for x in 0..20 { man.put_pixel(k % 8 * 112 + x, k / 8 * 104 + 103, image::Rgba([1, 200, 1, 255])); } } // his feet: 20 px in the bottom row
        HashMap::from([
            ("barracks.png".into(), file(&room)), ("barracks_swing.png".into(), file(&lamp)), ("barracks_depth.png".into(), file(&depth)),
            ("work_whet0_guard_3.png".into(), file(&man)),
            ("barracks_council.txt".into(), b"pile gear 1 2 3 0\r\nwork whet0_guard 40 7 100 3\r\ncrack 1 2 3 0 0\r\n".to_vec()),
            ("barracks_flames.txt".into(), b"100.5 20 36 999 18.2 999\n".to_vec()),
        ])
    }

    #[test]
    fn converts_and_loads_again() {
        let p = build(&sample()).unwrap();
        let r = &p.rooms["barracks"];
        assert_eq!((r.art.rect[2..].to_vec(), r.art.at), (vec![320, 39], [0, 0]), "the empty row is cut off, at the top");
        let px = |a: &Art, x: u32, y: u32| { let i = (((a.rect[1] + y) * p.size[0] + a.rect[0] + x) * 4) as usize; p.pixels[i..i + 4].to_vec() };
        assert_eq!(px(&r.art, 5, 4), [200, 1, 1, 255], "the lamp hangs in the room");
        assert_eq!((r.men.len(), &r.men[0].chore[..], r.men[0].frames.len()), (1, "whet", 64));
        let m = r.men[0].frames[63];
        assert_eq!((m.rect[2..].to_vec(), m.at), (vec![10, 1], [50, 7]), "the left half of him is behind the cupboard");
        assert_eq!(px(&m, 0, 0), [1, 200, 1, 255]);
        assert_eq!(r.fires, [[100.5, 20.0, 20.0]], "no higher than the pot above it");
        let dir = std::env::temp_dir().join(format!("shc-interiors-{}", std::process::id()));
        for _ in 0..2 { p.save(&dir).unwrap(); } // the second time over the first
        let q = Pack::load(&dir).unwrap();
        assert!(Pack::installed(&dir) && q.table() == p.table() && q.pixels == p.pixels && q.size == p.size);
        std::fs::write(dir.join(TABLE), p.table().replace("art 1 1 ", "art 9000 1 ")).unwrap();
        assert!(Pack::load(&dir).is_err(), "a picture outside the sheet");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!Pack::installed(&dir) && Pack::load(&dir).is_err() && build(&HashMap::new()).is_err());
    }

    /// SHC_INTERIORS_ZIP=his zip: all of it converts, and every building has its room.
    #[test]
    fn his_zip() {
        let Some(z) = std::env::var_os("SHC_INTERIORS_ZIP") else { return };
        let t = std::time::Instant::now();
        let p = build(&crate::source::open(&std::fs::read(z).unwrap()).unwrap()).unwrap();
        println!("{} rooms, {} people, {} fires on {:?} in {:.1?}", p.rooms.len(), p.rooms.values().map(|r| r.men.len()).sum::<usize>(), p.rooms.values().map(|r| r.fires.len()).sum::<usize>(), p.size, t.elapsed());
        for s in &crate::sets::SETS {
            for turn in if s.turns { 0..4 } else { 0..1 } {
                let r = &p.rooms[&if turn > 0 { format!("{}_t{turn}", s.name) } else { s.name.into() }];
                let (l, w) = (r.art.at[0], r.art.rect[2] as i32);
                assert!(l >= 0 && l + w <= s.size * 64 && r.art.rect[3] as f32 <= s.tall + 32.0, "{} {turn}: {:?}", s.name, r.art);
            }
        }
        assert!(["small_gate_shut", "large_gate_b_shut"].iter().all(|n| p.rooms.contains_key(*n)));
    }
}
