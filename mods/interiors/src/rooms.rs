//! Which building is open and what that looks like. Screen px of the map at scale 1 (y down), the tiles in the view's own
//! grid: x grows to the front left, y to the back left, `x - y` is the row on the screen (larger = nearer).
use crate::pack::{Art, Pack, Room};
use crate::sets::{cell, number, Opens, Set, DOOR, SETS};
use std::path::Path;

/// All the package sees of the game.
pub trait World {
    fn tile(&self, x: i32, y: i32) -> Option<Tile<'_>>;
}
/// A tile's sprite ("tile_castle 136"), how tall that is, how far the ground is raised (px); `site`: still being built.
#[derive(Clone, Copy)]
pub struct Tile<'a> { pub sprite: &'a str, pub tall: f32, pub lift: f32, pub site: bool }

/// How to draw a tile of an open building: its sprite at `alpha` over the sprite of tile `ground`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look { pub alpha: f32, pub ground: Option<(i32, i32)> }

/// Something to draw in map row `row`; within a row, larger `layer`s over smaller ones (0 = the tiles).
#[derive(Debug, PartialEq)]
pub struct Piece { pub picture: Picture, pub at: [f32; 2], pub alpha: f32, pub row: i32, pub layer: i32 }
#[derive(Debug, PartialEq)]
pub enum Picture {
    /// x, y, w, h on the package's sheet; `at` = its top left corner.
    Sheet([u32; 4]),
    /// One of the game's sprites at this scale; `at` = its pivot.
    Game(String, f32),
}

/// The mouse rests this long (s) before a building opens; opening takes this long.
const REST: f32 = 0.25;
const FADE: f32 = 0.15;

/// A building: which, and its front corner tile.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Place { set: usize, x: i32, y: i32 }

impl Place {
    fn set(&self) -> &'static Set { &SETS[self.set] }
    fn standing(&self, w: &impl World) -> bool {
        w.tile(self.x, self.y).is_some_and(|t| !t.site && number(t.sprite, self.set().sheet) == Some(self.set().first))
    }
    /// The building tile (x, y) belongs to.
    fn find(w: &impl World, x: i32, y: i32) -> Option<Place> {
        let t = w.tile(x, y)?;
        SETS.iter().enumerate().find_map(|(set, s)| {
            let (right, left) = cell(number(t.sprite, s.sheet)? - s.first, s.size)?;
            Some(Place { set, x: x + right, y: y - left })
        }).filter(|p| p.standing(w))
    }
}

struct Open {
    at: Place,
    /// 0 closed .. 1 open.
    alpha: f32,
    /// The footprint's front corner on the screen.
    foot: [f32; 2],
    /// Tiles that fade out, and the tile whose sprite lies there instead.
    fades: Vec<((i32, i32), Option<(i32, i32)>)>,
    /// The keep's door tiles among them: their places on the screen (their doors' leaves hide too).
    doors: Vec<[f32; 2]>,
    work: Vec<Chore>,
    /// The lowest portcullis seen since the last `draw`: its bottom and top above the foot.
    gate: Option<[f32; 2]>,
}

pub struct Rooms { pack: Pack, turn: usize, over: Option<(Place, f32)>, open: Vec<Open>, clock: f32 }

fn px(x: i32, y: i32) -> [f32; 2] { [-(x + y) as f32 * 32.0, (x - y) as f32 * 16.0] }
fn smooth(t: f32) -> f32 { t * t * (3.0 - 2.0 * t) }

impl Rooms {
    pub fn load(dir: &Path) -> Result<Self, String> { Pack::load(dir).map(Self::new) }
    fn new(pack: Pack) -> Self { Rooms { pack, turn: 0, over: None, open: vec![], clock: 0.0 } }
    pub fn installed(dir: &Path) -> bool { Pack::installed(dir) }
    /// The sheet (width, height, RGBA) for the graphics card; it isn't kept.
    pub fn take_sheet(&mut self) -> ([u32; 2], Vec<u8>) { (self.pack.size, std::mem::take(&mut self.pack.pixels)) }

    /// Is anything open (then `draw` changes from frame to frame)?
    pub fn any(&self) -> bool { !self.open.is_empty() }

    /// `dt` seconds later: the map turned `turn` quarters, the mouse is on tile `under` (None: not on the map, or busy with
    /// something else). Returns the tiles whose `look` changed.
    pub fn step(&mut self, w: &impl World, turn: usize, under: Option<(i32, i32)>, dt: f32) -> Vec<(i32, i32)> {
        if turn != self.turn { (self.turn, self.over) = (turn, None); self.open.clear(); } // everything is drawn anew then
        self.clock = (self.clock + dt) % 3600.0;
        let over = under.and_then(|(x, y)| Place::find(w, x, y));
        self.over = over.map(|p| (p, self.over.filter(|o| o.0 == p).map_or(0.0, |o| o.1 + dt)));
        let wanted = self.over.filter(|o| o.1 >= REST).map(|o| o.0);
        if let Some(p) = wanted.filter(|p| self.open.iter().all(|o| o.at != *p)) {
            let men = self.room(p, false).map_or(0, |r| r.men.len());
            self.open.push(Open::new(w, p, (0..men).map(|k| Chore::new((p.x * 7919 + p.y * 104_729) as u32 + k as u32)).collect()));
        }
        let mut changed = vec![];
        self.open.retain_mut(|o| {
            let was = o.alpha;
            o.alpha = if o.at.standing(w) { (was + if Some(o.at) == wanted { dt } else { -dt } / FADE).clamp(0.0, 1.0) } else { 0.0 };
            if o.alpha != was { changed.extend(o.fades.iter().map(|f| f.0)); }
            o.alpha > 0.0 || Some(o.at) == wanted
        });
        let (pack, turn) = (&self.pack, self.turn);
        for o in &mut self.open {
            let Some(r) = room(pack, turn, o.at, false) else { continue };
            for (c, m) in o.work.iter_mut().zip(&r.men) { c.step(&m.chore, dt); }
        }
        changed
    }

    fn room(&self, p: Place, shut: bool) -> Option<&Room> { room(&self.pack, self.turn, p, shut) }

    /// How to draw tile (x, y); None = as ever.
    pub fn look(&self, x: i32, y: i32) -> Option<Look> {
        self.open.iter().find_map(|o| o.fades.iter().find(|f| f.0 == (x, y)).map(|f| Look { alpha: 1.0 - smooth(o.alpha), ground: f.1 }))
    }

    /// Would the game's object `sprite`, drawn at `b` (left, top, right, bottom) in map row `row`, hang in an open room?
    /// Call it for every object before `draw`: it also sees there whether a gate is down.
    pub fn hides(&mut self, sprite: &str, b: [f32; 4], row: i32) -> bool {
        self.open.iter_mut().any(|o| {
            let (s, [fx, fy], front_row) = (o.at.set(), o.foot, o.at.x - o.at.y);
            if !(front_row - 2 * s.size..=front_row + 1).contains(&row) { return false; } // on something behind or before it
            let side = s.size as f32 * 32.0 + 6.4;
            let within = b[0] > fx - side && b[2] < fx + side && b[3] < fy + 6.4 && b[1] > fy - s.tall - 32.0;
            let mid = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
            let front = within && s.hides.iter().any(|h| sprite.starts_with(h));
            if front && sprite.starts_with("body_gate-") && o.gate.is_none_or(|g| fy - b[3] < g[0]) { o.gate = Some([fy - b[3], fy - b[1]]); }
            let leaf = b[2] - b[0] < 96.0 && sprite.starts_with("anim_castle") && o.doors.iter().any(|d| (mid[0] - d[0]).abs() <= 32.0 && (-20.0..=160.0).contains(&(d[1] - mid[1])));
            let crack = sprite.starts_with("cracks ") || number(sprite, "anim_castle").is_some_and(|n| (94..=126).contains(&n));
            let (out, up) = ((mid[0] - fx).abs(), fy - mid[1] - (mid[0] - fx).abs() / 2.0);
            let edge = front_row - (out / 32.0) as i32; // the row of the wall at this place
            let on_wall = crack && row <= edge + 1 && out < s.size as f32 * 32.0 && up > 0.0 && up < s.opening;
            (front || leaf || on_wall) && smooth(o.alpha) > 0.5
        })
    }

    /// What the open rooms look like now.
    pub fn draw(&mut self) -> Vec<Piece> {
        let mut out = vec![];
        for k in 0..self.open.len() {
            let gate = self.open[k].gate.take();
            let o = &self.open[k];
            let Some(r) = self.room(o.at, gate.is_some_and(|[low, high]| low < 0.45 * high)) else { continue };
            let (n, alpha) = (o.at.set().size, smooth(o.alpha));
            if alpha <= 0.0 { continue; }
            let left = [o.foot[0] - n as f32 * 32.0, o.foot[1]]; // the room picture's bottom left corner
            // The picture stands along the two front edges: each 32 px strip in the row of its edge tile, so that whoever is
            // before or behind the building stays there.
            let row = |strip: i32| { let s = strip.clamp(0, 2 * n - 1); o.at.x - o.at.y - if s < n { n - 1 - s } else { s - n } };
            let front = |l: f32, w: f32| (l as i32 / 32..=(l + w - 1.0) as i32 / 32).map(row).max().unwrap_or(row(0));
            let whole = |a: &Art, row, layer| Piece {
                picture: Picture::Sheet(a.rect), at: [left[0] + a.at[0] as f32, left[1] - (a.at[1] + a.rect[3] as i32) as f32], alpha, row, layer };
            let ([x, y, w, h], [l, b]) = (r.art.rect, r.art.at);
            for s in l / 32..=(l + w as i32 - 1) / 32 {
                let (from, to) = (l.max(s * 32), (l + w as i32).min(s * 32 + 32));
                out.push(whole(&Art { rect: [x + (from - l) as u32, y, (to - from) as u32, h], at: [from, b] }, row(s), 1));
            }
            let edge = |a: &Art| front(a.at[0] as f32, a.rect[2] as f32);
            if let Some(a) = &r.roof { out.push(whole(a, row(0), 1)); }
            if let Some(a) = &r.outside { out.push(whole(a, edge(a) + 1, 2)); }
            for (m, c) in r.men.iter().zip(&o.work) {
                let a = &m.frames[c.frame()];
                if a.rect[2] > 0 { out.push(whole(a, edge(a), 2)); }
            }
            for (i, &[x, y, h]) in r.fires.iter().enumerate() {
                // the game's own fire: 48 frames, 160 px high with the foot 14 px and the pivot 19 px up
                let (k, f) = (h / 160.0, ((self.clock * 20.0) as usize + i * 29) % 48);
                out.push(Piece { picture: Picture::Game(format!("body_fire2-{}", 149 + 2 * f), k), at: [left[0] + x, left[1] - y - 4.6 * k],
                    alpha, row: front((x - 13.0).max(0.0), 26.0), layer: 3 });
            }
            if let Some(a) = &r.front { out.push(whole(a, edge(a), 3)); }
        }
        out
    }
}

/// The room's picture for this side of the map and this state of the gate.
fn room(pack: &Pack, turn: usize, p: Place, shut: bool) -> Option<&Room> {
    let s = p.set();
    let name = if s.turns && turn > 0 { format!("{}_t{turn}", s.name) } else if shut { format!("{}_shut", s.name) } else { s.name.into() };
    pack.rooms.get(&name).or_else(|| pack.rooms.get(s.name))
}

impl Open {
    fn new(w: &impl World, at: Place, work: Vec<Chore>) -> Self {
        let (s, n) = (at.set(), at.set().size);
        let [x, y] = px(at.x, at.y);
        let foot = [x, y + 16.0 - w.tile(at.x, at.y).map_or(0.0, |t| t.lift)];
        let (mut fades, mut doors) = (vec![], vec![]);
        if let Opens::Roof(flat) = s.opens {
            let own = |x: i32, y: i32| w.tile(x, y).filter(|t| number(t.sprite, s.sheet).is_some());
            for (x, y) in (0..n * n).map(|k| (at.x - k % n, at.y + k / n)) {
                if own(x, y).is_none_or(|t| t.tall <= flat) { continue; }
                // the nearest low tile of the building shows what its ground looks like
                let ground = (1..4i32).flat_map(|r| (-r..=r).flat_map(move |i| (-r..=r).map(move |j| (r, i, j)))).filter(|&(r, i, j)| i.abs().max(j.abs()) == r)
                    .map(|(_, i, j)| (x + i, y + j)).find(|&(x, y)| own(x, y).is_some_and(|t| t.tall <= 80.0));
                fades.push(((x, y), ground));
            }
        }
        if s.sheet == "tile_castle" {
            // the tiles before the two front edges; the ground further out shows under a door
            for (x, y, dx, dy) in (0..n).flat_map(|k| [(at.x + 1, at.y + k, 1, 0), (at.x - k, at.y - 1, 0, -1)]) {
                if !w.tile(x, y).and_then(|t| number(t.sprite, s.sheet)).is_some_and(|k| DOOR.contains(&k)) { continue; }
                let ground = (1..7).map(|i| (x + dx * i, y + dy * i)).find(|&(x, y)| w.tile(x, y).is_some_and(|t| t.tall <= 42.0 && number(t.sprite, s.sheet).is_none()));
                fades.push(((x, y), ground));
                let [cx, cy] = px(x, y);
                doors.push([cx, cy - w.tile(x, y).map_or(0.0, |t| t.lift)]);
            }
        }
        Open { at, alpha: 0.0, foot, fades, doors, work, gate: None }
    }
}

/// Somebody at work: round after round, now and then a break or a rest.
struct Chore { rng: u32, at: f32, pace: f32, rest: f32, idle: bool }

impl Chore {
    fn new(seed: u32) -> Self { let mut c = Chore { rng: seed | 1, at: 0.0, pace: 0.0, rest: 0.0, idle: false }; c.at = c.chance() * 40.0; c }
    fn chance(&mut self) -> f32 { self.rng ^= self.rng << 13; self.rng ^= self.rng >> 17; self.rng ^= self.rng << 5; (self.rng >> 8) as f32 / (1 << 24) as f32 }
    fn frame(&self) -> usize { if self.rest > 0.0 { 0 } else if self.idle { 40 + (self.at as usize).min(23) } else { (self.at as usize).min(39) } }
    fn step(&mut self, chore: &str, dt: f32) {
        // frames a second, then how often in 100 rounds he takes a break and how often he rests
        let [speed, pause, rest] = match chore {
            "hammer" => [22.0, 14.0, 22.0], "stir" => [18.0, 18.0, 12.0], "sweep" => [20.0, 14.0, 14.0], "drill" => [22.0, 18.0, 25.0],
            "dig" => [22.0, 16.0, 20.0], "grind" => [22.0, 14.0, 10.0], "pound" => [22.0, 14.0, 14.0], "pray" => [8.0, 22.0, 40.0],
            "read" => [10.0, 26.0, 20.0], "weave" => [16.0, 24.0, 10.0], "fletch" => [14.0, 26.0, 16.0], "whet" => [22.0, 20.0, 14.0],
            "throw" => [14.0, 24.0, 12.0], "write" => [14.0, 26.0, 14.0], _ => [16.0, 18.0, 15.0],
        };
        if self.pace == 0.0 { self.pace = speed * (0.88 + 0.24 * self.chance()); }
        if self.rest > 0.0 { self.rest -= dt; return; }
        self.at += dt * self.pace;
        if self.at < if self.idle { 24.0 } else { 40.0 } { return; }
        let after = std::mem::replace(&mut self.idle, false);
        (self.at, self.pace) = (0.0, speed * (0.88 + 0.24 * self.chance()));
        let dice = self.chance() * 100.0;
        if !after && dice < pause { (self.idle, self.pace) = (true, self.pace.min(14.0)); }
        else if dice < pause + rest { self.rest = 0.4 + 1.6 * self.chance(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Map(HashMap<(i32, i32), (String, f32, bool)>);
    impl World for Map {
        fn tile(&self, x: i32, y: i32) -> Option<Tile<'_>> { self.0.get(&(x, y)).map(|(s, tall, site)| Tile { sprite: s, tall: *tall, lift: 10.0, site: *site }) }
    }
    /// Building `name` with its front corner at (100, 50): low tiles at the front corner, tall ones behind.
    fn map(name: &str) -> Map {
        let s = SETS.iter().find(|s| s.name == name).unwrap();
        Map((0..s.size * s.size).map(|k| {
            let (r, l) = cell(k, s.size).unwrap();
            ((100 - r, 50 + l), (format!("{} {:03}", s.sheet, s.first + k), if r + l < 2 { 32.0 } else { 200.0 }, false))
        }).collect())
    }
    fn rooms() -> Rooms { Rooms::new(crate::pack::build(&crate::pack::tests::sample()).unwrap()) }

    #[test]
    fn opens_after_a_rest_and_closes_again() {
        let (mut r, mut w) = (rooms(), map("barracks"));
        let on = Some((97, 52)); // any tile of it
        assert_eq!(Place::find(&w, 97, 52), Some(Place { set: 12, x: 100, y: 50 }));
        for _ in 0..2 { assert!(r.step(&w, 0, on, 0.1).is_empty() && !r.any()); }
        assert!(r.step(&w, 0, None, 0.1).is_empty(), "the mouse left: the wait starts again");
        for _ in 0..3 { assert!(r.step(&w, 0, on, 0.1).is_empty()); }
        let changed = r.step(&w, 0, on, 0.075);
        assert_eq!(changed.len(), 22, "all but the three low tiles at the front");
        let l = r.look(98, 52).unwrap();
        assert!((l.alpha - 0.5).abs() < 0.01 && l.ground.is_some_and(|(x, y)| w.tile(x, y).unwrap().tall < 80.0), "{l:?}");
        assert_eq!((r.look(100, 50), r.look(101, 50)), (None, None));
        r.step(&w, 0, on, 0.1);
        assert_eq!(r.look(98, 52).unwrap().alpha, 0.0);
        assert!(r.step(&w, 0, on, 0.1).is_empty(), "open: nothing changes any more");
        r.step(&w, 0, None, 0.075);
        assert!(r.any() && r.look(98, 52).unwrap().alpha > 0.4);
        assert!(!r.step(&w, 0, None, 0.1).is_empty() && !r.any() && r.look(98, 52).is_none(), "closed, its tiles drawn once more");
        // torn down while open, being built, and the map turned
        for _ in 0..5 { r.step(&w, 0, on, 0.1); }
        assert!(r.any() && r.step(&w, 2, on, 0.1).is_empty() && !r.any(), "another side");
        for _ in 0..5 { r.step(&w, 2, on, 0.1); }
        w.0.get_mut(&(100, 50)).unwrap().2 = true;
        assert!(!r.step(&w, 2, on, 0.1).is_empty() && !r.any() && Place::find(&w, 97, 52).is_none());
    }

    #[test]
    fn stands_on_its_front_edges() {
        let (mut r, w) = (rooms(), map("barracks"));
        for _ in 0..5 { r.step(&w, 0, Some((100, 50)), 0.1); }
        let p = r.draw();
        let strips: Vec<&Piece> = p.iter().filter(|p| p.layer == 1).collect();
        assert_eq!(strips.iter().map(|p| p.row).collect::<Vec<_>>(), [46, 47, 48, 49, 50, 50, 49, 48, 47, 46], "left corner, front corner, right corner");
        // the front corner tile's bottom: (100, 50) is at -4800, 800; 16 px down, 10 px up on its ground
        assert_eq!((strips[0].at, strips[9].at[0] + 32.0), ([-4800.0 - 160.0, 806.0 - 39.0], -4800.0 + 160.0));
        assert!(strips.iter().all(|p| matches!(p.picture, Picture::Sheet([_, _, 32, 39])) && p.alpha == 1.0));
        let man = p.iter().find(|p| p.layer == 2).unwrap();
        assert_eq!((man.at, man.row), ([-4960.0 + 50.0, 806.0 - 8.0], 47), "at 50, 7 in the room, before the strip he stands in");
        let fire = p.iter().find(|p| p.layer == 3).unwrap();
        assert!(matches!(&fire.picture, Picture::Game(n, k) if n.starts_with("body_fire2-") && *k == 0.125), "{fire:?}");
        let on_it = [-4810.0, 700.0, -4790.0, 740.0];
        assert!(r.hides("anim_flags 003", on_it, 49) && !r.hides("body_archer-3", on_it, 49) && !r.hides("anim_flags 003", [-4500.0, 700.0, -4480.0, 740.0], 49));
        assert!(!r.hides("anim_flags 003", on_it, 53) && !r.hides("anim_flags 003", on_it, 39), "on a building before it, on one behind");
        let at_the_side = [-4910.0, 700.0, -4890.0, 740.0]; // 100 px left of the front corner: the wall there stands in row 47
        assert!(r.hides("cracks 003", at_the_side, 48) && !r.hides("cracks 003", at_the_side, 50));
    }

    #[test]
    fn people_work_rest_and_go_on() {
        let mut c = Chore::new(7);
        let mut seen = [0; 64];
        for _ in 0..60_000 { c.step("fletch", 1.0 / 60.0); seen[c.frame()] += 1; }
        assert!(seen.iter().all(|&n| n > 0), "{seen:?}");
    }
}
