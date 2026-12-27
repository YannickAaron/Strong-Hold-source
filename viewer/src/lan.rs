//! LAN multiplayer over std::net (design + API: side-session-notes lan-mp.md): discovery, the lobby session and the
//! lockstep driver around `Live`.
//!
//! Inside the sim everything is the original's networked MP (state 1, `shc_sim::mp`): every player command is a chore
//! with an exec tick, every peer runs the same chores at the same tick in id order, and the original's own sync check
//! (FUN_180021ff0, `mp::sync_check`) compares the peers. Around it everything is ours (modern, not wire-compatible):
//! - Lockstep: each peer promises "every chore of mine with exec ≤ P is sent" (`Turn.through`). A peer runs the RunTick
//!   at tick T only when every other player's P ≥ T + 1: each chore that can run by T + 1 is then in its inbox before
//!   the parse at the end of RunTick T, which files it for the next RunTick (FUN_180023ee0 counts exec ≤ tick as late
//!   there, the tick already stepped, but a chore due at T + 1 still runs at T + 1: only exec ≤ T is late, `before`).
//! - Adaptive input delay: exec = tick + delay, the delay from the measured round trips (≥ 2 ticks; 4 on a LAN). It
//!   may shrink because a new chore never gets an exec tick below the last promise (`mp::set_timing_min`).
//! - Hold + state transfer: the host stops everyone before a tick and sends the peers that need it the 4 KB pages of
//!   its engine memory that differ from theirs (page hashes first, deflated). Used for: resync after a desync, a player
//!   rejoining, a spectator joining a running game, a saved game loaded into a LAN lobby, a new host after the host left.
//! - Host migration: every client listens too; when the host is gone the lowest remaining player becomes the host, the
//!   others reconnect to it, it removes the old host (DLL_KickMPPlayer) and resyncs everyone from its state.
//! Topology: a TCP star, the host relays. Discovery: a UDP query to port 47777 (broadcast + this machine; std only, so
//! portable; no Bonjour), or join by address. Wire format: little endian, versioned.
#![cfg_attr(not(feature = "live"), allow(dead_code))] // without the sim only the menu side builds
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{atomic::AtomicBool, atomic::Ordering, mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub const DISCOVERY_PORT: u16 = 47777;
pub const GAME_PORT: u16 = 47778;
// 7: custom lords; 8: Extended rules; 9: competitive games and custom maps; 10: T + 1 gate (MIN_DELAY 2).
const VERSION: u32 = 21; // 16: Lord David listens in the chat (chore 0x71, order 20) and speaks there himself. 17: his castle, his temper. 18: co-op mission restart on the existing connections. 19: David over the water. 20: deflated state pages. 21: his siege.
/// Input delay at the start, before any round trip is measured: the original's LAN floor (FUN_180027f00).
pub const DELAY: i32 = 10;
/// The fewest ticks from a command to its exec tick: the gate needs P ≥ T + 1 with P = tick + delay − 1.
pub const MIN_DELAY: i32 = 2;
pub const MAX_DELAY: i32 = 40;
/// Ticks between two sync checks in a game (5 s at speed 40; each costs a few ms).
pub const HASH_EVERY: i32 = 200;
/// Spectators get ids from 100 (players are 1..8).
pub const SPECTATOR: i32 = 100;
/// How long the game waits for a dropped player to come back before removing it.
/// Pauses per player and game (ours: the original has no player pause in multiplayer).
pub const PAUSES: i32 = 3;
pub const REJOIN_WAIT: Duration = Duration::from_secs(30);
/// Host migration: how long clients try the old host, then the new one.
const RECONNECT_OLD: Duration = Duration::from_secs(3);
/// The same over the internet (a new connection takes seconds there), before the host gives the player up (REJOIN_WAIT).
const RECONNECT_ONLINE: Duration = Duration::from_secs(20);
const MIGRATE_WAIT: Duration = Duration::from_secs(10);
/// A peer that takes no data this long is dropped (one stuck peer must not freeze the host's sim thread).
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// A connection that sends no Hello this long is dropped.
const HELLO_WAIT: Duration = Duration::from_secs(10);
/// Host: longer chat lines (the chat line takes 100 characters) and more chores per Turn are not relayed.
const CHAT_MAX: usize = 1024;
const TURN_MAX: usize = 256;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Human {
    pub name: String,
    pub team: i32,
    pub lord: i32, // lord look (DLL_RegisterMultiplayerUser lordType), -1 = the map's
    pub coa: String, // coat of arms (AvatarDesign string, the "lordtype|coa" lobby member data), "" = none
    /// The lobby's custom lords this player lacks (by name, from its Msg::Have): the host cannot start until none.
    pub missing: Vec<String>,
}

/// The lobby the host edits and every peer mirrors. Players: the humans (host first), then the AI lords.
#[derive(Clone, Debug, PartialEq)]
pub struct Lobby {
    pub map: String, // map file name: in skirmish::maps_dir(), or a user map (map_share.rs)
    /// 0 = one of the game's maps; else the user map's checksum (map_share::to_wire): peers without it get it from the host.
    pub map_sum: u64,
    pub humans: Vec<Human>,
    pub ais: Vec<(usize, i32)>, // (lord index as skirmish::Lobby.ais, team)
    pub keeps: Option<[i32; 8]>, // map position -> lobby row, as in skirmish::Lobby
    pub fairness: i32,
    pub goods: i32,
    pub outposts: bool,
    pub speed: i32,
    /// A co-op Crusader Trail mission instead of the free lobby: (trail 1..3, mission 0..9, keeps swapped);
    /// `game` then uses `shc_sim::trail::coop_setup` (fixed map, AIs, keeps; humans on team 1).
    pub coop: Option<(i32, i32, bool)>,
    /// The player number of each human (empty: 1, 2, ... in order); a loaded game keeps the save's.
    pub slots: Vec<i32>,
    pub spectators: Vec<String>,
    /// Started from a saved game: the host sends its state to everyone.
    pub loaded: bool,
    /// King of the Hill to this many points, 0 = conquest (skirmish::Lobby::hill).
    pub hill: i32,
    /// The custom lords among `ais` (an AI `custom_lords::BASE + i` is entry i): name and checksum (lord_share.rs).
    pub customs: Vec<(String, u64)>,
    /// Extended rules (skirmish::Lobby::extended)
    pub extended: bool,
    /// The competitive start (skirmish::competitive_start) for every human.
    pub competitive: bool,
}

impl Lobby {
    pub fn new(host: &str) -> Self {
        Lobby { map: "Crater Lake.map".into(), map_sum: 0, humans: vec![Human { name: host.into(), team: 0, lord: -1, coa: crate::menu::coa::mine().code(), missing: vec![] }], ais: vec![], fairness: 3, goods: 1,
            keeps: None, outposts: true, speed: 40, coop: None, slots: vec![], spectators: vec![], loaded: false, hill: 0, customs: vec![], extended: false, competitive: false }
    }
    pub fn players(&self) -> usize { self.humans.len() + self.ais.len() }
    /// The player number of human k (0 = the host): its slot, else the next number no slot has.
    pub fn player_of(&self, k: usize) -> i32 {
        self.slots.get(k).copied().unwrap_or_else(|| (1..).filter(|p| !self.slots.contains(p)).nth(k - self.slots.len()).unwrap())
    }
    /// The human players' numbers.
    pub fn player_numbers(&self) -> Vec<i32> { (0..self.humans.len()).map(|k| self.player_of(k)).collect() }
    /// A loaded game has a slot per human it was saved with; more humans would get numbers the save lacks.
    pub fn slots_full(&self) -> bool { self.loaded && self.humans.len() >= self.slots.len() }
}

/// How a peer joins: a new player in the lobby, a player coming back to a running game, a spectator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Join { Play, Rejoin(i32), Spectate }

#[derive(Clone, Debug)]
pub enum Msg {
    /// `tick` / `through`: a rejoining peer that kept its game (0 = it needs the whole state).
    Hello { name: String, version: u32, listen: u16, join: Join, tick: i32, through: i32, coa: String },
    Welcome { you: i32 },
    Refused(String),
    Lobby(Lobby),
    /// Every peer's listening address (host migration).
    Peers(Vec<(i32, SocketAddr)>),
    Chat { from: i32, text: String },
    /// In game: a chat line (or an insult, "\u{1}" + its number) to the players in bit mask `to` (bit p = player p);
    /// the host relays it to them (Platform_Multiplayer.SendIngameChat / SendIngameChatInsult).
    Say { from: i32, to: u32, text: String },
    /// `state`: the receiver gets the game state from the host instead of building the start itself.
    Start { lobby: Lobby, seed: i32, delay: i32, state: bool },
    /// After each RunTick: the sim's outgoing chore packets; every chore with exec ≤ `through` has been sent.
    Turn { from: i32, through: i32, packets: Vec<Vec<u8>> },
    /// The sync sums (`mp::sync_check`) after the stepping RunTick that reached `tick`.
    Hash { from: i32, tick: i32, sums: Vec<u32> },
    /// Player `who` leaves before the RunTick at tick `at` (DLL_KickMPPlayer); -1 = the connection dropped (Net → Lockstep).
    Left { who: i32, at: i32 },
    Ping { from: i32, t: u32 },
    Pong { from: i32, to: i32, t: u32 },
    /// Host → all: the longest round trip to a client, ms.
    Rtt { max_ms: u32 },
    /// Host → all: stop before the RunTick at `at`; the peers in `state` send their page hashes and get pages.
    Hold { at: i32, why: String, state: Vec<i32> },
    PageHashes { from: i32, hashes: Vec<u64> },
    /// Host → `to`: pages `idx` (4 KB each, deflated together); `last` ends the transfer.
    Pages { to: i32, last: bool, idx: Vec<u32>, z: Vec<u8> },
    Synced { from: i32 },
    /// Host → all: the hold at `at` is over; every player's promise, the players still in the game and the game mode's
    /// state outside the sim memory (`Lockstep::rules`).
    Go { at: i32, through: Vec<(i32, i32)>, active: Vec<i32>, rules: Vec<u8> },
    /// Net → Lockstep (host): a player came back / a spectator joined the running game.
    Joined { who: i32, tick: i32, through: i32 },
    /// To the host: player `from` pauses (`on`) or resumes the game.
    Pause { from: i32, on: bool },
    /// From the host: the game is paused by player `by` (0 = running again), who has `left` pauses left.
    Paused { by: i32, left: i32 },
    /// To the host: a player asks for game speed `rate`; from the host: everyone runs at `rate` now.
    Speed { rate: i32 },
    /// Client → host, in the lobby: the lobby's custom lords this player lacks (empty = has them all), and the map
    /// (`map_share::MISSING` + its name) when it lacks that.
    Have { from: i32, missing: Vec<String> },
    /// Host → a client that lacks the lobby's user map: the file (map_share::receive checks it).
    MapFile { name: String, sum: u64, bytes: Vec<u8> },
    /// Host orders a fresh co-op mission; each peer echoes this after its last old turn.
    Restart,
}

// ---- wire format: [u32 len][kind u8][fields], little endian, strings / blobs u32-length-prefixed

#[derive(Default)]
struct W(Vec<u8>);
impl W {
    fn u8(&mut self, v: u8) -> &mut Self { self.0.push(v); self }
    fn i32(&mut self, v: i32) -> &mut Self { self.0.extend(v.to_le_bytes()); self }
    fn u32(&mut self, v: u32) -> &mut Self { self.0.extend(v.to_le_bytes()); self }
    fn u64(&mut self, v: u64) -> &mut Self { self.0.extend(v.to_le_bytes()); self }
    fn bytes(&mut self, v: &[u8]) -> &mut Self { self.i32(v.len() as i32); self.0.extend(v); self }
    fn str(&mut self, v: &str) -> &mut Self { self.bytes(v.as_bytes()) }
    fn addr(&mut self, a: &SocketAddr) -> &mut Self { self.str(&a.ip().to_string()).u32(a.port() as u32) }
    fn join(&mut self, j: Join) -> &mut Self { match j { Join::Play => self.u8(0).i32(0), Join::Rejoin(p) => self.u8(1).i32(p), Join::Spectate => self.u8(2).i32(0) } }
    fn lobby(&mut self, l: &Lobby) -> &mut Self {
        self.str(&l.map).i32(l.humans.len() as i32);
        for h in &l.humans {
            self.str(&h.name).i32(h.team).i32(h.lord).str(&h.coa).i32(h.missing.len() as i32);
            for n in &h.missing { self.str(n); }
        }
        self.i32(l.ais.len() as i32);
        for &(lord, team) in &l.ais { self.i32(lord as i32).i32(team); }
        self.i32(l.fairness).i32(l.goods).u8(l.outposts as u8).i32(l.speed);
        match l.coop { Some((t, k, sw)) => self.u8(1).i32(t).i32(k).u8(sw as u8), None => self.u8(0) };
        self.i32(l.slots.len() as i32);
        for &s in &l.slots { self.i32(s); }
        self.i32(l.spectators.len() as i32);
        for s in &l.spectators { self.str(s); }
        self.u8(l.loaded as u8).i32(l.hill).i32(l.customs.len() as i32);
        for (n, s) in &l.customs { self.str(n).u64(*s); }
        self.u8(l.extended as u8).u8(l.competitive as u8).u64(l.map_sum).u8(l.keeps.is_some() as u8);
        if let Some(order) = l.keeps { for row in order { self.i32(row); } }
        self
    }
}

struct R<'a>(&'a [u8]);
impl R<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.0.len() < n { return None; }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> { self.take(1).map(|b| b[0]) }
    fn i32(&mut self) -> Option<i32> { self.take(4).map(|b| i32::from_le_bytes(b.try_into().unwrap())) }
    fn u32(&mut self) -> Option<u32> { self.take(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())) }
    fn u64(&mut self) -> Option<u64> { self.take(8).map(|b| u64::from_le_bytes(b.try_into().unwrap())) }
    fn len(&mut self) -> Option<usize> { self.i32().filter(|&n| (0..1 << 26).contains(&n)).map(|n| n as usize) }
    fn bytes(&mut self) -> Option<Vec<u8>> { let n = self.len()?; self.take(n).map(<[u8]>::to_vec) }
    fn str(&mut self) -> Option<String> { String::from_utf8(self.bytes()?).ok() }
    fn addr(&mut self) -> Option<SocketAddr> { let ip = self.str()?.parse().ok()?; Some(SocketAddr::new(ip, self.u32()? as u16)) }
    fn join(&mut self) -> Option<Join> { let (k, p) = (self.u8()?, self.i32()?); Some(match k { 0 => Join::Play, 1 => Join::Rejoin(p), _ => Join::Spectate }) }
    fn lobby(&mut self) -> Option<Lobby> {
        let map = self.str()?;
        let humans = (0..self.len()?).map(|_| Some(Human { name: self.str()?, team: self.i32()?, lord: self.i32()?, coa: self.str()?,
            missing: (0..self.len()?).map(|_| self.str()).collect::<Option<_>>()? })).collect::<Option<_>>()?;
        let ais = (0..self.len()?).map(|_| Some((self.i32()? as usize, self.i32()?))).collect::<Option<_>>()?;
        let (fairness, goods, outposts, speed) = (self.i32()?, self.i32()?, self.u8()? != 0, self.i32()?);
        let coop = if self.u8()? != 0 { Some((self.i32()?, self.i32()?, self.u8()? != 0)) } else { None };
        let slots = (0..self.len()?).map(|_| self.i32()).collect::<Option<_>>()?;
        let spectators = (0..self.len()?).map(|_| self.str()).collect::<Option<_>>()?;
        let (loaded, hill) = (self.u8()? != 0, self.i32()?);
        let customs = (0..self.len()?).map(|_| Some((self.str()?, self.u64()?))).collect::<Option<_>>()?;
        let (extended, competitive, map_sum) = (self.u8()? != 0, self.u8()? != 0, self.u64()?);
        let keeps = if self.u8()? != 0 {
            let mut order = [-10; 8];
            for row in &mut order { *row = self.i32()?; }
            Some(order)
        } else { None };
        Some(Lobby { map, map_sum, humans, ais, keeps, fairness, goods, outposts, speed, coop, slots, spectators, loaded, hill, customs, extended, competitive })
    }
}

impl Msg {
    fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        match self {
            Msg::Hello { name, version, listen, join, tick, through, coa } => { w.u8(1).str(name).u32(*version).u32(*listen as u32).join(*join).i32(*tick).i32(*through).str(coa); }
            Msg::Welcome { you } => { w.u8(2).i32(*you); }
            Msg::Refused(why) => { w.u8(3).str(why); }
            Msg::Lobby(l) => { w.u8(4).lobby(l); }
            Msg::Peers(v) => { w.u8(5).i32(v.len() as i32); for (p, a) in v { w.i32(*p).addr(a); } }
            Msg::Chat { from, text } => { w.u8(6).i32(*from).str(text); }
            Msg::Start { lobby, seed, delay, state } => { w.u8(7).lobby(lobby).i32(*seed).i32(*delay).u8(*state as u8); }
            Msg::Turn { from, through, packets } => {
                w.u8(8).i32(*from).i32(*through).i32(packets.len() as i32);
                for p in packets { w.bytes(p); }
            }
            Msg::Hash { from, tick, sums } => { w.u8(9).i32(*from).i32(*tick).i32(sums.len() as i32); for &s in sums { w.u32(s); } }
            Msg::Left { who, at } => { w.u8(10).i32(*who).i32(*at); }
            Msg::Ping { from, t } => { w.u8(11).i32(*from).u32(*t); }
            Msg::Pong { from, to, t } => { w.u8(12).i32(*from).i32(*to).u32(*t); }
            Msg::Rtt { max_ms } => { w.u8(13).u32(*max_ms); }
            Msg::Hold { at, why, state } => { w.u8(14).i32(*at).str(why).i32(state.len() as i32); for &p in state { w.i32(p); } }
            Msg::PageHashes { from, hashes } => { w.u8(15).i32(*from).i32(hashes.len() as i32); for &h in hashes { w.u64(h); } }
            Msg::Pages { to, last, idx, z } => { w.u8(16).i32(*to).u8(*last as u8).i32(idx.len() as i32); for &i in idx { w.u32(i); } w.bytes(z); }
            Msg::Synced { from } => { w.u8(17).i32(*from); }
            Msg::Go { at, through, active, rules } => {
                w.u8(18).i32(*at).i32(through.len() as i32);
                for &(p, t) in through { w.i32(p).i32(t); }
                w.i32(active.len() as i32);
                for &p in active { w.i32(p); }
                w.bytes(rules);
            }
            Msg::Joined { who, tick, through } => { w.u8(19).i32(*who).i32(*tick).i32(*through); }
            Msg::Pause { from, on } => { w.u8(20).i32(*from).u8(*on as u8); }
            Msg::Paused { by, left } => { w.u8(21).i32(*by).i32(*left); }
            Msg::Say { from, to, text } => { w.u8(22).i32(*from).u32(*to).str(text); }
            Msg::Speed { rate } => { w.u8(23).i32(*rate); }
            Msg::Have { from, missing } => { w.u8(24).i32(*from).i32(missing.len() as i32); for n in missing { w.str(n); } }
            Msg::MapFile { name, sum, bytes } => { w.u8(25).str(name).u64(*sum).bytes(bytes); }
            Msg::Restart => { w.u8(26); }
        }
        let mut out = (w.0.len() as u32).to_le_bytes().to_vec();
        out.extend(w.0);
        out
    }

    fn decode(b: &[u8]) -> Option<Msg> {
        let mut r = R(b);
        Some(match r.u8()? {
            1 => Msg::Hello { name: r.str()?, version: r.u32()?, listen: r.u32()? as u16, join: r.join()?, tick: r.i32()?, through: r.i32()?, coa: r.str()? },
            2 => Msg::Welcome { you: r.i32()? },
            3 => Msg::Refused(r.str()?),
            4 => Msg::Lobby(r.lobby()?),
            5 => Msg::Peers((0..r.len()?).map(|_| Some((r.i32()?, r.addr()?))).collect::<Option<_>>()?),
            6 => Msg::Chat { from: r.i32()?, text: r.str()? },
            22 => Msg::Say { from: r.i32()?, to: r.u32()?, text: r.str()? },
            7 => Msg::Start { lobby: r.lobby()?, seed: r.i32()?, delay: r.i32()?, state: r.u8()? != 0 },
            8 => {
                let (from, through) = (r.i32()?, r.i32()?);
                Msg::Turn { from, through, packets: (0..r.len()?).map(|_| r.bytes()).collect::<Option<_>>()? }
            }
            9 => {
                let (from, tick) = (r.i32()?, r.i32()?);
                Msg::Hash { from, tick, sums: (0..r.len()?).map(|_| r.u32()).collect::<Option<_>>()? }
            }
            10 => Msg::Left { who: r.i32()?, at: r.i32()? },
            11 => Msg::Ping { from: r.i32()?, t: r.u32()? },
            12 => Msg::Pong { from: r.i32()?, to: r.i32()?, t: r.u32()? },
            13 => Msg::Rtt { max_ms: r.u32()? },
            14 => {
                let (at, why) = (r.i32()?, r.str()?);
                Msg::Hold { at, why, state: (0..r.len()?).map(|_| r.i32()).collect::<Option<_>>()? }
            }
            15 => {
                let from = r.i32()?;
                Msg::PageHashes { from, hashes: (0..r.len()?).map(|_| r.u64()).collect::<Option<_>>()? }
            }
            16 => {
                let (to, last) = (r.i32()?, r.u8()? != 0);
                let idx = (0..r.len()?).map(|_| r.u32()).collect::<Option<_>>()?;
                Msg::Pages { to, last, idx, z: r.bytes()? }
            }
            17 => Msg::Synced { from: r.i32()? },
            18 => {
                let at = r.i32()?;
                let through = (0..r.len()?).map(|_| Some((r.i32()?, r.i32()?))).collect::<Option<_>>()?;
                let active = (0..r.len()?).map(|_| r.i32()).collect::<Option<_>>()?;
                Msg::Go { at, through, active, rules: r.bytes()? }
            }
            19 => Msg::Joined { who: r.i32()?, tick: r.i32()?, through: r.i32()? },
            20 => Msg::Pause { from: r.i32()?, on: r.u8()? != 0 },
            21 => Msg::Paused { by: r.i32()?, left: r.i32()? },
            23 => Msg::Speed { rate: r.i32()? },
            24 => { let from = r.i32()?; Msg::Have { from, missing: (0..r.len()?).map(|_| r.str()).collect::<Option<_>>()? } }
            25 => Msg::MapFile { name: r.str()?, sum: r.u64()?, bytes: r.bytes()? },
            26 => Msg::Restart,
            _ => return None,
        })
    }
}

/// One TCP connection: blocking writes, a reader thread that decodes frames into a channel (None = closed).
struct Conn {
    w: TcpStream,
    rx: mpsc::Receiver<Option<Msg>>,
    awaiting_restart: bool,
}

impl Conn {
    fn new(s: TcpStream) -> std::io::Result<Conn> {
        s.set_nodelay(true)?;
        s.set_nonblocking(false)?;
        s.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let mut r = s.try_clone()?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || loop {
            let mut n = [0u8; 4];
            if r.read_exact(&mut n).is_err() { let _ = tx.send(None); return; }
            let len = u32::from_le_bytes(n) as usize;
            let mut frame = vec![0u8; len.min(1 << 27)];
            let m = if len >= 1 << 27 || r.read_exact(&mut frame).is_err() { None } else { Msg::decode(&frame) };
            if m.is_none() && !frame.is_empty() { eprintln!("lan: bad or cut message ({len} bytes), connection closed"); }
            let stop = m.is_none();
            if tx.send(m).is_err() || stop { return; }
        });
        Ok(Conn { w: s, rx, awaiting_restart: false })
    }
    /// Bytes written (0 = the connection is gone). A failed write (the peer gone, or taking nothing for WRITE_TIMEOUT)
    /// closes it: the reader thread then reports it closed.
    fn send(&mut self, m: &Msg) -> usize {
        let b = m.encode();
        if self.w.write_all(&b).is_ok() { return b.len(); }
        let _ = self.w.shutdown(std::net::Shutdown::Both);
        0
    }
    /// Received messages so far; Err = the connection closed.
    fn recv(&mut self) -> Result<Vec<Msg>, Vec<Msg>> {
        let mut v = vec![];
        loop {
            match self.rx.try_recv() {
                // TCP preserves order. On the host, discard the previous game's
                // traffic up to the reply, before Net can relay it. On a client,
                // leave everything after Start or Restart for the new Lockstep.
                Ok(Some(Msg::Restart)) if self.awaiting_restart => self.awaiting_restart = false,
                Ok(Some(_)) if self.awaiting_restart => {}
                Ok(Some(m @ (Msg::Start { .. } | Msg::Restart))) => { v.push(m); return Ok(v); }
                Ok(Some(m)) => v.push(m),
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => return Err(v),
                Err(mpsc::TryRecvError::Empty) => return Ok(v),
            }
        }
    }
}

impl Drop for Conn {
    /// The reader thread holds a clone of the socket: shut it down so the peer sees the close at once.
    fn drop(&mut self) { let _ = self.w.shutdown(std::net::Shutdown::Both); }
}

/// A game found on the network. `running`: started (join to watch or to come back as `rejoin`'s player).
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub addr: SocketAddr,
    pub name: String,
    pub map: String,
    pub players: usize,
    pub running: bool,
    /// Players of a running game whose connection dropped: (player, name), they may rejoin.
    pub lost: Vec<(i32, String)>,
    /// The game mode (Lobby::hill: 0 conquest, else King of the Hill to that many points); None = a host from before
    /// the answer carried it.
    pub hill: Option<i32>,
}

/// Ask the LAN (broadcast + this machine) for hosted games; answers within `wait`.
pub fn discover(wait: Duration) -> Vec<Found> { discover_at(DISCOVERY_PORT, wait) }

/// `discover` asking the responders on `port` (tests: a host's private one).
fn discover_at(port: u16, wait: Duration) -> Vec<Found> {
    let Ok(s) = UdpSocket::bind("0.0.0.0:0") else { return vec![] };
    let _ = s.set_broadcast(true);
    let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
    for to in ["255.255.255.255", "127.0.0.1"] {
        let _ = s.send_to(b"SHC-LAN?", (to, port));
    }
    let (mut out, t0, mut buf) = (vec![], Instant::now(), [0u8; 1024]);
    while t0.elapsed() < wait {
        let Ok((n, from)) = s.recv_from(&mut buf) else { continue };
        let Some(found) = parse_found(&String::from_utf8_lossy(&buf[..n]), from.ip()) else { continue };
        // the same host answers the broadcast and the localhost query: keep one
        if !out.iter().any(|o: &Found| o.addr.port() == found.addr.port() && o.name == found.name) { out.push(found); }
    }
    out
}

/// A host's discovery answer (`Net::set_announce`) from `ip`; None = not ours / another VERSION.
pub(crate) fn parse_found(text: &str, ip: std::net::IpAddr) -> Option<Found> {
    let f: Vec<&str> = text.split('\n').collect();
    if f.len() < 7 || f[0] != format!("SHC-LAN {VERSION}") { return None; }
    let (port, players) = (f[4].parse::<u16>().ok()?, f[3].parse().ok()?);
    let lost = f[6].split(',').filter_map(|e| e.split_once(':')).filter_map(|(p, n)| Some((p.parse().ok()?, n.to_string()))).collect();
    // the mode came later as an 8th line: older hosts leave it out, older finders (f.len() >= 7) ignore it
    let hill = f.get(7).and_then(|h| h.parse().ok());
    Some(Found { addr: SocketAddr::new(ip, port), name: f[1].into(), map: f[2].into(), players, running: f[5] == "game", lost, hill })
}

/// "host:port" or "host" (GAME_PORT) → an address; names are resolved.
pub fn parse_addr(s: &str) -> Option<SocketAddr> {
    use std::net::ToSocketAddrs;
    let s = s.trim();
    if s.is_empty() { return None; }
    let with_port = if s.contains(':') { s.to_string() } else { format!("{s}:{GAME_PORT}") };
    with_port.to_socket_addrs().ok()?.next()
}

/// The host's discovery answer thread: replies to "SHC-LAN?" with the announce text while `stop` is false.
/// On `sock`, else on DISCOVERY_PORT, which may still be held by a host that just closed or by another host on this
/// machine (a second app copy, a test run): retried every 0.3 s; until then joining by address still works.
fn responder(sock: Option<UdpSocket>, announce: Arc<Mutex<String>>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let s = match sock { Some(s) => s, None => loop {
            if stop.load(Ordering::Relaxed) { return; }
            match UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)) {
                Ok(s) => break s,
                Err(_) => std::thread::sleep(Duration::from_millis(300)),
            }
        } };
        let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
        let mut buf = [0u8; 64];
        while !stop.load(Ordering::Relaxed) {
            if let Ok((n, from)) = s.recv_from(&mut buf) {
                if &buf[..n] == b"SHC-LAN?" {
                    let text = announce.lock().unwrap().clone();
                    let _ = s.send_to(text.as_bytes(), from);
                }
            }
        }
    });
}

/// A listening socket on `port` (0 = any free one), non-blocking.
fn listen(port: u16) -> std::io::Result<TcpListener> {
    let l = if port == 0 { TcpListener::bind("0.0.0.0:0")? } else {
        match (port..port + 20).find_map(|p| TcpListener::bind(("0.0.0.0", p)).ok()) { Some(l) => l, None => TcpListener::bind("0.0.0.0:0")? }
    };
    l.set_nonblocking(true)?;
    Ok(l)
}

/// A session's way to the internet (online.rs): the host's after Invite friends, a guest's who came by a code.
#[derive(Default)]
pub enum Online { #[default] Off, Going(mpsc::Receiver<Result<crate::online::Line, String>>), On(crate::online::Line), Failed(String) }

/// The address of a guest from the internet, as the others get it: none of them can reach it.
const NOWHERE: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0);

/// The session: the host (accepts players and spectators, owns the lobby, relays) or a client (mirrors it). Kept for
/// the whole game (the Lockstep owns it then).
pub struct Net {
    pub me: i32,
    host: bool,
    pub lobby: Lobby,
    pub chat: Vec<(i32, String)>,
    /// Host: Start sent; client: Start received (lobby, seed, delay).
    pub started: Option<(Lobby, i32, i32)>,
    /// Client: the Start says this peer gets the game state from the host (spectator, loaded game, rejoin).
    pub state: bool,
    /// Host: the saved game (.sav) the lobby starts from (`Lobby.loaded`).
    pub save: Option<std::path::PathBuf>,
    pub error: Option<String>,
    listener: Option<TcpListener>, // host: the game port; client: its own (for host migration)
    pending: Vec<(Instant, Conn)>, // host: connected (since), no Hello yet
    peers: Vec<(i32, Conn)>,       // host: clients / spectators by id; client: the host
    /// Every peer's listening address (host: what the clients connected to).
    pub addrs: Vec<(i32, SocketAddr)>,
    host_addr: Option<SocketAddr>,
    pub host_id: i32,
    lost: Vec<(i32, String)>, // host, in game: players whose connection dropped (announced for rejoining)
    removed: Vec<i32>,        // in game: players out for good (not let back in)
    name: String,
    announce: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    port: u16,
    pub sent_bytes: u64,
    /// Client, lobby: the customs table, local lord count and map last checked, and the missing list last sent.
    lords_checked: Option<(Vec<(String, u64)>, usize, String, u64)>,
    lords_reported: Option<Vec<String>>,
    pub online: Online,
}

impl Drop for Net {
    fn drop(&mut self) { self.stop.store(true, Ordering::Relaxed); }
}

impl Net {
    /// Host a game on `port` (0 = GAME_PORT, else the next free one), discoverable on the LAN.
    pub fn host(name: &str, port: u16) -> std::io::Result<Net> { Self::host_with(name, if port == 0 { GAME_PORT } else { port }, None) }

    /// Tests: a host on OS-assigned game and discovery ports, so parallel test runs and apps on this machine can't
    /// collide with it or answer for it.
    #[cfg(test)]
    pub(crate) fn test_host() -> Net { Self::host_with("Host", 0, Some(UdpSocket::bind("127.0.0.1:0").unwrap())).expect("host") }

    /// `host` on game port `port` (0 = any free one) with discovery on `disc` (None = DISCOVERY_PORT).
    fn host_with(name: &str, port: u16, disc: Option<UdpSocket>) -> std::io::Result<Net> {
        let l = listen(port)?;
        let port = l.local_addr()?.port();
        let (announce, stop) = (Arc::new(Mutex::new(String::new())), Arc::new(AtomicBool::new(false)));
        responder(disc, announce.clone(), stop.clone());
        let n = Net { me: 1, host: true, lobby: Lobby::new(name), chat: vec![], started: None, state: false, save: None, error: None, listener: Some(l), pending: vec![],
            peers: vec![], addrs: vec![], host_addr: None, host_id: 1, lost: vec![], removed: vec![], name: name.into(), announce, stop, port, sent_bytes: 0, lords_checked: None, lords_reported: None, online: Online::Off };
        n.set_announce();
        Ok(n)
    }

    /// Join the game at `addr` as a new player.
    #[cfg_attr(not(test), allow(dead_code))] // tests (lan, mp_menu, trail_menu)
    pub fn join(addr: SocketAddr, name: &str) -> Result<Net, String> { Self::join_as(addr, name, Join::Play, 0, 0) }

    /// Join the game at `addr`: as a new player (lobby), back as player p (`tick` / `through` of the game it kept, 0 =
    /// it needs the whole state), or to watch. Waits up to 3 s for the host's welcome (and lobby / start).
    pub fn join_as(addr: SocketAddr, name: &str, join: Join, tick: i32, through: i32) -> Result<Net, String> {
        let own = listen(0).map_err(|e| e.to_string())?;
        let listen_port = own.local_addr().map_err(|e| e.to_string())?.port();
        let s = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|e| format!("{addr}: {e}"))?;
        let mut c = Conn::new(s).map_err(|e| e.to_string())?;
        c.send(&Msg::Hello { name: name.into(), version: VERSION, listen: listen_port, join, tick, through, coa: crate::menu::coa::mine().code() });
        let t0 = Instant::now();
        let (mut me, mut lobby, mut started, mut addrs, mut state) = (0, None, None, vec![], false);
        while t0.elapsed() < Duration::from_secs(3) && (me == 0 || (lobby.is_none() && started.is_none() && !(matches!(join, Join::Rejoin(_)) && tick > 0))) {
            let (msgs, closed) = match c.recv() { Ok(v) => (v, false), Err(v) => (v, true) }; // a refusal comes with the close
            for m in msgs {
                match m {
                    Msg::Welcome { you } => me = you,
                    Msg::Lobby(l) => lobby = Some(l),
                    Msg::Start { lobby: l, seed, delay, state: s } => { lobby = Some(l.clone()); started = Some((l, seed, delay)); state = s }
                    Msg::Peers(v) => addrs = v,
                    Msg::Refused(why) => return Err(why),
                    _ => {}
                }
            }
            if closed { return Err("the host closed the connection".into()); }
            std::thread::sleep(Duration::from_millis(5));
        }
        if me == 0 { return Err("no answer from the host".into()); }
        let lobby = lobby.unwrap_or_else(|| Lobby::new(""));
        Ok(Net { me, host: false, lobby, chat: vec![], started, state, save: None, error: None, listener: Some(own), pending: vec![], peers: vec![(0, c)], addrs,
            host_addr: Some(addr), host_id: 1, lost: vec![], removed: vec![], name: name.into(), announce: Default::default(), stop: Arc::new(AtomicBool::new(true)),
            port: listen_port, sent_bytes: 0, lords_checked: None, lords_reported: None, online: Online::Off })
    }

    pub fn is_host(&self) -> bool { self.host }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn port(&self) -> u16 { self.port }

    /// Host: go online in the background (`poll` takes the result), unless that is under way or done.
    pub fn invite(&mut self) {
        if !self.host || matches!(self.online, Online::Going(_) | Online::On(_)) { return; }
        let ((tx, rx), port, announce) = (mpsc::channel(), self.port, self.announce.clone());
        std::thread::spawn(move || { let _ = tx.send(crate::online::host(port, announce)); });
        self.online = Online::Going(rx);
    }

    /// Peer `p`'s connection goes over the internet: Some(through a relay server); None = the local network.
    fn relayed(&self, p: i32) -> Option<bool> {
        let Online::On(line) = &self.online else { return None };
        if !self.host { return Some(line.relayed(0).unwrap_or(false)); }
        let port = self.peers.iter().find(|(q, _)| *q == p)?.1.w.peer_addr().ok()?.port();
        line.carries(port).then(|| line.relayed(port).unwrap_or(false))
    }

    fn set_announce(&self) {
        let l = &self.lobby;
        let name = l.humans.first().map_or(self.name.as_str(), |h| h.name.as_str());
        let lost: Vec<String> = self.lost.iter().map(|(p, n)| format!("{p}:{}", n.replace([',', ':', '\n'], " "))).collect();
        *self.announce.lock().unwrap() = format!("SHC-LAN {VERSION}\n{name}\n{}\n{}\n{}\n{}\n{}\n{}", l.map.trim_end_matches(".map"), l.players(), self.port,
            if self.started.is_some() { "game" } else { "lobby" }, lost.join(","), l.hill);
    }

    /// Host: to every peer except `but`; client: to the host.
    fn send(&mut self, m: &Msg, but: i32) {
        for (p, c) in &mut self.peers {
            if *p != but { self.sent_bytes += c.send(m) as u64; }
        }
    }

    /// Host: to peer `to` only.
    fn send_to(&mut self, to: i32, m: &Msg) {
        if let Some((_, c)) = self.peers.iter_mut().find(|(p, _)| *p == to) { self.sent_bytes += c.send(m) as u64; }
    }

    /// Host: change the lobby (map, AIs, teams, options) and show it to everyone.
    pub fn set_lobby(&mut self, l: Lobby) {
        if !self.is_host() || self.started.is_some() { return; }
        self.lobby = l;
        self.number_players();
        self.set_announce();
        let m = Msg::Lobby(self.lobby.clone());
        self.send(&m, 0);
    }

    /// Host, lobby: each player's connection (in join order, as the humans) takes its human's player number
    /// (`Lobby.player_of`: one lower after a player before it left, a loaded game's slots); a changed one gets its
    /// Welcome again, the addresses follow (Peers: host migration connects by them).
    fn number_players(&mut self) {
        let (mut k, mut moved) = (0, vec![]);
        for (p, c) in &mut self.peers {
            if *p >= SPECTATOR { continue; }
            k += 1;
            let q = self.lobby.player_of(k);
            if *p != q {
                moved.push((*p, q));
                *p = q;
                c.send(&Msg::Welcome { you: q });
            }
        }
        if moved.is_empty() { return; }
        for (p, _) in &mut self.addrs {
            if let Some(&(_, q)) = moved.iter().find(|(o, _)| o == p) { *p = q; }
        }
        self.send_peers();
    }

    /// In game: `text` to the players in mask `to` (Msg::Say); it shows here at once (recieveIngameChat on Send).
    pub fn say_to(&mut self, text: &str, to: u32) {
        self.chat.push((self.me, text.into()));
        let m = Msg::Say { from: self.me, to, text: text.into() };
        if self.host { self.relay(&m) } else { self.send(&m, self.me) }
    }

    /// In game: Lord David (player `who`) answers our player. The host passes it on, also back to us, so that everybody
    /// reads the talk in the same order.
    fn say_as(&mut self, who: i32, text: &str, to: u32) {
        let m = Msg::Say { from: who, to, text: text.into() };
        if !self.host { return self.send(&m, self.me); }
        if to & (1 << self.me.clamp(0, 31)) != 0 { self.chat.push((who, text.into())); }
        self.relay(&m)
    }

    /// Host: a Say to the peers it names, not back to its sender.
    fn relay(&mut self, m: &Msg) {
        let Msg::Say { from, to, .. } = m else { return };
        for k in 0..self.peers.len() {
            let p = self.peers[k].0;
            if p != *from && (1..32).contains(&p) && to & (1 << p) != 0 { self.sent_bytes += self.peers[k].1.send(m) as u64; }
        }
    }

    pub fn say(&mut self, text: &str) {
        let m = Msg::Chat { from: self.me, text: text.into() };
        self.chat.push((self.me, text.into()));
        self.send(&m, self.me);
    }

    /// Host: start the game for everyone; returns (lobby, seed, delay). Players of a loaded game and spectators get
    /// the state from the host (Start.state).
    pub fn start(&mut self, seed: i32, delay: i32) -> (Lobby, i32, i32) {
        let s = (self.lobby.clone(), seed, delay);
        self.started = Some((s.0.clone(), seed, delay));
        for k in 0..self.peers.len() {
            let state = self.lobby.loaded || self.peers[k].0 >= SPECTATOR;
            let m = Msg::Start { lobby: s.0.clone(), seed, delay, state };
            self.sent_bytes += self.peers[k].1.send(&m) as u64;
        }
        self.set_announce();
        s
    }

    fn send_peers(&mut self) {
        let m = Msg::Peers(self.addrs.clone());
        self.send(&m, 0);
    }

    /// Lobby / session housekeeping (call every frame, the Lockstep calls it in game): new players / spectators /
    /// rejoining players, lobby / chat / start messages, peers leaving. Game messages are returned.
    pub fn poll(&mut self) -> Vec<Msg> {
        let mut out = vec![];
        if let Online::Going(rx) = &self.online {
            match rx.try_recv() {
                Ok(Ok(line)) => self.online = Online::On(line),
                Ok(Err(why)) => self.online = Online::Failed(why),
                Err(_) => {}
            }
        }
        if self.host {
            if let Some(l) = &self.listener {
                while let Ok((s, _)) = l.accept() {
                    if let Ok(c) = Conn::new(s) { self.pending.push((Instant::now(), c)); }
                }
            }
        }
        // host: Hello → a human slot / back as player p / a spectator
        let mut i = 0;
        while i < self.pending.len() {
            let r = self.pending[i].1.recv();
            let hello = r.as_ref().map_or_else(|v| v, |v| v).iter().find_map(|m| match m {
                Msg::Hello { name, version, listen, join, tick, through, coa } => Some((name.clone(), *version, *listen, *join, *tick, *through, coa.clone())),
                _ => None,
            });
            let Some((name, v, listen_port, join, tick, through, coa)) = hello else {
                if r.is_err() || self.pending[i].0.elapsed() > HELLO_WAIT { self.pending.remove(i); } else { i += 1; }
                continue;
            };
            let mut c = self.pending.remove(i).1;
            let from = c.w.peer_addr().unwrap_or(SocketAddr::from(([127, 0, 0, 1], 0)));
            let addr = if matches!(&self.online, Online::On(l) if l.carries(from.port())) { NOWHERE } else { SocketAddr::new(from.ip(), listen_port) };
            let refuse = |c: &mut Conn, why: &str| { c.send(&Msg::Refused(why.into())); };
            if v != VERSION { refuse(&mut c, "Different game version."); continue; }
            let taken = |p: i32, peers: &[(i32, Conn)]| peers.iter().any(|(q, _)| *q == p);
            let id = match join {
                Join::Play if self.started.is_none() && self.lobby.players() < 8 && !self.lobby.slots_full() => {
                    let me = (2..=8).find(|p| !taken(*p, &self.peers) && !self.lobby.player_numbers().contains(p)).unwrap_or(8);
                    let mut l = self.lobby.clone();
                    crate::skirmish::insert_keep(&mut l.keeps, l.humans.len());
                    l.humans.push(Human { name, team: 0, lord: -1, coa, missing: vec![] });
                    l.ais.truncate(8 - l.humans.len());
                    self.peers.push((me, c));
                    self.set_lobby(l);
                    self.peers.last().unwrap().0 // its human's number (a loaded game's slot)
                }
                Join::Play => {
                    refuse(&mut c, if self.started.is_some() { "The game is running: watch it instead." } else if self.lobby.slots_full() { "The saved game has no free player: watch it instead." } else { "The game is full." });
                    continue;
                }
                // a dropped player (not removed yet), or a spectator back after a host migration
                Join::Rejoin(p) if self.started.is_some() && !taken(p, &self.peers) && p != self.me
                    && (p >= SPECTATOR || self.lobby.player_numbers().contains(&p) && !self.removed.contains(&p)) => {
                    self.peers.push((p, c));
                    self.lost.retain(|q| q.0 != p);
                    out.push(Msg::Joined { who: p, tick, through });
                    p
                }
                Join::Rejoin(_) => { refuse(&mut c, "No such player is missing in that game."); continue; }
                Join::Spectate => {
                    let id = (SPECTATOR..).find(|p| !taken(*p, &self.peers)).unwrap();
                    self.peers.push((id, c));
                    if self.started.is_none() {
                        let mut l = self.lobby.clone();
                        l.spectators.push(name);
                        self.set_lobby(l);
                    } else {
                        out.push(Msg::Joined { who: id, tick: 0, through: 0 });
                    }
                    id
                }
            };
            self.send_to(id, &Msg::Welcome { you: id });
            if let Some((l, seed, delay)) = self.started.clone() {
                if tick == 0 { self.send_to(id, &Msg::Start { lobby: l, seed, delay, state: true }); }
            } else {
                let m = Msg::Lobby(self.lobby.clone());
                self.send_to(id, &m);
            }
            self.addrs.retain(|(p, _)| *p != id);
            self.addrs.push((id, addr));
            self.send_peers();
            self.set_announce();
        }
        let mut gone = vec![];
        let humans: Vec<i32> = self.peers.iter().map(|p| p.0).chain([self.me]).collect();
        for k in 0..self.peers.len() {
            let from = self.peers[k].0;
            let (msgs, closed) = match self.peers[k].1.recv() { Ok(v) => (v, false), Err(v) => (v, true) };
            for m in msgs {
                let Some(m) = (if self.host { check(from, m, &humans) } else { Some(m) }) else { continue };
                match &m {
                    Msg::Lobby(l) if !self.host => self.lobby = l.clone(),
                    Msg::Welcome { you } if !self.host => self.me = *you, // renumbered: a player before us left the lobby
                    Msg::Peers(v) if !self.host => self.addrs = v.clone(),
                    Msg::Chat { from: f, text } => {
                        self.chat.push((*f, text.clone()));
                        if self.host { self.send(&m, from); }
                    }
                    Msg::Say { from: f, to, text } => {
                        if !self.host || to & (1 << self.me.clamp(0, 31)) != 0 { self.chat.push((*f, text.clone())); }
                        if self.host { self.relay(&m); }
                    }
                    Msg::Start { lobby, seed, delay, state } if !self.host => { self.started = Some((lobby.clone(), *seed, *delay)); self.state = *state }
                    Msg::Have { missing, .. } if self.host && self.started.is_none() => {
                        let mut l = self.lobby.clone();
                        if let Some(k) = l.player_numbers().iter().position(|&q| q == from) { l.humans[k].missing = missing.clone(); }
                        if l != self.lobby { self.set_lobby(l); }
                        // it lacks the lobby's user map: send it (map_share.rs)
                        if missing.iter().any(|n| n.strip_prefix(crate::map_share::MISSING) == Some(self.lobby.map.as_str())) && self.lobby.map_sum != 0 {
                            match crate::map_share::find(&self.lobby.map, self.lobby.map_sum).and_then(|p| std::fs::read(p).ok()) {
                                // ponytail: the host's frame waits while a few MB go out (a LAN: well under a second)
                                Some(bytes) => self.send_to(from, &Msg::MapFile { name: self.lobby.map.clone(), sum: self.lobby.map_sum, bytes }),
                                None => eprintln!("lan: {} lacks {}, which is not here either", from, self.lobby.map),
                            }
                        }
                    }
                    Msg::MapFile { name, sum, bytes } if !self.host => match crate::map_share::receive(name, *sum, bytes) {
                        Ok(p) => { println!("lan: got the map {}", p.display()); (self.lords_checked, self.lords_reported) = (None, None); } // Have again
                        Err(e) => eprintln!("lan: map from the host refused: {e}"),
                    },
                    Msg::Turn { .. } | Msg::Hash { .. } => {
                        if self.host { self.send(&m, from); }
                        out.push(m);
                    }
                    Msg::Hello { .. } | Msg::Welcome { .. } | Msg::Lobby(_) | Msg::Peers(_) | Msg::Start { .. } | Msg::Refused(_) | Msg::Have { .. } | Msg::MapFile { .. } => {}
                    _ => out.push(m),
                }
            }
            if closed { gone.push(from); }
        }
        self.report_lords();
        gone.sort_unstable_by(|a, b| b.cmp(a)); // the highest first: a lobby leave renumbers only those after it
        for p in gone {
            self.peers.retain(|(q, _)| *q != p);
            self.addrs.retain(|(q, _)| *q != p);
            if !self.host {
                self.error = Some("The host left the game.".into());
            } else if self.started.is_none() {
                // a player left the lobby: their slot goes (players after it move up); a spectator just goes
                let mut l = self.lobby.clone();
                if p < SPECTATOR {
                    if let Some(k) = l.player_numbers().iter().position(|&q| q == p) {
                        l.humans.remove(k);
                        crate::skirmish::remove_keep(&mut l.keeps, k);
                    }
                }
                self.set_lobby(l); // the players after it move up (`number_players`)
            } else if p < SPECTATOR {
                let name = self.lobby.player_numbers().iter().position(|&q| q == p).and_then(|k| self.lobby.humans.get(k)).map_or(String::new(), |h| h.name.clone());
                self.lost.push((p, name));
                self.set_announce();
                out.push(Msg::Left { who: p, at: -1 }); // the Lockstep waits for a rejoin, then removes the player
            } else {
                out.push(Msg::Left { who: p, at: -1 }); // a spectator: a hold no longer waits for it
            }
        }
        out
    }

    /// Client, lobby: tell the host which of the lobby's custom lords this machine lacks, when that changed (a new
    /// lobby, or a lord imported here meanwhile).
    fn report_lords(&mut self) {
        if self.host || self.started.is_some() { return; }
        let key = (self.lobby.customs.clone(), crate::custom_lords::count(), self.lobby.map.clone(), self.lobby.map_sum);
        if self.lords_checked.as_ref() == Some(&key) { return; }
        self.lords_checked = Some(key);
        let mut missing = crate::lord_share::missing(&self.lobby.customs);
        if self.lobby.coop.is_none() && crate::map_share::find(&self.lobby.map, self.lobby.map_sum).is_none() {
            crate::map_share::forget(); // copied in by hand meanwhile?
            if crate::map_share::find(&self.lobby.map, self.lobby.map_sum).is_none() { missing.push(format!("{}{}", crate::map_share::MISSING, self.lobby.map)); }
        }
        if self.lords_reported.as_ref() == Some(&missing) { return; }
        self.lords_reported = Some(missing.clone());
        let m = Msg::Have { from: self.me, missing };
        let me = self.me;
        self.send(&m, me); // a client's one peer is the host (id 0)
    }

    /// Player `p` is out of the game for good: no longer offered for rejoining, nor let back in.
    fn remove(&mut self, p: i32) {
        self.lost.retain(|q| q.0 != p);
        self.removed.push(p);
        self.set_announce();
    }

    /// Host migration: this client becomes the host (on its own listening socket), with no peers yet.
    fn become_host(&mut self) {
        (self.host, self.host_id, self.error) = (true, self.me, None);
        self.peers.clear();
        if let Some(l) = &self.listener { self.port = l.local_addr().map_or(0, |a| a.port()); }
        self.stop = Arc::new(AtomicBool::new(false));
        responder(None, self.announce.clone(), self.stop.clone());
        self.set_announce();
    }

    /// Host migration / rejoin: connect to `addr` as player `me` that kept its game at `tick` / `through`.
    fn reconnect(&mut self, addr: SocketAddr, host_id: i32, tick: i32, through: i32) -> bool {
        let Ok(s) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else { return false };
        let Ok(mut c) = Conn::new(s) else { return false };
        c.send(&Msg::Hello { name: self.name.clone(), version: VERSION, listen: self.port, join: Join::Rejoin(self.me), tick, through, coa: crate::menu::coa::mine().code() });
        // back only once welcomed (the host's first message): a refusal or no answer is another try
        if !matches!(c.rx.recv_timeout(Duration::from_secs(1)), Ok(Some(Msg::Welcome { .. }))) { return false; }
        (self.peers, self.host_addr, self.host_id, self.error) = (vec![(0, c)], Some(addr), host_id, None);
        true
    }
}

/// Host: a client's message `m` on connection `from` as the host takes it; None = dropped: one naming another sender,
/// game input from a spectator, what only the host sends (Left, Joined, Hold, Go, ...), chores the sim can't take
/// (relayed, one would stop every peer's game), overlong chat. Lobby chat takes the connection's id (a renumbered
/// client may not know its new one yet). A player's computer also speaks for the lord who answers him, never for another
/// human.
fn check(from: i32, m: Msg, humans: &[i32]) -> Option<Msg> {
    let player = from < SPECTATOR;
    match m {
        Msg::Chat { text, .. } => (text.len() <= CHAT_MAX).then_some(Msg::Chat { from, text }),
        Msg::Say { from: f, ref text, .. } if (f == from || player && (1..=8).contains(&f) && !humans.contains(&f)) && text.len() <= CHAT_MAX => Some(m),
        Msg::Turn { from: f, through, packets } if f == from && player => {
            Some(Msg::Turn { from, through, packets: packets.into_iter().filter(|p| chore_ok(p)).take(TURN_MAX).collect() })
        }
        Msg::Hash { from: f, .. } | Msg::Pause { from: f, .. } if f == from && player => Some(m),
        Msg::Speed { .. } if player => Some(m),
        Msg::Ping { from: f, .. } | Msg::Pong { from: f, .. } | Msg::PageHashes { from: f, .. } | Msg::Synced { from: f } if f == from => Some(m),
        Msg::Hello { .. } | Msg::Have { .. } => Some(m), // Have: the host uses the connection's id
        _ => None,
    }
}

/// The chore types the sim can size (`shc_sim::commands::size` panics on any other; test `chore_types_match_the_sim`).
fn chore_type(ty: u8) -> bool { matches!(ty, 0x0f..=0x26 | 0x29..=0x2d | 0x44..=0x4c | 0x4e | 0x56 | 0x61 | 0x66 | 0x6c | 0x6d | 0x71 | 0x77) }

/// A chore packet (`mp::f237d0`: type, exec u24, id i32, payload) the sim takes: a known type (not '}', the original's
/// relay packet, nor a heartbeat / ping), exec ≥ 1 (`mp::f23ee0` asserts it), the type's payload size.
fn chore_ok(p: &[u8]) -> bool {
    if p.len() < 8 || !chore_type(p[0]) || u32::from_le_bytes([p[1], p[2], p[3], 0]) < 1 { return false; }
    #[cfg(feature = "live")]
    if p.len() != 8 + shc_sim::commands::size(p[0]) as usize { return false; }
    true
}

// ---- the game start

/// The sim for an MP game as player `me`: the lobby as the original's MP start (DLL_PreInitMap_Multiplayer
/// skirmishGame = false, DLL_RegisterMultiplayerUser per human with its own `isSelf`, RegisterSkirmishUser per AI,
/// the host's seed via DLL_SetMPRandSeed), sync events off (the lockstep schedules), DLL_StartMultiplayerGameSynced.
#[cfg(feature = "live")]
pub fn game(l: &Lobby, me: i32, seed: i32) -> Result<shc_sim::mem::Mem, String> {
    if let Some((t, k, swapped)) = l.coop {
        // a co-op trail mission (trail session): the original's fixed MP-1 start for it
        let c = shc_sim::trail::COOP.get((t - 1) as usize).and_then(|c| c.get(k as usize)).ok_or(format!("no co-op mission {t}/{k}"))?;
        let lords = [0, 1].map(|h| l.humans.get(h).map_or(-1, |u| u.lord));
        let s = shc_sim::trail::coop_setup(shc_sim::data::aivs(), t, k, lords, me, swapped, seed).ok_or("co-op setup")?;
        let map = crate::skirmish::maps_dir().join(format!("{}.map", c.map));
        let file = std::fs::read(&map).map_err(|e| format!("{}: {e}", map.display()))?;
        return Ok(start_mem(&s, &file, seed));
    }
    let map = crate::map_share::find(&l.map, l.map_sum).ok_or(format!("{} is not on this machine", l.map))?;
    // the custom lords by this machine's own list (name + checksum); one missing here cannot start
    // missing() can populate a cold lord list. Resolve indexes only after
    // that scan, otherwise both peers can silently start with an empty slot.
    if let Some(n) = crate::lord_share::missing(&l.customs).first() { return Err(format!("{n} is not installed here: import his zip first")); }
    let ais = crate::lord_share::from_wire(&l.ais, &l.customs);
    let base = crate::skirmish::Lobby { ais, keeps: l.keeps, fairness: l.fairness, goods: l.goods, outposts: l.outposts, seed, extended: l.extended, ..crate::skirmish::Lobby::new(map.clone()) };
    let n = crate::skirmish::start_positions(&map).ok_or(format!("{} is not a skirmish map", l.map))?;
    if (n as usize) < l.players() { return Err(format!("{} has {n} start positions for {} players", l.map, l.players())); }
    if let Some(order) = l.keeps {
        let mut rows: Vec<_> = order.into_iter().take(n as usize).filter(|&v| v != -10).collect();
        rows.sort_unstable();
        if rows.into_iter().ne(0..l.players() as i32) { return Err(format!("Invalid starting positions for {}", l.map)); }
    }
    let h = l.humans.len() as i32;
    let mut s = crate::skirmish::setup_at(&base, h + 1); // the AIs after the humans
    s.preinit[0] = 0; // networked MP (MP state 1)
    s.humans = l.humans.iter().enumerate().map(|(k, u)| (k as i32 + 1, u.team, k as i32 + 1 == me, u.lord)).collect();
    s.mp_setup[4..8].copy_from_slice(&l.speed.to_le_bytes()); // starting_gamespeed
    let file = std::fs::read(&map).map_err(|e| format!("{}: {e}", map.display()))?;
    shc_formats::map::parse(&file).map_err(|e| format!("{}: {e:?}", l.map))?;
    let mut m = start_mem(&s, &file, seed);
    if l.competitive { crate::skirmish::competitive_start(&mut m, 1..=h); }
    if me >= SPECTATOR { local_bytes(&mut m, 0, false); }
    Ok(m)
}

/// The MP-1 sim from a setup: the map load (new_skirmish = DLL_LoadMapToPlay), the seed, sync events off, synced start.
#[cfg(feature = "live")]
fn start_mem(s: &shc_sim::setup::Setup, file: &[u8], seed: i32) -> shc_sim::mem::Mem {
    let mut m = shc_sim::mem::Mem::default();
    shc_sim::terrain::init_static(&mut m);
    shc_sim::setup::new_skirmish(&mut m, s, file, 1, Some(seed));
    m.set_u8(0x1887eb430, 0); // MP+0x27a120: the DE sync events (host-scheduled chores) off
    shc_sim::mp::start_synced(&mut m, 0);
    m
}

/// The human players of a saved game: those with a keep and no AI lord (section 1100, 0x188571c34[p] = lord + 1), in
/// player order after the one who saved it (hosting it gives the same castle back). (The loader resets the human-slot
/// table to single player, so it can't tell.)
#[cfg(feature = "live")]
pub fn save_humans(file: &[u8]) -> Result<Vec<i32>, String> {
    use shc_sim::buildings as b;
    let mut m = shc_sim::mem::Mem::default();
    shc_sim::world::load_save(&mut m, file).map_err(|e| format!("{e:?}"))?;
    let keep = |p: i32| (1..b::SLOTS).any(|i| b::state(&m, i) != 0 && b::owner(&m, i) == p && (0x28..=0x2c).contains(&b::kind(&m, i)));
    let mut humans: Vec<i32> = (1..9).filter(|&p| m.i32(0x188571c34 + p as u64 * 4) == 0 && keep(p)).collect();
    let mine = m.i32(0x1888e0d60);
    humans.sort_by_key(|&p| p != mine); // stable
    Ok(humans)
}

/// A saved game (.sav, the platform-independent native format) as a LAN game, loaded the way the original loads an MP
/// save (`setup::load_mp_save`: the lobby's humans registered as players 1.. in lobby order, DLL_LoadMapToPlay with
/// multiplayerSave), then the lobby's humans on the save's human players (`lobby.slots`; any others no longer human:
/// the original's C# remap does this), this peer = `me`, the host's DLL_StartMultiplayerGame(fromSave) and the synced
/// start, as `game` does.
#[cfg(feature = "live")]
pub fn load_game(file: &[u8], lobby: &Lobby, me: i32) -> Result<shc_sim::mem::Mem, String> {
    let mut m = shc_sim::mem::Mem::default();
    shc_sim::terrain::init_static(&mut m);
    let players = lobby.player_numbers();
    let humans: Vec<(i32, i32, bool)> = lobby.humans.iter().zip(&players).enumerate().map(|(k, (h, &p))| (k as i32 + 1, h.team, p == me)).collect();
    shc_sim::setup::load_mp_save(&mut m, file, lobby.speed, &humans).map_err(|e| format!("{e:?}"))?;
    for p in 1..9u64 {
        m.set_i32(0x188571bbc + p * 4, if players.contains(&(p as i32)) { p as i32 } else { -1 });
    }
    m.set_u8(0x1887eb430, 0);
    local_bytes(&mut m, me, me == lobby.player_of(0));
    shc_sim::mp::start_multiplayer_game(&mut m, true, 0);
    shc_sim::mp::start_synced(&mut m, 0);
    crate::custom_lords::restore(&m);
    Ok(m)
}

/// The engine bytes that belong to this peer: the local player (and its copies), the host flag (spectators: 0).
#[cfg(feature = "live")]
fn local_bytes(m: &mut shc_sim::mem::Mem, me: i32, host: bool) {
    m.set_i32(0x1888e0d60, me); // local player = MP+0x36fa50
    m.set_i32(0x188571bb8, me);
    m.set_i32(0x18033d9b4, me); // setup snapshot (FUN_180021bb0 +0x74)
    m.set_u32(0x188571cb0, host as u32);
}

// ---- state transfer: engine memory in 4 KB pages

const PAGE: usize = 4096;
/// Engine memory a peer keeps its own of when it gets the host's state into a running game: its draw cache and render
/// / UI events, UI timers, sound, its outgoing chore buffer.
const OWN: [(u64, u64); 5] = [
    (0x1809a133c, 0x1809a136c),
    (0x1809a23dc, 0x180a96624),
    (0x180a967b0, 0x181ac67b0),
    (0x181b60600, 0x181b61d00),
    (0x1888e42c0, 0x1888e8700),
];

#[cfg(feature = "live")]
fn pages() -> usize { (shc_sim::mem::END - shc_sim::mem::BASE) as usize / PAGE }

/// Per page: a 64-bit hash (0 for pages that lie inside OWN: never sent).
#[cfg(feature = "live")]
fn page_hashes(m: &shc_sim::mem::Mem) -> Vec<u64> {
    (0..pages()).map(|i| {
        let at = shc_sim::mem::BASE + (i * PAGE) as u64;
        if OWN.iter().any(|&(a, b)| at >= a && at + PAGE as u64 <= b) { return 0; }
        let mut h = 0x9e3779b97f4a7c15u64;
        for c in m.slice(at, PAGE).chunks_exact(8) {
            h = (h ^ u64::from_le_bytes(c.try_into().unwrap())).wrapping_mul(0xff51afd7ed558ccd).rotate_left(31);
        }
        h ^ (h >> 29)
    }).collect()
}

/// The pages `idx` as messages to `to`: up to 1024 pages each, the last one flagged. Deflate: half of what lz4 makes of
/// them, for 0.1 s of a game that stands still (over a relay server the rest takes 20 s).
#[cfg(feature = "live")]
fn page_messages(m: &shc_sim::mem::Mem, to: i32, idx: &[u32]) -> Vec<Msg> {
    let chunks: Vec<&[u32]> = if idx.is_empty() { vec![&[]] } else { idx.chunks(1024).collect() };
    let n = chunks.len();
    chunks.into_iter().enumerate().map(|(k, c)| {
        let mut raw = Vec::with_capacity(c.len() * PAGE);
        for &i in c { raw.extend_from_slice(m.slice(shc_sim::mem::BASE + i as u64 * PAGE as u64, PAGE)); }
        let mut z = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::default());
        let _ = z.write_all(&raw); // into a Vec: can't fail
        Msg::Pages { to, last: k + 1 == n, idx: c.to_vec(), z: z.finish().unwrap_or_default() }
    }).collect()
}

/// Write received pages into `m`; with `keep_own` the OWN ranges keep this peer's bytes.
#[cfg(feature = "live")]
fn apply_pages(m: &mut shc_sim::mem::Mem, chunks: &[(Vec<u32>, Vec<u8>)], keep_own: bool) -> Result<usize, String> {
    let saved: Vec<Vec<u8>> = if keep_own { OWN.iter().map(|&(a, b)| m.slice(a, (b - a) as usize).to_vec()).collect() } else { vec![] };
    let mut n = 0;
    for (idx, z) in chunks {
        let mut raw = Vec::with_capacity(idx.len() * PAGE);
        flate2::read::DeflateDecoder::new(&z[..]).take((idx.len() * PAGE + 1) as u64).read_to_end(&mut raw).map_err(|e| format!("pages: {e}"))?;
        if raw.len() != idx.len() * PAGE { return Err("pages: bad size".into()); }
        for (k, &i) in idx.iter().enumerate() {
            m.slice_mut(shc_sim::mem::BASE + i as u64 * PAGE as u64, PAGE).copy_from_slice(&raw[k * PAGE..(k + 1) * PAGE]);
        }
        n += idx.len();
    }
    for (&(a, _), v) in OWN.iter().zip(&saved) { m.slice_mut(a, v.len()).copy_from_slice(v); }
    Ok(n)
}

/// What a peer without the game starts from: the match's start, built here, so that the host sends only what changed
/// since (about 2 MB instead of 11). An empty memory when it cannot be built (a map this machine lacks). OWN stays
/// empty: its pages are never sent, and the start's old sounds and UI events must not play in a running game.
#[cfg(feature = "live")]
fn join_base(net: &Net) -> shc_sim::mem::Mem {
    let mut m = net.started.as_ref().and_then(|(l, seed, _)| game(l, net.me, *seed).ok()).unwrap_or_default();
    for (a, b) in OWN { m.slice_mut(a, (b - a) as usize).fill(0); }
    m
}

/// Save sections whose memory lies in pages `idx` (desync diagnosis after a resync).
#[cfg(feature = "live")]
fn sections_of(idx: &[u32]) -> Vec<i32> {
    let mut out = BTreeSet::new();
    for (id, at, n) in shc_sim::world::section_slots() {
        let (a, b) = (((at - shc_sim::mem::BASE) / PAGE as u64) as u32, ((at + n as u64 - 1 - shc_sim::mem::BASE) / PAGE as u64) as u32);
        if idx.iter().any(|&i| i >= a && i <= b) { out.insert(id); }
    }
    out.into_iter().collect()
}

// ---- the lockstep

/// What the UI shows of a LAN game (shared with the sim thread's `Lockstep`, `Lockstep::status`): the error that
/// stopped it, the players it waits for, the chat, what a hold is about; `say` = lines the UI wants sent.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub error: Option<String>,
    pub waiting_for: Vec<i32>,
    pub waiting_since: Option<Instant>,
    pub players: Vec<(i32, String)>,
    pub coa: Vec<(i32, String)>, // the humans' coats of arms (player, AvatarDesign code)
    pub chat: Vec<(i32, String)>,
    pub say: Vec<(String, u32)>, // lines (insults "\u{1}" + n) and their recipients' mask
    pub say_as: Vec<(i32, String, u32)>, // what Lord David (a player number) says to our player's words, and to whom
    pub me: i32,
    pub teams: Vec<(i32, i32)>, // the humans' lobby teams (0 = alone)
    pub holding: Option<String>,
    /// UI → game: the Pause key was pressed (pause, or resume when paused).
    pub pause: bool,
    /// Paused by (player, pauses that player has left).
    pub paused: Option<(i32, i32)>,
    /// Only the host of a co-op mission with a connected partner can restart it.
    pub can_restart: bool,
    pub restart: bool, // UI → game: Restart Mission / Play Again
    /// UI → game: this player asks for game speed n (keys, Options slider; the host decides).
    pub speed: Option<i32>,
    /// Game → UI: the speed everyone runs at from now on (main.rs `rate`).
    pub rate: Option<i32>,
    /// The Options GameSpeed setting last seen in this game: only a change of it is a speed request (`speed_setting`).
    pub cfg_speed: i32,
    pub delay: i32,
    pub rtt_ms: f32,
    /// Round trips (ms) to the peers we ping: a client's only peer is the host, the host's are all the others.
    pub pings: Vec<(i32, f32)>,
    /// The peers of `pings` that come over the internet: (player, through a relay server).
    pub relayed: Vec<(i32, bool)>,
    /// The players' colours (`replay::colours`, from the engine after each tick; 0 = the default).
    pub colours: [u8; 9],
}

/// A stop of every peer before the RunTick at `at` (see the module doc).
#[derive(Default)]
struct Hold {
    at: i32,
    why: String,
    state: BTreeSet<i32>,               // peers that get the host's state
    sent: bool,                          // client: page hashes sent / host: inbox parsed
    pending: Vec<(i32, Vec<u64>)>,       // host: page hashes to answer
    synced: BTreeSet<i32>,               // host: peers that applied the state
    chunks: Vec<(Vec<u32>, Vec<u8>)>,    // client: pages received
    done: bool,                          // client: last page received
    applied: bool,                       // client: state applied
    go: Option<(Vec<(i32, i32)>, Vec<i32>, Vec<u8>)>, // client: the host's Go
    kick: Option<i32>,                   // host migration: the old host, removed at `at`
    pages_sent: usize,
}

/// The lockstep driver of one peer's game (owned by its `Live`): `ready` gates each RunTick (and runs holds),
/// `before` / `after` wrap it.
pub struct Lockstep {
    net: Net,
    pub me: i32,
    pub spectator: bool,
    pub delay: i32,
    /// Adapt the delay to the measured round trips (else it stays as started).
    pub adaptive: bool,
    /// A desync resyncs everyone from the host's state (else it stops the game).
    pub resync: bool,
    pub hash_every: i32,
    /// How long a dropped player is waited for (REJOIN_WAIT).
    pub rejoin_wait: Duration,
    promised: i32,
    through: BTreeMap<i32, i32>, // other players' promises
    active: Vec<i32>,            // human players in the game
    inbox: Vec<(i32, Vec<u8>)>,
    kicks: Vec<(i32, i32)>, // (player, before the RunTick at this tick)
    own: BTreeMap<i32, Vec<u32>>,
    theirs: BTreeMap<i32, Vec<(i32, Vec<u32>)>>,
    last: i32,
    pub error: Option<String>,
    pub hashes_checked: u64,
    pub resyncs: u32,
    /// What happened (holds, resyncs and their differing save sections, rejoins, migrations), for logs and tests.
    pub log: Vec<String>,
    status: Arc<Mutex<Status>>,
    epoch: Instant,
    rtt: BTreeMap<i32, f32>,
    max_rtt: f32,
    pinged: Instant,
    adapted: Instant,
    hold: Option<Hold>,
    lost: BTreeMap<i32, Instant>,     // host: dropped players and when we stop waiting for them
    migrate: Option<(Instant, i32)>,  // client: the host is gone (since, old host)
    retried: Instant,                 // the last reconnect attempt
    dead_host: Option<i32>,           // new host: the old one, kicked at the migration hold
    paused_by: i32,                   // the player who paused the game (0 = running)
    restart: bool,                    // client received the host's restart marker
    pauses: BTreeMap<i32, i32>,       // host: pauses used per player
    speed: i32,                       // the game speed everyone runs at (ticks/s; the lobby's at the start)
    /// The game mode's state outside the sim memory (koth.rs `Hill::bytes`, kept current by Live): the host sends it
    /// with every hold's Go, so a peer that gets the host's pages gets the score that goes with them.
    pub rules: Vec<u8>,
    /// Client: the host's `rules` from the last Go, for Live to take.
    pub rules_in: Option<Vec<u8>>,
    /// Internet guest whose host is gone for good: Live saves the match here.
    pub orphan: Option<std::path::PathBuf>,
}

#[cfg(feature = "live")]
impl Lockstep {
    /// `tick` = the game's tick at the start (the same on every peer).
    pub fn new(net: Net, delay: i32, tick: i32) -> Lockstep {
        let active = net.lobby.player_numbers();
        let players = net.lobby.humans.iter().enumerate().map(|(k, h)| (net.lobby.player_of(k), h.name.clone())).collect();
        let teams = net.lobby.humans.iter().enumerate().map(|(k, h)| (net.lobby.player_of(k), h.team)).collect();
        let coa = net.lobby.humans.iter().enumerate().map(|(k, h)| (net.lobby.player_of(k), h.coa.clone())).collect();
        let status = Arc::new(Mutex::new(Status { players, coa, teams, me: net.me, chat: net.chat.clone(), delay, ..Default::default() }));
        let through = active.iter().map(|&p| (p, tick + delay - 1)).collect();
        let (spectator, speed) = (net.me >= SPECTATOR, net.lobby.speed);
        let mut ls = Lockstep { me: net.me, spectator, net, delay, adaptive: true, resync: true, hash_every: HASH_EVERY, rejoin_wait: REJOIN_WAIT, promised: tick + delay - 1,
            through, active, inbox: vec![], kicks: vec![], own: Default::default(), theirs: Default::default(), last: tick, error: None,
            hashes_checked: 0, resyncs: 0, log: vec![], status, epoch: Instant::now(), rtt: Default::default(), max_rtt: 0.0,
            pinged: Instant::now(), adapted: Instant::now(), hold: None, lost: Default::default(), migrate: None, retried: Instant::now(),
            dead_host: None, paused_by: 0, restart: false, pauses: Default::default(), speed, rules: vec![], rules_in: None, orphan: None };
        // the host of a loaded game / with spectators: they get its state at the first tick
        if ls.net.is_host() {
            let state: Vec<i32> = ls.net.peers.iter().map(|(p, _)| *p).filter(|&p| ls.net.lobby.loaded || p >= SPECTATOR).collect();
            if !state.is_empty() { ls.start_hold(tick, "the game state for the players joining", state); }
        }
        ls.status.lock().unwrap().can_restart = ls.can_restart();
        ls
    }

    /// A peer that gets its game from the host (spectator, player of a loaded game, a rejoining player that lost its
    /// game): page hashes of the match's start, the host's pages, then the Go. Blocks up to `wait`.
    pub fn join(net: Net, delay: i32, wait: Duration) -> Result<(Lockstep, shc_sim::mem::Mem), String> {
        let mut m = join_base(&net);
        let mut ls = Lockstep::new(net, delay, 0);
        ls.hold = Some(Hold { at: 0, why: "getting the game".into(), state: [ls.me].into(), ..Default::default() });
        ls.net.send(&Msg::PageHashes { from: ls.me, hashes: page_hashes(&m) }, ls.me);
        ls.hold.as_mut().unwrap().sent = true;
        let t0 = Instant::now();
        while ls.hold.is_some() {
            if t0.elapsed() > wait { return Err("the host did not send the game".into()); }
            ls.poll();
            if let Some(e) = &ls.error { return Err(e.clone()); }
            if ls.migrate.is_some() { return Err("The host left the game.".into()); }
            ls.hold_client(&mut m, false);
            std::thread::sleep(Duration::from_millis(2));
        }
        let tick = m.i32(shc_sim::core::TICK_COUNTER);
        ls.last = tick;
        local_bytes(&mut m, if ls.spectator { 0 } else { ls.me }, false);
        crate::custom_lords::restore(&m); // `join_base` set the lobby's; a loaded game has its own
        Ok((ls, m))
    }

    #[cfg_attr(not(test), allow(dead_code))] // tests
    pub fn players(&self) -> &[i32] { &self.active }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_host(&self) -> bool { self.net.is_host() }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn sent_bytes(&self) -> u64 { self.net.sent_bytes }

    /// The UI's view of this game; keep a clone before the Lockstep moves into the sim thread.
    pub fn status(&self) -> Arc<Mutex<Status>> { self.status.clone() }

    fn can_restart(&self) -> bool {
        self.net.is_host() && self.net.lobby.coop.is_some() && self.net.lobby.humans.len() == 2 && !self.net.lobby.loaded
            && self.net.started.is_some() && self.net.removed.is_empty() && self.lost.is_empty()
            && self.hold.as_ref().is_none_or(|h| h.state.is_empty())
            && self.net.peers.iter().all(|(_, c)| !c.awaiting_restart)
            && self.net.peers.iter().filter(|(p, _)| *p < SPECTATOR).count() + 1 == self.net.lobby.humans.len()
    }

    /// Called between ticks, also while paused or showing the results. After
    /// the final turn only established connections can participate in a restart.
    pub(crate) fn restart_requested(&mut self, finished: bool) -> bool {
        if self.net.lobby.coop.is_none() || self.net.lobby.loaded || self.net.started.is_none() { return false; }
        if finished && !self.restart {
            let host = self.net.is_host();
            self.net.peers.retain_mut(|(_, c)| match c.recv() {
                Ok(msgs) => {
                    if !host && msgs.iter().any(|m| matches!(m, Msg::Restart)) { self.restart = true; }
                    true
                }
                Err(_) => false,
            });
        }
        if !self.net.is_host() { return self.restart; }
        let mut s = self.status.lock().unwrap();
        if finished { s.can_restart = self.can_restart(); }
        std::mem::take(&mut s.restart) && self.can_restart()
    }

    /// Hand the session back to the normal LAN start path. The original Start
    /// retains both humans, their keeps, the seed and the initial input delay.
    /// Only the sockets and lobby survive; commands, clocks and scores start fresh.
    pub(crate) fn into_restart(self) -> crate::menu::mp_menu::Started {
        let mut net = self.net;
        let (lobby, seed, delay) = net.started.clone().expect("started co-op session");
        let host = net.is_host();
        for (_, c) in &mut net.peers {
            c.send(&Msg::Restart);
            c.awaiting_restart = host;
        }
        net.state = self.spectator; // rejoined players can build the mission again
        net.lobby = lobby.clone();
        crate::menu::mp_menu::Started { net, lobby, seed, delay }
    }

    fn now_ms(&self) -> u32 { self.epoch.elapsed().as_millis() as u32 }
    fn log(&mut self, s: String) { eprintln!("lan {}: {s}", self.me); self.log.push(s); }

    fn poll(&mut self) {
        if self.restart { return; }
        let (say, say_as, pause, speed) = { let mut s = self.status.lock().unwrap(); (std::mem::take(&mut s.say), std::mem::take(&mut s.say_as), std::mem::take(&mut s.pause), s.speed.take()) };
        for (text, to) in say { self.net.say_to(&text, to); }
        for (who, text, to) in say_as { self.net.say_as(who, &text, to); }
        if pause && !self.spectator {
            let on = self.paused_by == 0;
            if self.net.is_host() { self.pause(self.me, on) } else { self.net.send(&Msg::Pause { from: self.me, on }, self.me) }
        }
        if let Some(rate) = speed.filter(|_| !self.spectator) {
            if self.net.is_host() { self.set_speed(rate) } else { self.net.send(&Msg::Speed { rate }, self.me) }
        }
        let msgs = self.net.poll();
        if self.net.error.is_some() && !self.net.is_host() && self.migrate.is_none() && self.error.is_none() {
            // the host is gone: try it again, then host migration (`migrate_step`)
            let old = self.net.host_id;
            self.migrate = Some((Instant::now(), old));
            self.net.error = None;
            self.log(format!("lost the host (player {old})"));
        }
        for m in msgs {
            match m {
                Msg::Restart if !self.net.is_host() && self.net.started.is_some()
                    && self.net.lobby.coop.is_some() && !self.net.lobby.loaded => self.restart = true,
                Msg::Turn { from, through, packets } => {
                    let t = self.through.entry(from).or_insert(through);
                    *t = (*t).max(through);
                    self.inbox.extend(packets.into_iter().map(|p| (from, p)));
                }
                Msg::Hash { from, tick, sums } => {
                    self.theirs.entry(tick).or_default().push((from, sums));
                    self.compare(tick);
                }
                Msg::Left { who, at } if at < 0 => self.lost_player(who),
                Msg::Left { who, at } => {
                    self.active.retain(|&p| p != who);
                    self.through.remove(&who);
                    self.net.remove(who);
                    if !self.kicks.contains(&(who, at)) { self.kicks.push((who, at)); }
                    self.log(format!("player {who} leaves at tick {at}"));
                }
                Msg::Ping { from, t } => {
                    let pong = Msg::Pong { from: self.me, to: from, t };
                    if self.net.is_host() { self.net.send_to(from, &pong) } else { self.net.send(&pong, self.me) }
                }
                Msg::Pong { from, to, t } if to == self.me => {
                    let ms = self.now_ms().wrapping_sub(t) as f32;
                    let r = self.rtt.entry(from).or_insert(ms);
                    *r = *r * 0.7 + ms * 0.3;
                }
                Msg::Rtt { max_ms } => self.max_rtt = max_ms as f32,
                Msg::Hold { at, why, state } if !self.net.is_host() => {
                    let state: BTreeSet<i32> = state.into_iter().collect();
                    match &mut self.hold {
                        // the same hold, or a joiner's (at 0: its page hashes are out already)
                        Some(h) if h.at == at || h.at == 0 => { h.at = at; h.state.extend(state) }
                        _ => self.hold = Some(Hold { at, why: why.clone(), state, ..Default::default() }),
                    }
                    self.log(format!("hold at {at}: {why}"));
                }
                Msg::PageHashes { from, hashes } if self.net.is_host() => {
                    if let Some(h) = &mut self.hold { h.pending.push((from, hashes)) }
                }
                Msg::Pages { to, last, idx, z } if to == self.me => {
                    if let Some(h) = &mut self.hold {
                        if h.chunks.is_empty() {
                            // everything that came before the host's state is in it
                            self.inbox.clear();
                        }
                        h.chunks.push((idx, z));
                        h.done |= last;
                    }
                }
                Msg::Synced { from } if self.net.is_host() => { if let Some(h) = &mut self.hold { h.synced.insert(from); } }
                Msg::Go { at, through, active, rules } if !self.net.is_host() => {
                    if let Some(h) = &mut self.hold { if h.at == at || h.at == 0 { h.go = Some((through, active, rules)); } }
                }
                Msg::Pause { from, on } if self.net.is_host() => self.pause(from, on),
                Msg::Paused { by, left } if !self.net.is_host() => self.set_paused(by, left),
                Msg::Speed { rate } if self.net.is_host() => self.set_speed(rate),
                Msg::Speed { rate } => { self.speed = rate; self.status.lock().unwrap().rate = Some(rate); }
                Msg::Joined { who, tick, through } if self.net.is_host() => {
                    self.lost.remove(&who);
                    if who < SPECTATOR {
                        self.through.insert(who, through.max(*self.through.get(&who).unwrap_or(&0)));
                        if !self.active.contains(&who) { self.active.push(who); }
                    }
                    self.log(format!("{} {who} joined at their tick {tick}", if who >= SPECTATOR { "spectator" } else { "player" }));
                    let at = self.hold.as_ref().map_or(self.promised + 1, |h| h.at);
                    self.start_hold(at, if who >= SPECTATOR { "a spectator joins" } else { "a player comes back" }, vec![who]);
                }
                _ => {}
            }
        }
        // Keep the menu current while held, including during a reconnect.
        let mut s = self.status.lock().unwrap();
        s.can_restart = self.can_restart();
        if s.chat.len() != self.net.chat.len() { s.chat = self.net.chat.clone(); }
    }

    /// Host: stop everyone before the RunTick at `at` (no peer can be past it: they stop before the RunTick at our
    /// promise), the peers in `state` get our state. Joins a hold that is already on.
    fn start_hold(&mut self, at: i32, why: &str, state: Vec<i32>) {
        let h = self.hold.get_or_insert_with(|| Hold { at, why: why.into(), ..Default::default() });
        h.state.extend(state);
        if !h.why.contains(why) { h.why = format!("{}; {why}", h.why); }
        let m = Msg::Hold { at: h.at, why: h.why.clone(), state: h.state.iter().copied().collect() };
        self.net.send(&m, self.me);
        let s = format!("hold at {}: {}", h.at, h.why);
        self.log(s);
    }

    /// Host: player `from` pauses the game for everyone (`on`; PAUSES times per game) or resumes it (any player): a
    /// hold without state transfer whose Go waits for the resume. The original has no player pause in multiplayer
    /// (Director.SetPausedState ignores it); this one is ours, outside the sim.
    fn pause(&mut self, from: i32, on: bool) {
        if !self.active.contains(&from) || on == (self.paused_by != 0) { return; }
        let used = self.pauses.get(&from).copied().unwrap_or(0);
        if on && used >= PAUSES {
            let text = "No pauses left (3 per game).".to_string();
            if from == self.me { self.net.chat.push((0, text)) } else { self.net.send_to(from, &Msg::Chat { from: 0, text }) }
            return;
        }
        if on {
            self.pauses.insert(from, used + 1);
            let at = self.hold.as_ref().map_or(self.promised + 1, |h| h.at);
            let name = self.status.lock().unwrap().players.iter().find(|q| q.0 == from).map_or(format!("player {from}"), |q| q.1.clone());
            self.start_hold(at, &format!("paused by {name}"), vec![]);
        }
        let (by, left) = (if on { from } else { 0 }, PAUSES - self.pauses.get(&from).copied().unwrap_or(0));
        self.net.send(&Msg::Paused { by, left }, self.me);
        self.set_paused(by, left);
    }

    /// Host: a player's speed request, 10..90 by 5 like the original's MP: everyone runs at it from now on. Ours (the
    /// original keeps the lobby's speed in multiplayer); pacing only, the sim never sees it. The lockstep gate holds
    /// every peer to the slowest, so one shared speed is the only one that takes effect.
    fn set_speed(&mut self, rate: i32) {
        let rate = (rate / 5 * 5).clamp(10, 90);
        if rate == self.speed { return; }
        self.speed = rate;
        self.net.send(&Msg::Speed { rate }, self.me);
        self.status.lock().unwrap().rate = Some(rate);
        self.log(format!("game speed {rate}"));
    }

    fn set_paused(&mut self, by: i32, left: i32) {
        self.paused_by = by;
        self.status.lock().unwrap().paused = (by != 0).then_some((by, left));
        self.log(if by != 0 { format!("paused by player {by} ({left} left)") } else { "resumed".into() });
    }

    /// Host: player `who`'s connection dropped: everyone stops at its promise (the last tick the gate lets anyone
    /// reach without it) and waits up to `rejoin_wait`. A spectator's: a hold no longer waits for its Synced.
    fn lost_player(&mut self, who: i32) {
        if who >= SPECTATOR { if let Some(h) = &mut self.hold { h.state.remove(&who); } }
        if !self.active.contains(&who) { return; }
        self.lost.insert(who, Instant::now() + self.rejoin_wait);
        let at = self.through.get(&who).copied().unwrap_or(self.promised);
        self.start_hold(at, &format!("waiting for player {who} to come back"), vec![]);
    }

    /// Wall-clock pings to measure round trips; the delay follows them (`adaptive`).
    fn timing(&mut self) {
        if self.pinged.elapsed() > Duration::from_millis(500) {
            self.pinged = Instant::now();
            let ping = Msg::Ping { from: self.me, t: self.now_ms() };
            self.net.send(&ping, self.me);
            if self.net.is_host() {
                let max = self.rtt.values().fold(0.0f32, |a, &b| a.max(b));
                self.net.send(&Msg::Rtt { max_ms: max as u32 }, self.me);
            }
        }
        if !self.adaptive || self.adapted.elapsed() < Duration::from_millis(500) { return; }
        self.adapted = Instant::now();
        // our chores → host → the farthest client. The round trips include the peers' tick processing (pings are
        // answered between RunTicks): what a chore really waits for
        let far = if self.net.is_host() { self.rtt.values().fold(0.0f32, |a, &b| a.max(b)) } else { self.max_rtt };
        let to_host = if self.net.is_host() { 0.0 } else { self.rtt.values().next().copied().unwrap_or(far) };
        let path = to_host / 2.0 + far.max(to_host) / 2.0;
        // the shared speed, not the measured ticks: those catch up in bursts, and the shortest one made the delay 3× too long
        let tick_ms = 1000.0 / self.speed.max(1) as f32;
        let target = (MIN_DELAY + (path * 1.5 / tick_ms).ceil() as i32 + 1).clamp(MIN_DELAY, MAX_DELAY);
        // up at once (never unsafe), down one tick per half second
        self.delay = if target > self.delay { target } else if target < self.delay { self.delay - 1 } else { self.delay };
        if std::env::var_os("SHC_LAN_DEBUG").is_some() { eprintln!("lan {}: rtt {:?} max {} tick_ms {tick_ms} target {target} delay {}", self.me, self.rtt, self.max_rtt, self.delay); }
        let mut s = self.status.lock().unwrap();
        (s.delay, s.rtt_ms, s.pings) = (self.delay, path * 2.0, self.rtt.iter().map(|(&p, &r)| (p, r)).collect());
        s.relayed = self.rtt.keys().filter_map(|&p| Some((p, self.net.relayed(p)?))).collect();
    }

    /// Before the RunTick at `tick` (see the module doc); runs holds and host migration. Takes the engine memory
    /// because a hold may read or replace it.
    pub fn ready(&mut self, m: &mut shc_sim::mem::Mem) -> bool {
        self.poll();
        if self.restart { return false; }
        self.timing();
        let tick = m.i32(shc_sim::core::TICK_COUNTER);
        if self.migrate_step(m, tick) { return false; }
        if self.net.is_host() {
            let now = Instant::now();
            let gone: Vec<i32> = self.lost.iter().filter(|(_, &d)| d < now).map(|(&p, _)| p).collect();
            for p in gone {
                self.lost.remove(&p);
                let at = self.hold.as_ref().map_or(tick, |h| h.at);
                self.net.send(&Msg::Left { who: p, at }, self.me);
                self.active.retain(|&q| q != p);
                self.through.remove(&p);
                self.net.remove(p);
                self.kicks.push((p, at));
                if let Some(h) = &mut self.hold { h.state.remove(&p); }
                self.log(format!("player {p} did not come back: removed at tick {at}"));
            }
        }
        // a peer that gets the host's state holds at once: its ticks up to `at` are replaced anyway, and after a host
        // migration the two sides can each wait for the other's promise for the last ticks before it (sent to the old
        // host), so neither ticks to `at` and the hold never ends
        let early = |h: &Hold| !self.net.is_host() && h.state.contains(&self.me);
        if self.hold.as_ref().is_some_and(|h| tick >= h.at || early(h)) {
            if self.net.is_host() { self.hold_host(m, tick) } else { self.hold_client(m, true) }
            self.status.lock().unwrap().holding = self.hold.as_ref().map(|h| h.why.clone());
            return false;
        }
        let waiting: Vec<i32> = self.active.iter().copied().filter(|&p| p != self.me && self.through.get(&p).is_none_or(|&t| t < tick + 1)).collect();
        let ok = self.error.is_none() && waiting.is_empty() && self.kicks.iter().all(|&(_, at)| at >= tick);
        let mut s = self.status.lock().unwrap();
        s.waiting_since = if waiting.is_empty() { None } else { s.waiting_since.or(Some(Instant::now())) };
        (s.error, s.waiting_for, s.holding) = (self.error.clone(), waiting, None);
        if s.chat.len() != self.net.chat.len() { s.chat = self.net.chat.clone(); }
        ok
    }

    /// Host at a hold: everything received goes in first (it is all in our state then), then answer page hashes with
    /// the differing pages; Go once every state peer applied it and nobody is still awaited.
    fn hold_host(&mut self, m: &mut shc_sim::mem::Mem, tick: i32) {
        let now = self.now_ms();
        if !self.inbox.is_empty() || !self.hold.as_ref().unwrap().sent {
            for (p, pk) in std::mem::take(&mut self.inbox) { shc_sim::mp::receive_chore(m, p, &pk); }
            shc_sim::mp::f235f0(m, now);
        }
        let h = self.hold.as_mut().unwrap();
        if !h.sent {
            h.sent = true;
            // kicks due now and the old host of a migration happen before the state goes out
            for &(p, _) in self.kicks.iter().filter(|&&(_, at)| at <= tick) { shc_sim::mp::kick(m, p); }
            self.kicks.retain(|&(_, at)| at > tick);
            if let Some(old) = self.dead_host.take() {
                shc_sim::mp::kick(m, old);
                shc_sim::mp::promote_host(m, self.me, now);
                h.kick = Some(old);
            }
        }
        let pending = std::mem::take(&mut h.pending);
        if !pending.is_empty() {
            let mine = page_hashes(m);
            for (from, theirs) in pending {
                let idx: Vec<u32> = (0..mine.len()).filter(|&i| theirs.get(i) != Some(&mine[i])).map(|i| i as u32).collect();
                let secs = sections_of(&idx);
                let msgs = page_messages(m, from, &idx);
                let bytes: usize = msgs.iter().map(|x| if let Msg::Pages { z, .. } = x { z.len() } else { 0 }).sum();
                for x in msgs { self.net.send_to(from, &x); }
                let h = self.hold.as_mut().unwrap();
                h.pages_sent += idx.len();
                self.log(format!("state to {from}: {} pages ({} KB packed), save sections {:?}", idx.len(), bytes / 1024, &secs[..secs.len().min(24)]));
            }
        }
        let h = self.hold.as_ref().unwrap();
        let waiting_lost = self.lost.keys().any(|p| self.active.contains(p));
        if !waiting_lost && self.paused_by == 0 && h.state.iter().all(|p| h.synced.contains(p)) {
            let mut through: Vec<(i32, i32)> = self.through.iter().map(|(&p, &t)| (p, t)).collect();
            through.push((self.me, self.promised));
            let at = h.at;
            let go = Msg::Go { at, through, active: self.active.clone(), rules: self.rules.clone() };
            self.net.send(&go, self.me);
            self.net.send(&Msg::Speed { rate: self.speed }, self.me); // joiners start at the lobby's
            let why = h.why.clone();
            if !h.state.is_empty() && why.contains("desync") { self.resyncs += 1; }
            self.hold = None;
            self.own.retain(|&t, _| t < at);
            self.theirs.retain(|&t, _| t < at);
            self.log(format!("go at {at} ({why})"));
        }
    }

    /// Client at a hold: our outgoing chores are dropped (our state will be replaced), page hashes out once, the pages
    /// in, Synced, then wait for Go. `running`: the game exists already (keep our OWN memory).
    fn hold_client(&mut self, m: &mut shc_sim::mem::Mem, running: bool) {
        let me = self.me;
        let h = self.hold.as_mut().unwrap();
        let mine = h.state.contains(&me);
        if !h.sent {
            h.sent = true;
            if mine {
                shc_sim::mp::take_outgoing(m);
                let hashes = page_hashes(m);
                // nothing of ours runs before the hold (our queue is dropped): the host may run up to it without us
                self.promised = self.promised.max(h.at + 1);
                self.net.send(&Msg::Turn { from: me, through: self.promised, packets: vec![] }, me);
                self.net.send(&Msg::PageHashes { from: me, hashes }, me);
            }
        }
        let h = self.hold.as_mut().unwrap();
        if mine && h.done && !h.applied {
            let chunks = std::mem::take(&mut h.chunks);
            match apply_pages(m, &chunks, running) {
                Ok(n) => {
                    h.applied = true;
                    local_bytes(m, if self.spectator { 0 } else { me }, false);
                    shc_sim::mp::take_outgoing(m);
                    self.net.send(&Msg::Synced { from: me }, me);
                    self.log(format!("applied {n} pages of the host's state"));
                }
                Err(e) => self.error = Some(e),
            }
        }
        let h = self.hold.as_mut().unwrap();
        if let Some((through, active, rules)) = h.go.take() {
            if !mine || h.applied {
                let at = h.at;
                for (p, t) in through { if p != me { self.through.insert(p, t); } else { self.promised = self.promised.max(t); } }
                self.active = active;
                self.rules_in = Some(rules);
                if mine && h.why.contains("desync") { self.resyncs += 1; }
                self.hold = None;
                self.own.retain(|&t, _| t < at);
                self.theirs.retain(|&t, _| t < at);
                self.log(format!("go at {at}"));
            } else {
                h.go = Some((through, active, rules));
            }
        }
    }

    /// Client without its host: try the old host for RECONNECT_OLD, then the lowest remaining player hosts and the
    /// others connect to it. True while migrating (no ticks).
    fn migrate_step(&mut self, m: &mut shc_sim::mem::Mem, tick: i32) -> bool {
        let Some((since, old)) = self.migrate else { return false };
        let addr_of = |net: &Net, p: i32| net.addrs.iter().find(|(q, _)| *q == p).map(|(_, a)| *a);
        let online = if let Online::On(line) = &self.net.online { Some(line.over()) } else { None };
        let patience = match online { None => RECONNECT_OLD, Some(false) => RECONNECT_ONLINE, Some(true) => Duration::ZERO };
        if since.elapsed() < patience {
            if let Some(a) = self.net.host_addr {
                let due = self.retried.elapsed() > Duration::from_millis(400);
                if due { self.retried = Instant::now(); }
                if due && self.net.reconnect(a, old, tick, self.promised) {
                    self.migrate = None;
                    self.log("back with the host".into());
                    return false;
                }
            }
            return true;
        }
        if online.is_some() {
            // guests of an internet game can't reach each other: each keeps the match, one of them hosts it again
            self.migrate = None;
            let path = crate::saves::online_path(&self.net.lobby.map);
            let name = path.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned());
            self.error = Some(if self.spectator { "The host left the game.".into() } else {
                self.orphan = Some(path);
                crate::lang::trf("The host is gone. Your match is saved as \"{}\": host a game, load it there and send a new code.", &[&name])
            });
            return true;
        }
        let new = self.active.iter().copied().filter(|&p| p != old && addr_of(&self.net, p).is_none_or(|a| a != NOWHERE)).min();
        let Some(new) = new else { self.error = Some("The host left the game.".into()); self.migrate = None; return true };
        if new == self.me {
            self.net.become_host();
            self.net.remove(old);
            self.active.retain(|&p| p != old);
            self.through.remove(&old);
            self.dead_host = Some(old);
            self.migrate = None;
            self.log(format!("now the host (player {old} left)"));
            let others: Vec<i32> = self.active.iter().copied().filter(|&p| p != self.me).collect();
            for &p in &others { self.lost.insert(p, Instant::now() + MIGRATE_WAIT); }
            // everyone (once back) gets our state: the old host's last chores may have reached some peers only
            let at = self.promised.max(tick) + 1;
            self.start_hold(at, "a new host (the host left)", vec![]);
            if others.is_empty() {
                // alone now: remove the old host at once
                shc_sim::mp::kick(m, old);
                shc_sim::mp::promote_host(m, self.me, self.now_ms());
                self.dead_host = None;
                self.hold = None;
            }
            return false;
        }
        if since.elapsed() > RECONNECT_OLD + MIGRATE_WAIT {
            self.error = Some("The host left the game.".into());
            self.migrate = None;
            return true;
        }
        if let Some(a) = addr_of(&self.net, new) {
            let due = self.retried.elapsed() > Duration::from_millis(400);
            if due { self.retried = Instant::now(); }
            if due && self.net.reconnect(a, new, tick, self.promised) {
                self.migrate = None;
                self.net.remove(old);
                self.active.retain(|&p| p != old);
                self.through.remove(&old);
                self.log(format!("joined the new host, player {new}"));
            }
        }
        true
    }

    /// Before a RunTick: the peers' chores into DLL_ReceiveChore, due kicks, the exec-tick timing (never below our
    /// promise). A spectator drops anything its own UI queued.
    pub fn before(&mut self, m: &mut shc_sim::mem::Mem) {
        self.poll();
        let tick = m.i32(shc_sim::core::TICK_COUNTER);
        for (p, pk) in std::mem::take(&mut self.inbox) {
            // filed by the parse after this RunTick, for the next: one due by now would run late (exec: u24 at 1)
            if pk.len() >= 4 && i32::from_le_bytes([pk[1], pk[2], pk[3], 0]) <= tick && self.error.is_none() {
                self.error = Some(format!("Lockstep error: a chore arrived after its tick ({tick})"));
            }
            shc_sim::mp::receive_chore(m, p, &pk);
        }
        let due: Vec<i32> = self.kicks.iter().filter(|&&(_, at)| at <= tick).map(|&(p, _)| p).collect();
        for p in due {
            shc_sim::mp::kick(m, p);
            self.net.chat.push((0, format!("player {p} left the game")));
        }
        self.kicks.retain(|&(_, at)| at > tick);
        if self.spectator { shc_sim::mp::drop_chores_of(m, 0); }
        shc_sim::mp::set_timing_min(m, self.delay, self.promised + 1);
    }

    /// After a RunTick: the outgoing chores and our promise to the peers; a sync check every `hash_every` ticks.
    pub fn after(&mut self, m: &mut shc_sim::mem::Mem) {
        let tick = m.i32(shc_sim::core::TICK_COUNTER);
        self.status.lock().unwrap().colours = crate::replay::colours(m);
        let packets: Vec<Vec<u8>> = shc_sim::mp::take_outgoing(m).into_iter().map(|(_, p)| p).collect();
        // during a hold whose state replaces ours, what we queued is gone with it: not sent
        let replaced = self.hold.as_ref().is_some_and(|h| h.state.contains(&self.me) && !h.applied);
        if !self.spectator {
            self.promised = self.promised.max(shc_sim::mp::next_exec(m) - 1);
            let packets = if replaced { vec![] } else { packets };
            self.net.send(&Msg::Turn { from: self.me, through: self.promised, packets }, self.me);
        }
        if tick != self.last {
            if tick % self.hash_every == 0 {
                // the original's sync check (FUN_180021ff0): per-part checksums that leave out what differs by design
                if let Some(sums) = shc_sim::mp::sync_check(m) {
                    if !self.spectator { self.net.send(&Msg::Hash { from: self.me, tick, sums: sums.to_vec() }, self.me); }
                    self.own.insert(tick, sums.to_vec());
                    self.compare(tick);
                }
            }
        }
        self.last = tick;
    }

    fn compare(&mut self, tick: i32) {
        let Some(mine) = self.own.get(&tick).cloned() else { return };
        for (p, s) in self.theirs.remove(&tick).unwrap_or_default() {
            self.hashes_checked += 1;
            if s == mine { continue; }
            let parts = shc_sim::mp::SYNC_PARTS;
            let bad: Vec<&str> = mine.iter().zip(&s).zip(parts).filter(|((a, b), _)| a != b).map(|(_, n)| n).collect();
            let why = format!("desync at tick {tick} with player {p}: {} differ", bad.join(", "));
            if self.resync && self.net.is_host() {
                if self.hold.is_none() {
                    self.log(why.clone());
                    let state: Vec<i32> = self.net.peers.iter().map(|(q, _)| *q).collect();
                    let at = self.promised.max(tick) + 1;
                    self.start_hold(at, &format!("resync after a {why}"), state);
                }
            } else if self.resync {
                self.log(format!("{why} (the host resyncs)"));
            } else if self.error.is_none() {
                self.error = Some(format!("Desync at tick {tick} with player {p}: {} differ", bad.join(", ")));
            }
        }
        // keep a few ticks for late hashes, drop the rest
        while self.own.len() > 64 { let k = *self.own.keys().next().unwrap(); self.own.remove(&k); }
    }
}

/// The running LAN game's status for the UI thread (`App::lan_tick`); one game per app.
static UI: Mutex<Option<Arc<Mutex<Status>>>> = Mutex::new(None);
/// The LAN game's chat line and messages (UI thread).
use crate::hud::{ChatHit, ChatView};
static CHAT: Mutex<ChatUi> = Mutex::new(ChatUi::NEW);

/// Whom our player writes to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum To { #[default] All, Team, Enemies, Some(u32) }

/// A message in the chat: when it came and how long it shows (s), who wrote it (0 the game), to whom if not to everybody (ours
/// only), and the text ("\u{1}n" = insult n).
struct Line { at: Instant, secs: u64, who: i32, to: String, text: String }

/// The in-game chat. The OpenChat key opens the window (Ui::chat_panel), typed keys fill its line, Return / Send sends it to
/// whom it says, Tab goes to the next one, a taunt sends that insult, Escape closes it. Closed: the last 5 messages for 20 s
/// each (received insults 10 s). Muted players, Mute All Multiplayer Chat and the MuteInsults / MuteInsultSpeech options filter
/// what arrives (Platform_Multiplayer case 5 / 6).
pub(crate) struct ChatUi {
    pub open: bool,
    pub line: String,
    log: Vec<Line>,
    seen: usize,                         // Status.chat entries taken
    to: To,
    muted: [bool; 9],                    // Platform_Multiplayer.IsChatMute per player
    off: bool,                           // MPChatMuted (Mute All Multiplayer Chat)
    page: u8,                            // ChatView::page
    back: f32,                           // lines scrolled up
    most: usize,                         // as far as that goes
    hits: Vec<([f32; 4], ChatHit)>,      // the window's click targets of the last frame
    named: Vec<(String, String)>,        // our lines that have not come back yet, and to whom they went
    sent: Vec<(String, u32)>,            // what our player wrote since the last frame, and to whom (`take_sent`)
    lords: Vec<i32>,                     // lords who spoke since then
    hint: Option<Instant>,               // since when the game has told how to open it
}

impl Default for ChatUi { fn default() -> Self { Self::NEW } }

impl ChatUi {
    const NEW: ChatUi = ChatUi { open: false, line: String::new(), log: Vec::new(), seen: 0, to: To::All, muted: [false; 9], off: false, page: 0, back: 0.0, most: 0, hits: Vec::new(), named: Vec::new(), sent: Vec::new(), lords: Vec::new(), hint: None };
    const KEPT: usize = 200;

    /// Messages of `st` not seen yet into the log, unless muted; an insult plays its speech (Insult1..20.wav).
    fn sync(&mut self, st: &Status) {
        for (p, t) in st.chat.iter().skip(self.seen) {
            let own = *p == st.me || *p <= 0;
            if (1..=8).contains(p) && !st.players.iter().any(|q| q.0 == *p) { self.lords.push(*p); }
            if !own && (self.off || self.muted.get(*p as usize).copied().unwrap_or(false)) { continue; }
            let to = self.named.iter().position(|n| *p == st.me && n.0 == *t).map_or(String::new(), |k| self.named.remove(k).1);
            let mut secs = 20;
            if let Some(n) = insult(t) {
                if crate::menu::opt("MuteInsults", false) { continue; }
                if !crate::menu::opt("MuteInsultSpeech", false) { crate::audio::speech(1, &insult_wav(n)); }
                if !own { secs = 10; }
            }
            self.log.push(Line { at: Instant::now(), secs, who: *p, to, text: t.clone() });
        }
        self.seen = st.chat.len();
        let n = self.log.len().saturating_sub(Self::KEPT);
        self.log.drain(..n);
    }

    /// The messages to show, oldest first: all of them in the open window, else the last few.
    fn shown(&self) -> &[Line] {
        if self.open { return &self.log; }
        let fresh = self.log.iter().rev().take(5).take_while(|l| l.at.elapsed() < Duration::from_secs(l.secs)).count();
        &self.log[self.log.len() - fresh..]
    }

    /// The other players in `to` as Msg::Say's mask.
    fn mask(&self, st: &Status, to: To) -> u32 {
        let team = |p: i32| st.teams.iter().find(|t| t.0 == p).map_or(100 + p, |t| if t.1 > 0 { t.1 } else { 100 + p });
        st.players.iter().filter(|(p, _)| *p != st.me && (1..=8).contains(p)).filter(|(p, _)| match to {
            To::All => true,
            To::Team => team(*p) == team(st.me),
            To::Enemies => team(*p) != team(st.me),
            To::Some(m) => m & 1 << p != 0,
        }).fold(0, |m, (p, _)| m | 1 << p)
    }

    /// Whom one can write to: everybody, a team if that is not everybody, and each player if there are several.
    fn choices(&self, st: &Status) -> Vec<To> {
        let all = self.mask(st, To::All);
        let groups = [To::Team, To::Enemies].into_iter().filter(|&g| !matches!(self.mask(st, g), 0) && self.mask(st, g) != all);
        let players = (1..=8).map(|p| 1 << p).filter(|m| all & m != 0 && all != *m).map(To::Some);
        [To::All].into_iter().chain(groups).chain(players).collect()
    }

    fn name(&self, st: &Status, to: To) -> String {
        match to {
            // with one other player his name says more
            To::All => match &st.players.iter().filter(|p| p.0 != st.me).collect::<Vec<_>>()[..] { [one] => one.1.clone(), _ => crate::lang::tr("everyone").into() },
            To::Team => crate::lang::tr("your team").into(),
            To::Enemies => crate::lang::tr("the enemies").into(),
            To::Some(m) => st.players.iter().filter(|(p, _)| m & 1 << p != 0).map(|p| p.1.as_str()).collect::<Vec<_>>().join(", "),
        }
    }

    fn send(&mut self, st: &mut Status, line: &str) {
        let to = self.mask(st, self.to);
        if line.is_empty() || self.off || to == 0 { return; }
        if to != self.mask(st, To::All) { self.named.push((line.to_string(), self.name(st, self.to))); }
        st.say.push((line.to_string(), to));
        if insult(line).is_none() { self.sent.push((line.to_string(), to)); }
        (self.page, self.back) = (0, 0.0);
    }

    fn scroll(&mut self, lines: f32) { self.back = (self.back + lines).clamp(0.0, self.most as f32); }

    /// A key press while the window is open (Unity key name with modifiers, the typed text): Return sends the line
    /// (DetectEnterTextBox: not while chat is muted) and closes the window.
    pub fn key(&mut self, st: &Mutex<Status>, k: &str, c: Option<&str>) {
        match k.split(',').next().unwrap_or("") {
            "Return" | "KeypadEnter" => {
                let line = std::mem::take(&mut self.line);
                self.send(&mut st.lock().unwrap(), line.trim());
                self.open = false;
            }
            "Backspace" | "Delete" => { self.line.pop(); }
            "Tab" => {
                let all = self.choices(&st.lock().unwrap());
                let step = if k.contains(",shift") { all.len() - 1 } else { 1 };
                self.to = all[all.iter().position(|t| *t == self.to).map_or(0, |at| (at + step) % all.len())];
            }
            "UpArrow" => self.scroll(1.0),
            "DownArrow" => self.scroll(-1.0),
            "PageUp" => self.scroll(9.0),
            "PageDown" => self.scroll(-9.0),
            "Space" => self.line.push(' '),
            _ => if let Some(c) = c.filter(|c| !k.contains(",ctrl") && !c.chars().any(char::is_control)) {
                if self.line.chars().count() < 100 { self.line.push_str(c); } // MaxLength 100
                self.page = 0;
            },
        }
    }

    fn click(&mut self, st: &Mutex<Status>, hit: ChatHit) {
        let mut s = st.lock().unwrap();
        match hit {
            ChatHit::Panel => {}
            ChatHit::To(k) => if let Some(&to) = self.choices(&s).get(k) { self.to = match (self.to, to) {
                // one player more or less, never nobody
                (To::Some(had), To::Some(one)) => if had == one { To::All } else { To::Some(had ^ one) },
                _ => to,
            } },
            ChatHit::Page(p) => self.page = p,
            ChatHit::Taunt(n) => self.send(&mut s, &format!("\u{1}{n}")),
            ChatHit::Mute(p) => self.muted[p.clamp(0, 8) as usize] ^= true,
            ChatHit::Send => { let line = std::mem::take(&mut self.line); self.send(&mut s, line.trim()); }
            ChatHit::Check(2) => self.off ^= true,
            ChatHit::Check(k) => {
                let key = ["MuteInsults", "MuteInsultSpeech"][k];
                if let Err(e) = crate::menu::set_opt(key, !crate::menu::opt(key, false)) { eprintln!("settings.cfg: {e}"); }
            }
        }
    }
}

/// An insult line: "\u{1}" + its number 1..20 (nothing a player can type: the line takes no control characters).
fn insult(t: &str) -> Option<usize> { t.strip_prefix('\u{1}').and_then(|n| n.parse().ok()).filter(|n| (1..=20).contains(n)) }

/// SFXManager.insultSpeech: Insult1..5.wav, insult6..10.wav, Insult11..20.wav.
pub(crate) fn insult_wav(n: usize) -> String { if (6..=10).contains(&n) { format!("insult{n}.wav") } else { format!("Insult{n}.wav") } }

const CREAM: [f32; 4] = [0xef as f32 / 255.0, 0xf3 as f32 / 255.0, 0xc6 as f32 / 255.0, 1.0];

/// Player `p`'s colour: HUD_MPChatMessages.MPTeamColours[remapColours[p]] (`colours`, Status::colours); 0 = the game's
/// messages (gold).
fn player_colour(p: i32, colours: &[u8; 9]) -> [f32; 4] {
    const C: [[u8; 3]; 9] = [[255, 172, 43], [196, 2, 2], [70, 70, 200], [200, 97, 6], [198, 195, 0], [144, 0, 144], [128, 128, 128], [9, 193, 191], [2, 200, 2]];
    let c = C[if p <= 0 { 0 } else { crate::endgame::colour(colours, p.min(8) as u8) as usize }];
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0]
}
/// The same for his name on black: the dark ones (red, blue, purple) as much lighter as it takes to read them.
pub(crate) fn chat_colour(p: i32, colours: &[u8; 9]) -> [f32; 4] {
    let c = player_colour(p, colours);
    let light = 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let k = ((0.62 - light) / (1.0 - light)).max(0.0);
    [c[0] + (1.0 - c[0]) * k, c[1] + (1.0 - c[1]) * k, c[2] + (1.0 - c[2]) * k, 1.0]
}

/// A line of a chat: who, in which colour (the text's own when nobody says it), and what.
pub(crate) type ChatRow = (String, [f32; 4], String);

/// main.rs, every frame of a LAN game: the chat messages (HUD_MPChatMessages, bottom left above the goods), the chat
/// panel while open, and in the middle why the game stands: paused by whom (OST_GAME_PAUSED's text), another hold's
/// reason, or a slow peer ("Communication delay. Waiting for other players.", TEXT_MULTIPLAYER_CONNECTION_024).
/// `david`: the player number of Lord David, or 0. He is no player of the network game, but he speaks.
pub(crate) fn overlay(u: &mut crate::hud::Ui, cursor: [f32; 2], david: i32) -> Vec<crate::hud::HudTri> {
    let Some(st) = UI.lock().unwrap().clone() else { return vec![] };
    let st = st.lock().unwrap().clone();
    let mut chat = CHAT.lock().unwrap();
    chat.sync(&st);
    let name = |p: i32| st.players.iter().find(|q| q.0 == p).map_or_else(|| if p == david { "David".into() } else { format!("player {p}") }, |q| q.1.clone());
    let text = |u: &crate::hud::Ui, t: &str| insult(t).map_or(t.to_string(), |n| u.text_of(&format!("TEXT_INSULTS_{:03}", n + 1)));
    let (s, w, h, mut out) = (u.s, u.w, u.h, vec![]);
    let mut rows: Vec<ChatRow> = chat.shown().iter().map(|l| {
        let who = match l.who { 0 => String::new(), p if p != st.me => name(p), _ if l.to.is_empty() => crate::lang::tr("You").into(), _ => crate::lang::trf("You to {}", &[&l.to]) };
        (who, chat_colour(l.who, &st.colours), text(u, &l.text))
    }).collect();
    chat.hits.clear();
    if !chat.open {
        if chat.hint.is_some_and(|t| t.elapsed() < Duration::from_secs(20)) { rows.push((String::new(), [0.7, 0.68, 0.6, 1.0], "Press Enter to write to the others".into())); }
        u.chat_rows(&mut out, &rows);
    } else {
        let all = chat.choices(&st);
        let one = |m: u32| m.trailing_zeros() as i32;
        let faint = [0.7, 0.68, 0.6, 1.0];
        let empty = |t: &str| (String::new(), faint, t.to_string());
        let v = ChatView {
            to: all.iter().enumerate().map(|(k, &to)| match to {
                To::Some(m) => (name(one(m)), Some(player_colour(one(m), &st.colours)), matches!(chat.to, To::Some(had) if had & m != 0), ChatHit::To(k)),
                To::All if all.len() == 1 => (chat.name(&st, to), None, true, ChatHit::To(k)),
                _ => (match to { To::All => crate::lang::tr("Everyone").into(), To::Team => u.text_of("TEXT_MULTIPLAYER_CONNECTION_036"), _ => u.text_of("TEXT_NEW_CTEXT_263") }, None, chat.to == to, ChatHit::To(k)),
            }).collect(),
            page: chat.page,
            rows: if !rows.is_empty() { rows } else if david > 0 { vec![empty("Nobody has written anything yet."), empty("Lord David reads along: write his name, and he answers.")] } else { vec![empty("Nobody has written anything yet.")] },
            back: chat.back as usize,
            muted: st.players.iter().filter(|p| p.0 != st.me && (1..=8).contains(&p.0)).map(|(p, n)| (*p, n.clone(), chat_colour(*p, &st.colours), chat.muted[*p as usize])).collect(),
            checks: [crate::menu::opt("MuteInsults", false), crate::menu::opt("MuteInsultSpeech", false), chat.off],
            target: crate::lang::trf("To {}:", &[&chat.name(&st, chat.to)]),
            line: chat.line.clone(),
            send: !chat.line.trim().is_empty() && chat.mask(&st, chat.to) != 0 && !chat.off,
        };
        let (tris, hits, most) = u.chat_panel(&v, cursor);
        out.extend(tris);
        (chat.hits, chat.most) = (hits, most);
        chat.scroll(0.0);
    }
    let long = st.waiting_since.is_some_and(|t| t.elapsed() > Duration::from_secs(1));
    let centre = match (&st.paused, &st.holding) {
        (Some((by, left)), _) => Some(format!("{} - {} ({left} left)", u.text_of("TEXT_FEEDBACK_023"), name(*by))),
        (None, Some(why)) => Some(why.clone()),
        (None, None) if long => Some(u.text_of("TEXT_MULTIPLAYER_CONNECTION_024")),
        _ => None,
    };
    if let Some(t) = centre { u.text_sh(&mut out, &t, w / 2.0, 220.0 * s, 32.0, 0.5, CREAM); }
    // our ping chip, top centre: the slowest round trip we measure (a client's to the host); hover = each peer's + the delay
    if let Some(ms) = st.pings.iter().map(|p| p.1).reduce(f32::max) {
        let (c, word) = ping_quality(ms);
        let t = format!("Ping {} ms", ms.round());
        let tw = u.text(&mut vec![], &t, 0.0, 0.0, 14.0, 1.0, 0.0, 0.0, CREAM);
        let r = [w / 2.0 - tw / 2.0 - 6.0 * s, 4.0 * s, w / 2.0 + tw / 2.0 + 6.0 * s, 24.0 * s];
        crate::hud::Ui::fill(&mut out, r, [0.0, 0.0, 0.0, 0.4]);
        u.text_sh(&mut out, &t, w / 2.0, r[3] - 6.0 * s, 14.0, 0.5, c);
        if cursor[0] >= r[0] && cursor[0] < r[2] && cursor[1] >= r[1] && cursor[1] < r[3] {
            let mut lines = vec![(word.to_string(), c)]; // (Ui::text translates it)
            lines.extend(st.pings.iter().map(|&(p, ms)| {
                let way = match st.relayed.iter().find(|r| r.0 == p) { None => "", Some((_, false)) => "online", Some((_, true)) => "online, through a relay" };
                let way = if way.is_empty() { String::new() } else { format!(" ({})", crate::lang::tr(way)) };
                (format!("{}: {} ms{way}", name(p), ms.round()), ping_quality(ms).0)
            }));
            lines.push((crate::lang::trf("Input delay: {} ticks", &[&st.delay]), CREAM));
            let lw = lines.iter().map(|l| u.text(&mut vec![], &l.0, 0.0, 0.0, 14.0, 1.0, 0.0, 0.0, CREAM)).fold(0.0, f32::max);
            let b = [w / 2.0 - lw / 2.0 - 8.0 * s, r[3] + 4.0 * s, w / 2.0 + lw / 2.0 + 8.0 * s, r[3] + (8.0 + 20.0 * lines.len() as f32) * s];
            crate::hud::Ui::fill(&mut out, b, [0.0, 0.0, 0.0, 0.6]);
            for (k, (l, c)) in lines.iter().enumerate() { u.text_sh(&mut out, l, b[0] + 8.0 * s, b[1] + (18.0 + 20.0 * k as f32) * s, 14.0, 0.0, *c); }
        }
    }
    out
}

/// The ping chip's colour and word: under 80 ms green (orders feel immediate), under 200 ms yellow (a lag you notice),
/// else red (the input delay climbs to 10+ ticks, orders feel sluggish).
fn ping_quality(ms: f32) -> ([f32; 4], &'static str) {
    if ms < 80.0 { ([0.4, 0.9, 0.35, 1.0], "Connection: good") }
    else if ms < 200.0 { ([1.0, 0.82, 0.25, 1.0], "Connection: fair") }
    else { ([1.0, 0.35, 0.3, 1.0], "Connection: poor") }
}

/// A match on its way from its host (`lan_start`), and its lobby.
#[cfg(feature = "live")]
type Getting = (mpsc::Receiver<Result<(Lockstep, shc_sim::mem::Mem), String>>, Lobby);
#[cfg(feature = "live")]
static GETTING: Mutex<Option<Getting>> = Mutex::new(None);

#[cfg(feature = "live")]
impl crate::App {
    /// menu.rs Go::Lan: every player builds the same MP-1 game (`game`), or the host loads the saved game, or the peer
    /// gets the host's state (spectators, players of a loaded game); the Lockstep runs it at the lobby's speed.
    pub(crate) fn lan_start(&mut self, s: crate::menu::mp_menu::Started) {
        let crate::menu::mp_menu::Started { net, lobby, seed, delay } = s;
        let me = net.me;
        if net.state {
            // the host's state: seconds, over a relay server a minute. In the background, the menu says so (`lan_tick`)
            let wait = Duration::from_secs(if matches!(net.online, Online::On(_)) { 240 } else { 60 });
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || { let _ = tx.send(Lockstep::join(net, delay, wait)); });
            *GETTING.lock().unwrap() = Some((rx, lobby));
            self.menu.get_or_insert_with(crate::menu::Menu::main).mp_getting();
            return;
        }
        let fresh = net.save.is_none();
        let mut saved_hill = None;
        let r = if let Some(path) = net.save.clone() {
            crate::saves::load_with(&path, |bytes| load_game(bytes, &lobby, me)).map(|(m, saved)| {
                saved_hill = Some(saved.hill);
                let t = m.i32(shc_sim::core::TICK_COUNTER);
                (Lockstep::new(net, delay, t), m)
            })
        } else {
            game(&lobby, me, seed).map(|m| (Lockstep::new(net, delay, m.i32(shc_sim::core::TICK_COUNTER)), m))
        };
        self.lan_run(r, lobby, false, fresh, saved_hill);
    }

    /// The match is here (`state`: the host's), or the reason why not.
    fn lan_run(&mut self, r: Result<(Lockstep, shc_sim::mem::Mem), String>, lobby: Lobby, state: bool, fresh: bool, saved_hill: Option<Option<crate::koth::Hill>>) {
        match r {
            Ok((mut ls, mut m)) => {
                self.menu = None;
                // King of the Hill (koth.rs): every peer finds the same hill in the same start, the host of a loaded game
                // has the save's score, a peer that got the host's state got it with the hold's Go (here already, so the
                // replay recorder starts with it)
                let hill = if state { ls.rules_in.take().and_then(|b| crate::koth::Hill::from_bytes(&b)) } else if lobby.coop.is_some() { None } else {
                    saved_hill.unwrap_or_else(|| (lobby.hill > 0).then(|| crate::koth::Hill::begin(&mut m, lobby.hill)))
                };
                let mut l = crate::live::Live::from_mem(m);
                l.hill = hill;
                if ls.spectator { l.me = 0; }
                // David learns from a whole match only, as in solo games: not from a loaded, joined or co-op mission one
                if fresh && lobby.coop.is_none() && l.hill.is_none() { l.learning = { let me = l.me; crate::opponent::Session::watch(l.mem(), me) }; }
                ls.status().lock().unwrap().cfg_speed = crate::skirmish::Settings::load().game_speed() as i32;
                *UI.lock().unwrap() = Some(ls.status());
                *CHAT.lock().unwrap() = ChatUi { hint: Some(Instant::now()), ..Default::default() };
                l.net = Some(ls);
                let trail = lobby.coop.map(|(t, k, _)| (20 + t, k, 1)); // win → progress, back to its map
                self.start_live(l, crate::Session { trail, rate: Some(lobby.speed as f32), ..Default::default() });
            }
            Err(e) => { let mut m = self.menu.take().unwrap_or_else(crate::menu::Menu::main); m.error = Some(e); self.menu = Some(m); }
        }
    }

    /// main.rs key_event: while the chat line is open it takes the key presses; the OpenChat key (KeyManager: Return in
    /// multiplayer, keypad Enter) opens it. True = the key is taken.
    pub(crate) fn lan_key(&mut self, k: &str, c: Option<&str>, pressed: bool) -> bool {
        let Some(st) = UI.lock().unwrap().clone() else { return false };
        let mut chat = CHAT.lock().unwrap();
        if chat.open {
            if pressed && !self.mods.super_key() { chat.key(&st, k, c); }
            return pressed; // releases still end held scroll keys
        }
        let open = pressed && self.keys.get("OpenChat").iter().any(|b| !b.is_empty() && b.trim_end_matches(",mp") == k);
        if open { (chat.open, chat.hint) = (true, None); }
        open
    }

    /// main.rs left press at window px `c`: a click on the open chat window. True = taken.
    pub(crate) fn lan_click(&mut self, c: [f32; 2]) -> bool {
        let Some(st) = UI.lock().unwrap().clone() else { return false };
        let mut chat = CHAT.lock().unwrap();
        let inside = |r: &[f32; 4]| c[0] >= r[0] && c[0] < r[2] && c[1] >= r[1] && c[1] < r[3];
        // what lies on top was drawn last
        let Some(hit) = chat.hits.iter().rev().find(|(r, _)| inside(r)).map(|h| h.1) else { return false };
        chat.click(&st, hit);
        true
    }

    /// The mouse wheel over the open chat scrolls its messages, `lines` up. True = taken.
    pub(crate) fn lan_wheel(&mut self, lines: f32) -> bool {
        let (mut chat, c) = (CHAT.lock().unwrap(), self.cam.cursor);
        let over = chat.open && chat.hits.first().is_some_and(|(r, _)| c[0] >= r[0] && c[0] < r[2] && c[1] >= r[1] && c[1] < r[3]);
        if over { chat.scroll(lines); }
        over
    }

    /// main.rs escape: Escape closes an open chat line first (KeyManager: MPChatVisible = false).
    pub(crate) fn lan_escape(&mut self) -> bool {
        let mut c = CHAT.lock().unwrap();
        if !c.open { return false; }
        (c.open, c.line) = (false, String::new());
        true
    }

    /// main.rs hotkey "Pause": in a LAN game it pauses or resumes everyone (Lockstep::pause). True = handled.
    pub(crate) fn lan_pause(&mut self) -> bool {
        UI.lock().unwrap().as_ref().map(|st| st.lock().unwrap().pause = true).is_some()
    }
}

/// main.rs speed keys: in a LAN game ask the host for game speed `rate` (Lockstep::set_speed; it comes back as
/// Status.rate). True = handled.
pub(crate) fn ask_speed(rate: f32) -> bool {
    UI.lock().unwrap().as_ref().map(|st| st.lock().unwrap().speed = Some(rate as i32)).is_some()
}

/// A LAN game runs (Director.MultiplayerGame).
pub(crate) fn in_game() -> bool { UI.lock().unwrap().is_some() }

/// What our player has written in the chat since the last call, and to whom; and which lords have spoken there.
pub(crate) fn take_sent() -> (Vec<(String, u32)>, Vec<i32>) {
    let mut c = CHAT.lock().unwrap();
    (std::mem::take(&mut c.sent), std::mem::take(&mut c.lords))
}

/// Lord David (player `who`) says `text` in the chat of a LAN game, to the players in `to` (None: to everybody).
pub(crate) fn say_as(who: i32, text: String, to: Option<u32>) {
    let Some(st) = UI.lock().unwrap().clone() else { return };
    let mut s = st.lock().unwrap();
    let to = to.unwrap_or_else(|| s.players.iter().fold(0, |m, (p, _)| m | 1 << (*p).clamp(0, 31)));
    s.say_as.push((who, text, to));
}

#[cfg(all(feature = "live", target_os = "macos"))]
pub(crate) fn log_diagnostics() {
    let Some(st) = UI.lock().unwrap().clone() else { return };
    let Ok(s) = st.try_lock() else { return };
    // Omit addresses, player names, chat and free-form error/hold text.
    input_log!("lan protocol={VERSION} slot={} players={} delay={} rtt_ms={:.1} pings={:?} waiting={:?} wait_ms={:?} hold={} paused={} error={}",
        s.me, s.players.len(), s.delay, s.rtt_ms, s.pings, s.waiting_for,
        s.waiting_since.map(|t| t.elapsed().as_millis()), s.holding.is_some(), s.paused.is_some(), s.error.is_some());
}

/// main.rs insult keys in a LAN game: insult `n` to every player (SendIngameChatInsult to all of
/// GetMultiplayerChatInfo's players); it shows here through the chat log like a sent one (speech, MuteInsults).
pub(crate) fn send_insult(n: usize) {
    if let Some(st) = UI.lock().unwrap().clone() { send_insult_to(&st, n) }
}
fn send_insult_to(st: &Mutex<Status>, n: usize) {
    let mut s = st.lock().unwrap();
    let to = s.players.iter().fold(0, |m, (p, _)| m | 1 << (*p).clamp(0, 31));
    s.say.push((format!("\u{1}{n}"), to));
}

/// main.rs Options changed: in a LAN game only a moved GameSpeed slider asks for a speed (another option keeps the
/// game's). True = in a LAN game.
pub(crate) fn speed_setting(cfg: f32) -> bool {
    let Some(st) = UI.lock().unwrap().clone() else { return false };
    let mut s = st.lock().unwrap();
    if s.cfg_speed != cfg as i32 { (s.cfg_speed, s.speed) = (cfg as i32, Some(cfg as i32)); }
    true
}

#[cfg(feature = "live")]
impl crate::App {

    fn apply_lan_restart(&mut self) -> bool {
        let Some(start) = self.play.as_ref().and_then(|p| p.live.as_ref()).and_then(|l| l.restarted.try_recv().ok()) else { return false };
        // The old worker has relinquished the connections. Drop its last
        // frame and any open menu or placement before starting the new game.
        self.play = None;
        self.menu = None;
        self.loading = Default::default();
        self.drag_from = None;
        self.cam.drag = false;
        self.cam.keys = [false; 4];
        if let Some(u) = &mut self.ui { u.drop_tool(); u.radar = false; }
        *UI.lock().unwrap() = None;
        self.lan_start(start);
        true
    }

    /// Every frame: the menu's LAN session (a client's game start), a LAN game that stopped (desync without resync,
    /// host gone for good: back to the menu with the reason), what the game waits for in the window title.
    pub(crate) fn lan_tick(&mut self, el: &winit::event_loop::ActiveEventLoop) {
        if self.apply_lan_restart() { return; }
        if let Some(go) = self.menu.as_mut().and_then(|m| m.mp_poll()) { self.menu_go(go, el); }
        let waits = self.menu.as_ref().is_some_and(|m| m.mp_gets());
        let mut getting = GETTING.lock().unwrap();
        if !waits { *getting = None; } // the player went Back
        if let Some(Ok(r)) = getting.as_ref().map(|g| g.0.try_recv()) {
            let (_, lobby) = getting.take().unwrap();
            drop(getting);
            if let Some(m) = &mut self.menu { m.mp_got(); }
            self.lan_run(r, lobby, true, false, None);
        } else { drop(getting); }
        let Some(st) = UI.lock().unwrap().clone() else { return };
        let Some(p) = &mut self.play else { *UI.lock().unwrap() = None; return };
        let s = { let mut s = st.lock().unwrap(); let c = s.clone(); s.rate = None; c };
        if let Some(r) = s.rate { p.rate = r as f32; } // the host set everyone's game speed (Lockstep::set_speed)
        if let Some(e) = s.error {
            input_log!("lan stopped error=true");
            *UI.lock().unwrap() = None;
            self.menu_go(crate::menu::Go::ToMenu, el);
            if let Some(m) = &mut self.menu { m.error = Some(e); }
            return;
        }
        // "waiting for …" / the hold's reason in the window title, set only when it changes (macOS set_title blocks)
        static SHOWN: Mutex<String> = Mutex::new(String::new());
        let long = s.waiting_since.is_some_and(|t| t.elapsed() > Duration::from_secs(1));
        let waiting: Vec<&str> = s.waiting_for.iter().filter_map(|p| s.players.iter().find(|q| q.0 == *p).map(|q| q.1.as_str())).collect();
        let text = match &s.holding {
            Some(why) => why.clone(),
            None if long && !waiting.is_empty() => format!("waiting for {}", waiting.join(", ")),
            None => String::new(),
        };
        let mut shown = SHOWN.lock().unwrap();
        if *shown != text {
            if let Some(g) = &self.gfx { g.window.set_title(&format!("Strong Hold{}{text}", if text.is_empty() { "" } else { " - " })); }
            *shown = text;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip() {
        let mut l = Lobby::new("host");
        l.humans.push(Human { name: "zwei".into(), team: 2, lord: 5, coa: "0222110191010".into(), missing: vec!["Lord T".into()] });
        l.customs = vec![("Lord T".into(), 0x1234_5678_9abc_def0)];
        l.ais.push((4, 1));
        l.keeps = Some([1, -10, 0, 2, -10, -10, -10, -10]);
        (l.coop, l.slots, l.spectators, l.loaded, l.hill, l.extended) = (Some((2, 7, true)), vec![1, 3], vec!["watcher".into()], true, 300, true);
        let a: SocketAddr = "192.168.1.20:47790".parse().unwrap();
        for m in [Msg::Hello { name: "a".into(), version: 2, listen: 51000, join: Join::Rejoin(3), tick: 77, through: 90, coa: "0222110191010".into() }, Msg::Lobby(l.clone()),
            Msg::Start { lobby: l, seed: -7, delay: 10, state: true }, Msg::Peers(vec![(2, a)]),
            Msg::Turn { from: 2, through: 77, packets: vec![vec![1, 2, 3], vec![]] }, Msg::Hash { from: 1, tick: 40, sums: vec![1, u32::MAX] },
            Msg::Left { who: 2, at: 99 }, Msg::Chat { from: 1, text: "hallo ü".into() }, Msg::Ping { from: 1, t: 5 }, Msg::Pong { from: 2, to: 1, t: 5 },
            Msg::Rtt { max_ms: 3 }, Msg::Hold { at: 9, why: "x".into(), state: vec![2, 100] }, Msg::PageHashes { from: 2, hashes: vec![0, u64::MAX] },
            Msg::Pages { to: 2, last: true, idx: vec![4, 9], z: vec![1, 2] }, Msg::Synced { from: 2 },
            Msg::Go { at: 9, through: vec![(1, 20)], active: vec![1, 2], rules: b"koth1,5".to_vec() }, Msg::Joined { who: 100, tick: 0, through: 0 }, Msg::Pause { from: 2, on: true }, Msg::Paused { by: 2, left: 1 },
            Msg::Speed { rate: 65 }, Msg::Have { from: 2, missing: vec!["Lord T".into()] }, Msg::Restart] {
            let e = m.encode();
            assert_eq!(u32::from_le_bytes(e[..4].try_into().unwrap()) as usize, e.len() - 4);
            assert_eq!(format!("{:?}", Msg::decode(&e[4..]).unwrap()), format!("{m:?}"));
        }
    }

    #[test]
    fn addresses_parse() {
        assert_eq!(parse_addr("127.0.0.1"), Some(SocketAddr::from(([127, 0, 0, 1], GAME_PORT))));
        assert_eq!(parse_addr(" 10.0.0.7:5000 "), Some(SocketAddr::from(([10, 0, 0, 7], 5000))));
        assert_eq!(parse_addr(""), None);
        assert_eq!(parse_addr("not an address:x"), None);
    }

    #[test]
    fn ping_quality_bands() {
        let words: Vec<&str> = [0.0, 79.9, 80.0, 199.9, 200.0, 5000.0].iter().map(|&ms| ping_quality(ms).1).collect();
        assert_eq!(words, ["Connection: good", "Connection: good", "Connection: fair", "Connection: fair", "Connection: poor", "Connection: poor"]);
        assert_ne!(ping_quality(10.0).0, ping_quality(100.0).0);
        assert_ne!(ping_quality(100.0).0, ping_quality(300.0).0);
    }

    /// Host and client on localhost: discovery finds the host, the client joins, the lobby and chat reach both.
    #[test]
    fn lobby_on_localhost() {
        // OS-assigned game and discovery ports: other test runs / apps on this machine can't take or answer them.
        // Deadlines are generous for a loaded machine; the loops end as soon as the condition holds.
        let disc = UdpSocket::bind("127.0.0.1:0").unwrap();
        let disc_port = disc.local_addr().unwrap().port();
        let mut h = Net::host_with("Host", 0, Some(disc)).expect("host");
        let addr = SocketAddr::from(([127, 0, 0, 1], h.port()));
        let join = std::thread::spawn(move || Net::join(addr, "Gast").expect("join"));
        let t0 = Instant::now();
        while h.lobby.humans.len() < 2 && t0.elapsed() < Duration::from_secs(10) { h.poll(); std::thread::sleep(Duration::from_millis(5)); }
        let mut c = join.join().unwrap();
        assert_eq!(c.me, 2);
        let mut l = h.lobby.clone();
        l.ais.push((0, 0));
        l.hill = crate::koth::TARGETS[2];
        h.set_lobby(l.clone());
        h.say("hi");
        let t0 = Instant::now();
        while (c.lobby != l || c.chat.is_empty()) && t0.elapsed() < Duration::from_secs(10) { c.poll(); std::thread::sleep(Duration::from_millis(5)); }
        assert_eq!(c.lobby, l);
        assert_eq!(c.chat, vec![(1, "hi".to_string())]);
        let (t0, mut found) = (Instant::now(), vec![]);
        while !found.iter().any(|f: &Found| f.addr.port() == h.port()) && t0.elapsed() < Duration::from_secs(10) { found = discover_at(disc_port, Duration::from_millis(300)); }
        assert!(found.iter().any(|f| f.addr.port() == h.port() && f.name == "Host" && f.players == l.players() && !f.running && f.hill == Some(600)), "{found:?}");
    }

    /// The discovery answer's game mode (8th line): read from a new host, None from an older one; the first 7 lines
    /// stay what older finders parse.
    #[test]
    fn found_carries_mode() {
        let ip = std::net::IpAddr::from([127, 0, 0, 1]);
        let new = format!("SHC-LAN {VERSION}\nHost\nCrater Lake\n2\n47778\nlobby\n3:Ann\n600");
        let f = parse_found(&new, ip).unwrap();
        assert_eq!((f.addr.port(), f.players, f.lost.clone(), f.hill), (47778, 2, vec![(3, "Ann".to_string())], Some(600)));
        let old: Vec<&str> = new.split('\n').take(7).collect();
        assert_eq!(parse_found(&old.join("\n"), ip), Some(Found { hill: None, ..f }), "an older host");
        assert_eq!(parse_found("SHC-LAN 6\nHost\nx\n2\n1\nlobby\n\n0", ip), None, "another version");
    }

    /// In-game chat to some players (HUD_MPChatPanel recipients): a client's line to one other client goes through the
    /// host without showing there; an insult to everyone reaches all; the panel's mask / team picks and insult lines.
    #[test]
    fn chat_recipients() {
        let mut h = Net::test_host();
        let addr = SocketAddr::from(([127, 0, 0, 1], h.port()));
        let mut cs = vec![];
        for k in 0..2 {
            let j = std::thread::spawn(move || Net::join(addr, &format!("Gast{k}")).expect("join"));
            let t0 = Instant::now();
            while h.lobby.humans.len() < k + 2 && t0.elapsed() < Duration::from_secs(10) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
            cs.push(j.join().unwrap());
        }
        assert_eq!((cs[0].me, cs[1].me), (2, 3));
        cs[0].say_to("psst", 1 << 3);
        cs[1].say_to("\u{1}3", 1 << 1 | 1 << 2);
        let t0 = Instant::now();
        while (cs[1].chat.len() < 2 || cs[0].chat.len() < 2 || h.chat.is_empty()) && t0.elapsed() < Duration::from_secs(10) {
            h.poll();
            for c in &mut cs { c.poll(); }
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(100));
        h.poll();
        assert_eq!(h.chat, vec![(3, "\u{1}3".to_string())], "the host gets the insult, not the private line");
        assert!(cs[1].chat.contains(&(2, "psst".to_string())) && cs[0].chat.contains(&(3, "\u{1}3".to_string())));
        // Lord David (player 4, played by the computer) answers a guest: from the guest's computer over the host to everybody,
        // once each. Nobody speaks for another human.
        for n in [&mut h].into_iter().chain(&mut cs) { n.chat.clear(); }
        cs[0].say_as(4, "Knock, knock.", 0b1110);
        cs[0].say_as(3, "I am a chicken", 0b1110);
        h.say_as(4, "Good day.", 1 << 1 | 1 << 3);
        let t0 = Instant::now();
        while (h.chat.len() < 2 || cs[1].chat.len() < 2 || cs[0].chat.is_empty()) && t0.elapsed() < Duration::from_secs(10) {
            h.poll();
            for c in &mut cs { c.poll(); }
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(100));
        for n in [&mut h].into_iter().chain(&mut cs) { n.poll(); n.chat.sort(); }
        let (both, one) = (vec![(4, "Good day.".to_string()), (4, "Knock, knock.".to_string())], vec![(4, "Knock, knock.".to_string())]);
        assert_eq!((&h.chat, &cs[1].chat, &cs[0].chat), (&both, &both, &one));
        let st = Status { players: vec![(1, "Host".into()), (2, "Gast0".into()), (3, "Gast1".into())], teams: vec![(1, 1), (2, 1), (3, 2)], me: 1, ..Default::default() };
        let m = Mutex::new(st.clone());
        let mut ui = ChatUi::NEW;
        let (all, ann, bob) = (To::All, To::Some(1 << 2), To::Some(1 << 3));
        assert_eq!(ui.choices(&st), [all, To::Team, To::Enemies, ann, bob]);
        assert_eq!([all, To::Team, To::Enemies, ann].map(|t| ui.mask(&st, t)), [0b1100, 0b0100, 0b1000, 0b0100]);
        for (click, to) in [(3, ann), (4, To::Some(0b1100)), (3, bob), (4, all), (4, bob), (1, To::Team), (2, To::Enemies)] {
            ui.click(&m, ChatHit::To(click));
            assert_eq!(ui.to, to);
        }
        for to in [ann, bob, all, To::Team] { ui.key(&m, "Tab", None); assert_eq!(ui.to, to); }
        ui.key(&m, "Tab,shift", None);
        assert_eq!(ui.to, all);
        // two players: nobody to choose from; everybody in one team: no enemies
        let two = Status { players: st.players[..2].to_vec(), ..st.clone() };
        assert_eq!(ui.choices(&two), [all]);
        assert_eq!(ui.choices(&Status { teams: vec![(1, 1), (2, 1), (3, 1)], ..st.clone() }), [all, ann, bob]);
        ui.to = To::Enemies;
        ui.click(&m, ChatHit::Taunt(3));
        assert_eq!(m.lock().unwrap().say, vec![("\u{1}3".to_string(), 0b1000)]);
        assert!(ui.sent.is_empty(), "a taunt is no message to David");
        // ours comes back with whom it went to; the closed chat shows the last five, the open one all of them
        ui.sync(&Status { chat: (0..9).map(|k| (3, format!("{k}"))).chain([(1, "\u{1}3".to_string())]).collect(), ..st.clone() });
        assert_eq!((ui.shown().len(), ui.shown()[4].to.as_str(), ui.named.len()), (5, "the enemies", 0));
        ui.open = true;
        assert_eq!(ui.shown().len(), 10);
        ui.most = 7;
        ui.key(&m, "PageUp", None);
        assert_eq!(ui.back, 7.0);
        send_insult_to(&m, 12); // the insult key: to everyone, whatever the panel picked
        assert_eq!(m.lock().unwrap().say[1], ("\u{1}12".to_string(), 0b1110));
        assert_eq!((insult("\u{1}3"), insult("\u{1}21"), insult("hi")), (Some(3), None, None));
        assert_eq!(insult_wav(7), "insult7.wav");
    }

    /// A player leaves the lobby: the ones after it move up, and so do their addresses (host migration connects by them).
    #[test]
    fn lobby_leave_renumbers_addresses() {
        let mut h = Net::test_host();
        h.lobby.ais.push((4, 0));
        h.lobby.keeps = Some([1, -10, 0, -10, -10, -10, -10, -10]);
        let addr = SocketAddr::from(([127, 0, 0, 1], h.port()));
        let mut cs = vec![];
        for k in 0..3 {
            let j = std::thread::spawn(move || Net::join(addr, &format!("Gast{k}")).expect("join"));
            let t0 = Instant::now();
            while h.lobby.humans.len() < k + 2 && t0.elapsed() < Duration::from_secs(10) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
            cs.push(j.join().unwrap());
        }
        assert_eq!(h.lobby.keeps, Some([4, 1, 0, 2, 3, -10, -10, -10]));
        drop(cs.remove(0)); // player 2 leaves
        let own = |c: &Net| (c.me, SocketAddr::from(([127, 0, 0, 1], c.port())));
        let t0 = Instant::now();
        while ((cs[0].me, cs[1].me) != (2, 3) || cs.iter().any(|c| !c.addrs.contains(&own(c)))) && t0.elapsed() < Duration::from_secs(10) {
            h.poll();
            for c in &mut cs { c.poll(); }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!((cs[0].me, cs[1].me), (2, 3));
        assert_eq!(h.lobby.keeps, Some([3, -10, 0, 1, 2, -10, -10, -10]));
        for c in &cs { assert!(c.addrs.contains(&own(c)), "{:?}", c.addrs); }
        assert_eq!(h.addrs.iter().map(|a| a.0).collect::<BTreeSet<_>>(), [2, 3].into());
    }

    /// The host takes only what the sim can take, from whom it claims: a spoofed sender, a spectator's Turn, a
    /// host-only Left and the chores that panic the sim ('}', an unknown type, exec 0, a short payload) are dropped.
    #[cfg(feature = "live")]
    #[test]
    fn untrusted_input_dropped() {
        let mut h = Net::test_host();
        let addr = SocketAddr::from(([127, 0, 0, 1], h.port()));
        let j = std::thread::spawn(move || Net::join(addr, "Gast").expect("join"));
        let t0 = Instant::now();
        while h.lobby.humans.len() < 2 && t0.elapsed() < Duration::from_secs(10) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
        let mut c = j.join().unwrap();
        let j = std::thread::spawn(move || Net::join_as(addr, "Zuschauer", Join::Spectate, 0, 0).expect("spectate"));
        while h.lobby.spectators.is_empty() && t0.elapsed() < Duration::from_secs(10) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
        let mut s = j.join().unwrap();
        h.start(1, DELAY);
        let tax = |ty: u8, exec: u8| vec![ty, exec, 0, 0, 0, 0, 0, 0, 3]; // chore 0x22 (tax): 1 payload byte
        let good = Msg::Turn { from: 2, through: 50, packets: vec![tax(0x22, 5)] };
        c.send(&Msg::Turn { from: 2, through: 50, packets: vec![tax(0x22, 5), tax(b'}', 5), tax(0x7c, 5), tax(0x22, 0), tax(0x22, 5)[..8].to_vec()] }, 2);
        c.send(&Msg::Turn { from: 1, through: 99, packets: vec![tax(0x22, 5)] }, 2);
        c.send(&Msg::Left { who: 1, at: 5 }, 2);
        c.send(&Msg::Restart, 2);
        c.send(&Msg::Pause { from: 1, on: true }, 2);
        let me = s.me;
        s.send(&Msg::Turn { from: me, through: 99, packets: vec![tax(0x22, 5)] }, me);
        let mut got = vec![];
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(500) { got.extend(h.poll()); std::thread::sleep(Duration::from_millis(5)); }
        assert_eq!(got.iter().map(|m| format!("{m:?}")).collect::<Vec<_>>(), [format!("{good:?}")]);
    }

    /// A loaded game's lobby takes as many humans as the save has slots; one more is refused with the reason.
    #[test]
    fn loaded_lobby_refuses_extra_joins() {
        let mut h = Net::test_host();
        let mut l = h.lobby.clone();
        (l.loaded, l.slots) = (true, vec![1, 3]);
        h.set_lobby(l);
        let addr = SocketAddr::from(([127, 0, 0, 1], h.port()));
        let j = std::thread::spawn(move || Net::join(addr, "Gast"));
        let t0 = Instant::now();
        while h.lobby.humans.len() < 2 && t0.elapsed() < Duration::from_secs(10) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
        let c = j.join().unwrap().expect("the save's second slot");
        assert_eq!(c.me, 3);
        let j = std::thread::spawn(move || Net::join(addr, "Dritter"));
        let t0 = Instant::now();
        while !j.is_finished() && t0.elapsed() < Duration::from_secs(10) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
        let why = match j.join().unwrap() { Ok(_) => "joined".to_string(), Err(e) => e };
        assert_eq!(why, "The saved game has no free player: watch it instead.");
        assert_eq!(h.lobby.humans.len(), 2);
    }

    /// The host's limits: chat over CHAT_MAX is dropped, a Turn keeps its first TURN_MAX chores, a connection that
    /// never says Hello is dropped after HELLO_WAIT.
    #[test]
    fn host_limits() {
        let tax = |exec: u8| vec![0x22, exec, 0, 0, 0, 0, 0, 0, 3];
        assert!(check(2, Msg::Chat { from: 2, text: "x".repeat(CHAT_MAX + 1) }, &[1, 2]).is_none());
        assert!(check(2, Msg::Chat { from: 2, text: "x".repeat(CHAT_MAX) }, &[1, 2]).is_some());
        assert!(check(2, Msg::Say { from: 2, to: 0, text: "x".repeat(CHAT_MAX + 1) }, &[1, 2]).is_none());
        let Some(Msg::Turn { packets, .. }) = check(2, Msg::Turn { from: 2, through: 9, packets: vec![tax(5); TURN_MAX + 40] }, &[1, 2]) else { panic!("turn") };
        assert_eq!(packets.len(), TURN_MAX);
        let mut h = Net::test_host();
        let s = TcpStream::connect(("127.0.0.1", h.port())).unwrap();
        let t0 = Instant::now();
        while h.pending.is_empty() && t0.elapsed() < Duration::from_secs(5) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
        assert_eq!(h.pending.len(), 1, "accepted, waiting for Hello");
        h.pending[0].0 = Instant::now() - HELLO_WAIT - Duration::from_secs(1);
        h.poll();
        assert!(h.pending.is_empty(), "dropped without a Hello");
        drop(s);
    }

    /// `chore_type` is the set `shc_sim::commands::size` takes without a panic.
    #[cfg(feature = "live")]
    #[test]
    fn chore_types_match_the_sim() {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let sim: Vec<u8> = (0..=0x7f).filter(|&t| std::panic::catch_unwind(|| shc_sim::commands::size(t)).is_ok()).collect();
        std::panic::set_hook(hook);
        assert_eq!(sim, (0..=0x7f).filter(|&t| chore_type(t)).collect::<Vec<u8>>());
    }

    /// A peer of the previous protocol (no Extended rules, one memory page less) is refused at the door, not let in to
    /// desync mid-game.
    #[test]
    fn old_version_refused() {
        let mut h = Net::test_host();
        let mut s = TcpStream::connect(("127.0.0.1", h.port())).unwrap();
        s.write_all(&Msg::Hello { name: "Old".into(), version: VERSION - 1, listen: 1, join: Join::Play, tick: 0, through: 0, coa: String::new() }.encode()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let reader = std::thread::spawn(move || {
            let mut n = [0u8; 4];
            s.read_exact(&mut n).unwrap();
            let mut b = vec![0u8; u32::from_le_bytes(n) as usize];
            s.read_exact(&mut b).unwrap();
            Msg::decode(&b)
        });
        let t0 = Instant::now();
        while !reader.is_finished() && t0.elapsed() < Duration::from_secs(10) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
        assert_eq!(format!("{:?}", reader.join().unwrap()), format!("{:?}", Some(Msg::Refused("Different game version.".into()))));
        assert_eq!(h.lobby.humans.len(), 1);
    }

    /// A client that stops reading is dropped after WRITE_TIMEOUT instead of blocking the host for good.
    #[test]
    fn stuck_peer_dropped() {
        let mut h = Net::test_host();
        let mut s = TcpStream::connect(("127.0.0.1", h.port())).unwrap();
        s.write_all(&Msg::Hello { name: "Stuck".into(), version: VERSION, listen: 1, join: Join::Play, tick: 0, through: 0, coa: String::new() }.encode()).unwrap();
        let t0 = Instant::now();
        while h.lobby.humans.len() < 2 && t0.elapsed() < Duration::from_secs(10) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
        assert_eq!(h.lobby.humans.len(), 2);
        let big = Msg::Pages { to: 2, last: false, idx: vec![], z: vec![0; 1 << 20] };
        let t0 = Instant::now();
        while h.lobby.humans.len() > 1 && t0.elapsed() < WRITE_TIMEOUT * 4 { h.send_to(2, &big); h.poll(); }
        assert_eq!(h.lobby.humans.len(), 1, "the stuck peer is dropped");
        drop(s);
    }

    /// Both Lives in their own threads for `ms` (stepping whenever the lockstep lets them); returns them.
    #[cfg(feature = "live")]
    fn run_for(ls: Vec<Live>, ms: u64) -> Vec<Live> {
        let stop = Arc::new(AtomicBool::new(false));
        let hs: Vec<_> = ls.into_iter().map(|mut l| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) { if l.net_ready() { l.step(); } else { std::thread::sleep(Duration::from_micros(300)); } }
                l
            })
        }).collect();
        std::thread::sleep(Duration::from_millis(ms));
        stop.store(true, Ordering::Relaxed);
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    }

    /// The pause announcement precedes the stop by the input delay. Both
    /// peers can be at the same tick while still on their way to the hold.
    #[cfg(feature = "live")]
    fn pause_both(mut ls: Vec<Live>, by: i32) -> Vec<Live> {
        ls.iter().find(|l| l.me == by).unwrap().net.as_ref().unwrap().status().lock().unwrap().pause = true;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            ls = run_for(ls, 200);
            if ls.iter().all(|l| {
                let n = l.net.as_ref().unwrap();
                n.paused_by == by && n.hold.as_ref().is_some_and(|h| l.tick() == h.at)
                    && n.status.lock().unwrap().holding.is_some()
            }) {
                assert_eq!(ls[0].tick(), ls[1].tick());
                return ls;
            }
            assert!(Instant::now() < deadline, "not paused: {} / {}", log(&ls[0]), log(&ls[1]));
        }
    }

    /// The pause (ours): the client's Pause key stops both games at the same tick, they stay there; the host's
    /// Pause key resumes, both go on in sync; a player's 4th pause is refused (a game message to them).
    #[cfg(feature = "live")]
    #[test]
    fn pause_and_resume() {
        if !maps() { return; }
        let ls = start(1, 10);
        let st: Vec<_> = ls.iter().map(|l| l.net.as_ref().unwrap().status()).collect();
        let mut ls = pause_both(run_for(ls, 200), 2);
        assert!(st.iter().all(|s| s.lock().unwrap().paused == Some((2, PAUSES - 1))));
        let at = ls[0].tick();
        ls = run_for(ls, 500);
        assert_eq!((ls[0].tick(), ls[1].tick()), (at, at), "stays paused");
        let why = st[1].lock().unwrap().holding.clone();
        assert!(why.as_deref().is_some_and(|w| w.contains("paused by Gast0")), "{why:?}");
        st[0].lock().unwrap().pause = true; // anyone resumes
        let mut ls = run_all(ls, at + 200);
        assert_eq!(sums(&mut ls[0]), sums(&mut ls[1]));
        assert!(st.iter().all(|s| s.lock().unwrap().paused.is_none()));
        println!("paused at {at}, resumed: {}", log(&ls[1]));
        // the quota, on the host: player 2 used 1 of PAUSES
        let n = ls[0].net.as_mut().unwrap();
        for _ in 1..PAUSES { n.pause(2, true); assert_eq!(n.paused_by, 2); n.pause(2, false); }
        n.pause(2, true);
        assert_eq!(n.paused_by, 0, "4th pause refused");
    }

    /// The game speed (ours): the client's speed key reaches everyone through the host, 10..90 by 5; the games stay
    /// in sync.
    #[cfg(feature = "live")]
    #[test]
    fn speed_for_everyone() {
        if !maps() { return; }
        let ls = start(1, 10);
        let st: Vec<_> = ls.iter().map(|l| l.net.as_ref().unwrap().status()).collect();
        let rates = || st.iter().map(|s| s.lock().unwrap().rate.take()).collect::<Vec<_>>();
        st[1].lock().unwrap().speed = Some(63);
        let ls = run_for(ls, 300);
        assert_eq!(rates(), [Some(60), Some(60)], "{} / {}", log(&ls[0]), log(&ls[1]));
        st[0].lock().unwrap().speed = Some(500);
        let ls = run_for(ls, 300);
        assert_eq!(rates(), [Some(90), Some(90)]);
        st[1].lock().unwrap().speed = Some(90); // unchanged: nothing sent
        let ls = run_for(ls, 300);
        assert_eq!(rates(), [None, None]);
        let at = ls[0].tick().max(ls[1].tick()) + 100;
        let mut ls = run_all(ls, at);
        assert_eq!(sums(&mut ls[0]), sums(&mut ls[1]));
    }

    /// The in-game chat: a line typed on the client (the chat line's keys) reaches the host, whose message list
    /// shows it.
    #[cfg(feature = "live")]
    #[test]
    fn chat_in_game() {
        if !maps() { return; }
        let ls = start(1, 10);
        let st: Vec<_> = ls.iter().map(|l| l.net.as_ref().unwrap().status()).collect();
        let mut ui = ChatUi { open: true, ..Default::default() };
        for (k, c) in [("H,shift", Some("H")), ("I", Some("i")), ("Space", None), ("Alpha1,shift", Some("!")), ("X", Some("x")), ("Backspace", None), ("Return", None)] {
            ui.key(&st[1], k, c);
        }
        assert!(!ui.open && ui.line.is_empty());
        let t0 = ls[0].tick();
        let ls = run_all(ls, t0 + 100);
        assert_eq!(st[0].lock().unwrap().chat.last(), Some(&(2, "Hi !".to_string())));
        let mut host = ChatUi::default();
        host.sync(&st[0].lock().unwrap());
        assert_eq!(host.shown().last().map(|l| (l.who, l.text.as_str())), Some((2, "Hi !")));
        drop(ls);
    }

    /// A LAN game saves as .msv (the original's multiplayer saves; the LAN lobby lists only those).
    #[cfg(feature = "live")]
    #[test]
    fn lan_saves_are_msv() {
        if !maps() { return; }
        let dir = std::env::temp_dir().join(format!("shc-msv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ls = start(1, 10);
        ls[0].save(&dir.join("lan game.sav")).unwrap();
        crate::saves::wait(&dir.join("lan game.msv"));
        assert!(dir.join("lan game.msv").exists() && !dir.join("lan game.sav").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(feature = "live")]
    mod games {
        use super::*;
        use crate::live::Live;

        pub fn maps() -> bool { crate::skirmish::maps_dir().join("Crater Lake.map").exists() }

        /// A host and `n` clients on localhost, started on Crater Lake with one AI (Rat): their Lives.
        pub fn start(n: usize, hash_every: i32) -> Vec<Live> { start_with(n, hash_every, |_| {}) }

        /// `start` with the host's lobby changed by `f` first.
        pub fn start_with(n: usize, hash_every: i32, f: impl Fn(&mut Lobby)) -> Vec<Live> { start_over(n, hash_every, f, |a| a) }

        /// `start_with`, the clients connecting to `line(the host's address)`.
        pub fn start_over(n: usize, hash_every: i32, f: impl Fn(&mut Lobby), line: impl Fn(SocketAddr) -> SocketAddr) -> Vec<Live> {
            let host = Net::test_host();
            let addr = line(SocketAddr::from(([127, 0, 0, 1], host.port())));
            start_by(host, n, hash_every, f, |_| (addr, Online::Off))
        }

        /// A host online and `n` guests who came by its code (`relay`: through the real relay servers).
        pub fn start_online(n: usize, relay: bool) -> Vec<Live> {
            let big = |l: &mut Lobby| if n > 3 { l.map = "Close Encounters.map".into(); l.ais.clear(); };
            let mut host = Net::test_host();
            host.online = Online::On(crate::online::testing::host(host.port, host.announce.clone(), relay));
            start_by(host, n, if relay { HASH_EVERY } else { 10 }, big, |h| {
                let (found, line) = online_line(h, relay);
                assert_eq!((found.name.as_str(), found.running), ("Host", false));
                (found.addr, Online::On(line))
            })
        }
        pub fn online_line(host: &Net, relay: bool) -> (Found, crate::online::Line) {
            let Online::On(line) = &host.online else { panic!("not online") };
            crate::online::testing::find(line, relay).expect("found")
        }

        fn start_by(mut host: Net, n: usize, hash_every: i32, f: impl Fn(&mut Lobby), way: impl Fn(&Net) -> (SocketAddr, Online)) -> Vec<Live> {
            let mut clients = vec![];
            for k in 0..n {
                let (addr, online) = way(&host);
                let j = std::thread::spawn(move || { let mut n = Net::join(addr, &format!("Gast{k}")).expect("join"); n.online = online; n });
                let t0 = Instant::now();
                while host.lobby.humans.len() < k + 2 && t0.elapsed() < Duration::from_secs(5) { host.poll(); std::thread::sleep(Duration::from_millis(2)); }
                clients.push(j.join().unwrap());
            }
            let mut l = host.lobby.clone();
            l.ais = vec![(0, 0)];
            f(&mut l);
            host.set_lobby(l);
            let (lobby, seed, delay) = host.start(1792400000, DELAY);
            let t0 = Instant::now();
            while clients.iter().any(|c| c.started.is_none()) && t0.elapsed() < Duration::from_secs(10) {
                for c in &mut clients { c.poll(); }
                std::thread::sleep(Duration::from_millis(2));
            }
            std::iter::once(host).chain(clients).map(|net| {
                let mut l = Live::from_mem(game(&lobby, net.me, seed).unwrap());
                l.view = Some([0, 40, 0, 40]);
                let mut ls = Lockstep::new(net, delay, l.tick());
                ls.hash_every = hash_every;
                l.net = Some(ls);
                l
            }).collect()
        }

        /// Run `l` until tick `until` (and no hold is on), 120 s at most. Returns it and its error, if any.
        pub fn run(mut l: Live, until: i32) -> (Live, Option<String>) {
            let t0 = Instant::now();
            while (l.tick() < until || l.net.as_ref().is_some_and(|n| n.hold.is_some())) && t0.elapsed() < Duration::from_secs(120) {
                if let Some(e) = l.net.as_ref().and_then(|n| n.error.clone()) { return (l, Some(e)); }
                if l.net_ready() { l.step(); } else { std::thread::sleep(Duration::from_micros(300)); }
            }
            let e = l.net.as_ref().and_then(|n| n.error.clone());
            (l, e)
        }

        /// `run` at the game's pace: at most one tick per `tick_ms`.
        pub fn run_paced(mut l: Live, until: i32, tick_ms: u64) -> (Live, Option<String>) {
            let mut next = Instant::now();
            while l.tick() < until {
                if let Some(e) = l.net.as_ref().and_then(|n| n.error.clone()) { return (l, Some(e)); }
                // like the app's sim thread: the lockstep is polled every loop, the tick runs when due
                if l.net_ready() && Instant::now() >= next {
                    l.step();
                    next = (next + Duration::from_millis(tick_ms)).max(Instant::now() - Duration::from_millis(100));
                } else { std::thread::sleep(Duration::from_micros(300)); }
            }
            (l, None)
        }

        /// Every Live in its own thread until `until`; panics on an error.
        pub fn run_all(ls: Vec<Live>, until: i32) -> Vec<Live> {
            let hs: Vec<_> = ls.into_iter().map(|l| std::thread::spawn(move || run(l, until))).collect();
            hs.into_iter().map(|h| {
                let (l, e) = h.join().unwrap();
                assert!(e.is_none(), "player {}: {e:?}", l.me);
                l
            }).collect()
        }

        pub fn sums(l: &mut Live) -> [u32; 14] {
            let mut m = l.mem().clone();
            shc_sim::mp::sync_check(&mut m).unwrap()
        }

        pub fn log(l: &Live) -> String { l.net.as_ref().map_or(String::new(), |n| n.log.join(" | ")) }
    }
    #[cfg(feature = "live")]
    use games::*;
    #[cfg(feature = "live")]
    use crate::live::Live;

    /// Four outposts per player, both human. Leave one place in each army:
    /// simultaneous guards must share it, and raids may replace a loss only once.
    #[cfg(feature = "live")]
    #[test]
    fn outposts_share_the_army_limit_in_lockstep() {
        use shc_sim::{game, units};
        let map = "MP-The rocky divide.map";
        if !crate::skirmish::maps_dir().join(map).exists() { return; }
        let ls = start_with(1, 25, |l| {
            l.map = map.into();
            l.ais.clear();
            l.outposts = true;
        });
        let armies = |l: &Live| [1, 2].map(|p| l.mem_ref().i32(game::player(p) + 0x53c));
        let mut ls = run_all(ls, 1000);
        for l in &mut ls {
            assert_eq!(armies(l), [12, 12]);
            l.mem().set_i32(game::GOLD_LIMIT_SRC, 206); // (206 - 100) / 2 - 40 = 13
        }
        let mut ls = run_all(ls, 2100); // guards at 1202, first waves at 2001
        for l in &mut ls {
            assert_eq!(armies(l), [13, 13]);
            let m = l.mem();
            let guard = (1..m.i32(units::OBJ)).find(|&i| {
                let r = units::u(i);
                m.i16(r + 0x96) == 1 && m.i16(r + 0x42a) == 50
            }).unwrap();
            m.set_i16(units::u(guard) + 0x8c, 3); // delete on the next unit pass
        }
        let ls = run_all(ls, 2101);
        assert_eq!(armies(&ls[0]), [12, 13]);
        let mut ls = run_all(ls, 2500);
        for l in &ls {
            assert_eq!(armies(l), [13, 13]);
            assert_eq!(l.net.as_ref().unwrap().resyncs, 0);
        }
        assert_eq!(sums(&mut ls[0]), sums(&mut ls[1]));
    }

    /// Adaptive delay + compact messages: on localhost the delay drops from the start's 10 to ≤ 4 ticks; the peers stay
    /// in sync; a quiet tick costs few bytes.
    #[cfg(feature = "live")]
    #[test]
    fn adaptive_delay_compact() {
        if !maps() { return; }
        let ls = start(1, 1);
        let t0 = ls[0].tick();
        // at the game's default pace (40 ticks/s), as the app runs it
        let hs: Vec<_> = ls.into_iter().map(|l| std::thread::spawn(move || run_paced(l, t0 + 600, 25))).collect();
        let mut ls: Vec<Live> = hs.into_iter().map(|h| { let (l, e) = h.join().unwrap(); assert!(e.is_none(), "{e:?}"); l }).collect();
        let (a, b) = (sums(&mut ls[0]), sums(&mut ls[1]));
        let n = ls[0].net.as_ref().unwrap();
        let per_tick = n.sent_bytes() as f32 / 600.0;
        println!("delay {} / {}, rtt {:.2} ms, host sent {:.1} B/tick (sync check every tick: 70 B of it), checks {}", n.delay,
            ls[1].net.as_ref().unwrap().delay, n.status.lock().unwrap().rtt_ms, per_tick, n.hashes_checked);
        assert_eq!(a, b);
        // localhost: 4 when idle. A loaded machine (parallel builds) raises the round trip and with it the delay, rightly,
        // so the drop is checked only when both measured < 20 ms (target ≤ 5 at 25 ms ticks).
        // ponytail: skips under load; a pure-fn test of timing() if this needs coverage on busy CI
        let rtts: Vec<f32> = ls.iter().map(|l| l.net.as_ref().unwrap().status.lock().unwrap().rtt_ms).collect();
        if rtts.iter().all(|&r| r < 20.0) {
            assert!(n.delay < DELAY && ls[1].net.as_ref().unwrap().delay < DELAY, "delay did not adapt (rtt {rtts:?} ms)");
        } else {
            println!("delay check skipped: loaded machine, rtt {rtts:?} ms");
        }
        assert!(per_tick < 200.0, "{per_tick} B/tick");
        assert!(n.hashes_checked >= 590);
    }

    /// A TCP line to `to` that delays everything by `ms` + up to `jitter` ms each way.
    #[cfg(feature = "live")]
    fn slow_line(to: SocketAddr, ms: u64, jitter: u64) -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        std::thread::spawn(move || for a in l.incoming().flatten() {
            let b = TcpStream::connect(to).unwrap();
            for (mut r, mut w) in [(a.try_clone().unwrap(), b.try_clone().unwrap()), (b, a)] {
                w.set_nodelay(true).unwrap();
                let (tx, rx) = mpsc::channel::<(Instant, Vec<u8>)>();
                std::thread::spawn(move || {
                    let (mut buf, mut k, mut last) = (vec![0u8; 65536], 0u64, Instant::now());
                    while let Ok(n @ 1..) = r.read(&mut buf) {
                        k += 7;
                        last = last.max(Instant::now() + Duration::from_millis(ms + k % (jitter + 1))); // TCP: in order
                        if tx.send((last, buf[..n].to_vec())).is_err() { break; }
                    }
                });
                std::thread::spawn(move || {
                    for (t, b) in rx { std::thread::sleep(t.saturating_duration_since(Instant::now())); if w.write_all(&b).is_err() { break; } }
                    let _ = w.shutdown(std::net::Shutdown::Both);
                });
            }
        });
        at
    }

    /// Internet-like ping (80 ms, uneven): an order still takes effect within half a second, and the game keeps its pace.
    #[cfg(feature = "live")]
    #[test]
    fn orders_stay_quick_at_high_ping() {
        if !maps() { return; }
        let ls = start_over(1, 10, |_| {}, |a| slow_line(a, 40, 10));
        let (t0, began) = (ls[0].tick(), Instant::now());
        let hs: Vec<_> = ls.into_iter().map(|l| std::thread::spawn(move || run_paced(l, t0 + 480, 25))).collect(); // 12 s
        let mut ls: Vec<Live> = hs.into_iter().map(|h| { let (l, e) = h.join().unwrap(); assert!(e.is_none(), "{e:?}"); l }).collect();
        let took = began.elapsed();
        let delays: Vec<i32> = ls.iter().map(|l| l.net.as_ref().unwrap().delay).collect();
        println!("order delay {:?} ms, 12 s of game in {:.1} s", delays.iter().map(|d| d * 25).collect::<Vec<_>>(), took.as_secs_f32());
        assert!(delays.iter().all(|d| d * 25 < 500), "{delays:?} ticks");
        assert!(took < Duration::from_secs(15), "{took:?}");
        let (a, b) = (sums(&mut ls[0]), sums(&mut ls[1]));
        assert_eq!(a, b);
    }

    /// Extended rules over LAN: both peers start Extended; the host builds a barracks and a Sassanid Stable and recruits
    /// a Sassanid Knight (all as chores through the lockstep); the original's sync check finds no difference, and the
    /// client has the same marked knight.
    #[cfg(feature = "live")]
    #[test]
    fn extended_lockstep() {
        use shc_sim::buildings as b;
        if !maps() { return; }
        let mut ls = start_with(1, 10, |l| l.extended = true);
        assert!(ls.iter_mut().all(|l| shc_sim::ext::on(l.mem())), "both Extended");
        let t0 = ls[0].tick();
        let mut ls = run_all(ls, t0 + 150); // the start goods and their stockpile
        for l in &mut ls { // the same writes on both peers at the same tick: gold, wood
            let m = l.mem();
            m.set_i32(0x18379926c + b::PSTRIDE, 5000);
            let yard = (1..b::SLOTS).find(|&i| b::state(m, i) == 2 && b::owner(m, i) == 1 && b::kind(m, i) == 10).expect("stockpile");
            m.set_i32(b::rec(yard) + 0x120 + 2 * 4, 200);
        }
        let mut ls = run_all(ls, t0 + 170);
        let (kx, ky) = ls[0].keep().map(|(x, y)| (x as i32, y as i32)).unwrap();
        let mut spots = (8..40).step_by(3).flat_map(|d| [(d, 0), (-d, 0), (0, d), (0, -d)]).map(|(dx, dy)| (kx + dx, ky + dy));
        for tool in [0x56, 0x51, crate::hud::SASSANID_STABLE] { // barracks, armoury, ours
            let h = &mut ls[0];
            assert!(h.set_tool(tool), "tool {tool:#x}");
            let (x, y) = spots.find(|&(x, y)| h.hover(tool, x, y).ok).expect("no spot");
            assert!(h.click(tool, x, y).1 > 0, "no chore for {tool:#x}");
            h.set_tool(0);
        }
        let mut ls = run_all(ls, t0 + 0x227 + 300); // the stable breeds its first horse
        for l in &mut ls { // a pike and metal armour in the armoury, on both at the same tick
            let m = l.mem();
            let arm = (1..b::SLOTS).find(|&i| b::state(m, i) == 2 && b::owner(m, i) == 1 && b::kind(m, i) == 11).expect("armoury");
            let (_, goods) = shc_sim::ext::recruit_cost(m);
            for g in goods[..3].iter().filter(|&&g| g > 0) {
                m.set_i32(b::rec(arm) + 0x120 + *g as u64 * 4, 5);
                m.set_i32(shc_sim::game::player(1) + 0x4d0 + *g as u64 * 4, 5); // the player's total of it
            }
        }
        let mut ls = run_all(ls, t0 + 0x227 + 320);
        assert_eq!(shc_sim::ext::can_recruit(ls[0].mem(), 1), Ok(()));
        assert_eq!(ls[0].game_action(1007, 1, 0x5a), 0);
        let mut ls = run_all(ls, t0 + 0x227 + 900);
        let (a, c) = (sums(&mut ls[0]), sums(&mut ls[1]));
        let knights = |l: &mut Live| { let m = l.mem(); (1..m.i32(shc_sim::units::OBJ)).filter(|&i| shc_sim::ext::is_sassanid(m, i)).count() };
        let stables = |l: &mut Live| { let m = l.mem(); (1..b::SLOTS).filter(|&i| shc_sim::ext::is_sassanid_stable(m, i)).count() };
        println!("host: {}\nclient: {}", log(&ls[0]), log(&ls[1]));
        assert_eq!(a, c, "in sync");
        assert_eq!((stables(&mut ls[0]), stables(&mut ls[1])), (1, 1), "the stable on both");
        assert_eq!((knights(&mut ls[0]), knights(&mut ls[1])), (1, 1), "the Sassanid Knight on both");
        assert_eq!(ls[1].net.as_ref().unwrap().resyncs, 0, "no resync needed");
    }

    /// A placement shows at once, on the placer's screen only: the original's MP ghost (mapaction::f583e0, drawn by
    /// frontend::f63220) until its chore puts the building there, the ghost gone in that same tick. A ghost whose
    /// chore builds nothing goes at its expiry tick (FUN_18007a840). The peers stay in sync (checked every tick). At
    /// the shortest delay (MIN_DELAY), where the chore reaches the other peer just before the parse that files it.
    #[cfg(feature = "live")]
    #[test]
    fn placement_ghost_until_built() {
        use shc_sim::buildings as b;
        if !maps() { return; }
        let mut ls = start(1, 1);
        for l in &mut ls { let n = l.net.as_mut().unwrap(); (n.adaptive, n.delay) = (false, MIN_DELAY); }
        let t0 = ls[0].tick();
        let mut ls = run_all(ls, t0 + 150);
        let ghost = |l: &Live| std::array::from_fn::<i32, 6, _>(|f| l.mem_ref().i32(0x1832d9e20 + f as u64 * 4)); // slot 0
        let woodcutters = |l: &Live| { let m = l.mem_ref(); (1..b::SLOTS).filter(|&i| b::state(m, i) != 0 && b::kind(m, i) == 3).count() };
        let spot = |l: &mut Live| {
            let (kx, ky) = l.keep().map(|(x, y)| (x as i32, y as i32)).unwrap();
            assert!(l.set_tool(0x33), "woodcutter tool");
            let s = (8..40).step_by(3).flat_map(|d| [(kx + d, ky), (kx - d, ky), (kx, ky + d), (kx, ky - d)]).find(|&(x, y)| l.hover(0x33, x, y).ok).expect("a spot");
            l.set_tool(0);
            s
        };
        let before = woodcutters(&ls[0]);
        let (x, y) = spot(&mut ls[0]);
        assert!(ls[0].set_tool(0x33));
        let (v, n) = ls[0].click(0x33, x, y);
        assert!(n > 0, "placed");
        ls[0].set_tool(0);
        assert_eq!(ghost(&ls[0])[..3], [v.x, v.y, 0x33], "the placer's ghost, at the footprint's corner");
        let t = ls[0].tick();
        let mut built = false;
        for until in t + 1..t + 60 {
            ls = run_all(ls, until);
            built = woodcutters(&ls[0]) > before;
            assert_eq!(woodcutters(&ls[1]) > before, built, "tick {until}: the same on both");
            assert_eq!(ghost(&ls[0])[2] != 0, !built, "tick {until}: the ghost until the building, not both");
            assert_eq!(ghost(&ls[1])[2], 0, "tick {until}: no ghost on the other peer");
            if built { println!("built {} ticks after the click; chores in just in time on the client: {}", until - t, shc_sim::mp::late(ls[1].mem_ref())); break; }
        }
        assert!(built, "the chore built it");
        // the client's ghost of a placement its chore refused (written as f583e0 does): drawn until it expires
        let (x, y) = spot(&mut ls[1]);
        let now = ls[1].tick();
        for (f, v) in [x, y, 0x33, 3, now + 3, 0].into_iter().enumerate() { ls[1].mem().set_i32(0x1832d9e20 + f as u64 * 4, v); }
        ls = run_all(ls, now + 2);
        assert_eq!(ghost(&ls[1])[2], 0x33, "before its expiry");
        let mut ls = run_all(ls, now + 3);
        assert_eq!(ghost(&ls[1])[2], 0, "expired");
        let mut ls = run_all(ls, now + 20);
        assert_eq!(sums(&mut ls[0]), sums(&mut ls[1]), "in sync");
        assert!(ls.iter().all(|l| l.net.as_ref().unwrap().resyncs == 0), "no resync: {} / {}", log(&ls[0]), log(&ls[1]));
        assert!(ls[0].net.as_ref().unwrap().hashes_checked >= 150, "checked every tick");
    }

    /// A desync (one building byte changed on the client) is found by the original's sync check and repaired from the
    /// host's state; the game goes on in sync.
    #[cfg(feature = "live")]
    #[test]
    fn desync_resyncs() {
        if !maps() { return; }
        let ls = start(1, 10);
        let t0 = ls[0].tick();
        let mut ls = run_all(ls, t0 + 150);
        let b = shc_sim::buildings::rec(1) + 0x100;
        let m = ls[1].mem();
        m.set_u8(b, m.u8(b) ^ 0x55);
        let mut ls = run_all(ls, t0 + 400);
        let (a, b) = (sums(&mut ls[0]), sums(&mut ls[1]));
        println!("host: {}\nclient: {}", log(&ls[0]), log(&ls[1]));
        assert_eq!(a, b, "after the resync");
        assert!(ls[1].net.as_ref().unwrap().resyncs >= 1, "no resync");
    }

    /// King of the Hill over LAN (koth.rs): both peers set up the same hill, neutral fort and guards and count the same
    /// (the host's archers there, the guards killed at the same tick on both); after a desync the resync hands the
    /// client the host's score with the host's state; the fort changes hands on both in sync.
    #[cfg(feature = "live")]
    #[test]
    fn koth_in_lockstep() {
        if !maps() { return; }
        let mut ls = start(1, 10);
        let mut mine = vec![];
        for l in &mut ls {
            let h = crate::koth::Hill::begin(l.mem(), 1000); // the hill player's fort and guards, the same on both
            let at = crate::koth::Hill { x: h.x - 5, ..h.clone() };
            mine = crate::koth::tests::spawn(l.mem(), &at, 1, 22, 6); // the host's archers below the tower
            l.hill = Some(h);
        }
        assert_eq!(ls[0].hill, ls[1].hill, "the same hill");
        let t0 = ls[0].tick();
        let mut ls = run_all(ls, t0 + 60);
        assert_eq!(ls[0].hill.as_ref().map(|h| h.holder), Some(-1), "the guards and your archers");
        for l in &mut ls { // both at the same tick: the guards die on both
            for g in crate::koth::tests::guards(l.mem_ref(), l.hill.as_ref().unwrap()) { shc_sim::units::helpers::apply_hit(l.mem(), mine[0], g, 10_000_000); }
        }
        let mut ls = run_all(ls, t0 + 300);
        let team = crate::koth::sides(ls[0].mem_ref())[1] as usize;
        assert!(ls[0].hill.as_ref().is_some_and(|h| h.score[team] >= 6), "{:?}", ls[0].hill);
        assert_eq!((sums(&mut ls[0]), ls[0].hill.clone()), (sums(&mut ls[1]), ls[1].hill.clone()));
        // the client's score off, and a building byte so the sync check finds the desync
        ls[1].hill.as_mut().unwrap().score[team] += 50;
        let b = shc_sim::buildings::rec(1) + 0x100;
        let m = ls[1].mem();
        m.set_u8(b, m.u8(b) ^ 0x55);
        let mut ls = run_all(ls, t0 + 600);
        println!("host: {}\nclient: {}", log(&ls[0]), log(&ls[1]));
        assert!(ls[1].net.as_ref().unwrap().resyncs >= 1, "no resync");
        assert_eq!((sums(&mut ls[0]), ls[0].hill.clone()), (sums(&mut ls[1]), ls[1].hill.clone()), "the host's score came with its state");
        // alone on the hill for koth::TAKE seconds: the fort changes hands on both, in sync
        let mut ls = run_all(ls, t0 + 1200);
        let fort = |l: &Live| crate::koth::fort(l.mem_ref(), l.hill.as_ref().unwrap()).map(|f| f.1);
        assert_eq!((fort(&ls[0]), fort(&ls[1])), (Some(1), Some(1)), "{:?}", ls[0].hill);
        assert_eq!((sums(&mut ls[0]), ls[0].hill.clone()), (sums(&mut ls[1]), ls[1].hill.clone()), "in sync after the capture");
        // the AI lord's first wave to the hill (koth::lords, tick koth::WAVE): the same groups on both, in sync on its way
        let ai = (1..9).find(|&p| { let m = ls[0].mem_ref(); m.i32(0x188571c34 + p as u64 * 4) != 0 && m.i32(0x188571bbc + p as u64 * 4) == -1 }).unwrap();
        let mut ls = run_all(ls, t0 + 1600);
        let force = |l: &Live| crate::koth::tests::force(l.mem_ref(), ai).0;
        assert!(!force(&ls[0]).is_empty() && force(&ls[0]) == force(&ls[1]), "{:?} / {:?}", force(&ls[0]), force(&ls[1]));
        assert_eq!((sums(&mut ls[0]), ls[0].hill.clone()), (sums(&mut ls[1]), ls[1].hill.clone()), "in sync with the AI's orders");
    }

    /// MPPing (Alt+P, KeyFunctions 202): the sender's chore 0x66 (0x7f, its view centre) reaches the others; a teammate
    /// gets a camera spot (FUN_1800f3eb0: the HUD's action-point button), an enemy and the sender none.
    #[cfg(feature = "live")]
    #[test]
    fn ally_ping_reaches_teammate() {
        if !maps() { return; }
        let mut ls = start_with(2, 10, |l| { l.humans[0].team = 1; l.humans[1].team = 1; l.humans[2].team = 2; });
        for l in &mut ls { l.centre = [200, 210, 30, 30]; }
        let t0 = ls[0].tick();
        let mut ls = run_all(ls, t0 + 20);
        ls[0].game_action(202, -1, 0);
        let ls = run_all(ls, t0 + 200); // past the lockstep delay, however far it adapted
        assert_eq!(ls.iter().map(|l| l.action_point()).collect::<Vec<_>>(), [None, Some((200, 210)), None], "teammate only");
    }

    /// A player drops out and comes back (its app lost the game: it gets the host's state); everyone waited for it.
    /// A player that does not come back is removed and the others play on.
    #[cfg(feature = "live")]
    #[test]
    fn rejoin_after_drop() {
        if !maps() { return; }
        let ls = start(1, 10);
        let t0 = ls[0].tick();
        let mut ls = run_all(ls, t0 + 100).into_iter();
        let (host, client) = (ls.next().unwrap(), ls.next().unwrap());
        let addr = SocketAddr::from(([127, 0, 0, 1], host.net.as_ref().unwrap().net.port()));
        drop(client); // its app quit
        let h = std::thread::spawn(move || run(host, t0 + 300));
        std::thread::sleep(Duration::from_millis(500));
        let net = Net::join_as(addr, "Gast0", Join::Rejoin(2), 0, 0).expect("rejoin");
        let (_, _, delay) = net.started.clone().expect("start");
        assert!(net.state);
        let (ls2, m) = Lockstep::join(net, delay, Duration::from_secs(30)).expect("state");
        let mut c = Live::from_mem(m);
        c.view = Some([0, 40, 0, 40]);
        c.net = Some(ls2);
        let (c, e) = run(c, t0 + 300);
        assert!(e.is_none(), "{e:?}");
        let (mut host, e) = h.join().unwrap();
        assert!(e.is_none(), "{e:?}");
        let mut c = c;
        println!("host: {}", log(&host));
        assert_eq!(sums(&mut host), sums(&mut c));
        assert!(log(&host).contains("comes back"));
        let kb: usize = log(&host).split("pages (").nth(1).and_then(|s| s.split(' ').next()?.parse().ok()).expect("state sent");
        assert!(kb < 1024, "{kb} KB: only what changed since the start (all of it: 11 MB with lz4)");
        // now it quits for good: removed after the wait, the host plays on
        drop(c);
        host.net.as_mut().unwrap().rejoin_wait = Duration::from_secs(1);
        let (mut host, e) = run(host, t0 + 450);
        assert!(e.is_none(), "{e:?}");
        assert_eq!(host.net.as_ref().unwrap().players(), &[1]);
        assert_eq!(host.mem_ref().i32(0x188571bbc + 2 * 4), -1, "player 2 removed (human slot -1)");
        // removed for good: no longer offered for rejoining, and refused when it tries
        let n = &mut host.net.as_mut().unwrap().net;
        assert!(n.lost.is_empty(), "{:?}", n.lost);
        let j = std::thread::spawn(move || Net::join_as(addr, "Gast0", Join::Rejoin(2), 0, 0).err());
        while !j.is_finished() { n.poll(); std::thread::sleep(Duration::from_millis(2)); }
        assert_eq!(j.join().unwrap().as_deref(), Some("No such player is missing in that game."));
    }

    /// Restart a paused human co-op mission, then Play Again from the frozen
    /// results. Reuse the sockets twice with the same players and swapped keeps.
    #[cfg(feature = "live")]
    #[test]
    fn coop_restart_two_peers() {
        if !crate::skirmish::maps_dir().join("TippedScales.map").exists() { return; }
        let mut ls = start_with(1, 5, |l| {
            l.map = "TippedScales.map".into();
            l.ais.clear();
            for h in &mut l.humans { h.team = 1; }
            l.coop = Some((1, 0, true));
        });
        let original = ls[0].net.as_ref().unwrap().net.started.clone().unwrap();
        let start = ls[0].tick();
        ls = run_all(ls, start + 30);
        for finished in [false, true] {
            let host = ls[0].net.as_ref().unwrap().status();
            assert!(host.lock().unwrap().can_restart);
            assert!(!ls[1].net.as_ref().unwrap().status().lock().unwrap().can_restart);
            if finished {
                for l in &mut ls {
                    l.mem().set_i32(0x183663f68, 1);
                    shc_sim::game::end_check(l.mem());
                    assert!(l.finished());
                }
            } else {
                ls = pause_both(ls, 1);
                // This old turn is in flight when the host restarts. Accepting
                // it in the new game would let the host run ahead of its peer.
                ls[1].net.as_mut().unwrap().net.send(&Msg::Turn { from: 2, through: 5000, packets: vec![] }, 2);
                host.lock().unwrap().restart = true;
            }
            let mut workers: Vec<_> = ls.into_iter().map(|l| crate::live::Thread::spawn(l, true, 90.0)).collect();
            if finished {
                for worker in &mut workers {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while worker.frames().is_empty() {
                        assert!(Instant::now() < deadline, "missing final frame");
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
                host.lock().unwrap().restart = true;
            }
            ls = workers.into_iter().zip([1, 2]).map(|(worker, me)| {
                let s = worker.restarted.recv_timeout(Duration::from_secs(5)).expect("restart on both peers");
                assert_eq!((&s.lobby, s.seed, s.delay), (&original.0, original.1, original.2));
                assert_eq!(s.net.me, me);
                let mut l = Live::from_mem(game(&s.lobby, me, s.seed).unwrap());
                assert_eq!(l.tick(), start);
                assert!(!l.finished());
                l.view = Some([0, 40, 0, 40]);
                let mut n = Lockstep::new(s.net, s.delay, start);
                n.hash_every = 5;
                n.resync = false;
                l.net = Some(n);
                l
            }).collect();
            ls[1].set_tax(3);
            ls = run_all(ls, start + 100);
            assert!(ls.iter().all(|l| l.tick() == start + 100 && l.net.as_ref().unwrap().hashes_checked > 10));
            assert!(ls[0].net.as_ref().unwrap().through[&2] < 5000);
            assert_eq!(sums(&mut ls[0]), sums(&mut ls[1]));
        }
    }

    /// Exercise the pause menu's dispatch and the handoff back to lan_start.
    /// Although both apps have a trail id, neither should launch a solo trail.
    #[cfg(feature = "live")]
    #[test]
    fn coop_restart_menu() {
        if !crate::skirmish::maps_dir().join("TippedScales.map").is_file()
            || !crate::cache_dir().join("sprites.tsv").is_file() { return; }
        crate::skirmish::set_test_profile(std::env::temp_dir().join("shc-coop-restart-test"));
        let ls = start_with(1, 5, |l| {
            l.map = "TippedScales.map".into();
            l.ais.clear();
            l.coop = Some((1, 0, false));
        });
        let mut apps = [crate::App::with_assets(), crate::App::with_assets()];
        for (app, l) in apps.iter_mut().zip(ls) {
            app.start_live(l, crate::Session { trail: Some((21, 0, 1)), ..Default::default() });
            app.menu = Some(crate::menu::Menu::pause(app.can_restart()));
        }
        assert!(apps[0].can_restart() && !apps[1].can_restart());
        apps[1].restart_mission();
        apps[0].restart_mission();
        for (app, me) in apps.iter_mut().zip([1, 2]) {
            assert!(!app.loading.in_progress());
            let deadline = Instant::now() + Duration::from_secs(10);
            while !app.apply_lan_restart() {
                assert!(Instant::now() < deadline, "player {me} did not restart");
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(app.menu.is_none());
            assert_eq!(app.trail, Some((21, 0, 1, false)));
            let worker = app.play.as_ref().unwrap().live.as_ref().unwrap();
            let s = worker.lan.as_ref().unwrap().lock().unwrap();
            assert_eq!((s.me, s.players.len()), (me, 2));
        }
        *UI.lock().unwrap() = None;
    }

    /// Once the guest has won, both workers must stop on the very same frame,
    /// even though Run normally ignores the local pause flag in multiplayer.
    #[cfg(feature = "live")]
    #[test]
    fn endgame_lan_stops_on_both_peers() {
        if !maps() { return; }
        let ls = start_with(1, 10, |l| {
            l.humans[0].team = 1;
            l.humans[1].team = 2;
            l.ais.clear();
        });
        let tick = ls[0].tick() + 10;
        let mut workers: Vec<_> = run_all(ls, tick).into_iter().map(|mut l| {
            l.mem().set_i32(shc_sim::game::player(1) + 0x2210, 1);
            assert!(!l.finished(), "early elimination is not the final result");
            crate::live::Thread::spawn(l, true, 90.0)
        }).collect();
        for (worker, result) in workers.iter_mut().zip([2, 1]) {
            let deadline = Instant::now() + Duration::from_secs(5);
            let frame = loop {
                if let Some(frame) = worker.frames().into_iter().next() { break frame; }
                assert!(Instant::now() < deadline, "missing final LAN frame");
                std::thread::yield_now();
            };
            let end = frame.hud.end.unwrap();
            assert_eq!((frame.tick, end.result), (tick + 1, result));
            assert_eq!(end.winners, [(2, "Gast0".to_string())]);
            worker.send(crate::live::Cmd::Step);
        }
        std::thread::sleep(Duration::from_millis(100));
        assert!(workers.iter_mut().all(|w| w.frames().is_empty()));
    }

    /// A spectator joins a running game (the host's state), then follows it: its sync sums equal the players'.
    #[cfg(feature = "live")]
    #[test]
    fn spectator_joins() {
        if !maps() { return; }
        let ls = start(1, 10);
        let t0 = ls[0].tick();
        let ls = run_all(ls, t0 + 100);
        let addr = SocketAddr::from(([127, 0, 0, 1], ls[0].net.as_ref().unwrap().net.port()));
        let hs: Vec<_> = ls.into_iter().map(|l| std::thread::spawn(move || run(l, t0 + 350))).collect();
        let net = Net::join_as(addr, "Zuschauer", Join::Spectate, 0, 0).expect("spectate");
        assert!(net.me >= SPECTATOR);
        let (ls3, m) = Lockstep::join(net, DELAY, Duration::from_secs(30)).expect("state");
        let mut s = Live::from_mem(m);
        s.me = 0;
        s.net = Some(ls3);
        let (mut s, e) = run(s, t0 + 350);
        assert!(e.is_none(), "{e:?}");
        let mut ls: Vec<Live> = hs.into_iter().map(|h| { let (l, e) = h.join().unwrap(); assert!(e.is_none(), "{e:?}"); l }).collect();
        let (a, b, c) = (sums(&mut ls[0]), sums(&mut ls[1]), sums(&mut s));
        assert_eq!(a, b);
        assert_eq!(a, c, "spectator");
        assert_eq!(s.mem_ref().i32(0x1888e0d60), 0, "a spectator is nobody");
    }

    /// A LAN game saved (native .sav) and loaded into a new LAN lobby: the host loads it, the client gets the state,
    /// both play on in sync.
    #[cfg(feature = "live")]
    #[test]
    fn save_and_load_lan_game() { save_and_load(2, vec![1, 2]); }

    /// A loaded game whose humans are not 1, 2, ...: the client joined as player 2 becomes the save's player 3.
    #[cfg(feature = "live")]
    #[test]
    fn load_lan_game_other_slots() { save_and_load(3, vec![1, 3]); }

    /// A game of `players` humans saved, loaded by the host and one client on the save's players `slots`.
    #[cfg(feature = "live")]
    fn save_and_load(players: usize, slots: Vec<i32>) {
        if !maps() { return; }
        let ls = start(players - 1, 10);
        let t0 = ls[0].tick();
        let mut ls = run_all(ls, t0 + 150);
        let sav = shc_sim::save::save_game(ls[0].mem(), 60_000);
        drop(ls);
        let humans = save_humans(&sav).expect("save");
        assert_eq!(humans, (1..=players as i32).collect::<Vec<_>>());
        let mut host = Net::test_host();
        let addr = SocketAddr::from(([127, 0, 0, 1], host.port()));
        let j = std::thread::spawn(move || Net::join(addr, "Gast0").expect("join"));
        let t1 = Instant::now();
        while host.lobby.humans.len() < 2 && t1.elapsed() < Duration::from_secs(5) { host.poll(); std::thread::sleep(Duration::from_millis(2)); }
        let mut client = j.join().unwrap();
        let mut l = host.lobby.clone();
        (l.loaded, l.slots) = (true, slots.clone());
        host.set_lobby(l);
        let (lobby, _, delay) = host.start(0, DELAY);
        let m = load_game(&sav, &lobby, 1).expect("load");
        let tick = m.i32(shc_sim::core::TICK_COUNTER);
        let mut h = Live::from_mem(m);
        h.view = Some([0, 40, 0, 40]);
        h.net = Some(Lockstep::new(host, delay, tick));
        let hh = std::thread::spawn(move || run(h, tick + 200));
        while client.started.is_none() { client.poll(); std::thread::sleep(Duration::from_millis(2)); }
        assert!(client.state, "the client gets the state");
        let (ls2, m2) = Lockstep::join(client, delay, Duration::from_secs(60)).expect("state");
        assert_eq!(m2.i32(shc_sim::core::TICK_COUNTER), tick);
        let mut c = Live::from_mem(m2);
        c.view = Some([0, 40, 0, 40]);
        c.net = Some(ls2);
        let (mut c, e) = run(c, tick + 200);
        assert!(e.is_none(), "{e:?}");
        let (mut h, e) = hh.join().unwrap();
        assert!(e.is_none(), "{e:?}");
        assert_eq!(sums(&mut h), sums(&mut c));
        assert_eq!((c.me, c.mem_ref().i32(0x1888e0d60)), (slots[1], slots[1]));
    }

    /// The host leaves a 3-player game: the lowest remaining player hosts, the other reconnects to it, the old host
    /// is removed and both play on in sync. With 2 players, the one left plays on alone.
    #[cfg(feature = "live")]
    #[test]
    fn host_migration() {
        if !maps() { return; }
        let ls = start(2, 10);
        let t0 = ls[0].tick();
        let mut ls = run_all(ls, t0 + 150).into_iter();
        drop(ls.next()); // the host quits
        let mut ls = run_all(ls.collect(), t0 + 400);
        println!("p2: {}\np3: {}", log(&ls[0]), log(&ls[1]));
        assert!(ls[0].net.as_ref().unwrap().is_host(), "player 2 hosts");
        assert_eq!(ls[0].net.as_ref().unwrap().players(), &[2, 3]);
        let (a, b) = (sums(&mut ls[0]), sums(&mut ls[1]));
        assert_eq!(a, b);
        assert_eq!(ls[1].mem_ref().i32(0x188571bbc + 4), -1, "player 1 removed");
        // and player 3 is left alone when player 2 quits too
        let mut ls = ls.into_iter();
        drop(ls.next());
        let (p3, e) = run(ls.next().unwrap(), t0 + 500);
        assert!(e.is_none(), "{e:?}");
        assert!(p3.net.as_ref().unwrap().is_host());
    }

    /// The host quits while a spectator watches: the spectator comes back to the new host as a spectator, gets its
    /// state and follows the game on.
    #[cfg(feature = "live")]
    #[test]
    fn spectator_follows_host_migration() {
        if !maps() { return; }
        let ls = start(1, 10);
        let t0 = ls[0].tick();
        let ls = run_all(ls, t0 + 100);
        let addr = SocketAddr::from(([127, 0, 0, 1], ls[0].net.as_ref().unwrap().net.port()));
        let hs: Vec<_> = ls.into_iter().map(|l| std::thread::spawn(move || run(l, t0 + 200))).collect();
        let net = Net::join_as(addr, "Zuschauer", Join::Spectate, 0, 0).expect("spectate");
        let (ls3, m) = Lockstep::join(net, DELAY, Duration::from_secs(30)).expect("state");
        let mut s = Live::from_mem(m);
        s.me = 0;
        s.net = Some(ls3);
        let (s, e) = run(s, t0 + 200);
        assert!(e.is_none(), "{e:?}");
        let mut ls: Vec<Live> = hs.into_iter().map(|h| { let (l, e) = h.join().unwrap(); assert!(e.is_none(), "{e:?}"); l }).collect();
        drop(ls.remove(0)); // the host quits
        let mut ls = run_all(vec![ls.remove(0), s], t0 + 500);
        println!("p2: {}\nspectator: {}", log(&ls[0]), log(&ls[1]));
        assert!(ls[0].net.as_ref().unwrap().is_host(), "player 2 hosts");
        assert!(log(&ls[1]).contains("joined the new host"));
        assert_eq!(sums(&mut ls[0]), sums(&mut ls[1]));
    }

    /// By invite code: two players in sync, nobody gets the guest's address, both see that it goes over the internet.
    /// Then the line breaks in the middle: the guest comes back by itself and has lost nothing.
    #[cfg(feature = "live")]
    #[test]
    fn online_match_and_a_broken_line() {
        if !maps() { return; }
        let ls = start_online(1, false);
        let t0 = ls[0].tick();
        let hs: Vec<_> = ls.into_iter().map(|l| std::thread::spawn(move || run_paced(l, t0 + 120, 10))).collect();
        let ls: Vec<Live> = hs.into_iter().map(|h| { let (l, e) = h.join().unwrap(); assert!(e.is_none(), "{e:?}"); l }).collect();
        for (l, p) in ls.iter().zip([2, 1]) {
            let n = l.net.as_ref().unwrap();
            assert_eq!(n.net.addrs, [(2, NOWHERE)]);
            assert_eq!(n.status.lock().unwrap().relayed, [(p, false)], "online, direct");
        }
        let Online::On(line) = &ls[1].net.as_ref().unwrap().net.online else { panic!() };
        line.cut();
        let mut ls = run_all(ls, t0 + 400);
        println!("host: {}\nguest: {}", log(&ls[0]), log(&ls[1]));
        assert!(log(&ls[1]).contains("back with the host"));
        assert_eq!(sums(&mut ls[0]), sums(&mut ls[1]));
    }

    /// Eight players by one code.
    #[cfg(feature = "live")]
    #[test]
    fn online_eight_players() {
        if !maps() { return; }
        let ls = start_online(7, false);
        let t0 = ls[0].tick();
        let mut ls = run_all(ls, t0 + 150);
        let first = sums(&mut ls[0]);
        for l in &mut ls[1..] { assert_eq!(first, sums(l)); }
        assert_eq!(ls[0].net.as_ref().unwrap().net.addrs.iter().filter(|a| a.1 == NOWHERE).count(), 7);
    }

    /// The code of a running game: a player whose app quit gets back in, a stranger watches. Then the host quits: the
    /// player has the match as a save, his own castle first; nobody waits for a new host.
    #[cfg(feature = "live")]
    #[test]
    fn online_rejoin_watch_and_no_host() {
        if !maps() { return; }
        let dir = std::env::temp_dir().join(format!("shc-online-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Saves")).unwrap();
        let ls = start_online(1, false);
        let t0 = ls[0].tick();
        let mut ls = run_all(ls, t0 + 60).into_iter();
        let (host, guest) = (ls.next().unwrap(), ls.next().unwrap());
        let code = { let Online::On(l) = &host.net.as_ref().unwrap().net.online else { panic!() }; crate::online::testing::find(l, false).unwrap() };
        assert!(code.0.running && code.0.lost.is_empty());
        let find = online_line(&host.net.as_ref().unwrap().net, false);
        drop(guest); // its app quit
        let h = std::thread::spawn(move || run(host, t0 + 300));
        std::thread::sleep(Duration::from_millis(500));
        let join = |(found, line): (Found, crate::online::Line), name: &str, how| {
            let mut net = Net::join_as(found.addr, name, how, 0, 0).expect("in");
            net.online = Online::On(line);
            let (ls, m) = Lockstep::join(net, DELAY, Duration::from_secs(30)).expect("state");
            let mut l = Live::from_mem(m);
            (l.view, l.net) = (Some([0, 40, 0, 40]), Some(ls));
            l
        };
        let guest = std::thread::spawn({ let g = join(find, "Gast0", Join::Rejoin(2)); move || run(g, t0 + 300) });
        let watcher = join(code, "Fremder", Join::Spectate);
        let (mut watcher, e) = run(watcher, t0 + 300);
        assert!(e.is_none(), "{e:?}");
        let (mut guest, e) = guest.join().unwrap();
        assert!(e.is_none(), "{e:?}");
        let (mut host, e) = h.join().unwrap();
        assert!(e.is_none(), "{e:?}");
        let s = sums(&mut host);
        assert!(s == sums(&mut guest) && s == sums(&mut watcher));
        crate::skirmish::set_test_profile(&dir);
        drop(host);
        let t = Instant::now();
        let (guest, e) = run(guest, t0 + 900);
        assert!(e.as_deref().is_some_and(|e| e.starts_with("The host is gone. Your match is saved as \"Crater Lake online-")), "{e:?}");
        assert!(t.elapsed() < Duration::from_secs(8), "the host said goodbye: {:?}", t.elapsed());
        assert!(guest.net.as_ref().unwrap().orphan.is_none(), "saved");
        let (_, e) = run(watcher, t0 + 900);
        assert_eq!(e.as_deref(), Some("The host left the game."));
        let saves = || std::fs::read_dir(dir.join("Saves")).unwrap().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "msv")).collect::<Vec<_>>();
        while saves().is_empty() && t.elapsed() < Duration::from_secs(30) { std::thread::sleep(Duration::from_millis(50)); }
        let v = saves();
        assert_eq!(v.len(), 1, "only the player's: {v:?}");
        crate::saves::wait(&v[0]);
        assert_eq!(save_humans(&std::fs::read(&v[0]).unwrap()).unwrap(), [2, 1], "who saved it is first");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Needs the internet: a match and a spectator's join through iroh's relay servers only (no direct path).
    #[cfg(feature = "live")]
    #[test]
    #[ignore]
    fn online_by_relay() {
        if !maps() { return; }
        crate::skirmish::set_test_profile(std::env::temp_dir().join("shc-online-relay"));
        let guests = std::env::var("GUESTS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        let t = Instant::now();
        let ls = start_online(guests, true);
        println!("{guests} guests in the game after {:.1} s", t.elapsed().as_secs_f32());
        let (t0, began) = (ls[0].tick(), Instant::now());
        let hs: Vec<_> = ls.into_iter().map(|l| std::thread::spawn(move || run_paced(l, t0 + 800, 25))).collect(); // 20 s
        let mut ls: Vec<Live> = hs.into_iter().map(|h| { let (l, e) = h.join().unwrap(); assert!(e.is_none(), "{e:?}"); l }).collect();
        let n = |l: &Live| { let n = l.net.as_ref().unwrap(); let s = n.status.lock().unwrap(); (n.delay * 25, s.rtt_ms.round(), n.sent_bytes(), s.relayed.clone()) };
        println!("20 s of game in {:.1} s; (order delay ms, round trip ms, bytes sent, relayed): {:?}", began.elapsed().as_secs_f32(), ls.iter().map(n).collect::<Vec<_>>());
        let first = sums(&mut ls[0]);
        for l in &mut ls[1..] { assert_eq!(first, sums(l)); }
        let (found, line) = online_line(&ls[0].net.as_ref().unwrap().net, true);
        let hs: Vec<_> = ls.into_iter().map(|l| std::thread::spawn(move || run_paced(l, t0 + 880, 25))).collect();
        let t = Instant::now();
        let mut net = Net::join_as(found.addr, "Zuschauer", Join::Spectate, 0, 0).expect("watch");
        net.online = Online::On(line);
        Lockstep::join(net, DELAY, Duration::from_secs(120)).expect("state");
        println!("a spectator is in after {:.1} s", t.elapsed().as_secs_f32());
        let all: Vec<_> = hs.into_iter().map(|h| h.join().unwrap()).collect(); // the host stays until the last is done
        for (_, e) in &all { assert!(e.is_none(), "{e:?}"); }
    }

    /// One peer of `lockstep_two_peers`: builds near its keep, recruits Arab archers at its mercenary post, box-selects
    /// its troops and sends them at the AI's keep, changes tax and rations; a sync check every tick. Returns
    /// (player, final tick, sync checks compared, final sync sums).
    #[cfg(feature = "live")]
    fn peer(net: Net, lobby: Lobby, seed: i32, delay: i32, ticks: i32, done: Arc<std::sync::Barrier>) -> (i32, i32, u64, [u32; 14]) {
        use crate::live::{Live, TroopIn};
        let me = net.me;
        let mut l = Live::from_mem(game(&lobby, me, seed).expect("game"));
        let custom = !lobby.customs.is_empty();
        if custom {
            let lord = crate::custom_lords::in_game(3).expect("peer missing its custom lord");
            assert_eq!(crate::lord_share::checksum(&lord), lobby.customs[0].1);
            assert_eq!(shc_sim::ai::strategy::revision(l.mem_ref(), 3), lord.config[305]);
        }
        l.learning = crate::opponent::Session::watch(l.mem_ref(), me);
        assert_eq!(l.learning.is_some(), custom && shc_sim::ai::strategy::revision(l.mem_ref(), 3) == 4, "each learns about its own player");
        let t0 = l.tick();
        let mut ls = Lockstep::new(net, delay, t0);
        ls.hash_every = 1;
        l.net = Some(ls);
        let keep = |l: &Live, p: i32| {
            use shc_sim::buildings as b;
            let m = l.mem_ref();
            (1..b::SLOTS).filter(|&i| matches!(b::state(m, i), 1 | 2) && b::owner(m, i) == p && (0x28..=0x2c).contains(&b::kind(m, i))).map(|i| {
                let (r, n) = (b::rec(i), m.i32(b::rec(i) + 0xf8));
                (m.i16(r + 0xee) as i32 + n / 2, m.i16(r + 0xf0) as i32 + n / 2)
            }).next()
        };
        let (kx, ky) = keep(&l, me).expect("own keep");
        let px = |l: &Live, x: i32, y: i32| { let (a, b) = crate::replay::to_west_pub(l.rotation(), x as i16, y as i16); crate::replay::cell_px(a, b) };
        let c = px(&l, kx, ky);
        let view = [c[0] - 1400.0, c[1] - 800.0, c[0] + 1400.0, c[1] + 800.0];
        l.view = Some(crate::live::camera(view));
        l.records();
        let mut builds = [51, 72, 54, 86, 78, 56, 54, 72].into_iter(); // woodcutter, apples, hovel, mercenary post, hunter, quarry, ...
        let mut next_build = 40;
        let (mut waited, mut stepping) = (Duration::ZERO, Duration::ZERO);
        while l.tick() < t0 + ticks {
            if let Some(e) = l.net.as_ref().and_then(|n| n.error.clone()) { panic!("player {me}: {e}"); }
            let w = Instant::now();
            if !l.net_ready() { std::thread::sleep(Duration::from_micros(200)); waited += w.elapsed(); continue; }
            let k = l.tick() - t0;
            if k == 10 || k % 1000 == 500 { l.set_tax((k / 1000 + me) % 8); }
            if k % 1000 == 900 { l.set_rations((k / 1000 + me) % 4); }
            if k == next_build {
                if let Some(tool) = builds.next() {
                    l.set_tool(tool);
                    let spot = (6..30).flat_map(|r| (-r..=r).flat_map(move |d| [(kx + d, ky - r), (kx + d, ky + r), (kx - r, ky + d), (kx + r, ky + d)]))
                        .find(|&(x, y)| l.hover(tool, x, y).ok);
                    if let Some((x, y)) = spot { l.click(tool, x, y); }
                    l.clear_preview();
                    l.set_tool(0);
                    next_build += 120;
                }
            }
            if k >= 1000 && k % 150 == 0 { l.game_action(1007, 1, 70 + (k / 150) % 3); } // Arab archer / slave / slinger
            // David listens to both of them, each on his own computer
            if custom && shc_sim::ai::strategy::revision(l.mem_ref(), 3) == 4 {
                use shc_sim::{ai::scout::truce, ext::WORD};
                match k - me * 7 {
                    600 => { let v = crate::lindschied::view(l.mem_ref(), 3, me); assert!(v.price > 0, "{v:?}"); l.game_action4(WORD, 3, 0, v.price); }
                    700 => { l.game_action4(WORD, 3, 1, 3 - me); l.game_action4(WORD, 3, 2, 0); }
                    800 => assert!(truce(l.mem_ref(), 3, 1) > 0 && truce(l.mem_ref(), 3, 2) > 0, "both of them have peace"),
                    _ => {}
                }
            }
            // troop orders: box-select around the keep, then a click on a tile toward the AI's keep
            if k >= 1500 {
                let (ax, ay) = keep(&l, 3).unwrap_or((200, 200));
                let s = |w: [f32; 2]| [w[0] + 5000.0, w[1] + 5000.0];
                match k % 400 {
                    0 => l.troop_event(TroopIn::Right(true)),
                    1 => l.troop_event(TroopIn::Right(false)),
                    2 => {
                        let (a, b) = ([c[0] - 700.0, c[1] - 450.0], [c[0] + 700.0, c[1] + 450.0]);
                        l.troop_event(TroopIn::Press(a, s(a), view));
                        l.troop_event(TroopIn::Cursor(b, s(b), [false; 3]));
                    }
                    3 => l.troop_event(TroopIn::Release),
                    4 => {
                        let f = ((k / 400) % 4 + 1) as i32;
                        l.mouse = [kx + (ax - kx) * f / 5, ky + (ay - ky) * f / 5];
                        let w = [-1e6, -1e6];
                        l.troop_event(TroopIn::Cursor(w, [1.0, 1.0], [false; 3]));
                        l.troop_event(TroopIn::Press(w, [1.0, 1.0], view));
                    }
                    5 => { l.troop_event(TroopIn::Release); l.mouse = [-1, -1]; }
                    _ => {}
                }
            }
            let s = Instant::now();
            l.step();
            stepping += s.elapsed();
        }
        println!("player {me}: RunTicks {stepping:?}, waiting for the peer {waited:?}");
        // let the other peer finish and compare the last sync checks
        let t1 = Instant::now();
        while t1.elapsed() < Duration::from_secs(5) {
            l.net_ready();
            let n = l.net.as_ref().unwrap();
            if n.hashes_checked >= ticks as u64 - 2 { break; }
            std::thread::sleep(Duration::from_millis(5));
        }
        let n = l.net.as_ref().unwrap();
        assert!(n.error.is_none(), "player {me}: {:?}", n.error);
        let checked = n.hashes_checked;
        let sums = shc_sim::mp::sync_check(l.mem()).unwrap();
        // each of them keeps the match with David on his own computer, and nobody's name is in it
        if ticks >= 4_800 && crate::custom_lords::in_game(3).is_some_and(|c| c.name == crate::lindschied::NAME) {
            crate::skirmish::set_test_profile(std::env::temp_dir().join(format!("shc-lan-kept-{me}-{}", std::process::id())));
            crate::matches::keep(&mut l, true);
            crate::matches::tests::same_match(&crate::matches::list().pop().expect("kept"), &l, &["Wilhelmine"]);
            // and what he learned from it, once this player is beaten; the match itself never saw it
            assert_eq!((l.mem_ref().u8(shc_sim::ext::WATCH + 3), shc_sim::ai::scout::habits(l.mem_ref(), 3)), (0, Default::default()));
            let mut session = l.learning.take().expect("still learning");
            l.mem().set_i32(shc_sim::game::player(me as u32) + 0x2244, 2);
            assert!(!session.step(l.mem()));
            assert_eq!(crate::opponent::progress().0, 1);
            let _ = std::fs::remove_dir_all(crate::skirmish::saves_dir().parent().unwrap());
        }
        if custom && ticks >= 1600 && shc_sim::ai::strategy::revision(l.mem_ref(), 3) >= 2 {
            let plan = shc_sim::ai::scout::plan(l.mem_ref(), 3);
            eprintln!("peer {me}: custom lord plan {plan}, {checked} checks");
            assert!(plan > 0, "AI must actually have run");
        }
        done.wait(); // neither peer drops its connection before both are through
        (me, l.tick(), checked, sums)
    }

    /// Step 5 of the LAN task: two sims in one process, connected through the real net code on localhost (host +
    /// client), players 1 and 2 human, 3 = Rat; scripted orders on both sides; the original's sync sums compared every
    /// tick. SHC_MP_TICKS = ticks (default 10,000).
    #[cfg(feature = "live")]
    #[test]
    fn lockstep_two_peers() {
        if !crate::skirmish::maps_dir().join("Crater Lake.map").exists() { return; }
        let ticks: i32 = std::env::var("SHC_MP_TICKS").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000);
        let mut host = Net::test_host();
        let addr = SocketAddr::from(([127, 0, 0, 1], host.port()));
        let join = std::thread::spawn(move || Net::join(addr, "Gast").expect("join"));
        let t0 = Instant::now();
        while host.lobby.humans.len() < 2 && t0.elapsed() < Duration::from_secs(5) { host.poll(); std::thread::sleep(Duration::from_millis(2)); }
        let mut client = join.join().unwrap();
        let mut l = host.lobby.clone();
        l.ais = vec![(0, 0)];
        host.set_lobby(l);
        let (lobby, seed, delay) = host.start(1792400000, DELAY);
        while client.started.is_none() && t0.elapsed() < Duration::from_secs(10) { client.poll(); std::thread::sleep(Duration::from_millis(2)); }
        let (cl, cs, cd) = client.started.clone().expect("client got Start");
        assert_eq!((&cl, cs, cd), (&lobby, seed, delay));
        let start = Instant::now();
        let done = Arc::new(std::sync::Barrier::new(2));
        let d2 = done.clone();
        let a = std::thread::spawn(move || peer(host, lobby, seed, delay, ticks, done));
        let b = std::thread::spawn(move || peer(client, cl, cs, cd, ticks, d2));
        let (a, b) = (a.join().expect("host peer"), b.join().expect("client peer"));
        println!("{ticks} ticks in {:?}: host {:?}, client {:?}", start.elapsed(), (a.0, a.1, a.2), (b.0, b.1, b.2));
        assert_eq!(a.3, b.3, "final sync sums differ");
        assert!(a.2 >= ticks as u64 - 2 && b.2 >= ticks as u64 - 2, "sync checks compared: {} / {}", a.2, b.2);
    }

    /// A user map in a LAN game: a client whose Have says it lacks the lobby's map gets the file from the host
    /// (Msg::MapFile), and map_share::receive keeps it where `find` (the game start's lookup) finds it.
    #[cfg(feature = "live")]
    #[test]
    fn custom_map_lan() {
        let Ok(bytes) = std::fs::read(crate::skirmish::maps_dir().join("Crater Lake.map")) else { return };
        let dir = std::env::temp_dir().join(format!("shc-lan-map-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::skirmish::set_test_profile(dir.clone());
        let mine = crate::map_share::receive("Shared Isle.map", 0, &bytes).unwrap(); // the host's user map
        let (name, sum) = crate::map_share::to_wire(&mine);
        assert_eq!((name.as_str(), sum), ("Shared Isle.map", crate::map_share::checksum(&bytes)));
        let mut h = Net::test_host();
        let mut l = h.lobby.clone();
        (l.map, l.map_sum) = (name.clone(), sum);
        h.set_lobby(l);
        let mut s = TcpStream::connect(("127.0.0.1", h.port())).unwrap();
        s.write_all(&Msg::Hello { name: "Gast".into(), version: VERSION, listen: 1, join: Join::Play, tick: 0, through: 0, coa: String::new() }.encode()).unwrap();
        let t0 = Instant::now();
        while h.lobby.humans.len() < 2 && t0.elapsed() < Duration::from_secs(5) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
        s.write_all(&Msg::Have { from: 2, missing: vec![format!("{}{name}", crate::map_share::MISSING)] }.encode()).unwrap();
        // the fake client reads frames on its own thread (the host's write waits for it) until the map comes
        let reader = std::thread::spawn(move || {
            let mut len = [0u8; 4];
            while s.read_exact(&mut len).is_ok() {
                let mut f = vec![0u8; u32::from_le_bytes(len) as usize];
                if s.read_exact(&mut f).is_err() { break; }
                if let Some(Msg::MapFile { name, sum, bytes }) = Msg::decode(&f) { return Some((name, sum, bytes)); }
            }
            None
        });
        while !reader.is_finished() && t0.elapsed() < Duration::from_secs(10) { h.poll(); std::thread::sleep(Duration::from_millis(2)); }
        let (n, s2, b) = reader.join().unwrap().expect("no MapFile from the host");
        assert_eq!((n.as_str(), s2, b.len()), ("Shared Isle.map", sum, bytes.len()));
        assert_eq!(h.lobby.humans[1].missing.len(), 1, "Start waits for it");
        // the client side: a machine without the map keeps what came
        std::fs::remove_file(&mine).unwrap();
        crate::map_share::forget();
        assert!(crate::map_share::find(&n, s2).is_none());
        let kept = crate::map_share::receive(&n, s2, &b).unwrap();
        assert_eq!(crate::map_share::find(&n, s2), Some(kept));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A custom lord in a LAN game: a lord the client lacks shows in its Have and blocks the host's Start (the
    /// lobby's `missing`); once only lords both have are in, the game starts with the custom lord registered as DE
    /// does (player 3 = after the 2 humans, lord slot 3 + 0x1d) and both peers stay in sync. SHC_MP_TICKS (2,000).
    #[cfg(feature = "live")]
    #[test]
    fn custom_lord_lan() {
        check_lord_lan(false);
    }

    #[cfg(feature = "live")]
    #[test]
    #[ignore = "two loopback peers, installed map and strategy-enabled custom AI"]
    fn strategy_lord_lan() {
        check_lord_lan(true);
    }

    #[cfg(feature = "live")]
    fn check_lord_lan(strategy: bool) {
        if !crate::skirmish::maps_dir().join("Crater Lake.map").exists() { return; }
        use crate::{custom_lords::BASE, lord_share};
        let ticks: i32 = std::env::var("SHC_MP_TICKS").ok().and_then(|v| v.parse().ok()).unwrap_or(if strategy { 4_900 } else { 2_000 });
        let (name, guest) = (if strategy { crate::lindschied::NAME } else { "Test Lord" }, "Wilhelmine Tatz");
        // a player folder with "Test Lord": Frederick's config, flat field names, his castles by fallback
        let dir = std::env::temp_dir().join(format!("shc-lan-lord-{strategy}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("CustomLords").join(name)).unwrap();
        let row: Vec<&str> = include_str!("../../re/data/ai_lords.tsv").lines().find(|l| l.starts_with("10\t")).unwrap().split('\t').skip(1).collect();
        let names = include_str!("../../re/data/aic_fields.tsv").lines().skip(1).map(|l| l.split('\t').nth(3).unwrap());
        let body: Vec<String> = names.zip(&row).take(280).map(|(n, v)| format!("\"{n}\":{v}")).collect();
        let text = if strategy {
            include_str!("../../re/lindschied/Lord David von Lindschied.lordjson").to_owned()
        } else { format!("{{\"lord\":{{{}}}}}", body.join(",")) };
        std::fs::write(dir.join("CustomLords").join(name).join(format!("{name}.lordjson")), text).unwrap();
        crate::skirmish::set_test_profile(dir.clone());
        assert_eq!(crate::custom_lords::rescan(), 1);
        let mut host = Net::test_host();
        let addr = SocketAddr::from(([127, 0, 0, 1], host.port()));
        let join = std::thread::spawn(move || Net::join(addr, guest).expect("join"));
        let t0 = Instant::now();
        while host.lobby.humans.len() < 2 && t0.elapsed() < Duration::from_secs(5) { host.poll(); std::thread::sleep(Duration::from_millis(2)); }
        let mut client = join.join().unwrap();
        let (ais, customs) = lord_share::to_wire(&[(BASE, 0)]);
        assert_eq!((ais.clone(), customs.len(), customs[0].0.as_str()), (vec![(BASE, 0)], 1, name));
        // a lord nobody has, next to Test Lord: the client reports it, the lobby marks it
        let wait = |host: &mut Net, client: &mut Net, want: Vec<String>| {
            let t = Instant::now();
            while (host.lobby.humans[1].missing != want || client.lobby.humans[1].missing != want) && t.elapsed() < Duration::from_secs(5) {
                host.poll(); client.poll(); std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!((&host.lobby.humans[1].missing, &client.lobby.humans[1].missing), (&want, &want), "host and client see who lacks what");
        };
        let mut l = host.lobby.clone();
        (l.ais, l.customs) = (vec![(BASE, 0), (BASE + 1, 0)], vec![customs[0].clone(), ("Ghost".into(), 7)]);
        host.set_lobby(l);
        wait(&mut host, &mut client, vec!["Ghost".into()]);
        assert!(game(&host.lobby, 1, 1).is_err_and(|e| e.contains("Ghost")), "no start with a lord missing here");
        let mut l = host.lobby.clone();
        (l.ais, l.customs) = (ais, customs);
        host.set_lobby(l);
        wait(&mut host, &mut client, vec![]);
        let (lobby, seed, delay) = host.start(1792400000, DELAY);
        while client.started.is_none() && t0.elapsed() < Duration::from_secs(10) { client.poll(); std::thread::sleep(Duration::from_millis(2)); }
        let (cl, cs, cd) = client.started.clone().expect("client got Start");
        let m = game(&lobby, 1, seed).expect("custom lord game");
        if strategy { assert_eq!(shc_sim::ai::strategy::revision(&m, 3), 4); }
        assert_eq!((m.i32(0x188571c34 + 3 * 4), m.i32(shc_sim::ai::F + (3 + 0x1d) * 0x5e4)), (3 + 0x1d, 9), "the AI is the custom lord, Frederick's config");
        assert_eq!(crate::custom_lords::in_game(3).map(|c| c.name), Some(name.into()));
        let done = Arc::new(std::sync::Barrier::new(2));
        let d2 = done.clone();
        let (da, db) = (dir.clone(), dir.clone()); // the player folder is per thread in tests
        let a = std::thread::spawn(move || { crate::skirmish::set_test_profile(da); peer(host, lobby, seed, delay, ticks, done) });
        let b = std::thread::spawn(move || { crate::skirmish::set_test_profile(db); peer(client, cl, cs, cd, ticks, d2) });
        let (a, b) = (a.join().expect("host peer"), b.join().expect("client peer"));
        assert_eq!(a.3, b.3, "final sync sums differ");
        assert!(a.2 >= ticks as u64 - 2 && b.2 >= ticks as u64 - 2, "sync checks compared: {} / {}", a.2, b.2);
        crate::custom_lords::set_in_game(3, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
