//! A forecast from the board at this instant. No enemy orders, stockpiles,
//! AI state, player identity or stealth units enter observations or labels.
use bytemuck::{Pod, Zeroable};
use shc_sim::{ai, buildings as b, ext, game::player, mem::Mem, units};
use std::{collections::VecDeque, fs, path::PathBuf};

#[path = "opponent_weights.rs"]
mod net;

pub const PERIOD: i32 = 400;
pub type Features = [i8; 56];

fn side(m: &Mem, p: i32) -> i32 {
    m.i32(0x1837ebecc + p as u64 * 4)
}
fn dist(a: (i32, i32), b: (i32, i32)) -> i32 {
    (a.0 - b.0).abs().max((a.1 - b.1).abs())
}

/// One history per ordered pair. Counts are compressed before differencing
/// so the model sees the same representation offline and in a new game.
#[derive(Clone, Copy, Default, Pod, Zeroable)]
#[repr(C)]
pub struct History {
    last: [i8; 8],
    samples: u32,
    contacts: u32,
    since: u32,
    waves: u32,
    close: u32,
}

impl History {
    pub fn sample(&mut self, m: &Mem, p: i32, q: i32, tick: i32) -> Option<(Features, bool)> {
        if side(m, p) == side(m, q) || ai::build::lord_unit(m, p) == 0 || ai::build::lord_unit(m, q) == 0 {
            return None;
        }
        let (home, enemy) = (ext::raid_home(m, p)?, ext::raid_home(m, q)?);
        let mut a = [0i32; 56];
        let mut closest = 800;
        let mut fourth = [800; 4];
        for i in 1..m.i32(units::OBJ) {
            let u = units::u(i);
            if m.i16(u + 0x8c) != 2 || m.i16(u + 0x2a0) != 0 {
                continue;
            }
            let owner = m.i16(u + 0x96) as i32;
            let kind = m.i16(u + 0x8e);
            if !(1..=8).contains(&owner)
                || !matches!(kind,22..=28 | 39..=41 | 58 | 59 | 70..=72 | 74..=76 | 78..=80 | 82..=85)
            {
                continue;
            }
            let at = (m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32);
            let d = dist(home, at);
            if owner != q {
                if owner == p {
                    a[17] += 1;
                    a[18] += (d <= 40) as i32;
                } else if side(m, owner) == side(m, p) {
                    a[19] += (d <= 55) as i32;
                } else {
                    a[20] += (d <= 64) as i32;
                    a[21] += (dist(enemy, at) <= 48) as i32;
                }
                continue;
            }
            let away = dist(enemy, at);
            closest = closest.min(d);
            if d < fourth[3] {
                fourth[3] = d;
                fourth.sort_unstable();
            }
            a[0] += 1;
            a[match kind {
                28 | 74 => 1,
                22 | 23 | 70 | 72 | 76 | 82 => 2,
                39..=41 | 58 | 59 => 3,
                25 | 27 | 75 => 4,
                _ => 5,
            }] += 1;
            a[6] += (away > 32) as i32;
            a[7] += (away > 55) as i32;
            a[8] += (d < away) as i32;
            for (j, r) in [36, 48, 64, 96, 140].into_iter().enumerate() {
                a[9 + j] += (d <= r) as i32;
            }
            a[16] += (d <= 80 && away > 32) as i32;
        }
        let contact = a[9] >= 4;
        a[14] = closest;
        a[15] = fourth[3];
        for i in 1..b::SLOTS {
            if b::state(m, i) != 2 {
                continue;
            }
            match b::owner(m, i) {
                o if o == q => {
                    a[22] += 1;
                    match b::kind(m, i) {
                        45 | 46 | 74..=78 => a[23] += 1,
                        30..=33 => a[24] += 1,
                        12 | 13 | 15 | 16 => a[25] += 1,
                        1 | 3 | 5 => a[26] += 1,
                        54 => a[27] += 1,
                        _ => {}
                    }
                }
                o if o == p && matches!(b::kind(m, i), 45 | 46 | 75..=78) => {
                    a[28] += 1;
                    a[29] += (m.i16(b::rec(i) + 0x10c) < m.i16(b::rec(i) + 0x10e)) as i32;
                }
                _ => {}
            }
        }
        let r = player(p as u32);
        a[30..40].copy_from_slice(&[
            shc_sim::hudstate::keep_enclosed(m, p) as i32,
            shc_sim::hudstate::keep_enclosed(m, q) as i32,
            m.i32(r + 0x2180),
            m.i32(r + 0x50c),
            m.i32(r + 0x209c),
            m.i32(r + 0x30e8),
            m.i32(r + 0x30f0),
            (m.i32(r + 0x2ba4) != 0) as i32,
            dist(home, enemy),
            m.i32(0x1860ab524),
        ]);
        a[40] = tick;
        a[41] = (1..=8)
            .filter(|&o| ai::build::lord_unit(m, o) != 0 && side(m, o) != side(m, p))
            .count() as i32;
        if contact && self.close == 0 {
            self.waves += 1;
        }
        self.samples += 1;
        self.contacts += contact as u32;
        self.since = if contact { 0 } else { self.since + 1 };
        self.close = contact as u32;
        a[42..48].copy_from_slice(&[
            self.waves as i32,
            self.since as i32,
            (100 * self.contacts / self.samples) as i32,
            (home.0 - enemy.0).abs(),
            (home.1 - enemy.1).abs(),
            m.i32(r + 0x60),
        ]);
        let scale = [
            160, 30, 80, 8, 50, 50, 60, 50, 40, 16, 24, 32, 40, 50, 200, 200, 32, 200, 120, 40, 40, 40, 180, 12, 24,
            12, 20, 20, 12, 6, 1, 1, 180, 3000, 100, 60, 150, 1, 400, 800, 160000, 6, 8, 60, 100, 400, 400, 10000,
        ];
        let mut x = [0i8; 56];
        for (i, s) in scale.into_iter().enumerate() {
            x[i] = (a[i].saturating_mul(64) / s).clamp(0, 127) as i8;
        }
        let now = [0, 6, 8, 10, 12, 14, 15, 22].map(|i| x[i]);
        if self.samples > 1 {
            for (i, n) in now.iter().enumerate() {
                x[48 + i] = n.saturating_sub(self.last[i]);
            }
        }
        self.last = now;
        Some((x, contact))
    }
}

const HORIZON: usize = 6;
// Low-cost precaution: also needs four visible troops and a reachable tower.
pub const ALERT: i16 = 180;

/// Clipped ReLUs in 1/64 units. Keep seven extra fractional bits for
/// learning from small errors. Never run a platform math library in play.
fn predict(x: &Features, profile: &Profile) -> Pending {
    let mut h = [0i16; 128];
    for (j, row) in net::W.iter().enumerate() {
        let dot = row
            .iter()
            .zip(x)
            .map(|(&w, &a)| i32::from(w) * i32::from(a))
            .sum::<i32>();
        h[j] = (dot + 64 * i32::from(net::B[j])).div_euclid(256).clamp(0, 128) as i16;
    }
    let dot = |w: &[i16]| {
        w.iter()
            .zip(h)
            .map(|(&a, b)| i32::from(a) * i32::from(b))
            .sum::<i32>()
            .div_euclid(64)
    };
    let adjustment = (dot(&profile.head) + i32::from(profile.bias)).div_euclid(128);
    let score = net::C + dot(&net::V) + adjustment.clamp(-384, 384);
    let probability = net::SIGMOID[(128 + score.div_euclid(16).clamp(-128, 128)) as usize];
    Pending {
        h,
        probability,
        state: 1,
    }
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Pending {
    h: [i16; 128],
    probability: i16,
    state: i16, // 0 unused/already under attack, 1 open, 2 contact observed
}

impl Default for Pending {
    fn default() -> Self {
        Self::zeroed()
    }
}

#[derive(Clone, Copy, Pod, Zeroable, PartialEq, Debug)]
#[repr(C)]
pub struct Profile {
    games: u32,
    reviews: u32,
    head: [i16; 128],
    bias: i16,
    reserved: i16,
}

impl Default for Profile {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl Profile {
    fn weights(&self) -> [i16; 129] {
        let mut values = [self.bias; 129];
        values[..128].copy_from_slice(&self.head);
        values
    }

    fn valid(&self) -> bool {
        self.reserved == 0 && self.weights().iter().all(|w| (-12288..=12288).contains(w))
    }
    fn review(&mut self, pending: Pending) {
        let error = if pending.state == 2 { 1000 } else { 0 } - i32::from(pending.probability);
        let weights = self.head.iter_mut().chain(std::iter::once(&mut self.bias));
        for (w, h) in weights.zip(pending.h.into_iter().chain([64])) {
            *w = (i32::from(*w) + i32::from(h) * error / 2000).clamp(-12288, 12288) as i16;
        }
        self.reviews = self.reviews.saturating_add(1);
    }
}

#[derive(Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct Learner {
    history: History,
    pub profile: Profile,
    last_tick: i32,
    saved_reviews: u32,
    david: i32,
    watch: i32,
    queue: [Pending; HORIZON],
}

impl Learner {
    // A warning at t can only train the output layer at t+2400. Truncated
    // windows and ongoing contact are never credited as correct forecasts.
    fn advance(&mut self, x: &Features, contact: bool, learn: bool) -> i16 {
        if contact {
            for entry in &mut self.queue {
                if entry.state == 1 {
                    entry.state = 2;
                }
            }
        }
        let mature = self.queue[0];
        if learn && mature.state != 0 {
            self.profile.review(mature);
        }
        let mut next = predict(x, &self.profile);
        if contact {
            next.state = 0;
        }
        self.queue.rotate_left(1);
        self.queue[HORIZON - 1] = next;
        next.probability
    }

    pub fn observe(&mut self, m: &Mem, p: i32, q: i32, tick: i32, learn: bool) -> Option<(Features, bool, i16)> {
        if tick < 800 || tick % PERIOD != 0 || tick <= self.last_tick {
            return None;
        }
        if tick - self.last_tick != PERIOD {
            self.queue = [Pending::default(); HORIZON];
        }
        let (x, contact) = self.history.sample(m, p, q, tick)?;
        self.last_tick = tick;
        let prob = self.advance(&x, contact, learn);
        self.watch = if !contact && prob >= ALERT { q } else { 0 };
        Some((x, contact, prob))
    }
}

fn encode<T: Pod>(value: &T) -> String {
    use std::fmt::Write;
    let mut s = format!("David1:{}:", net::ID);
    for byte in bytemuck::bytes_of(value) {
        write!(s, "{byte:02x}").unwrap();
    }
    s
}

fn decode<T: Pod>(s: &str) -> Option<T> {
    let hex = s.strip_prefix("David1:")?.strip_prefix(net::ID)?.strip_prefix(':')?;
    if hex.len() != 2 * std::mem::size_of::<T>() || !hex.is_ascii() {
        return None;
    }
    let mut value = T::zeroed();
    for (i, b) in bytemuck::bytes_of_mut(&mut value).iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(value)
}

fn profile_path() -> PathBuf {
    crate::skirmish::profile_dir().join("DavidLearning-v1.txt")
}
pub fn export_dir() -> PathBuf {
    crate::skirmish::profile_dir().join("DavidPredictions")
}

fn profile() -> Profile {
    if !fs::metadata(profile_path()).is_ok_and(|f| f.is_file() && f.len() <= 1024) {
        return Profile::default();
    }
    fs::read_to_string(profile_path())
        .ok()
        .and_then(|s| decode::<Profile>(&s))
        .filter(Profile::valid)
        .unwrap_or_default()
}

pub fn progress() -> (u32, u32) {
    let p = profile();
    (p.games, p.reviews)
}

type Row = (i32, i16, bool, Features, [i16; 129]);
const MAX_ROWS: usize = 1024;

fn export(rows: &VecDeque<Row>) -> std::io::Result<()> {
    use std::io::Write;
    if !rows.iter().take(rows.len().saturating_sub(HORIZON)).any(|row| !row.2) {
        return Ok(());
    }
    let dir = export_dir();
    fs::create_dir_all(&dir)?;
    // Stream the bounded history to avoid allocating a second copy of
    // the whole match. Partial writes are never visible to the trainer.
    let tmp = dir.join(format!(".david-{}.part", std::process::id()));
    let result = (|| {
        let mut file = std::io::BufWriter::new(fs::File::create(&tmp)?);
        let mut id = 0xcbf29ce484222325u64;
        let mut line = |s: String| {
            for b in s.bytes() {
                id = (id ^ u64::from(b)).wrapping_mul(0x100000001b3);
            }
            writeln!(file, "{s}")
        };
        line(format!(
            concat!(
                r#"{{"schema":"david-approach-1","period":400,"horizon":6,"fields":["tick","probability_per_mille","contact","future_contact","features","learned_head"],"#,
                r#""model":"{}","scale":256,"learned_scale":32768,"hidden":{:?},"bias":{:?},"output":{:?},"intercept":{}}}"#
            ),
            net::ID,
            net::W,
            net::B,
            net::V,
            net::C
        ))?;
        for (i, (tick, prob, contact, x, head)) in rows.iter().enumerate() {
            let outcome = if !contact && i + HORIZON < rows.len() {
                (1..=HORIZON).any(|k| rows[i + k].2) as i32
            } else {
                -1
            };
            line(format!("[{tick},{prob},{},{outcome},{x:?},{head:?}]", *contact as u8))?;
        }
        file.flush()?;
        drop(file);
        fs::rename(&tmp, dir.join(format!("david-{id:016x}.jsonl")))
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

/// Only created by the single-player skirmish loader. The simulation sees
/// just the lookout slot. The replay recorder captures changes to that byte.
pub struct Session {
    brain: Learner,
    rows: VecDeque<Row>,
    sharing: bool,
}

impl Session {
    pub fn start(m: &mut Mem, saved: Option<&str>, new_game: bool) -> Option<Self> {
        if !crate::lindschied::enabled(crate::lindschied::LEARN) || m.i32(ext::HILL_TILE) != 0 {
            return None;
        }
        let eligible = |p: i32| {
            (2..=8).contains(&p)
                && side(m, 1) != side(m, p)
                && crate::custom_lords::in_game(p as usize).is_some_and(|c| {
                    c.name == crate::lindschied::NAME
                        && c.config.get(304) == Some(&4)
                        && m.i32(player(p as u32) + ai::P_LORD) == p + 30
                })
        };
        let brain = if new_game {
            let david = (2..=8).find(|&p| eligible(p))?;
            let profile = profile();
            Learner {
                david,
                profile,
                saved_reviews: profile.reviews,
                ..Default::default()
            }
        } else {
            let b = decode::<Learner>(saved?)?;
            let h = b.history;
            if !eligible(b.david)
                || !b.profile.valid()
                || !(0..=1).contains(&b.watch)
                || !(0..=m.i32(shc_sim::core::TICK_COUNTER)).contains(&b.last_tick)
                || h.samples > 6_000_000
                || h.contacts > h.samples
                || h.waves > h.samples
                || h.since > h.samples
                || h.close > 1
                || b.queue.iter().any(|e| {
                    !(0..=2).contains(&e.state)
                        || !(0..=1000).contains(&e.probability)
                        || e.h.iter().any(|n| !(0..=128).contains(n))
                })
            {
                return None;
            }
            b
        };
        m.set_u8(ext::WATCH + brain.david as u64, brain.watch as u8);
        Some(Self {
            brain,
            rows: VecDeque::new(),
            sharing: crate::lindschied::enabled(crate::lindschied::EXPORT),
        })
    }

    pub fn snapshot(&self) -> String {
        encode(&self.brain)
    }

    #[cfg(test)]
    pub fn profile_counts(&self) -> (u32, u32) {
        (self.brain.profile.games, self.brain.profile.reviews)
    }

    fn finish(&mut self) -> std::io::Result<()> {
        let current = profile();
        let next = &mut self.brain.profile;
        // A second finish from a reloaded save mustn't double-count this
        // match or replace newer learning from another completed branch.
        if current.games == next.games
            && current.reviews == self.brain.saved_reviews
            && next.reviews > current.reviews
        {
            next.games = next.games.saturating_add(1);
            crate::paths::write_atomic(&profile_path(), encode(next))?;
        }
        if self.sharing && crate::lindschied::enabled(crate::lindschied::EXPORT) {
            export(&self.rows)?;
        }
        Ok(())
    }

    pub fn step(&mut self, m: &mut Mem) -> bool {
        let tick = m.i32(shc_sim::core::TICK_COUNTER);
        let p = self.brain.david;
        let at = ext::WATCH + p as u64;
        if tick < 800 {
            return true;
        }
        let ended = [1, p].into_iter().any(|q| {
            let r = player(q as u32);
            m.i32(r + 0x2244) != 0 || m.i32(r + 0x2210) != 0
        });
        if !ended && (tick % PERIOD != 0 || tick == self.brain.last_tick) {
            return true;
        }
        if !crate::lindschied::enabled(crate::lindschied::LEARN) {
            m.set_u8(at, 0);
            return false;
        }
        if ended {
            m.set_u8(at, 0);
            if let Err(e) = self.finish() {
                eprintln!("David learning: {e}");
            }
            return false;
        }
        self.sharing &= crate::lindschied::enabled(crate::lindschied::EXPORT);
        if let Some((x, contact, prob)) = self.brain.observe(m, p, 1, tick, true) {
            if self.sharing {
                if self.rows.len() == MAX_ROWS {
                    self.rows.pop_front();
                }
                if self.rows.back().is_some_and(|r| tick - r.0 != PERIOD) {
                    self.rows.clear();
                }
                self.rows
                    .push_back((tick, prob, contact, x, self.brain.profile.weights()));
            }
            m.set_u8(at, self.brain.watch as u8);
        } else {
            m.set_u8(at, 0);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_only_after_observing_the_whole_window() {
        let mut a = Learner::default();
        let x = [0; 56];
        for _ in 0..HORIZON {
            a.advance(&x, false, true);
        }
        assert_eq!(a.profile, Profile::default());
        let mut b = decode::<Learner>(&encode(&a)).unwrap();
        a.advance(&x, true, true);
        b.advance(&x, false, true);
        assert_eq!(a.profile.reviews, 1);
        assert!(a.profile.bias > b.profile.bias);
        for _ in 0..100 {
            a.advance(&x, true, true);
        }
        assert_eq!(a.profile.reviews, 6, "ongoing contact supplied no new forecast");
        assert!(a.profile.valid());
        assert!(decode::<Learner>("David1:ab").is_none());
    }

    #[test]
    fn profile_carries_forward_once_and_export_is_optional() {
        let dir = std::env::temp_dir().join(format!("david-forecast-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        crate::skirmish::set_test_profile(dir.clone());
        let mut session = Session {
            brain: Default::default(),
            rows: Default::default(),
            sharing: false,
        };
        for i in 0..60 {
            let mut x = [0; 56];
            let contact = i % 12 == 8;
            x[9] = if contact { 16 } else { 0 };
            x[15] = if contact { 10 } else { 18 };
            let prob = session.brain.advance(&x, contact, true);
            session
                .rows
                .push_back(((i + 2) * PERIOD, prob, contact, x, session.brain.profile.weights()));
        }
        let mut branch = session.brain;
        session.finish().unwrap();
        assert_eq!(profile(), session.brain.profile);
        assert!(!export_dir().exists());
        branch.profile.head[16] = -96;
        session.brain = branch;
        session.finish().unwrap();
        assert_eq!(profile().games, 1);
        assert_ne!(profile(), branch.profile);
        export(&session.rows).unwrap();
        let path = fs::read_dir(export_dir()).unwrap().next().unwrap().unwrap().path();
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 61);
        if let Some(out) = std::env::var_os("DAVID_TEST_EXPORT") {
            fs::copy(path, out).unwrap();
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
