//! King of the Hill (ours; the skirmish lobby's other game mode next to conquest), on the engine's own King of the
//! Hill. The DLL has that mode's skeleton but nothing that counts (side-session-notes king-of-the-hill.md): the map
//! flag 0x183666168, a reserved neutral "hill player" 0x1837ed8c0 (no lord, no keep people, no goods), a score per
//! player (PlayerRecord +0x229c, the HUD's koth_scores) and game::end_check's win: a present player at 0 wins for its
//! team. On top of that, here:
//! - The hill: a round area in the middle of the map's main land with a square tower in its centre. At the start
//!   the tower belongs to the hill player (a free slot), with archers on it. If there's no safe site for both
//!   staircases, the circle stays a ground objective all game.
//! - Every game second (`SECOND` ticks) a side, a player with its allies (the sim's team table), scores a point when
//!   it has military units on the hill and nobody else has (the hill's guards count as a side that never scores);
//!   contested = nobody scores. Peasants and workers don't count. The engine's score counts down from the target.
//! - The fort: a side alone on the hill for `TAKE` seconds takes it: the old tower (or its ruins) goes, the side's
//!   strongest player there gets a new one on the spot. Its archers on the hill climb onto it; stairs on its north
//!   and south sides (they change hands with it) let anyone walk up. Both flights and their landings are immune
//!   to damage. The tower heals every tick and changes hands only by holding the hill.
//! - The first side to the target wins through end_check. A dead lord still knocks a player out as usual.
//! - The AI lords play it too (`lords`): they send troops to take the hill, reinforce it according to the opposition
//!   and the score, and keep a reserve at home (the sim's AI doesn't know the mode).
//! The rules read the sim between ticks and act through the engine's own functions (placement, demolition, spawn,
//! teleport, group orders), the same on every LAN peer. What lives outside the sim
//! memory (the hill, the counts, the capture clock) travels explicitly: a sidecar next to a save (`<save>.hill`), the
//! Go of a LAN hold (lan.rs), a replay's info block and seek snapshots (game_replay.rs; a replay replays the writes,
//! it only counts).
#![cfg_attr(not(feature = "live"), allow(dead_code))] // without the sim only the drawing builds
use crate::hud::{HudTri, Ui};
use crate::Vert;

/// Ticks per point: a game second at the default speed (40 ticks/s).
pub const SECOND: i32 = 40;
/// The hill's radius in tiles (the tower takes the middle 6×6).
pub const RADIUS: i32 = 8;
/// Game seconds a side must hold the hill alone to take its fort.
pub const TAKE: i32 = 20;
/// The lobby's targets: Short, Normal, Long.
pub const TARGETS: [i32; 3] = [180, 300, 600];
/// The lobby's names for them.
pub const LENGTHS: [&str; 3] = ["Short", "Normal", "Long"];
/// The lobby's game modes (lobby.rs picker): name, how you win, picture, the targets to pick from (`Lobby::hill`; none:
/// conquest, 0). A new mode = a row here plus its rules code.
pub const MODES: [(&str, &str, &str, &[i32]); 2] = [
    ("Conquest", "Last lord standing wins, together with his allies.", "shield_gauntlet", &[]),
    ("King of the Hill", "Hold the hill with soldiers to score 1 point per second while no enemies are on it. \
        If there is a fort, hold for 20 seconds to take it. The first side to the target wins.", "shield_crown", &TARGETS),
];

/// Game mode `hill`'s name: "Conquest", "King of the Hill · Normal".
pub fn mode_name(hill: i32) -> String {
    match TARGETS.iter().position(|&t| t == hill) {
        Some(k) => format!("{} · {}", crate::lang::tr(MODES[1].0), crate::lang::tr(LENGTHS[k])),
        None if hill > 0 => format!("{} · {}", crate::lang::tr(MODES[1].0), crate::lang::trf("{} points", &[&hill])),
        None => crate::lang::tr(MODES[0].0).to_string(),
    }
}
/// `Hill::holder` while only the hill's guards are on it.
pub const GUARDS: i32 = 9;
/// Ticks between orders and routine reinforcements. An enemy on the hill gets a response on the next order.
pub const ORDERS: i32 = 5 * SECOND;
pub const WAVE: i32 = 15 * SECOND;

/// The mode's state outside the sim. `score` and `holder` are by team id (the sim's team table, 1..8).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hill {
    pub target: i32,
    pub x: i32, // the centre tile (game coordinates); the tower's top-left is (x - 2, y - 2)
    pub y: i32,
    pub score: [i32; 9],
    pub holder: i32, // at the last count: a team, GUARDS, 0 = nobody, -1 = contested
    pub winner: i32, // the team that reached the target, 0 = none yet
    pub last: i32,   // the tick of the last count (a paused redraw or a reload never counts twice)
    pub keeper: i32, // the engine's hill player (0x1837ed8c0): the free slot the neutral fort started with, 0 = none
    pub taking: i32, // the team alone on the hill on its way to the fort, 0 = nobody
    pub since: i32,  // the tick capture, a contest or a vacancy began
    pub ground: bool, // no safe site for a tower, even after capture
    pub owner: i32,  // last rightful fort owner; 0 until built, -1 until a legacy save's first count
}

impl Hill {
    /// koth3 appends the site type and fort owner to the old save, replay and LAN fields.
    pub fn encode(&self) -> String {
        let mut v = vec![self.target, self.x, self.y, self.holder, self.winner, self.last, self.keeper, self.taking, self.since];
        v.extend(&self.score[1..]);
        let version = if self.owner < 0 { "koth2" } else {
            v.extend([self.ground as i32, self.owner]);
            "koth3"
        };
        format!("{version},{}", v.iter().map(i32::to_string).collect::<Vec<_>>().join(","))
    }
    pub fn decode(s: &str) -> Option<Hill> {
        let (version, fields) = s.trim().split_once(',')?;
        let v: Vec<i32> = fields.split(',').map(|t| t.parse().ok()).collect::<Option<_>>()?;
        let (ground, owner) = match (version, v.len()) {
            ("koth2", 17) => (false, -1), // learn the owner from the saved tower at the next count
            ("koth3", 19) if v[17] == 0 && (0..=8).contains(&v[18]) => (false, v[18]),
            ("koth3", 19) if v[17] == 1 && v[18] == 0 => (true, 0),
            _ => return None,
        };
        if v[0] <= 0 || !(0..800).contains(&v[1]) || !(0..800).contains(&v[2]) { return None; }
        let mut score = [0; 9];
        score[1..].copy_from_slice(&v[9..17]);
        Some(Hill { target: v[0], x: v[1], y: v[2], holder: v[3], winner: v[4], last: v[5], keeper: v[6], taking: v[7], since: v[8], score, ground, owner })
    }

    /// Optional state as bytes (empty = conquest), for LAN messages and replay files.
    pub fn bytes(h: &Option<Hill>) -> Vec<u8> { h.as_ref().map_or(vec![], |h| h.encode().into_bytes()) }
    pub fn from_bytes(b: &[u8]) -> Option<Hill> { std::str::from_utf8(b).ok().and_then(Hill::decode) }

    /// The sidecar of save `path` (`Crater Lake.sav` -> `Crater Lake.sav.hill`).
    pub fn sidecar(path: &std::path::Path) -> std::path::PathBuf {
        let mut s = path.as_os_str().to_owned();
        s.push(".hill");
        s.into()
    }
    pub fn read_beside(path: &std::path::Path) -> Option<Hill> { std::fs::read_to_string(Self::sidecar(path)).ok().and_then(|s| Hill::decode(&s)) }

    /// The hill's tiles: those within RADIUS of the centre.
    pub fn on(&self, x: i32, y: i32) -> bool { (x - self.x).pow(2) + (y - self.y).pow(2) <= RADIUS * RADIUS }
    /// The tower's footprint (6×6 from (x − 2, y − 2)).
    pub fn in_fort(&self, x: i32, y: i32) -> bool { (self.x - 2..self.x + 4).contains(&x) && (self.y - 2..self.y + 4).contains(&y) }
}

#[cfg(feature = "live")]
pub use sim::*;

#[cfg(feature = "live")]
mod sim {
    use super::*;
    use shc_sim::{buildings as b, core::TICK_COUNTER, ext::hill_flights as flights, game::player, mem::Mem, units};
    use std::collections::BTreeMap;

    /// The units object: +0 = slots in use + 1; record i at UN + i * 0x490: +0x6e4 state (2 alive), +0x6e6 type,
    /// +0x6ee owner, +0x71c / +0x71e tile x / y, +0x8f8 dead flag (UNITS.md, offsets from the object).
    const UN: u64 = 0x1867e53f0;
    /// eChimps CHIMP_TYPE_LORD.
    const LORD: i32 = 55;
    /// What climbs onto the fort: archers, crossbowmen, Arab archers, slingers.
    const LIFT: [i32; 4] = [22, 23, 70, 72];
    /// The fort's guards at the start (archers) and the most units its top takes.
    const GUARD_COUNT: i32 = 6;
    const SEATS: usize = 8;
    /// MAPPER_TOWER4, the square tower (eStructs 0x4d, 6×6), and its ruins' kind (MAPPER_TOWER4_DESTROYED 0x76).
    const TOWER: i32 = 0x71;
    const TOWER_KIND: i32 = 0x4d;
    const RUINS: i32 = 0x59;
    /// The engine's King of the Hill: the map flag, the hill player, game::end_check's latch (the game is over).
    const KOTH: u64 = 0x183666168;
    const HILL_PLAYER: u64 = 0x1837ed8c0;
    const OVER: u64 = 0x1837ebe84;
    /// Tiles units can't stand on: NAVIGATION.md's blocked mask, buildings and wall tops.
    const BLOCKED: u32 = 0x4a50_14b1 | 0x1000_0100;

    /// game::end_check's `present`: a network human or an AI lord.
    fn present(m: &Mem, p: u64) -> bool { m.i32(0x188571bbc + p * 4) != -1 || m.i32(0x188571c34 + p * 4) != 0 }
    /// Present and not out yet.
    fn playing(m: &Mem, p: u64) -> bool { present(m, p) && m.i32(player(p as u32) + 0x2210) == 0 }
    fn team(m: &Mem, p: u64) -> i32 { m.i32(0x1837ebecc + p * 4) }

    /// Each player's team (the sim's table 0x1837ebecc), 0 = not playing.
    pub fn sides(m: &Mem) -> [i32; 9] {
        std::array::from_fn(|p| if p > 0 && playing(m, p as u64) { team(m, p as u64).clamp(0, 8) } else { 0 })
    }

    /// The building on the hill's centre, if it is the tower or its ruins: (id, owner, kind).
    pub fn fort(m: &Mem, h: &Hill) -> Option<(i32, i32, i32)> {
        // Until the first capture in an eight-player game, even a square tower placed
        // exactly on the objective belongs to its builder. It must remain sellable.
        if h.ground || h.owner == 0 { return None; }
        let id = units::bld(m, units::tile(m, h.x, h.y)) as i32;
        (id > 0 && matches!(b::state(m, id), 1 | 2) && matches!(b::kind(m, id), TOWER_KIND | RUINS)
            && m.i16(b::rec(id) + 0xee) as i32 == h.x - 2 && m.i16(b::rec(id) + 0xf0) as i32 == h.y - 2)
            .then(|| (id, b::owner(m, id), b::kind(m, id)))
    }

    /// One thing a count decides (`Hill::update`) and `apply` does.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Act { Take(i32), Lift(i32, i32, i32) }

    /// A flight may have all five steps yet be impassable: the engine adds the step heights
    /// to the underlying slope. Walkers can only cross a rise of at most 16 between steps.
    fn stair_site(m: &Mem, x: i32, y: i32) -> bool {
        // buildings::place levels the footprint halfway between its highest and lowest tiles.
        let (mut lo, mut hi) = (255, 0);
        for ty in y - 2..=y + 3 {
            for tx in x - 2..=x + 3 {
                let z = m.u8(shc_sim::terrain::H45 + units::tile(m, tx, ty) as u64) as i32;
                (lo, hi) = (lo.min(z), hi.max(z));
            }
        }
        let level = (lo + hi) / 2;
        flights(x, y).iter().all(|&(tx, start, dy)| {
            let mut last = level + 90;
            for k in 0..6 {
                let t = units::tile(m, tx, start + k * dy);
                let Some(z) = shc_sim::ai::build::hill_step_height(m, t, k as usize) else { return false; };
                if (z as i32 - last).abs() > 16 { return false; }
                last = z as i32;
            }
            let entry = units::tile(m, tx, start + 6 * dy);
            units::flags(m, entry) & BLOCKED == 0 && (units::height(m, entry) as i32 - last).abs() <= 16
        })
    }

    impl Hill {
        /// Prefer the middle of the largest walkable region. Give every keep at least 40 tiles of clearance
        /// and penalise sites where the furthest start is over 50% farther away than the nearest one.
        pub fn new(m: &Mem, target: i32) -> Hill {
            let (mut lo, mut hi) = ((800, 800), (0, 0));
            let mut regions = std::collections::BTreeMap::new();
            let open = |x: i32, y: i32| units::valid_xy(m, x, y) && units::flags(m, units::tile(m, x, y)) & BLOCKED == 0;
            for y in 0..800 {
                for x in 0..800 {
                    if !units::valid_xy(m, x, y) { continue; }
                    (lo, hi) = ((lo.0.min(x), lo.1.min(y)), (hi.0.max(x), hi.1.max(y)));
                    let r = units::region(m, units::tile(m, x, y));
                    if r > 0 && open(x, y) { *regions.entry(r).or_insert(0) += 1; }
                }
            }
            let land = regions.iter().max_by_key(|&(r, n)| (*n, -(*r as i32))).map_or(0, |(&r, _)| r);
            let (cx, cy) = if lo.0 > hi.0 { (400, 400) } else { ((lo.0 + hi.0) / 2, (lo.1 + hi.1) / 2) };
            let ok = |x: i32, y: i32| open(x, y) && units::region(m, units::tile(m, x, y)) == land;
            let keeps: Vec<_> = (1..=8).filter(|&p| present(m, p)).map(|p| {
                let pr = player(p as u32);
                (m.i32(pr + 0x1d8), m.i32(pr + 0x1dc))
            }).collect();
            let rank = |x, y| {
                let (near, far) = keeps.iter().map(|&k| dist(k, (x, y)).isqrt())
                    .fold((2000, 0), |(lo, hi), d| (lo.min(d), hi.max(d)));
                let skew = (far - 3 * near / 2).max(0);
                ((40 - near).max(0), dist((cx, cy), (x, y)) + skew * skew, y, x)
            };
            let mut spots: Vec<_> = (cy - 100..=cy + 100).flat_map(|y| (cx - 100..=cx + 100).map(move |x| (x, y)))
                .filter(|&(x, y)| ok(x, y)).map(|(x, y)| rank(x, y)).collect();
            if spots.is_empty() {
                // The middle can be entirely water. Keep even a ground objective on walkable land.
                spots.extend((lo.1..=hi.1).flat_map(|y| (lo.0..=hi.0).map(move |x| (x, y)))
                    .filter(|&(x, y)| ok(x, y)).map(|(x, y)| rank(x, y)));
            }
            spots.sort_unstable();
            // A clear apron around the tower, both high-wall landings, all ten steps and room to enter
            // from either end. The engine allows walking on some terrain where it refuses to build walls.
            let site = spots.iter().find(|&&(short, _, y, x)| short == 0
                && (y-3..=y+4).all(|ty| (x-3..=x+4).all(|tx| ok(tx, ty)))
                && (y-9..=y+10).all(|ty| (x-1..=x+2).all(|tx| ok(tx, ty)))
                && stair_site(m, x, y));
            let (_, _, y, x) = site.or_else(|| spots.first()).copied().unwrap_or((0, 0, cy, cx));
            Hill { target, x, y, ground: site.is_none(), ..Default::default() }
        }

        pub fn protect(&self, m: &mut Mem) {
            let built = self.owner > 0 || (self.owner < 0 && fort(m, self).is_some());
            let marker = if self.ground || !built { 0 } else { units::tile(m, self.x, self.y) + 1 };
            if m.i32(shc_sim::ext::HILL_TILE) != marker { m.set_i32(shc_sim::ext::HILL_TILE, marker); }
        }

        /// A new game (every LAN peer the same): the hill, the engine's King of the Hill on (the flag, every player's
        /// score at the target), a free slot as the hill player (a team nobody playing has) with the tower and its
        /// guards. No free slot (8 players): no neutral fort, the first side to take the hill gets the tower.
        pub fn begin(m: &mut Mem, target: i32) -> Hill {
            let mut h = Hill::new(m, target);
            if !h.ground { h.keeper = (2..9u64).rev().find(|&p| !present(m, p)).map_or(0, |p| p as i32); }
            m.set_i32(KOTH, 1);
            m.set_i32(HILL_PLAYER, h.keeper);
            for p in 1..9u64 { if present(m, p) { m.set_i32(player(p as u32) + 0x229c, target); } }
            if h.keeper > 0 {
                let k = h.keeper as u64;
                let used: Vec<i32> = (1..9u64).filter(|&p| present(m, p)).map(|p| team(m, p)).collect();
                if used.contains(&team(m, k)) {
                    if let Some(t) = (1..=8).find(|t| !used.contains(t)) { m.set_i32(0x1837ebecc + k * 4, t); }
                }
                h.owner = h.keeper;
                build_fort(m, &h, h.keeper);
                if fort(m, &h).is_none() || !stairs_complete(m, &h) {
                    // Never strand guards if the engine couldn't build the complete fort.
                    remove_fort(m, &h);
                    h.ground = true;
                    h.keeper = 0;
                    h.owner = 0;
                    m.set_i32(HILL_PLAYER, 0);
                    return h;
                }
                for (x, y) in seats(&h).take(GUARD_COUNT as usize) {
                    let z = units::height(m, units::tile(m, x, y)) as i16;
                    units::helpers::spawn(m, h.keeper, h.keeper as i16, (x * 8) as i16, (y * 8) as i16, z, 22);
                }
            }
            h.protect(m);
            h
        }

        /// After a stepping tick: on a game second, count who is on the hill, score, and decide the fort (None = no
        /// count this tick). Reads only: `apply` writes.
        pub fn update(&mut self, m: &Mem) -> Option<Vec<Act>> {
            let tick = m.i32(TICK_COUNTER);
            if self.winner != 0 || tick == self.last || tick % SECOND != 0 || m.i32(OVER) != 0 { return None; }
            self.last = tick;
            let team = sides(m);
            let side = |o: usize| if o > 0 && o as i32 == self.keeper { GUARDS } else { team[o.min(8)] };
            let fort = fort(m, self).filter(|f| f.2 == TOWER_KIND);
            if let Some((_, p, _)) = fort { self.owner = p; }
            else if self.owner < 0 { self.owner = 0; }
            let garrison = fort.map_or(0, |f| team[f.1.clamp(0, 8) as usize]);
            let (mut on, mut men, mut seated, mut climb) = ([false; 10], [0; 9], 0, vec![]);
            for i in 1..m.i32(UN).clamp(0, 10_000) {
                let r = UN + i as u64 * 0x490;
                if m.i16(r + 0x6e4) != 2 || m.i16(r + 0x8f8) != 0 { continue; }
                let ty = m.i16(r + 0x6e6) as i32;
                let (o, x, y) = ((m.i16(r + 0x6ee) as usize).min(8), m.i16(r + 0x71c) as i32, m.i16(r + 0x71e) as i32);
                let s = side(o) as usize;
                if !(shc_sim::scenario::military(ty) || ty == LORD) || s == 0 || !self.on(x, y) { continue; }
                (on[s], men[o]) = (true, men[o] + 1);
                if garrison > 0 && garrison == s as i32 {
                    if self.in_fort(x, y) { seated += 1 } else if LIFT.contains(&ty) { climb.push(i) }
                }
            }
            let previous = self.holder;
            self.holder = match on.iter().filter(|&&b| b).count() { 0 => 0, 1 => on.iter().position(|&b| b).unwrap() as i32, _ => -1 };
            if self.holder <= 0 && previous != self.holder { self.since = tick; }
            let mut acts = vec![];
            if (1..=8).contains(&self.holder) {
                let s = &mut self.score[self.holder as usize];
                *s += 1;
                if *s >= self.target { self.winner = self.holder; }
            }
            // the fort: a side alone on the hill for TAKE seconds takes it (unless it is its own); its strongest player there
            let theirs = fort.is_some_and(|f| side(f.1.clamp(0, 8) as usize) == self.holder);
            if !self.ground && (1..=8).contains(&self.holder) && !theirs {
                if self.taking != self.holder { (self.taking, self.since) = (self.holder, tick); }
                else if tick - self.since >= TAKE * SECOND {
                    // With eight players the site may have been built on before the first capture.
                    // Keep scoring on the ground instead of demolishing somebody else's buildings.
                    if self.owner == 0 && !vacant_site(m, self) {
                        self.ground = true;
                    } else {
                        let p = (1..9).filter(|&p| team[p] == self.holder).max_by_key(|&p| (men[p], -(p as i32))).unwrap_or(1);
                        acts.push(Act::Take(p as i32));
                        self.owner = p as i32;
                    }
                    self.taking = 0;
                }
            } else {
                self.taking = 0;
            }
            // Allies share the same eight seats, including when a teammate owns the tower.
            let free = seats(self).filter(|&(x, y)| m.i16(units::TILE_HEAD + units::tile(m, x, y) as u64 * 2) == 0);
            for (u, (x, y)) in climb.into_iter().zip(free).take(SEATS.saturating_sub(seated)) { acts.push(Act::Lift(u, x, y)); }
            Some(acts)
        }
    }

    /// The fort's stairs: against the middle of its south and north sides a high wall piece (0x19: the tower takes
    /// walkers from a wall, not from stairs) and a flight of 5 down from it (0xb5, 80 high, .. 0xb9); placed the AI's
    /// way where the ground is free, else (standing already) handed to `p`
    /// (the tile's owner bits, as place_wall sets them). Anyone may walk them, as on any stairs.
    pub(super) fn stairs(m: &mut Mem, h: &Hill, p: i32) {
        const OWNER: u64 = shc_sim::terrain::W + 0xe1afe0;
        const FLAGS: u64 = shc_sim::terrain::W + 0x898400;
        for (x, y0, dy) in flights(h.x, h.y) {
            for k in 0..6 {
                let (y, t) = (y0 + dy * k, units::tile(m, x, y0 + dy * k) as u64);
                if !units::valid_xy(m, x, y) { break; }
                if m.u32(FLAGS + t * 4) & 0x900 != 0 { m.set_u8(OWNER + t, (m.u8(OWNER + t) & 0xf8) | (p as u8).wrapping_sub(1)); }
                else { shc_sim::ai::build::place_hill_step(m, p, x, y, k as usize); }
            }
        }
    }

    pub(super) fn stairs_complete(m: &Mem, h: &Hill) -> bool {
        flights(h.x, h.y).iter().all(|&(x, y, dy)| (0..6).all(|k| {
            let ty = y + k * dy;
            units::valid_xy(m, x, ty) && units::flags(m, units::tile(m, x, ty)) & 0x900 == if k == 0 { 0x100 } else { 0x900 }
        }))
    }

    fn remove_fort(m: &mut Mem, h: &Hill) {
        if let Some((id, _, _)) = fort(m, h) {
            shc_sim::setup::fc34a0(m, id);
            b::remove(m, id);
        }
    }

    fn vacant_site(m: &Mem, h: &Hill) -> bool {
        (h.y - 2..h.y + 4).all(|y| (h.x - 2..h.x + 4).all(|x| {
            let t = units::tile(m, x, y);
            units::bld(m, t) == 0 && units::flags(m, t) & BLOCKED == 0
        })) && stair_site(m, h.x, h.y)
    }

    fn build_fort(m: &mut Mem, h: &Hill, p: i32) {
        remove_fort(m, h);
        let clear = (h.y - 2..h.y + 4).all(|y| (h.x - 2..h.x + 4).all(|x| units::bld(m, units::tile(m, x, y)) == 0));
        if clear {
            b::place(m, p, h.x - 2, h.y - 2, TOWER, 6, 0, true);
            if fort(m, h).is_some() { stairs(m, h, p); }
        }
    }

    /// The tower's top, inner 4×4, row by row: where guards stand and climbers land.
    fn seats(h: &Hill) -> impl Iterator<Item = (i32, i32)> {
        let (x0, y0) = (h.x - 1, h.y - 1);
        (0..16).map(move |k| (x0 + k % 4, y0 + k / 4))
    }

    /// A count's writes: the engine's score (+0x229c = what each playing player's team still needs; 0 = the team
    /// wins, game::end_check), the fort changing hands (the old tower or its ruins demolished the engine's way, the
    /// new one placed if the footprint is clear), the climbers onto the tower.
    pub fn apply(m: &mut Mem, h: &Hill, acts: &[Act]) {
        for p in 1..9u64 {
            if playing(m, p) { m.set_i32(player(p as u32) + 0x229c, (h.target - h.score[team(m, p).clamp(0, 8) as usize]).max(0)); }
        }
        for &a in acts {
            match a {
                Act::Take(p) => build_fort(m, h, p),
                Act::Lift(u, x, y) => {
                    let z = units::height(m, units::tile(m, x, y)) as i32;
                    units::motion::teleport(m, u, x, y, z);
                }
            }
        }
    }

    /// Live's hook after every RunTick: count and act, and the AI lords' orders (`write`: not while a replay plays,
    /// whose recorded writes do).
    pub fn after_tick(h: &mut Option<Hill>, m: &mut Mem, write: bool) {
        if let Some(h) = h {
            // Heal normal damage. A lethal hit can remove the building within one engine tick;
            // restore it to its owner without making the team earn another capture.
            if write && m.i32(OVER) == 0 {
                if let Some((id, p, TOWER_KIND)) = fort(m, h) {
                    let r = b::rec(id);
                    m.set_i16(r + 0x10c, m.i16(r + 0x10e));
                    if m.i32(TICK_COUNTER) % SECOND == 0 && !stairs_complete(m, h) { stairs(m, h, p); }
                } else if h.owner > 0 && !h.ground { build_fort(m, h, h.owner); }
            }
            if let Some(acts) = h.update(m) {
                if write {
                    apply(m, h, &acts);
                    if h.winner == 0 && m.i32(TICK_COUNTER) % ORDERS == 0 { lords(m, h); }
                }
            }
        }
    }

    /// Unit groups (ai::groups): +0x34 serial, +0x40 state (2 in use), +0x5a leader, +0x5c size, +0x64c / +0x650
    /// the building an attack order is at (id, serial).
    const GROUPS: u64 = shc_sim::ai::A;
    pub(super) fn grp(g: i32) -> u64 { GROUPS + g as u64 * 0x688 }
    /// Unit i's group while it is one (in use, the serial it joined: +0x930 / +0x93c), 0 = none.
    pub(super) fn group(m: &Mem, i: i32) -> i32 {
        let r = UN + i as u64 * 0x490;
        let g = m.i16(r + 0x930) as i32;
        if g > 0 && m.i16(grp(g) + 0x40) == 2 && m.i32(grp(g) + 0x34) == m.i32(r + 0x93c) { g } else { 0 }
    }
    /// How close (tiles from the hill's centre) a force's leader gets before it fights.
    const FIGHT: i32 = RADIUS + 6;
    /// The troops a lord sends: no lord, engineers, laddermen, tunnelers, siege engines, healers or sappers.
    pub(super) fn fighter(ty: i32) -> bool { matches!(ty, 0x16..=0x1c | 0x25 | 0x46..=0x4c | 0x4e | 0x50..=0x53 | 0x55) }

    fn rec(i: i32) -> u64 { UN + i as u64 * 0x490 }
    fn pos(m: &Mem, i: i32) -> (i32, i32) { (m.i16(rec(i) + 0x71c) as i32, m.i16(rec(i) + 0x71e) as i32) }
    fn dist((x, y): (i32, i32), (a, b): (i32, i32)) -> i32 { (x - a).pow(2) + (y - b).pow(2) }
    fn shooter(m: &Mem, i: i32) -> bool { matches!(m.i16(rec(i) + 0x6e6), 22 | 23 | 70 | 72 | 74 | 76 | 82) }

    /// Open ground in the circle, grouped by nav region. The closest side can be cut off by water or walls.
    fn approaches(m: &Mem, h: &Hill, tower: bool) -> BTreeMap<i32, Vec<(i32, i32)>> {
        let mut spots = BTreeMap::new();
        for y in h.y - RADIUS..=h.y + RADIUS {
            for x in h.x - RADIUS..=h.x + RADIUS {
                if !h.on(x, y) || (tower && h.in_fort(x, y)) || !units::valid_xy(m, x, y) { continue; }
                let t = units::tile(m, x, y);
                let r = units::region(m, t) as i32;
                if r <= 0 || units::flags(m, t) & (BLOCKED | 0x800) != 0 { continue; }
                spots.entry(r).or_insert_with(Vec::new).push((x, y));
            }
        }
        spots
    }

    /// A safe hill needs only a garrison. Count all allies in the circle and on the road once each.
    fn reinforcements(enemies: usize, allies: usize, marching: usize, urgent: bool) -> usize {
        let wanted = if urgent { 32 } else if allies > 0 && enemies == 0 { SEATS }
            else { (2 * enemies + 4).clamp(12, 32) };
        wanted.saturating_sub(allies + marching)
    }

    #[test]
    fn reinforce_for_the_objective() {
        assert_eq!(reinforcements(0, SEATS, 0, false), 0, "allies have it covered");
        assert_eq!(reinforcements(6, 5, 11, false), 0, "enough troops on the way");
        assert!(reinforcements(10, 5, 11, false) > 0, "the fight grew");
        assert!(reinforcements(1, 0, 12, true) > 0, "an opponent can win soon");
    }

    fn can_climb(m: &Mem, i: i32) -> bool {
        m.i32(0x1803204e0 + m.i16(rec(i) + 0x6e6) as u64 * 4) != 0
    }

    /// Keep a quarter of the defenders at home (one in an emergency unless other guards cover it).
    /// Take mustering field troops first, then the nearest defenders.
    fn wave(m: &Mem, centre: (i32, i32), mut home: Vec<i32>, field: usize, count: usize, urgent: bool, guarded: bool) -> [Vec<i32>; 3] {
        let defender = |i| matches!(m.i16(rec(i) + 0xa82), 1 | 4);
        let defenders = home.iter().filter(|&&i| defender(i)).count();
        let reserve = if urgent { usize::from(!guarded) } else { ((defenders + field) / 4).clamp(2, 6) };
        home.sort_by_key(|&i| (defender(i), dist(pos(m, i), centre), i));
        home.truncate(home.len() - reserve.min(defenders));
        let count = count.min(home.len());
        let (mut shoot, mut rest): (Vec<i32>, Vec<i32>) = home.into_iter().partition(|&i| shooter(m, i));
        shoot.truncate((count * 2 / 3).max(count.saturating_sub(rest.len())));
        rest.truncate(count - shoot.len());
        // A rider leading infantry stops at the foot of the stairs. Give the
        // riders their own point in the circle so the foot soldiers can climb.
        let (foot, riders) = rest.into_iter().partition(|&i| can_climb(m, i));
        [shoot, foot, riders]
    }

    #[derive(Default)]
    struct Army {
        home: Vec<i32>,
        diggers: Vec<i32>,
        patrol: Vec<i32>,
        bodyguards: usize,
        force: Vec<(i32, Vec<i32>)>,
    }

    /// Hill groups are outside the lord's squad slots. Borrowed moat troops keep role 5 so they can
    /// return to slot 10 when there's a garrison. Bodyguards stay with the lord.
    fn army(m: &Mem, p: usize, n: i32, muster: bool) -> Army {
        let pr = player(p as u32);
        let keep = (m.i32(pr + 0x1d8), m.i32(pr + 0x1dc));
        let squads: Vec<i32> = (0..300u64).map(|k| (m.i16(pr + 0x48a0 + k * 2) as i32, m.i32(pr + 0x4af8 + k * 4)))
            .filter(|&(g, s)| g > 0 && m.i32(grp(g) + 0x34) == s).map(|(g, _)| g).collect();
        let mut a = Army::default();
        for i in 1..n {
            let r = rec(i);
            if !alive(m, i) || m.i16(r + 0x6ee) as usize != p || !fighter(m.i16(r + 0x6e6) as i32)
                || m.u8(r + 0xa6b) != 0 || m.i16(r + 0x8f6) == 1 { continue; }
            let (g, role) = (group(m, i), m.i16(r + 0xa82));
            if g <= 0 { continue; }
            if squads.contains(&g) {
                match role {
                    1 | 4 => a.home.push(i),
                    5 => a.diggers.push(i),
                    6 if dist(pos(m, i), keep) <= 40 * 40 => a.patrol.push(i),
                    7 if dist(pos(m, i), keep) <= 40 * 40 => a.bodyguards += 1,
                    2 | 16..=20 if muster && dist(pos(m, i), keep) <= 40 * 40 => a.home.push(i),
                    _ => {}
                }
            } else if matches!(role, 1 | 5) {
                match a.force.iter_mut().find(|f| f.0 == g) { Some(f) => f.1.push(i), None => a.force.push((g, vec![i])) }
            }
        }
        a
    }

    fn alive(m: &Mem, i: i32) -> bool { m.i16(rec(i) + 0x6e4) == 2 && m.i16(rec(i) + 0x8f8) == 0 }

    /// Rejoin the original moat squad only when enough troops remain on the hill.
    fn release_diggers(m: &mut Mem, p: usize, force: &mut [(i32, Vec<i32>)], h: &Hill, spare: &mut usize) {
        let pr = player(p as u32);
        let moat = m.i16(pr + 0x48b4) as i32;
        if moat <= 0 || m.i16(grp(moat) + 0x40) != 2 || m.i32(grp(moat) + 0x34) != m.i32(pr + 0x4b20) { return; }
        for (g, us) in force {
            us.retain(|&i| {
                let (x, y) = pos(m, i);
                if m.i16(rec(i) + 0xa82) != 5 || (*spare == 0 && h.on(x, y)) { return true; }
                if h.on(x, y) { *spare -= 1; }
                units::helpers::group_leave(m, GROUPS, i, *g);
                shc_sim::ai::groups::join(m, i, moat);
                false
            });
        }
    }

    /// Budget reinforcements per side. The nearest available ally leads, the others fill the gap
    /// and keep a reserve for follow-up attacks. Separate waves avoid leaving distant members behind.
    pub fn lords(m: &mut Mem, h: &Hill) {
        let tick = m.i32(TICK_COUNTER);
        let team = sides(m);
        let side = |o: usize| if o > 0 && o as i32 == h.keeper { GUARDS } else { team[o.min(8)] };
        let n = m.i32(UN).clamp(0, 10_000);
        let tower = fort(m, h).filter(|f| f.2 == TOWER_KIND);
        let centre = (h.x, h.y);
        // who is on the hill: (unit, side, on the tower)
        let men: Vec<(i32, i32, bool)> = (1..n).filter(|&i| alive(m, i)).filter_map(|i| {
            let (ty, (x, y)) = (m.i16(rec(i) + 0x6e6) as i32, pos(m, i));
            let s = side(m.i16(rec(i) + 0x6ee) as usize);
            (s != 0 && (shc_sim::scenario::military(ty) || ty == LORD) && h.on(x, y)).then(|| (i, s, tower.is_some() && h.in_fort(x, y)))
        }).collect();
        let spots = approaches(m, h, tower.is_some());
        let mut marching = [0usize; 9];
        let mut spare = men.iter().filter(|&&(_, s, _)| s == h.holder).count().saturating_sub(SEATS);
        let mut armies = vec![];
        for p in 1..9usize {
            let pu = p as u64;
            if team[p] == 0 || m.i32(0x188571c34 + pu * 4) == 0 || m.i32(0x188571bbc + pu * 4) != -1 { continue; }
            let (me, pr) = (team[p], player(p as u32));
            let opposed = men.iter().any(|&(_, s, _)| s != me && s != GUARDS);
            let mut a = army(m, p, n, opposed);
            if h.holder == me && h.taking == 0 {
                release_diggers(m, p, &mut a.force, h, &mut spare);
                a.force.retain(|(_, us)| !us.is_empty());
            }
            marching[me as usize] += a.force.iter().flat_map(|f| &f.1).filter(|&&i| {
                let (x, y) = pos(m, i);
                !h.on(x, y)
            }).count();
            let distance = dist((m.i32(pr + 0x1d8), m.i32(pr + 0x1dc)), centre).isqrt();
            armies.push((distance, p, opposed, a));
        }
        armies.sort_by_key(|&(distance, p, ..)| (distance, p));
        for (distance, p, opposed, Army { mut force, mut home, mut diggers, mut patrol, bodyguards }) in armies {
            let (me, pr) = (team[p], player(p as u32));
            let allies = men.iter().filter(|&&(_, s, _)| s == me).count();
            let finish = allies == 0 && h.target - h.score[me as usize] <= 15;
            // A slow column can spend most of a short game crossing a large map.
            let deadline = 60.max(distance * 2 / 3 + 20);
            let vacant = h.holder == 0 && tick - h.since >= 2 * WAVE;
            let urgent = vacant || finish || men.iter().any(|&(_, s, _)| s != me && s != GUARDS && h.target - h.score[s as usize] <= deadline);
            let defended = opposed && men.iter().any(|&(_, s, top)| s != me && top);
            let send = (opposed || finish || tick % WAVE == 0) && m.i32(pr + 0x38f0) < 1;
            // Use the same reachability check for dispatch and for the actual move, cached per region pair.
            let mut routes = BTreeMap::new();
            let mut reaches = |m: &mut Mem, i: i32, to: i32| {
                let from = units::region(m, m.i32(rec(i) + 0x72c)) as i32;
                *routes.entry((from, to)).or_insert_with(|| shc_sim::nav::route::route(m, p as i32, from, to, 0) != 0)
            };
            if send {
                let road = &mut marching[me as usize];
                let count = reinforcements(men.len() - allies, allies, *road, urgent || defended);
                let field = force.iter().map(|f| f.1.len()).sum::<usize>();
                if defended && count > 0 {
                    // The castle's escort stays home. Keep two guards with
                    // the workers and two on the moat, even on a last push.
                    for reserve in [&mut patrol, &mut diggers] {
                        reserve.sort_by_key(|&i| (dist(pos(m, i), centre), i));
                        home.extend(reserve.drain(..reserve.len().saturating_sub(2)));
                    }
                }
                home.retain(|&i| count > 0 && spots.keys().any(|&to| reaches(m, i, to)));
                if tick >= 2 * WAVE && count > 0 && field + home.len() <= 3 && diggers.len() > 2 {
                    diggers.sort_by_key(|&i| (dist(pos(m, i), centre), i));
                    diggers.truncate(diggers.len() - 2);
                    home.extend(diggers.into_iter().filter(|&i| spots.keys().any(|&to| reaches(m, i, to))));
                }
                // If the regular army is exhausted, a spare patrolman can reclaim an empty hill.
                // Leave at least two guards and never touch the lord's personal escort.
                let guarded = (vacant || finish) && patrol.len() + bodyguards >= 2 && home.len() <= 1;
                if guarded && home.is_empty() && *road == 0 && patrol.len() > 2 {
                    patrol.sort_by_key(|&i| (dist(pos(m, i), centre), i));
                    if let Some(i) = patrol.into_iter().find(|&i| spots.keys().any(|&to| reaches(m, i, to))) { home.push(i); }
                }
                for us in wave(m, centre, home, field, count, urgent, guarded) {
                    let g = band(m, p as i32, &us);
                    if g > 0 {
                        for &i in &us {
                            let (x, y) = pos(m, i);
                            if !h.on(x, y) { *road += 1; }
                            if m.i16(rec(i) + 0xa82) != 5 { m.set_i16(rec(i) + 0xa82, 1); }
                        }
                        force.push((g, us));
                    }
                }
            }
            let roof_target = men.iter().filter(|&&(_, s, _)| s != me).min_by_key(|&&(_, _, top)| !top);
            let roof_fight = roof_target.is_some_and(|t| t.2);
            let assault = opposed && roof_fight && force.iter().any(|(_, us)| us.iter().any(|&i| {
                !shooter(m, i) && dist(pos(m, i), centre) < 30 * 30
            }));
            let stalled = h.holder == -1 && tick - h.since >= 20 * SECOND && tick % (20 * SECOND) == 0;
            for (g, us) in force {
                let shooters = shooter(m, us[0]);
                // Once the roof is clear bring the infantry back to guard the approaches, freeing seats for bows.
                let (up, us): (Vec<i32>, Vec<i32>) = us.into_iter().partition(|&i| {
                    let (x, y) = pos(m, i);
                    tower.is_some() && (shooters || roof_fight) && h.in_fort(x, y)
                });
                let roof = if us.is_empty() { g } else { band(m, p as i32, &up) };
                if let Some(&(t, _, _)) = roof_target.filter(|_| roof > 0) { attack(m, roof, &up, t); }
                if us.is_empty() { continue; }
                let leader = m.i16(grp(g) + 0x5a) as i32;
                let (lx, ly) = pos(m, leader);
                // Commit to the stairs before entering bow range. Without anyone in the circle even
                // the first archers need to press in to interrupt the enemy's clock.
                let can_climb = us.iter().any(|&i| can_climb(m, i));
                if opposed && roof_fight && can_climb && (!shooters || (!assault && allies == 0)) && dist((lx, ly), centre) < 38 * 38 {
                    order(m, g, 6, h.x, h.y, 1000);
                    continue;
                }
                // Once the hill is contested, let bows cover the infantry from outside the ring.
                let cover = assault && shooters;
                let range = if cover || (opposed && roof_fight && !shooters) { 28 } else { FIGHT };
                if dist((lx, ly), centre) <= range * range && (cover || !shooters || allies > 0 || h.on(lx, ly)) {
                    let near = men.iter().filter(|&&(_, s, _)| s != me)
                        .min_by_key(|&&(i, _, top)| (top != shooters, if top { m.i32(units::u(i) + 0x3c8) } else { 0 }, dist(pos(m, i), (lx, ly)), i));
                    if let Some(&(t, _, top)) = near {
                        // A repeated attack through an obstruction can leave both sides stationary forever.
                        // Move to a reachable tile near the target before engaging again.
                        if stalled && !top && attacking(m, &us, t) {
                            let target = pos(m, t);
                            let flank = spots.iter().filter(|&(&to, _)| reaches(m, leader, to)).flat_map(|(_, tiles)| tiles)
                                .filter(|&&a| dist(a, (lx, ly)) > 4).min_by_key(|&&a| dist(a, target));
                            if let Some(&(x, y)) = flank { order(m, g, 6, x, y, 1000); continue; }
                        }
                        if !top || shooters {
                            attack(m, g, &us, t);
                            continue;
                        }
                        // Walk up the stairs to the guards. Mounted units can't climb (walk_to's type table).
                        if can_climb {
                            order(m, g, if stalled { 6 } else { 7 }, h.x, h.y, 1000);
                            continue;
                        }
                    }
                }
                // onto the hill, unless all are there or on their way (walking, +0x74e = 2, to a goal +0x744 on it)
                let away = us.iter().any(|&i| {
                    let (x, y) = pos(m, i);
                    (!h.on(x, y) || (tower.is_some() && h.in_fort(x, y)))
                        && !(m.i16(rec(i) + 0x74e) == 2 && h.on(m.i16(rec(i) + 0x744) as i32, m.i16(rec(i) + 0x746) as i32))
                });
                if away {
                    // Aim inside the rim so formation offsets still count. Fall back to the edge on tight maps.
                    let goal = spots.iter().filter(|&(&to, _)| reaches(m, leader, to)).flat_map(|(_, tiles)| tiles)
                        .min_by_key(|&&xy| (dist(xy, centre) > (RADIUS - 2).pow(2), dist(xy, (lx, ly))));
                    // Order 6 uses this exact tile. Order 7 can snap it back onto the tower.
                    if let Some(&(x, y)) = goal { order(m, g, 6, x, y, 1000); }
                }
            }
        }
    }

    fn attacking(m: &Mem, us: &[i32], t: i32) -> bool {
        let serial = m.i32(rec(t) + 0x6f0);
        us.iter().any(|&i| m.i16(rec(i) + 0x9f4) == 4 && m.i16(rec(i) + 0x9f6) as i32 == t && m.i32(rec(i) + 0x9f8) == serial)
    }

    fn attack(m: &mut Mem, g: i32, us: &[i32], t: i32) {
        if !attacking(m, us, t) { order(m, g, 4, t, m.i32(rec(t) + 0x6f0), 0); }
    }

    /// Group g's order (chore 0x24's FUN_18011da80), its members' arrived flags (+0x42c) dropped first
    /// (FUN_180125140, as the lord's turns do before sending a squad: a move skips arrived members).
    pub(super) fn order(m: &mut Mem, g: i32, what: i32, a: i32, b: i32, c: i32) {
        shc_sim::ai::groups::clear_hold(m, g);
        shc_sim::orders::f11da80(m, g, what, a, b, c);
    }

    /// `us` (p's) leave their groups for a new one (FUN_180118e80, FUN_180122fc0, FUN_18011c490: as the lord's
    /// defence turns regroup). 0 = none (no one, or no free group).
    pub(super) fn band(m: &mut Mem, p: i32, us: &[i32]) -> i32 {
        if us.is_empty() { return 0; }
        let g = shc_sim::ai::groups::new_group_top(m, p);
        if g <= 0 { return 0; }
        for &i in us {
            let cur = m.i16(UN + i as u64 * 0x490 + 0x930) as i32;
            if cur > 0 { shc_sim::units::helpers::group_leave(m, GROUPS, i, cur); }
            shc_sim::ai::groups::join(m, i, g);
        }
        g
    }

    /// The HUD's view: the hill, each player's team (0 = not playing), colours (endgame::radar_colours), names (text
    /// keys of AI lords, else plain names: you, the LAN game's humans by `names`, else "Player n"), the fort's owner
    /// (0 = in ruins / none) and guards left, the tick.
    pub fn board(h: &Hill, m: &Mem, me: i32, names: &[(i32, String)]) -> Board {
        let team = sides(m);
        let names = crate::endgame::player_names(m, me, names);
        let guards = (1..m.i32(UN).clamp(0, 10_000)).filter(|&i| {
            let r = UN + i as u64 * 0x490;
            m.i16(r + 0x6e4) == 2 && m.i16(r + 0x8f8) == 0 && h.keeper > 0 && m.i16(r + 0x6ee) as i32 == h.keeper
        }).count() as i32;
        let fort = fort(m, h).filter(|f| f.2 == TOWER_KIND).map_or(0, |f| f.1);
        let t = units::tile(m, h.x, h.y);
        let height = units::helpers::tile_height(m, t) - units::height(m, t) as i32; // the tower's top above the ground
        Board { hill: h.clone(), team, colours: crate::endgame::radar_colours(m), names, fort, guards, height, tick: m.i32(TICK_COUNTER) }
    }
}

/// What the HUD draws (HudState::hill). `fort` = the tower's owner (the hill player while neutral), 0 = none;
/// `height` = its top above the ground (height units, ×2 = world px).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board { pub hill: Hill, pub team: [i32; 9], pub colours: [u8; 9], pub names: [String; 9], pub fort: i32, pub guards: i32, pub height: i32, pub tick: i32 }

impl Board {
    /// The sides still playing, by their first player: (team, players).
    pub fn sides(&self) -> Vec<(i32, Vec<u8>)> {
        let mut v: Vec<(i32, Vec<u8>)> = vec![];
        for p in 1..9u8 {
            let t = self.team[p as usize];
            if t <= 0 { continue; }
            match v.iter_mut().find(|s| s.0 == t) { Some(s) => s.1.push(p), None => v.push((t, vec![p])) }
        }
        v
    }
    /// A team's colour index: its first player's (endgame::colour), 0 = none.
    pub fn colour(&self, team: i32) -> u8 {
        (1..9u8).find(|&p| self.team[p as usize] == team).map_or(0, |p| crate::endgame::colour(&self.colours, p))
    }
    /// The colour index the flag flies: the tower's owner's, neutral (0) for the hill player or no tower.
    pub fn flag(&self) -> u8 { if self.fort > 0 && self.fort != self.hill.keeper { crate::endgame::colour(&self.colours, self.fort as u8) } else { 0 } }
}

/// A low kerb of sandstone around the scoring tiles. Each stone rests on one tile, with
/// a gap at the stairs. Sort with the world so the tower, people and trees cover it.
pub fn ring(b: &Board, wx: i16, wy: i16, world: &crate::replay::World) -> Vec<(i32, crate::Tri)> {
    use crate::replay::{self, N};
    let h = &b.hill;
    const COUNT: usize = 56;
    let mut out = Vec::with_capacity(COUNT * 8);
    let paint = match h.holder {
        -1 => [0.84, 0.29, 0.08, 1.0],
        0 | GUARDS => [1.0, 0.78, 0.38, 1.0],
        side => crate::endgame::rgb(b.colour(side)),
    };
    for k in 0..COUNT {
        let (sn, cs) = (std::f32::consts::TAU * k as f32 / COUNT as f32).sin_cos();
        let r = RADIUS as f32 + 0.15;
        let (x, y) = (wx as f32 + cs * r, wy as f32 + sn * r);
        let (tx, ty) = (x.round() as i16, y.round() as i16);
        if !(0..N as i16).contains(&tx) || !(0..N as i16).contains(&ty) { continue; }
        let (gx, gy) = replay::from_west(world.rot, tx, ty);
        if b.fort > 0 && gx as i32 == h.x + i32::from((gy as i32) < h.y) { continue; }
        let i = ty as usize * N + tx as usize;
        // A stone can straddle the front edge of the tile's diamond. Draw after the
        // neighbouring ground as well, or that row clips the front of the stone.
        let row = replay::row(i) + 1;
        let z = world.tiles[i][5] as f32 * 2.0;
        let mut slab = |length: f32, width: f32, lift: f32, color: [f32; 4]| {
            let corner = |a: f32, b: f32| {
                let (u, v) = (x - sn * a + cs * b, y + cs * a + sn * b);
                Vert { pos: [-(u + v) * 32.0, (u - v) * 16.0 - z - lift], color, uv: [0.0; 2], team: [0.0; 4] }
            };
            let (a, b, c, d) = (corner(-length, -width), corner(length, -width), corner(length, width), corner(-length, width));
            out.push((row, (6, [a, b, c])));
            out.push((row, (6, [a, c, d])));
        };
        // Negative alpha is an untextured, translucent world colour (sprite.wgsl).
        let wide = k % 7 == 0;
        let width = if wide { 0.28 } else { 0.18 };
        let shade = [0.92, 0.81, 0.87, 0.96, 0.83][k % 5];
        slab(0.43, width + 0.04, -2.0, [0.20, 0.12, 0.06, -0.55]);
        slab(0.41, width, 0.0, [0.32, 0.20, 0.10, -0.85]);
        slab(0.38, width - 0.02, 2.0, [shade, shade * 0.85, shade * 0.6, -0.80]);
        if wide || (h.holder != GUARDS && h.holder != 0 && (h.holder != -1 || k % 2 == 0)) {
            slab(0.33, width - 0.075, 2.0, [paint[0], paint[1], paint[2], -0.72]);
        }
    }
    out.sort_by_key(|s| s.0);
    out
}

/// One point per uncontested game second. Stays put during contests and between captures.
fn hold_time(target: i32, score: i32) -> String {
    let left = target.saturating_sub(score).max(0);
    format!("{}:{:02}", left / 60, left % 60)
}

fn fit_name(ui: &mut Ui, name: &str, width: f32, size: f32) -> String {
    if ui.tw(name, size) <= width { return name.to_owned(); }
    let mut short = String::new();
    let mut left = width - ui.tw("...", size);
    for ch in name.chars() {
        left -= ui.tw(&ch.to_string(), size);
        if left < 0.0 { break; }
        short.push(ch);
    }
    short.push_str("...");
    short
}

/// The king is the scoring side, even while the fort still flies its previous
/// owner's flag. Return the panel and size button for the HUD's normal hit testing.
pub fn bar(ui: &mut Ui, out: &mut Vec<HudTri>, b: &Board, me: i32, cursor: [f32; 2]) -> ([f32; 4], [f32; 4]) {
    let (s, compact) = (ui.s, ui.hill_compact);
    const INK: [f32; 4] = [0.21, 0.095, 0.04, 1.0];
    const CREAM: [f32; 4] = [1.0, 0.91, 0.70, 1.0];
    const GOLD: [f32; 4] = [1.0, 0.78, 0.32, 1.0];
    let mut sides = b.sides();
    let hill = &b.hill;
    let mine = b.team.get(me as usize).copied().unwrap_or(0);
    sides.sort_by_key(|&(t, _)| t != mine);
    let name = |ui: &Ui, team: i32, ps: &[u8]| {
        if ps.len() > 1 { return crate::lang::trf("Team {}", &[&team]); }
        let key = &b.names[ps[0] as usize];
        let mut label = ui.text_of(key);
        // The built-in AI names include a title after the comma, e.g. "Rat, Duc ...".
        if key.starts_with("TEXT_") {
            if let Some(i) = label.find(',') { label.truncate(i); }
        }
        label
    };
    let king = sides.iter().find(|x| x.0 == hill.holder).map(|(t, ps)| name(ui, *t, ps));
    if compact { sides.retain(|&(t, _)| t == mine || (mine == 0 && t == hill.holder)); }
    let (bw, top, row) = if compact { (211.0, 32.0, 24.0) } else { (282.0, 79.0, 24.0) };
    let foot = top + row * sides.len() as f32;
    let bh = foot + if hill.taking > 0 { 30.0 } else { 6.0 };
    let (x0, y0) = (ui.w - (bw + 21.0) * s, 21.0 * s);
    let r = |x: f32, y: f32, ww: f32, hh: f32| [x0 + x * s, y0 + y * s, x0 + (x + ww) * s, y0 + (y + hh) * s];
    ui.img(out, "Panel_BG", r(1.0, 1.0, bw - 2.0, bh - 2.0), [1.0, 1.0, 1.0, 0.96]);
    ui.img(out, "Panel_BG", r(1.0, 31.0, bw - 2.0, bh - 32.0), [0.36, 0.30, 0.24, 1.0]);
    ui.img(out, "Panel_Divider", r(1.0, 28.0, bw - 2.0, 6.0), [1.0; 4]);
    ui.panel_frame(out, r(0.0, 0.0, bw, bh), s * 0.74, "Panel_Corner_");
    let button = r(bw - 36.0, 2.0, 32.0, 29.0);
    let hot = (button[0]..button[2]).contains(&cursor[0]) && (button[1]..button[3]).contains(&cursor[1]);
    ui.glow_bar(out, r(bw - 33.0, 4.0, 26.0, 25.0), hot, false, [1.0; 4]);
    Ui::fill(out, r(bw - 25.0, 15.5, 10.0, 2.0), CREAM);
    if compact { Ui::fill(out, r(bw - 21.0, 11.5, 2.0, 10.0), CREAM); }
    else {
        let crest = if b.flag() > 0 { crate::endgame::shield(b.flag()) } else { MODES[1].2 };
        ui.img_fit(out, crest, r(9.0, 4.0, 26.0, 26.0), [1.0; 4]);
        ui.text(out, "King of the Hill", x0 + 39.0 * s, y0 + 22.0 * s, 17.0, 1.0, 0.0, 0.0, INK);
        ui.text(out, &crate::lang::trf("{} points", &[&hill.target]), x0 + (bw - 40.0) * s, y0 + 21.0 * s, 13.0, 1.0, 0.0, 1.0, INK);
        ui.img(out, "Panel_Divider", r(3.0, 56.0, bw - 6.0, 6.0), [1.0; 4]);
        for (text, x, align) in [("Side", 12.0, 0.0), ("Score", 198.0, 1.0), ("Hold to win", bw - 11.0, 1.0)] {
            ui.text_sh(out, text, x0 + x * s, y0 + 74.0 * s, 12.0, align, CREAM);
        }
    }
    let (status, icon) = match king {
        Some(king) => (crate::lang::trf("King: {}", &[&king]), crate::endgame::shield(b.colour(hill.holder))),
        None if hill.holder == -1 => (crate::lang::tr("Contested!").to_string(), "shield_multiplayer"),
        None if hill.holder == GUARDS => (crate::lang::trf("Fort guards: {}", &[&b.guards]), MODES[1].2),
        None => (crate::lang::tr("Unclaimed").to_string(), MODES[1].2),
    };
    let status_y = if compact { 16.0 } else { 45.0 };
    let enemy = compact && mine > 0 && (1..=8).contains(&hill.holder) && hill.holder != mine;
    let right = if compact { bw - 39.0 } else { bw - 11.0 };
    let label = fit_name(ui, &status, right - 35.0 - if enemy { 42.0 } else { 0.0 }, 15.0);
    let start = if compact { 11.0 } else { (bw - ui.tw(&label, 15.0) - 26.0) / 2.0 };
    ui.img_fit(out, icon, r(start, status_y - 10.5, 21.0, 21.0), [1.0; 4]);
    if compact {
        ui.text(out, &label, x0 + (start + 25.0) * s, y0 + 21.0 * s, 15.0, 1.0, 0.0, 0.0, INK);
        if enemy {
            let left = hold_time(hill.target, hill.score[hill.holder as usize]);
            ui.text(out, &left, x0 + right * s, y0 + 21.0 * s, 14.0, 1.0, 0.0, 1.0, INK);
        }
    } else {
        let colour = if hill.holder == -1 { [1.0, 0.57, 0.32, 1.0] } else { GOLD };
        ui.text_sh(out, &label, x0 + (start + 25.0) * s, y0 + 50.0 * s, 15.0, 0.0, colour);
    }
    for (k, (t, ps)) in sides.iter().enumerate() {
        let y = top + row * k as f32;
        let (ours, active) = (mine == *t, hill.holder == *t);
        let text = if ours { GOLD } else { CREAM };
        if ours { ui.img(out, "Panel_BG", r(5.0, y, bw - 10.0, row), [0.61, 0.40, 0.18, 1.0]); }
        let score = hill.score[*t as usize];
        let left = hold_time(hill.target, score);
        let base = y0 + (y + 17.0) * s;
        if compact {
            let player = if ours { me as u8 } else { ps[0] };
            ui.img_fit(out, crate::endgame::shield(crate::endgame::colour(&b.colours, player)), r(10.0, y + 2.0, 20.0, 20.0), [1.0; 4]);
            if ours { ui.text_sh(out, "You", x0 + 34.0 * s, base, 14.0, 0.0, text); }
            ui.text_sh(out, &format!("{score}/{}", hill.target), x0 + 120.0 * s, base, 15.0, 1.0, text);
            ui.text_sh(out, &crate::lang::trf("{} to win", &[&left]), x0 + (bw - 10.0) * s, base, 13.0, 1.0, CREAM);
            continue;
        }
        for (j, &p) in ps.iter().enumerate().rev() {
            ui.img_fit(out, crate::endgame::shield(crate::endgame::colour(&b.colours, p)), r(9.0 + 8.0 * j as f32, y + 1.0, 20.0, 21.0), [1.0; 4]);
        }
        let nx = 33.0 + 8.0 * (ps.len() - 1) as f32;
        let bx = 104.0_f32.max(nx + 48.0);
        let track = 166.0 - bx;
        let label = if ours { crate::lang::tr("You").to_string() } else { fit_name(ui, &name(ui, *t, ps), bx - nx - 4.0, 14.0) };
        ui.text_sh(out, &label, x0 + nx * s, base, 14.0, 0.0, text);
        let c = crate::endgame::rgb(b.colour(*t));
        let fill = (track - 4.0) * (score as f32 / hill.target.max(1) as f32).clamp(0.0, 1.0);
        Ui::fill(out, r(bx, y + 5.0, track, 13.0), if active { GOLD } else { [0.61, 0.46, 0.29, 1.0] });
        Ui::fill(out, r(bx + 1.0, y + 6.0, track - 2.0, 11.0), [0.09, 0.05, 0.03, 1.0]);
        Ui::fill(out, r(bx + 2.0, y + 7.0, fill, 9.0), c);
        Ui::fill(out, r(bx + 2.0, y + 7.0, fill, 2.0), [1.0, 0.96, 0.77, 0.28]);
        Ui::fill(out, r(bx + 2.0, y + 14.0, fill, 2.0), [0.12, 0.04, 0.01, 0.4]);
        ui.text_sh(out, &score.to_string(), x0 + 198.0 * s, base, if ours { 18.0 } else { 15.0 }, 1.0, text);
        ui.text_sh(out, &left, x0 + (bw - 12.0) * s, base, 15.0, 1.0, text);
    }
    if hill.taking > 0 {
        ui.img(out, "Panel_Divider", r(3.0, foot - 2.0, bw - 6.0, 6.0), [1.0; 4]);
        let base = y0 + (foot + 19.0) * s;
        let elapsed = (b.tick - hill.since).clamp(0, TAKE * SECOND);
        ui.text_sh(out, "Taking fort", x0 + 11.0 * s, base, 14.0, 0.0, CREAM);
        let f = elapsed as f32 / (TAKE * SECOND) as f32;
        Ui::fill(out, r(99.0, foot + 8.0, bw - 148.0, 12.0), INK);
        Ui::fill(out, r(100.0, foot + 9.0, bw - 150.0, 10.0), [0.09, 0.05, 0.03, 1.0]);
        ui.img(out, "Panel_BG", r(101.0, foot + 10.0, (bw - 152.0) * f, 8.0), GOLD);
        ui.text_sh(out, &format!("{} s", TAKE - elapsed / SECOND), x0 + (bw - 11.0) * s, base, 14.0, 1.0, GOLD);
    }
    (r(0.0, 0.0, bw, bh), button)
}

#[test]
fn hold_time_counts_only_points_still_needed() {
    assert_eq!(hold_time(600, 0), "10:00");
    assert_eq!(hold_time(300, 181), "1:59");
    assert_eq!(hold_time(180, 179), "0:01");
    assert_eq!(hold_time(180, 180), "0:00");
}

#[test]
fn compact_scoreboard_toggles_without_affecting_the_match() {
    let Some(mut ui) = Ui::load(&crate::cache_dir().join("ui")) else { return };
    let mut st = crate::hud::HudState::default();
    st.lords.me = 3;
    st.hill = Some(Board {
        hill: Hill { target: 600, holder: 1, taking: 1, ..Default::default() },
        team: [0, 1, 2, 2, 3, 4, 5, 6, 7],
        names: std::array::from_fn(|p| format!("A long player name {p}")),
        ..Default::default()
    });
    let draw = |ui: &mut Ui| { ui.draw(&st, 1380.0, 820.0, [0.0; 2], 0, None); };
    draw(&mut ui);
    let toggle = [ui.w - 41.0 * ui.s, 37.0 * ui.s];
    let last_row = [ui.w - 120.0 * ui.s, 250.0 * ui.s];
    assert!(ui.over(last_row) && ui.click(toggle) && ui.hill_compact);
    draw(&mut ui);
    assert!(!ui.over(last_row) && ui.click(toggle) && !ui.hill_compact);
    draw(&mut ui);
    assert!(ui.over(last_row) && ui.actions.is_empty());
}

#[test]
fn encode_round_trip() {
    let h = Hill { target: 300, x: 402, y: 397, score: [0, 12, 0, 7, 0, 0, 0, 0, 1], holder: -1, winner: 0, last: 4000, keeper: 8, taking: 3, since: 3960, owner: 8, ground: false };
    assert_eq!(Hill::decode(&h.encode()), Some(h.clone()));
    assert_eq!(Hill::from_bytes(&Hill::bytes(&Some(h.clone()))), Some(h));
    let legacy = Hill::decode("koth2,300,402,397,-1,0,4000,8,3,3960,12,0,7,0,0,0,0,1").unwrap();
    assert_eq!((legacy.score[1], legacy.keeper, legacy.owner, legacy.ground), (12, 8, -1, false));
    assert_eq!(Hill::decode(&legacy.encode()), Some(legacy.clone()));
    let ground = Hill { ground: true, keeper: 0, owner: 0, taking: 0, ..legacy };
    assert_eq!(Hill::decode(&ground.encode()), Some(ground));
    assert_eq!((Hill::from_bytes(&[]), Hill::decode("koth2,0,1,2,0,0,0,0,0,0,0,0,0,0,0,0,0,0"), Hill::decode("koth1,1")), (None, None, None));
    assert_eq!(Hill::sidecar(std::path::Path::new("/s/Crater Lake.sav")), std::path::PathBuf::from("/s/Crater Lake.sav.hill"));
    let h = Hill { x: 400, y: 400, ..Default::default() };
    assert!(h.in_fort(398, 398) && h.in_fort(403, 403) && !h.in_fort(397, 400) && !h.in_fort(400, 404));
}

#[cfg(all(test, feature = "live"))]
pub mod tests {
    use super::*;
    use crate::live::Live;
    use shc_sim::{mem::Mem, units};

    /// Crater Lake vs the Rat (player 2), King of the Hill to `target` (the hill player = slot 8 with the fort), a
    /// small camera (fast ticks), first draw done; None = no game install.
    pub fn game(target: i32) -> Option<Live> {
        game_against(target, 0)
    }

    fn game_against(target: i32, ai: usize) -> Option<Live> {
        scenario("Crater Lake", target, vec![(ai, 0)])
    }

    fn scenario(name: &str, target: i32, ais: Vec<(usize, i32)>) -> Option<Live> {
        let map = crate::skirmish::maps_dir().join(format!("{name}.map"));
        if !map.exists() { return None; }
        let lobby = crate::skirmish::Lobby { ais, seed: 1234, hill: target, ..crate::skirmish::Lobby::new(map) };
        let mut l = Live::from_mem(crate::skirmish::start(&lobby).unwrap()).with_hill(lobby.hill);
        l.view = Some([0, 40, 0, 40]);
        l.records();
        Some(l)
    }

    /// `n` units of type `ty` for `owner` around (h.x, h.y) (the engine's spawn, FUN_18017ef30).
    pub fn spawn(m: &mut Mem, h: &Hill, owner: i32, ty: i32, n: usize) -> Vec<i32> {
        (0..n as i32).map(|k| {
            let (x, y) = (h.x + k % 3 - 1, h.y + k / 3 - 1);
            let z = units::height(m, units::tile(m, x, y)) as i16;
            units::helpers::spawn(m, owner, owner as i16, (x * 8) as i16, (y * 8) as i16, z, ty)
        }).collect()
    }

    /// The hill player's units alive.
    pub fn guards(m: &Mem, h: &Hill) -> Vec<i32> {
        (1..m.i32(0x1867e53f0)).filter(|&i| { let r = units::u(i); m.i16(r + 0x8c) == 2 && m.i16(r + 0x2a0) == 0 && m.i16(r + 0x96) as i32 == h.keeper }).collect()
    }

    /// Your units on the tower's footprint (its top).
    fn on_tower(m: &Mem, h: &Hill, us: &[i32]) -> usize {
        us.iter().filter(|&&i| { let r = units::u(i); m.i16(r + 0x8c) == 2 && h.in_fort(m.i16(r + 0xc4) as i32, m.i16(r + 0xc6) as i32) }).count()
    }

    /// Step until the next count (a game second) has run.
    pub fn second(l: &mut Live) { l.step(); while l.tick() % SECOND != 0 { l.step(); } }

    fn hill(l: &Live) -> Hill { l.hill.clone().unwrap() }

    #[test]
    fn ground_hill_scores_without_a_capture_clock() {
        let Some(mut l) = scenario("Caesarea Swampland", 180, vec![(2, 0); 3]) else { return };
        let h = hill(&l);
        assert!(h.ground && h.keeper == 0 && fort(l.mem_ref(), &h).is_none());
        spawn(l.mem(), &h, 1, 27, 1);
        for _ in 0..TAKE + 2 { second(&mut l); }
        let me = sides(l.mem_ref())[1];
        assert!(hill(&l).score[me as usize] > TAKE);
        assert_eq!((hill(&l).taking, hill(&l).owner, fort(l.mem_ref(), &h)), (0, 0, None));
    }

    #[test]
    fn fort_clear_of_keeps_and_both_stairs_complete() {
        for (name, players) in [("Trapesac Island", 6), ("Enclosure", 4), ("The Ford Across the River", 2), ("Upwards Alliance", 2)] {
            let Some(l) = scenario(name, 180, vec![(2, 0); players - 1]) else { continue };
            let h = hill(&l);
            assert!(fort(l.mem_ref(), &h).is_some() && stairs_complete(l.mem_ref(), &h), "{name}: {h:?}");
            for (x, y, dy) in shc_sim::ext::hill_flights(h.x, h.y) {
                let height = |k| units::height(l.mem_ref(), units::tile(l.mem_ref(), x, y + k * dy));
                for k in 0..6 { assert!(height(k).abs_diff(height(k + 1)) <= 16, "{name}: impassable step {k}"); }
            }
            for p in 1..=players as u32 {
                let pr = shc_sim::game::player(p);
                let (x, y) = (l.mem_ref().i32(pr + 0x1d8), l.mem_ref().i32(pr + 0x1dc));
                assert!((h.x - x).pow(2) + (h.y - y).pow(2) >= 40 * 40, "{name}: {h:?} keep {p}");
            }
        }
    }

    #[test]
    fn full_game_builds_the_first_fort_only_if_still_clear() {
        for blocked in [false, true] {
            let Some(mut l) = scenario("Hell on the Hill", 180, vec![(2, 0); 7]) else { return };
            let h = hill(&l);
            assert!(!h.ground && h.keeper == 0 && fort(l.mem_ref(), &h).is_none());
            if blocked {
                shc_sim::ai::build::place_wall(l.mem(), 1, h.x, h.y + 6, 0x19);
                assert_ne!(units::flags(l.mem_ref(), units::tile(l.mem_ref(), h.x, h.y + 6)) & 0x100, 0);
            }
            spawn(l.mem(), &h, 1, 27, 1);
            let me = sides(l.mem_ref())[1];
            for _ in 0..=TAKE { second(&mut l); }
            let h = hill(&l);
            assert_eq!(h.score[me as usize], TAKE + 1, "{h:?}");
            assert_eq!(h.ground, blocked);
            assert_eq!(fort(l.mem_ref(), &h).map(|f| f.1), (!blocked).then_some(1));
            assert_eq!(stairs_complete(l.mem_ref(), &h), !blocked);
        }
    }

    #[test]
    fn player_built_tower_before_first_capture_is_not_the_fort() {
        let Some(mut l) = scenario("Hell on the Hill", 180, vec![(2, 0); 7]) else { return };
        let h = hill(&l);
        shc_sim::buildings::place(l.mem(), 2, h.x - 2, h.y - 2, 0x71, 6, 0, true);
        let tile = units::tile(l.mem_ref(), h.x, h.y);
        let id = units::bld(l.mem_ref(), tile);
        assert!(id > 0);
        spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, 27, 1);
        for _ in 0..=TAKE { second(&mut l); }
        assert!(hill(&l).ground && hill(&l).owner == 0);
        assert_eq!(units::bld(l.mem_ref(), tile), id);
        assert!(!shc_sim::ext::hill_tower(l.mem_ref(), id as i32));
        assert!(!stairs_complete(l.mem_ref(), &h));
    }

    #[test]
    fn allied_lords_share_waves_and_tower_space() {
        let Some(mut l) = scenario("Crossroads", 300, vec![(2, 1), (2, 1)]) else { return };
        let h = hill(&l);
        while l.tick() < WAVE { second(&mut l); }
        let (a, b) = (force(l.mem_ref(), 2).0.len(), force(l.mem_ref(), 3).0.len());
        assert!(a > 0 && b > 0 && a + b == 16, "shared attack against six guards: {a} + {b}");
        apply(l.mem(), &h, &[Act::Take(2)]);
        let archers = spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 3, 22, 6);
        second(&mut l);
        assert!(on_tower(l.mem_ref(), &h, &archers) > 0, "an ally can garrison the tower");
    }

    #[test]
    fn sentinel_borrows_a_wave_but_keeps_diggers_at_home() {
        let Some(mut l) = scenario("Bow Ridge", 180, vec![(17, 0)]) else { return };
        let h = hill(&l);
        for _ in 0..90 {
            second(&mut l);
            if hill(&l).holder == -1 { break; }
        }
        let m = l.mem_ref();
        let moat = m.i16(shc_sim::game::player(2) + 0x48b4) as i32;
        assert!(moat > 0 && m.i16(grp(moat) + 0x5c) >= 2);
        assert!((1..m.i32(0x1867e53f0)).any(|i| {
            let r = units::u(i);
            m.i16(r + 0x96) == 2 && m.i16(r + 0x42a) == 5 && group(m, i) != moat
                && h.on(m.i16(r + 0xc4) as i32, m.i16(r + 0xc6) as i32)
        }), "moat troops contest the hill");
    }

    /// No scripted reinforcements: the Rat starts with spearmen. They have to climb the stairs to clear the
    /// guards; hanging around at the base left the hill contested indefinitely.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "8,000 ticks: cargo test --release")]
    fn ai_clears_the_guards_with_its_starting_army() {
        let Some(mut l) = game(300) else { return };
        let h = hill(&l);
        let rat = sides(l.mem_ref())[2] as usize;
        for _ in 0..200 { second(&mut l); }
        assert!(guards(l.mem_ref(), &h).is_empty() && hill(&l).score[rat] > TAKE, "{:?}", l.hill);
        assert_eq!(fort(l.mem_ref(), &h).map(|f| f.1), Some(2));
        let (sent, home) = force(l.mem_ref(), 2);
        assert!(home.len() >= 2, "kept a reserve");
        let bows: Vec<_> = sent.into_iter().filter(|&i| l.mem_ref().i16(units::u(i) + 0x8e) == 22).collect();
        assert!(on_tower(l.mem_ref(), &h, &bows) > 0, "room for the archers: {bows:?}");
    }

    /// A player already scoring from a full complement of guards. The Pig has to interrupt the clock and
    /// win the tower back with its own troops.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "6,000 ticks: cargo test --release")]
    fn ai_retakes_a_defended_hill() {
        let Some(mut l) = game_against(180, 2) else { return };
        let h = hill(&l);
        let mine = spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, 22, 6);
        second(&mut l);
        for g in guards(l.mem_ref(), &h) { units::helpers::apply_hit(l.mem(), mine[0], g, 10_000_000); }
        for _ in 0..30 { second(&mut l); }
        assert_eq!(fort(l.mem_ref(), &h).map(|f| f.1), Some(1));
        assert_eq!(on_tower(l.mem_ref(), &h, &mine), 6);
        for _ in 0..120 { second(&mut l); }
        let team = sides(l.mem_ref());
        assert_eq!(fort(l.mem_ref(), &h).map(|f| f.1), Some(2), "{:?}", l.hill);
        assert!(hill(&l).score[team[2] as usize] > TAKE && hill(&l).score[team[1] as usize] < 120);
    }

    /// The Rat used to lose this game without ever interrupting the clock.
    /// No troops are spawned for him; he needs his barracks and market.
    #[test]
    fn rat_recruits_and_wins_back_the_tower() {
        let Some(mut l) = game_against(180, 0) else { return };
        let h = hill(&l);
        let mine = spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, 22, 8);
        second(&mut l);
        for g in guards(l.mem_ref(), &h) { units::helpers::apply_hit(l.mem(), mine[0], g, 10_000_000); }
        let rat = sides(l.mem_ref())[2];
        let mut recruited = false;
        for sec in 2..=450 {
            second(&mut l);
            let m = l.mem_ref();
            if sec == 30 { assert_eq!(on_tower(m, &h, &mine), 8); }
            recruited |= (1..m.i32(units::OBJ)).any(|i| {
                let r = units::u(i);
                m.i16(r + 0x8c) == 2 && m.i16(r + 0x96) == 2 && m.i16(r + 0x8e) == 26
            });
            if hill(&l).winner != 0 { break; }
        }
        assert!(recruited);
        assert_eq!((hill(&l).owner, hill(&l).winner), (2, rat));
    }

    /// A scripted game: the engine's King of the Hill is on (the flag, slot 8 as the hill player, every score at the
    /// target) with the neutral tower and its 6 guards in the middle of the main land; the guards hold the hill (no
    /// score); your archers there contest it (the Rat's peasants don't count); with the guards dead you score and,
    /// alone for TAKE seconds, take the fort: the tower is rebuilt as yours and your archers climb onto it; a Rat
    /// swordsman contests it; then you reach the target and the engine's own King of the Hill check ends the game
    /// (Victory, you win). Nothing counts after the end.
    #[test]
    fn fort_guards_capture_and_win() {
        let Some(mut l) = game(30) else { return };
        let h = hill(&l);
        let m = l.mem_ref();
        assert!(units::valid_xy(m, h.x, h.y) && (h.x - 400).abs() < 80 && (h.y - 400).abs() < 80, "hill at {},{}", h.x, h.y);
        assert_eq!((m.i32(0x183666168), m.i32(0x1837ed8c0), h.keeper), (1, 8, 8), "engine KotH on, slot 8 the hill player");
        assert_eq!(fort(m, &h).map(|f| (f.1, f.2)), Some((8, 0x4d)), "the neutral square tower");
        let (me, rat) = (sides(m)[1], sides(m)[2]);
        let engine = |l: &Live| [1u32, 2].map(|p| l.mem_ref().i32(shc_sim::game::player(p) + 0x229c));
        assert!(me > 0 && rat > 0 && me != rat && engine(&l) == [30, 30], "teams {:?}, engine scores {:?}", sides(m), engine(&l));
        for _ in 0..2 { second(&mut l); }
        let b = board(&hill(&l), l.mem_ref(), 1, &[]);
        assert_eq!((b.hill.holder, b.hill.score, b.fort, b.guards), (GUARDS, [0; 9], 8, 6), "the guards hold it");
        spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 2, 1, 3); // the Rat's peasants
        let mine = spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, 22, 6); // your archers below the tower
        second(&mut l);
        assert_eq!(hill(&l).holder, -1, "your archers contest the guards");
        for g in guards(l.mem_ref(), &h) { units::helpers::apply_hit(l.mem(), mine[0], g, 10_000_000); }
        second(&mut l);
        let hl = hill(&l);
        assert_eq!((hl.holder, hl.score[me as usize], hl.taking, engine(&l)), (me, 1, me, [29, 30]), "yours: the engine's score counts down");
        let mut n = 0;
        while fort(l.mem_ref(), &h).map(|f| f.1) != Some(1) && n < TAKE + 2 { second(&mut l); n += 1; }
        assert_eq!(fort(l.mem_ref(), &h).map(|f| (f.1, f.2)), Some((1, 0x4d)), "after {n} s alone: your tower");
        assert_eq!(hill(&l).score[me as usize], TAKE + 1);
        second(&mut l);
        assert!(on_tower(l.mem_ref(), &h, &mine) >= 4, "your archers climbed onto it: {}", on_tower(l.mem_ref(), &h, &mine));
        assert_eq!(board(&hill(&l), l.mem_ref(), 1, &[]).flag(), crate::endgame::colour(&crate::endgame::radar_colours(l.mem_ref()), 1), "your flag");
        // a Rat swordsman arrives right before a count: contested, nobody scores
        let before = hill(&l).score[me as usize];
        while (l.tick() + 1) % SECOND != 0 { l.step(); }
        let theirs = spawn(l.mem(), &Hill { x: h.x + 6, ..h.clone() }, 2, 27, 1);
        l.step();
        assert_eq!((hill(&l).holder, hill(&l).score[me as usize], hill(&l).score[rat as usize]), (-1, before, 0), "contested");
        units::helpers::apply_hit(l.mem(), mine[0], theirs[0], 10_000_000);
        let mut n = 0;
        while hill(&l).winner == 0 && n < 40 { second(&mut l); n += 1; }
        let hl = hill(&l);
        assert_eq!((hl.winner, hl.score[me as usize], engine(&l)[0]), (me, 30, 0), "you reached the target");
        for _ in 0..3 { l.step(); }
        let end = crate::endgame::read(l.mem_ref()).expect("the engine's King of the Hill ended the game");
        assert_eq!((end.result, end.winners.iter().map(|w| w.0).collect::<Vec<_>>()), (1, vec![1]), "Victory: you win");
        assert_eq!(l.hud().hill.map(|b| b.hill.winner), Some(me));
        let frozen = l.hill.clone();
        for _ in 0..2 { second(&mut l); }
        assert_eq!(l.hill, frozen, "no counting after the end");
    }

    /// The fort comes with stairs (south and north, the hill player's) that a swordsman walks up onto its top, and it
    /// can't be destroyed: a blow far past its hit points leaves it standing at full health; once taken, the stairs
    /// are the new owner's.
    #[test]
    fn fort_has_stairs_and_stands() {
        let Some(mut l) = game(1000) else { return };
        let h = hill(&l);
        let m = l.mem_ref();
        let flags = |m: &Mem, x: i32, y: i32| m.u32(shc_sim::terrain::W + 0x898400 + units::tile(m, x, y) as u64 * 4);
        let owner = |m: &Mem, x: i32, y: i32| m.u8(shc_sim::terrain::W + 0xe1afe0 + units::tile(m, x, y) as u64) & 7;
        let steps: Vec<(i32, i32)> = (1..6).map(|k| (h.x, h.y + 4 + k)).chain((1..6).map(|k| (h.x + 1, h.y - 3 - k))).collect();
        let built: Vec<_> = steps.iter().filter(|&&(x, y)| flags(m, x, y) & 0x800 != 0).collect();
        assert_eq!(built.len(), 10, "stairs at {built:?} of {steps:?}");
        assert!(built.iter().all(|&&(x, y)| owner(m, x, y) as i32 == h.keeper - 1), "the hill player's");
        // a blow far past its hit points
        let (id, _, _) = fort(l.mem_ref(), &h).unwrap();
        let r = shc_sim::buildings::rec(id);
        let max = l.mem_ref().i16(r + 0x10e);
        l.mem().set_i16(r + 0x10c, 1);
        second(&mut l);
        assert_eq!((fort(l.mem_ref(), &h).map(|f| f.0), l.mem_ref().i16(r + 0x10c)), (Some(id), max), "standing, healed");
        // your swordsman walks up the stairs (the guards gone)
        let mine = spawn(l.mem(), &Hill { x: h.x + 1, y: h.y + 13, ..h.clone() }, 1, 27, 1)[0];
        for g in guards(l.mem_ref(), &h) { units::helpers::apply_hit(l.mem(), mine, g, 10_000_000); }
        let mut n = 0;
        // ponytail: re-ordered every second (a count's lift or a repath can stop it)
        while on_tower(l.mem_ref(), &h, &[mine]) == 0 && n < 60 { units::motion::walk_to(l.mem(), mine, h.x, h.y, 0); second(&mut l); n += 1; }
        let u = units::u(mine);
        let at = (l.mem_ref().i16(u + 0xc4), l.mem_ref().i16(u + 0xc6));
        assert_eq!(on_tower(l.mem_ref(), &h, &[mine]), 1, "on the tower after {n} s: at {at:?}");
        while fort(l.mem_ref(), &h).map(|f| f.1) != Some(1) && n < 120 { second(&mut l); n += 1; }
        assert_eq!(fort(l.mem_ref(), &h).map(|f| f.1), Some(1), "taken");
        assert!(built.iter().all(|&&(x, y)| owner(l.mem_ref(), x, y) == 0), "your stairs now");
    }

    #[test]
    fn hill_stairs_resist_direct_hits_splash_and_tunnellers() {
        use shc_sim::{buildings::fire, ext::hill_flights};
        let Some(mut l) = game(180) else { return };
        let h = hill(&l);
        let m = l.mem();
        for owner in [h.keeper, 1] {
            if owner == 1 { apply(m, &h, &[Act::Take(1)]); }
            for (x, start, dy) in hill_flights(h.x, h.y) {
                for k in 0..6 {
                    let y = start + k * dy;
                    let t = units::tile(m, x, y);
                    let height = units::height(m, t);
                    assert_eq!(fire::damage(m, t, x, y, 1, 0, 2, 1, 0), 0);
                    assert_eq!(units::height(m, t), height, "even a small hit could break the climb");
                    assert_eq!(fire::damage(m, t, x, y, 500, 0, 2, 1, 0), 0);
                    fire::ring_damage(m, t, x, y, 500, 2, 0);
                    units::natives::clear_tile(m, t, x, y);
                    assert_eq!(units::height(m, t), height);
                    assert!(stairs_complete(m, &h), "both flights intact before any repair tick");
                }
            }
        }
        // A wall beside the stairs still takes splash damage from the same impact.
        let (x, y) = (h.x, h.y + 7);
        let wall = units::tile(m, x + 1, y);
        shc_sim::ai::build::place_wall(m, 1, x + 1, y, 0x19);
        assert_ne!(units::flags(m, wall) & 0x100, 0);
        fire::ring_damage(m, units::tile(m, x, y), x, y, 500, 2, 0);
        assert_eq!(units::flags(m, wall) & 0x100, 0);
        assert!(stairs_complete(m, &h));
    }

    #[test]
    fn cannot_sell_the_fort_and_destruction_restores_the_owner() {
        use shc_sim::{buildings, commands};
        let Some(mut l) = game(180) else { return };
        let h = hill(&l);
        apply(l.mem(), &h, &[Act::Take(1)]);
        second(&mut l);
        let (id, _, _) = fort(l.mem_ref(), &h).unwrap();
        let serial = l.mem_ref().i32(buildings::rec(id) + 0xd8);
        let mut payload = (id as i16).to_le_bytes().to_vec();
        payload.push(100);
        payload.extend(serial.to_le_bytes());
        commands::execute(l.mem(), 1, commands::DELETE, &payload);
        assert_eq!(fort(l.mem_ref(), &h), Some((id, 1, 0x4d)));
        let step = units::tile(l.mem_ref(), h.x, h.y + 6);
        let mut payload = step.to_le_bytes().to_vec();
        payload.push(100);
        commands::execute(l.mem(), 1, commands::UNMARK, &payload);
        assert!(stairs_complete(l.mem_ref(), &h), "no selling the stairs either");
        let flags = shc_sim::terrain::FLAGS + step as u64 * 4;
        l.mem().set_u32(flags, 0);
        assert!(!stairs_complete(l.mem_ref(), &h));
        second(&mut l);
        assert!(stairs_complete(l.mem_ref(), &h), "lost steps repaired");
        shc_sim::setup::fc34a0(l.mem(), id);
        buildings::remove(l.mem(), id);
        assert_eq!(fort(l.mem_ref(), &h), None);
        l.step();
        assert_eq!(fort(l.mem_ref(), &h).map(|f| f.1), Some(1));
        assert!(stairs_complete(l.mem_ref(), &h));
    }

    /// p's defenders (AI role 1) outside its squads (its hill force, `lords`) and in them (at home).
    pub fn force(m: &Mem, p: i32) -> (Vec<i32>, Vec<i32>) {
        let pr = shc_sim::game::player(p as u32);
        let squad = |g: i32| (0..300u64).any(|k| m.i16(pr + 0x48a0 + k * 2) as i32 == g && m.i32(pr + 0x4af8 + k * 4) == m.i32(grp(g) + 0x34));
        (1..m.i32(0x1867e53f0)).filter(|&i| {
            let r = units::u(i);
            m.i16(r + 0x8c) == 2 && m.i16(r + 0x2a0) == 0 && m.i16(r + 0x96) as i32 == p && fighter(m.i16(r + 0x8e) as i32) && m.i16(r + 0x42a) == 1 && group(m, i) > 0
        }).partition(|&i| !squad(group(m, i)))
    }

    /// 9 crossbowmen and 9 macemen for the Rat, on the way from the hill to its keep (P+0x1d8 / +0x1dc).
    fn rat_troops(l: &mut Live, h: &Hill) {
        let pr = shc_sim::game::player(2);
        let (kx, ky) = (l.mem_ref().i32(pr + 0x1d8), l.mem_ref().i32(pr + 0x1dc));
        let at = |f: i32| Hill { x: h.x + (kx - h.x) * f / 10, y: h.y + (ky - h.y) * f / 10, ..h.clone() };
        spawn(l.mem(), &at(6), 2, 23, 9);
        spawn(l.mem(), &at(7), 2, 26, 9);
    }

    #[test]
    fn ai_responds_between_waves_and_keeps_a_reserve() {
        let Some(mut l) = game(300) else { return };
        let mut h = hill(&l);
        rat_troops(&mut l, &h);
        while l.tick() < WAVE - 2 * SECOND { second(&mut l); }
        spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, 27, 1);
        second(&mut l);
        let m = l.mem();
        let alarm = shc_sim::game::player(2) + 0x38f0;
        m.set_i32(alarm, 1);
        lords(m, &h);
        assert!(force(m, 2).0.is_empty(), "keep under attack");
        m.set_i32(alarm, 0);
        lords(m, &h);
        let (sent, home) = force(m, 2);
        assert!(!sent.is_empty() && home.len() > 1, "contest before the next wave");
        lords(m, &h);
        assert_eq!(force(m, 2).0, sent, "the wave already on its way is enough");
        h.score[sides(m)[1] as usize] = h.target - 30;
        lords(m, &h);
        let (more, reserve) = force(m, 2);
        assert!(more.len() > sent.len() && !reserve.is_empty(), "last-minute reinforcements");
    }

    #[test]
    fn ai_reclaims_an_empty_hill_between_waves_near_victory() {
        let Some(mut l) = game(180) else { return };
        let mut h = hill(&l);
        rat_troops(&mut l, &h);
        while l.tick() < 2 * ORDERS { second(&mut l); }
        let m = l.mem();
        let rat = sides(m)[2] as usize;
        let attacker = force(m, 2).1[0];
        for g in guards(m, &h) { units::helpers::apply_hit(m, attacker, g, 10_000_000); }
        assert!(guards(m, &h).is_empty());
        lords(m, &h);
        assert!(force(m, 2).0.is_empty());
        h.score[rat] = h.target - 10;
        lords(m, &h);
        let (sent, home) = force(m, 2);
        assert!(!sent.is_empty() && !home.is_empty());
    }

    /// The AI lords play the hill (`lords`): the Rat's crossbowmen and macemen (spawned towards its keep, put in its
    /// defender squads by its own military turn) are left alone until the first wave. It sends a mixed force
    /// and keeps a reserve. The crossbowmen and macemen fight the neutral guards, the Rat holds the
    /// hill alone and takes the fort: its tower, its crossbowmen climb onto it, it scores.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "13,000 ticks: cargo test --release")]
    fn ai_takes_the_hill() {
        let Some(mut l) = game(1000) else { return };
        let h = hill(&l);
        rat_troops(&mut l, &h);
        let rat = sides(l.mem_ref())[2];
        while l.tick() < WAVE - SECOND { second(&mut l); }
        let (sent, home) = force(l.mem_ref(), 2);
        assert!(sent.is_empty() && home.len() >= 18 && hill(&l).holder == GUARDS, "before the first wave: {} sent, {} home", sent.len(), home.len());
        second(&mut l);
        let (sent, home) = force(l.mem_ref(), 2);
        assert!(sent.len() >= 9 && home.len() >= 2, "the first wave: {} sent, {} home", sent.len(), home.len());
        for ty in [23, 26] { assert!(sent.iter().any(|&i| l.mem_ref().i16(units::u(i) + 0x8e) == ty), "missing type {ty}"); }
        while fort(l.mem_ref(), &h).map(|f| f.1) != Some(2) && l.tick() < 16_000 { second(&mut l); }
        let hl = hill(&l);
        assert_eq!(fort(l.mem_ref(), &h).map(|f| (f.1, f.2)), Some((2, 0x4d)), "the Rat's tower at {}: {hl:?}", l.tick());
        assert!(guards(l.mem_ref(), &h).is_empty() && hl.holder == rat && hl.score[rat as usize] > TAKE, "{hl:?}");
        // The faster macemen can now take the tower before the crossbowmen arrive.
        while l.tick() < 200 * SECOND { second(&mut l); }
        let (mut sent, _) = force(l.mem_ref(), 2);
        sent.retain(|&i| l.mem_ref().i16(units::u(i) + 0x8e) == 23);
        assert!(on_tower(l.mem_ref(), &h, &sent) >= 4, "its crossbowmen on its tower: {}", on_tower(l.mem_ref(), &h, &sent));
    }

    /// Force an autosave exactly when scoring changes both the sidecar and the engine's remaining score.
    #[test]
    fn autosave_counts_the_same_tick() {
        let Some(mut l) = game(1000) else { return };
        let h = hill(&l);
        let mine = spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, 22, 6);
        second(&mut l);
        for g in guards(l.mem_ref(), &h) { units::helpers::apply_hit(l.mem(), mine[0], g, 10_000_000); }
        while (l.tick() + 1) % SECOND != 0 { l.step(); }
        let dir = std::env::temp_dir().join(format!("shc-auto-hill-{}", std::process::id()));
        let path = dir.join("Autosave-1.sav");
        l.autosave_next = Some(path.clone());
        l.step();
        let saved = hill(&l);
        assert_eq!((saved.last, saved.score[sides(l.mem_ref())[1] as usize]), (l.tick(), 1));
        second(&mut l); // the worker must keep the original snapshot
        crate::saves::wait(&path);
        let back = Live::load(path.to_str().unwrap());
        assert_eq!(back.tick(), saved.last);
        assert_eq!(back.mem_ref().i32(shc_sim::game::player(1) + 0x229c), 999);
        assert_eq!(Hill::read_beside(&path), Some(saved));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A save mid-game keeps the mode: the engine's side (flag, hill player, scores, the tower, its guards) is in the
    /// save, the rest in its sidecar; the loaded game counts and takes the fort like the running one.
    #[test]
    fn save_and_load_keep_the_score() {
        let Some(mut l) = game(1000) else { return };
        let h = hill(&l);
        let mine = spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, 22, 6);
        second(&mut l); // the guards (spawned before the first tick) are live now
        for g in guards(l.mem_ref(), &h) { units::helpers::apply_hit(l.mem(), mine[0], g, 10_000_000); }
        for _ in 0..4 { second(&mut l); }
        for _ in 0..7 { l.step(); } // between two counts, on the way to the fort
        let dir = std::env::temp_dir().join(format!("shc-koth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("koth.sav");
        l.save(&path).unwrap();
        crate::saves::wait(&path);
        let saved = l.hill.clone();
        let me = sides(l.mem_ref())[1] as usize;
        assert!(saved.as_ref().is_some_and(|s| s.score[me] == 4 && s.taking == me as i32), "{saved:?}");
        let mut back = Live::load(path.to_str().unwrap());
        back.hill = Hill::read_beside(&path);
        back.view = Some([0, 40, 0, 40]);
        back.records();
        assert_eq!((&back.hill, back.tick()), (&saved, l.tick()), "loaded with the score");
        let m = back.mem_ref();
        assert_eq!((m.i32(0x183666168), m.i32(0x1837ed8c0), m.i32(shc_sim::game::player(1) + 0x229c)), (1, 8, 996), "the engine's side in the save");
        for _ in 0..TAKE { second(&mut l); second(&mut back); }
        assert_eq!(back.hill.as_ref().unwrap().score[me], 4 + TAKE);
        assert_eq!(back.hill, l.hill, "counts on like the running game");
        assert_eq!(fort(back.mem_ref(), &h).map(|f| f.1), Some(1), "and takes the fort");
        back.hill = None;
        back.save(&path).unwrap(); // a conquest save over it drops the sidecar
        crate::saves::wait(&path);
        assert!(!Hill::sidecar(&path).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A replay of a King of the Hill game (through its file) counts the same in playback, its recorded writes take
    /// the fort and end the game the same (no desync), and a seek (from a snapshot past the start) has the state of
    /// that frame.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "2,400 ticks: cargo test --release")]
    fn replay_counts_the_same() {
        use crate::game_replay::{restore, Player, Replay, Tap, SNAP_EVERY};
        let Some(mut l) = game(55) else { return };
        let h = hill(&l);
        let mine = spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, 22, 6);
        let mut hills = vec![]; // the state after every frame
        while l.tick() % SECOND != 0 || hills.is_empty() { l.step(); hills.push(l.hill.clone()); } // the guards live
        for g in guards(l.mem_ref(), &h) { units::helpers::apply_hit(l.mem(), mine[0], g, 10_000_000); }
        while hill(&l).winner == 0 && l.tick() < 5000 { l.step(); hills.push(l.hill.clone()); }
        for _ in 0..3 { l.step(); hills.push(l.hill.clone()); }
        assert!(crate::endgame::read(l.mem_ref()).is_some_and(|e| e.result == 1), "won");
        assert_eq!(fort(l.mem_ref(), &h).map(|f| f.1), Some(1), "the fort taken");
        let m = l.mem_ref().clone();
        let Some(Tap::Rec(r)) = &mut l.tap else { panic!() };
        let rep = r.replay(&m).unwrap();
        assert!(rep.frames.len() > SNAP_EVERY + 100, "{} frames", rep.frames.len());
        let path = std::env::temp_dir().join(format!("shc-koth-{}.shcreplay", std::process::id()));
        rep.write(&path).unwrap();
        let rep = Replay::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(rep.hill, Some(h.clone()), "the start's hill in the file");
        let mut p = Player::new(rep);
        let mut mm = restore(&p.replay.start);
        let mut ret = vec![0; shc_sim::hudstate::RET_LEN];
        let first = 1; // frame 0 = the first draw (no tick)
        while p.run(&mut mm, &mut ret) {
            if p.at > first { assert_eq!(p.hill, hills[p.at - first - 1], "frame {}", p.at); }
        }
        assert_eq!((p.desync, &p.hill), (None, &l.hill));
        assert_eq!(fort(&mm, &h).map(|f| f.1), Some(1), "the replay takes the fort");
        assert!(crate::endgame::read(&mm).is_some_and(|e| e.result == 1), "the replay ends the same");
        let to = SNAP_EVERY + 50;
        let (_, q) = p.seek(to, Default::default());
        assert_eq!(q.hill, hills[to - first - 1], "seek from the snapshot at {SNAP_EVERY}");
    }

    /// SHC_SAVES=<dir> (screenshots): `Hill.sav` (the neutral fort and its guards against your archers, contested),
    /// `HillTaken.sav` (your tower with your archers on it, the Rat's men close by), `HillWon.sav` (to 25: just won)
    /// and `HillAI.sav` (the Rat's waves fighting the guards), with their sidecars; prints SHC_FOCUS for the hill.
    #[test]
    #[ignore]
    fn write_hill_saves() {
        let Some(dir) = std::env::var_os("SHC_SAVES").map(std::path::PathBuf::from) else { return };
        let wait = |p: &std::path::Path| while crate::saves::pending(p) || !p.exists() { std::thread::sleep(std::time::Duration::from_millis(20)); };
        for (target, name) in [(300, "Hill.sav"), (300, "HillTaken.sav"), (25, "HillWon.sav")] {
            let Some(mut l) = game(target) else { return };
            let h = hill(&l);
            let mine = spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, 22, 6);
            spawn(l.mem(), &Hill { x: h.x - 5, y: h.y + 4, ..h.clone() }, 1, 24, 4);
            second(&mut l);
            if name != "Hill.sav" {
                for g in guards(l.mem_ref(), &h) { units::helpers::apply_hit(l.mem(), mine[0], g, 10_000_000); }
                while fort(l.mem_ref(), &h).map(|f| f.1) != Some(1) { second(&mut l); }
                for _ in 0..2 { second(&mut l); }
                spawn(l.mem(), &Hill { x: h.x + 12, ..h.clone() }, 2, 26, 3);
                while name == "HillWon.sav" && hill(&l).winner == 0 { second(&mut l); }
            }
            for _ in 0..3 { l.step(); }
            let path = dir.join(name);
            l.save(&path).unwrap();
            wait(&path);
            let (wx, wy) = crate::replay::to_west_pub(l.rotation(), h.x as i16, h.y as i16);
            println!("{name}: {:?}, SHC_FOCUS={wx},{wy}", l.hill);
        }
        // HillAI.sav: the Rat's waves at the hill (`lords`), shooting the guards off the tower, two of them down
        let Some(mut l) = game(300) else { return };
        let h = hill(&l);
        rat_troops(&mut l, &h);
        second(&mut l); // the guards live
        while guards(l.mem_ref(), &h).len() > 4 && l.tick() < 16_000 { second(&mut l); }
        let path = dir.join("HillAI.sav");
        l.save(&path).unwrap();
        wait(&path);
        let (wx, wy) = crate::replay::to_west_pub(l.rotation(), h.x as i16, (h.y + 4) as i16);
        println!("HillAI.sav: tick {} {:?}, SHC_FOCUS={wx},{wy}", l.tick(), l.hill);
    }
}
