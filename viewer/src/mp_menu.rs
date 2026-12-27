//! The LAN multiplayer front end, a child module of menu.rs (like trail_menu.rs): the LAN screen (Host a game / the
//! games found on the network / Back) and the multiplayer lobby, which is the skirmish lobby itself (the original
//! shares FRONT_Multiplayer between both) with the humans of the `lan::Net` session in the player rows. The host edits
//! map, AI lords, teams and options; clients follow the host's lobby and wait for Play. Network: crate::lan.
#![cfg_attr(not(feature = "live"), allow(dead_code))] // without the sim only the menu side builds
use super::*;
use crate::lan;
use std::time::{Duration, Instant};

/// The LAN screen (the lobby is `Screen::Lobby` with `Menu.mp.net` set).
#[derive(Clone, Copy, PartialEq)]
pub enum T { Lan }

/// LAN clicks (menu.rs `Act::Mp`).
#[derive(Clone, Copy, PartialEq)]
pub enum A { Open, Host, Join(usize), Type, JoinAddr, Paste, Invite }

/// A started LAN game for main.rs (`Go::Lan`): the session, the lobby as started, the host's seed and the input delay
/// (whether this peer gets the game state from the host / loads a save: `Net.state` / `Net.save`).
pub struct Started { pub net: lan::Net, pub lobby: lan::Lobby, pub seed: i32, pub delay: i32 }

/// The menu's LAN state: the games found (a background query every 2 s on the LAN screen), the session once hosting
/// or joined, and (host) the lobby last sent.
#[derive(Default)]
pub struct Mp {
    pub net: Option<lan::Net>,
    found: Vec<lan::Found>,
    scan: Option<(std::sync::mpsc::Receiver<Vec<lan::Found>>, Instant)>,
    scanned: bool,
    pushed: Option<lan::Lobby>,
    /// Host: the saved game the lobby loads (the MPLoad button).
    save: Option<PathBuf>,
    /// The LAN screen's "join by address" field: its text, and whether keys go into it.
    addr: String,
    pub(super) typing: bool,
    /// Host picking a saved game: the lobby to return to (screen, map list, its infos, scroll).
    back: Option<(Lobby, Vec<PathBuf>, Vec<skirmish::MapInfo>, usize)>,
    /// The loaded save's human players (`lan::save_humans`).
    save_slots: Vec<i32>,
    /// Looking for the game behind an invite code (online.rs).
    finding: Option<std::sync::mpsc::Receiver<Result<(lan::Found, crate::online::Line), String>>>,
    /// Host: the invite code is in the clipboard.
    copied: bool,
    /// The host sends the match (lan.rs `GETTING`).
    getting: bool,
}

/// The player's name for the lobby: Options > Player Settings, else the Mac user.
fn player_name() -> String { super::coa::player_name() }

/// The skirmish lobby's view of a LAN lobby (map path, AIs, options; your team = the host's).
fn to_skirmish(l: &lan::Lobby, seed: i32) -> Lobby {
    let map = crate::map_share::find(&l.map, l.map_sum).unwrap_or_else(|| skirmish::maps_dir().join(&l.map));
    Lobby { map: map.clone(), team: l.humans.first().map_or(0, |h| h.team), ais: crate::lord_share::from_wire(&l.ais, &l.customs), fairness: l.fairness,
        keeps: l.keeps, goods: l.goods, outposts: l.outposts, seed, hill: l.hill, extended: l.extended, competitive: l.competitive, ..Lobby::new(map) }
}

impl Menu {
    /// Rows of the humans for the lobby's player list in a LAN game: (kind, name), yours marked; None = single player.
    pub(super) fn mp_rows(&self, _ui: &Ui) -> Option<Vec<(String, String)>> {
        let n = self.mp.net.as_ref()?;
        Some(n.lobby.humans.iter().enumerate().map(|(k, h)| {
            let kind = if k == 0 { "Host".to_string() } else { "Player".to_string() };
            let me = if k as i32 + 1 == n.me { crate::lang::trf("{} (you)", &[&h.name]) } else { h.name.clone() };
            (kind, me)
        }).collect())
    }

    /// Humans in the lobby (1 in single player).
    pub(super) fn mp_humans(&self) -> usize { self.mp.net.as_ref().map_or(1, |n| n.lobby.humans.len()) }

    /// Only the host may press Play in a LAN lobby, and only with somebody to play against.
    pub(super) fn mp_can_start(&self) -> bool { self.mp.net.as_ref().is_none_or(|n| n.is_host() && n.lobby.humans.iter().all(|h| h.missing.is_empty())) }

    /// LAN lobby: who lacks which custom lord ("Ann needs Lord X"), None = everyone has them.
    pub(super) fn mp_missing_lords(&self) -> Option<String> {
        let n = self.mp.net.as_ref()?;
        let who: Vec<String> = n.lobby.humans.iter().filter(|h| !h.missing.is_empty()).map(|h| format!("{} needs {}", h.name, h.missing.join(", "))).collect();
        (!who.is_empty()).then(|| format!("{}: import the lord's zip there, or remove him.", who.join("; ")))
    }

    /// The skirmish list's lobby (as Act::Skirmish opens it) on `map` (None: Crater Lake, else the first).
    fn mp_open_lobby(&mut self, map: Option<&str>) {
        let path = map.filter(|name| std::path::Path::new(name).file_name().is_some_and(|f| f == *name))
            .map(|name| skirmish::maps_dir().join(name)).unwrap_or_default();
        let mut l = Lobby::new(path);
        l.ais.clear(); // a LAN game starts with just the humans
        if map.is_none() { l = l.with_mods(); } // the host's; a client gets them from him
        self.open_lobby(l);
    }

    /// Clicks that LAN games handle before menu.rs: the LAN screen, Play / Back in a LAN lobby, and a client's edits
    /// (the host owns the lobby). None = not ours.
    pub(super) fn mp_click_first(&mut self, a: Act) -> Option<Option<Go>> {
        if let Act::Mp(a) = a {
            return Some(self.mp_click(a));
        }
        self.mp.net.as_ref()?;
        // the host picks a saved game for the lobby (the MPLoad button → the Load screen → back with it)
        if let (Screen::Load, Some(_)) = (&self.screen, &self.mp.back) {
            match a {
                Act::Pick(i) => {
                    let f = self.files[i].clone();
                    #[cfg(feature = "live")]
                    let humans = std::fs::read(&f).map_err(|e| e.to_string()).and_then(|b| lan::save_humans(&b));
                    #[cfg(not(feature = "live"))] // no sim, no LAN game (lan_start is live-only)
                    let humans: Result<Vec<i32>, String> = Err("needs the live build".into());
                    let need = self.mp.net.as_ref().map_or(1, |n| n.lobby.humans.len());
                    match humans {
                        Ok(h) if h.len() >= need => {
                            self.mp_back();
                            (self.mp.save, self.mp.save_slots) = (Some(f.clone()), h);
                            self.error = Some(format!("Loads {} (players: humans in the save's order)", f.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned())));
                        }
                        Ok(h) => self.error = Some(format!("That save has {} human players, the lobby {need}", h.len())),
                        Err(e) => self.error = Some(format!("Can't load: {e}")),
                    }
                    return Some(None);
                }
                Act::Back => { self.mp_back(); return Some(None); }
                _ => return None,
            }
        }
        let net = self.mp.net.as_mut()?;
        if !matches!(self.screen, Screen::Lobby(_)) { return None; }
        match a {
            Act::Start if net.is_host() => {
                let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_secs() as i32);
                self.mp_push();
                let net = self.mp.net.as_mut().unwrap();
                let (lobby, seed, delay) = net.start(seed, lan::DELAY);
                let net = self.mp.net.take().unwrap();
                let mut net = net;
                net.save = self.mp.save.clone();
                Some(Some(Go::Lan(Box::new(Started { net, lobby, seed, delay }))))
            }
            Act::Back | Act::Quit => None,
            Act::LoadList if net.is_host() => {
                if let Screen::Lobby(l) = &self.screen { self.mp.back = Some((l.clone(), self.files.clone(), self.infos.clone(), self.scroll)); }
                let _ = crate::saves::files(); // (resets the Load screen's shown preview)
                self.open(Screen::Load, Self::mp_saves(&skirmish::saves_dir()));
                Some(None)
            }
            Act::LoadList => Some(None),
            Act::TeamsOpen | Act::TeamsClose => None, // a client looks, the host seats
            // Browsing is local. Only the host can pick a map or change the game rules.
            Act::Lobby(lobby::A::ModsOpen | lobby::A::ModsClose | lobby::A::Search | lobby::A::ClearSearch
                | lobby::A::Sort(_) | lobby::A::Filter(_) | lobby::A::Choose(..) | lobby::A::Fits | lobby::A::Reset
                | lobby::A::Scroll(_) | lobby::A::Thumb) => None,
            _ if !net.is_host() => Some(None),
            _ => None,
        }
    }

    fn mp_click(&mut self, a: A) -> Option<Go> {
        match a {
            A::Open => {
                *self = Menu { screen: Screen::Mp(T::Lan), ..Self::main() };
                self.mp_scan();
            }
            A::Host => match lan::Net::host(&player_name(), 0) {
                Ok(net) => {
                    self.mp = Mp { net: Some(net), ..Default::default() };
                    self.mp_open_lobby(None);
                }
                Err(e) => self.error = Some(format!("Can't host: {e}")),
            },
            A::Join(i) => if let Some(f) = self.mp.found.get(i).cloned() { return self.mp_join_found(f, None); },
            A::Paste => match crate::ux::clipboard().as_deref().and_then(crate::online::code_in) {
                Some(code) => { self.mp.addr = code; return self.mp_click(A::JoinAddr); }
                None => self.error = Some("There is no invite code in the clipboard. Copy the one your friend sent you.".into()),
            },
            A::Invite => self.mp_invite(),
            A::Type => self.mp.typing = true,
            A::JoinAddr if crate::online::code_in(&self.mp.addr).is_some() => {
                let code = crate::online::code_in(&self.mp.addr).unwrap();
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || { let _ = tx.send(crate::online::find(&code)); });
                (self.mp.finding, self.mp.typing) = (Some(rx), false);
            }
            A::JoinAddr => match lan::parse_addr(&self.mp.addr) {
                Some(a) => { let s = self.mp.addr.clone(); return self.mp_join(a, lan::Join::Play, &s, None); }
                None => self.error = Some(format!("Not an address: {:?} (e.g. 192.168.1.20 or 192.168.1.20:47778)", self.mp.addr)),
            },
        }
        None
    }

    /// Join a game found on the network or by its code: a running one as the player whose name we have, else to watch.
    fn mp_join_found(&mut self, f: lan::Found, line: Option<crate::online::Line>) -> Option<Go> {
        let me = player_name();
        let join = match f.lost.iter().find(|(_, n)| *n == me) {
            Some(&(p, _)) => lan::Join::Rejoin(p),
            None if f.running => lan::Join::Spectate,
            None => lan::Join::Play,
        };
        self.mp_join(f.addr, join, &f.name, line)
    }

    /// Join the game at `addr`: a lobby opens (new player), or the running game starts at once (spectator / back in).
    /// `line`: what leads there over the internet.
    fn mp_join(&mut self, addr: std::net::SocketAddr, join: lan::Join, what: &str, line: Option<crate::online::Line>) -> Option<Go> {
        match lan::Net::join_as(addr, &player_name(), join, 0, 0) {
            Ok(mut net) => {
                if let Some(line) = line { net.online = lan::Online::On(line); }
                if let Some((lobby, seed, delay)) = net.started.clone() {
                    return Some(Go::Lan(Box::new(Started { net, lobby, seed, delay })));
                }
                let (map, coop) = (net.lobby.map.clone(), net.lobby.coop);
                self.mp = Mp { net: Some(net), ..Default::default() };
                match coop { // a co-op trail game: its co-op lobby (trail_menu.rs)
                    Some((t, k, _)) => self.screen = Screen::Trail(super::trail_menu::T::Map(20 + t, k + 1)),
                    None => self.mp_open_lobby(Some(&map)),
                }
            }
            Err(e) => self.error = Some(format!("Can't join {what}: {e}")),
        }
        None
    }

    /// Invite friends: go online; once the code is there it is copied (`mp_invite_poll`), a click then copies it again.
    fn mp_invite(&mut self) {
        self.mp.copied = false;
        if let Some(net) = &mut self.mp.net { net.invite(); }
    }

    /// The Invite button of both lobbies: its text; None = not the host, no button.
    pub(super) fn mp_invite_label(&self) -> Option<&'static str> {
        let net = self.mp.net.as_ref().filter(|n| n.is_host())?;
        Some(match net.online {
            lan::Online::Going(_) => "Going online...",
            lan::Online::On(_) if self.mp.copied => "Code copied: send it",
            _ => "Invite friends",
        })
    }

    /// Host, every frame in a lobby: the new code into the clipboard, or why there is none.
    pub(super) fn mp_invite_poll(&mut self) {
        let Some(net) = &mut self.mp.net else { return };
        match &net.online {
            lan::Online::On(line) if net.is_host() && !self.mp.copied => { crate::ux::copy(&line.code()); self.mp.copied = true; }
            lan::Online::Failed(why) => { self.error = Some(why.clone()); net.online = lan::Online::Off; }
            _ => {}
        }
    }

    /// The host is sending the match (lan.rs `lan_start`): this screen says so until it is here; Back gives up.
    pub fn mp_getting(&mut self) { *self = Menu { screen: Screen::Mp(T::Lan), mp: Mp { getting: true, ..Default::default() }, ..Self::main() }; }
    pub fn mp_gets(&self) -> bool { self.mp.getting && matches!(self.screen, Screen::Mp(T::Lan)) }
    pub fn mp_got(&mut self) { self.mp.getting = false; }

    pub fn on_mp(&self) -> bool { matches!(self.screen, Screen::Mp(T::Lan)) }

    /// Cmd+V on the multiplayer screen: a code joins at once, other text goes into the address field.
    pub fn mp_paste(&mut self) -> Option<Go> {
        if self.mp.getting { return None; }
        let text = crate::ux::clipboard()?;
        if crate::online::code_in(&text).is_some() { return self.mp_click(A::Paste); }
        self.mp.addr = text.trim().chars().filter(|c| c.is_ascii_alphanumeric() || ".:-".contains(*c)).take(64).collect();
        self.mp.typing = true;
        None
    }

    /// Keys go into the address field (menu.rs `capturing` / `key`).
    pub(super) fn mp_typing(&self) -> bool { self.mp.typing && matches!(self.screen, Screen::Mp(T::Lan)) }

    /// A key (keys.rs Unity name) in the address field: digits, '.', ':', letters and '-' for host names, Backspace,
    /// Return joins.
    pub(super) fn mp_key(&mut self, k: &str) -> Option<Go> {
        let (code, shift) = (k.split(',').next().unwrap_or(""), k.contains("shift"));
        let c = match code {
            "Backspace" | "Delete" => { self.mp.addr.pop(); return None }
            "Return" | "KeypadEnter" => { self.mp.typing = false; return self.mp_click(A::JoinAddr) }
            "Period" | "KeypadPeriod" if shift => ':',
            "Semicolon" => ':', // ":" with or without Shift (layouts differ); ";" never occurs in an address
            "Period" | "KeypadPeriod" => '.',
            "Minus" => '-',
            _ => match code.strip_prefix("Alpha").or(code.strip_prefix("Keypad")).and_then(|d| d.parse::<u8>().ok()) {
                Some(d) if d < 10 => (b'0' + d) as char,
                _ if code.len() == 1 && code.as_bytes()[0].is_ascii_alphabetic() => code.to_ascii_lowercase().chars().next().unwrap(),
                _ => return None,
            },
        };
        if self.mp.addr.len() < 64 { self.mp.addr.push(c); }
        None
    }

        /// The LAN lobby's Load list: the multiplayer saves (.msv, as the original keeps them apart from .sav; a LAN game
    /// saves as .msv, live.rs) in `dir`, newest first.
    fn mp_saves(dir: &std::path::Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("msv"))).collect();
        let t = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        v.sort_by_key(|p| std::cmp::Reverse(t(p)));
        v
    }

    /// Back from the Load screen to the LAN lobby as it was.
    fn mp_back(&mut self) {
        if let Some((l, files, infos, scroll)) = self.mp.back.take() {
            let (net, copied) = (self.mp.net.take(), self.mp.copied);
            self.open(Screen::Lobby(l), files);
            (self.mp.net, self.mp.copied, self.infos, self.scroll) = (net, copied, infos, scroll);
        }
    }

    /// Ask the network for games in the background (answers within 0.4 s).
    fn mp_scan(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || { let _ = tx.send(lan::discover(Duration::from_millis(400))); });
        self.mp.scan = Some((rx, Instant::now()));
    }

    /// Host: the lobby screen's state to the clients when it changed.
    fn mp_push(&mut self) {
        let (Some(net), Screen::Lobby(l)) = (self.mp.net.as_mut(), &mut self.screen) else { return };
        if !net.is_host() { return; }
        // a player who left can leave a team of one, or everyone else in one team
        let mut t = teams(Some(net), l);
        normalize(&mut t);
        set_teams(Some(net), l, &t);
        let speed = if l.competitive { skirmish::COMPETITIVE_SPEED } else { skirmish::Settings::load().game_speed() as i32 };
        let mut humans = net.lobby.humans.clone();
        if let Some(h) = humans.first_mut() { h.team = l.team; }
        let (map, map_sum) = crate::map_share::to_wire(&l.map);
        let ais: Vec<(usize, i32)> = l.ais.iter().take(8usize.saturating_sub(humans.len())).copied().collect();
        let (ais, customs) = crate::lord_share::to_wire(&ais);
        let new = lan::Lobby { map, map_sum, humans, ais, keeps: l.keeps, customs, fairness: l.fairness, goods: l.goods, outposts: l.outposts, speed, coop: net.lobby.coop,
            slots: self.mp.save_slots.iter().copied().take(net.lobby.humans.len()).collect(), spectators: net.lobby.spectators.clone(),
            loaded: self.mp.save.is_some(), hill: l.hill, extended: l.extended, competitive: l.competitive };
        if self.mp.pushed.as_ref() != Some(&new) || new != net.lobby {
            net.set_lobby(new.clone());
            self.mp.pushed = Some(new);
        }
    }

    /// Every frame (main.rs): the LAN screen's game list, the lobby session (players joining / leaving, the host's
    /// edits to the clients, the clients following them), a client's game start. Some(Go::Lan) = start it.
    pub fn mp_poll(&mut self) -> Option<Go> {
        if matches!(self.screen, Screen::Trail(_)) { return self.trail_poll(); } // the co-op trail lobby (trail_menu.rs)
        if let Screen::Mp(T::Lan) = self.screen {
            if let Some((rx, t0)) = &self.mp.scan {
                if let Ok(v) = rx.try_recv() { (self.mp.found, self.mp.scanned) = (v, true); }
                if t0.elapsed() > Duration::from_secs(2) { self.mp_scan(); }
            }
            let r = self.mp.finding.as_ref()?.try_recv().ok()?;
            self.mp.finding = None;
            return match r {
                Ok((f, line)) => self.mp_join_found(f, Some(line)),
                Err(e) => { self.error = Some(e); None }
            };
        }
        self.mp.net.as_ref()?;
        self.mp_invite_poll();
        // on every screen (the host picking a save, a lord's page): else a player joining meanwhile gets no answer
        self.mp_push();
        let net = self.mp.net.as_mut().unwrap();
        let before = net.lobby.humans.len();
        net.poll();
        if net.lobby.humans.len() != before { self.team_pick = None; } // the members moved up or down
        if let Some(e) = net.error.clone() {
            *self = Menu { screen: Screen::Mp(T::Lan), error: Some(e), ..Self::main() };
            self.mp_scan();
            return None;
        }
        if net.is_host() {
            // A join or departure during poll can renumber the rows, even while the host is on a subpage.
            match &mut self.screen {
                Screen::Lobby(l) => l.keeps = net.lobby.keeps,
                Screen::Lord(p) => p.lobby.keeps = net.lobby.keeps,
                Screen::Load => if let Some((l, ..)) = &mut self.mp.back { l.keeps = net.lobby.keeps; },
                _ => {}
            }
            return None;
        }
        if let Some((lobby, seed, delay)) = net.started.clone() {
            let net = self.mp.net.take().unwrap();
            return Some(Go::Lan(Box::new(Started { net, lobby, seed, delay })));
        }
        // a client mirrors the host's lobby (the map list follows its map)
        let want = to_skirmish(&net.lobby, 0);
        if let Screen::Lobby(l) = &mut self.screen {
            let new_map = l.map != want.map;
            l.keeps = want.keeps;
            (l.map, l.team, l.ais, l.fairness, l.goods, l.outposts, l.hill, l.extended, l.competitive) = (want.map.clone(), want.team, want.ais.clone(), want.fairness, want.goods, want.outposts, want.hill, want.extended, want.competitive);
            if new_map {
                if !self.files.contains(&want.map) {
                    self.reset_maps();
                    self.lobby_rebuild(None, &want.map);
                }
                if let Some(i) = self.files.iter().position(|f| *f == want.map) {
                    self.select(i);
                    self.scroll = i.saturating_sub(LIST_ROWS / 2).min(self.files.len().saturating_sub(LIST_ROWS)); // its row in view
                }
            }
        }
        None
    }

    /// The LAN screen (1920×1080 grid, like Load Game): Host, the games found, Back.
    pub(super) fn mp_draw(&mut self, ui: &mut Ui, out: &mut Vec<HudTri>, _t: T, cursor: [f32; 2]) {
        self.panel(ui, out, 460.0, 120.0, 1000.0, 860.0);
        self.text(ui, out, "Multiplayer", 960.0, 200.0, 56.0, 0.5, GOLD);
        if self.mp.getting || self.mp.finding.is_some() {
            let s = if self.mp.getting { "Getting the match from the host. This can take a minute." } else { "Connecting to your friend's game..." };
            self.text(ui, out, s, 960.0, 520.0, 34.0, 0.5, CREAM);
            self.button(ui, out, "Back", 840.0, 890.0, 240.0, 60.0, Act::Back, cursor);
            return;
        }
        self.button(ui, out, "Host a game", 490.0, 250.0, 460.0, 64.0, Act::Mp(A::Host), cursor);
        self.button(ui, out, "Paste invite code", 970.0, 250.0, 460.0, 64.0, Act::Mp(A::Paste), cursor);
        self.text(ui, out, "Games on your network", 960.0, 380.0, 34.0, 0.5, GOLD);
        let found = self.mp.found.clone();
        if found.is_empty() {
            let s = if self.mp.scanned { "No games found yet. Ask the other player to host." } else { "Searching the network..." };
            self.text(ui, out, s, 960.0, 460.0, 28.0, 0.5, DIM);
        }
        let me = player_name();
        for (i, f) in found.iter().enumerate().take(5) {
            let what = match f.lost.iter().find(|(_, n)| *n == me) {
                Some(_) => "rejoin".to_string(),
                None if f.running => "watch".to_string(),
                None => format!("{} players", f.players),
            };
            // the game mode (ours; an older host's answer doesn't say)
            let mode = f.hill.map_or(String::new(), |h| format!(" - {}", crate::koth::mode_name(h)));
            let label = format!("{} - {}{mode} ({what}) - {}", f.name, f.map, f.addr.ip());
            self.button(ui, out, &label, 490.0, 420.0 + 72.0 * i as f32, 940.0, 60.0, Act::Mp(A::Join(i)), cursor);
        }
        // join by address (another network segment, or the broadcast is blocked)
        self.text(ui, out, "Or join by address or invite code", 960.0, 790.0, 28.0, 0.5, GOLD);
        let blink = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() / 500) % 2 == 0;
        let caret = if self.mp.typing && blink { "|" } else { "" };
        let field = if self.mp.addr.is_empty() && !self.mp.typing { "click, type e.g. 192.168.1.20".to_string() } else { format!("{}{caret}", self.mp.addr) };
        let p = self.r(560.0, 810.0, 560.0, 56.0); // a text box, not a button
        widget(out, |o| Ui::text_field(o, p, self.mp.typing || Self::inside(p, cursor), self.s));
        self.text(ui, out, &field, 840.0, 847.0, if field.len() > 40 { 16.0 } else { 26.0 }, 0.5, CREAM); // a code: 52 characters
        self.hits.push((p, Act::Mp(A::Type)));
        self.button(ui, out, "Join", 1140.0, 810.0, 220.0, 56.0, Act::Mp(A::JoinAddr), cursor);
        self.button(ui, out, "Back", 840.0, 890.0, 240.0, 60.0, Act::Back, cursor);
    }
}

/// Two menus on localhost: one hosts (its lobby gets an AI and another map), the other finds and joins it; both poll
/// for 6 s like the UI does every frame. The client mirrors the host's lobby, nobody loses the connection, and the
/// host's Play starts the game on both (Go::Lan).
#[cfg(feature = "live")]
#[test]
fn lan_lobby_menus() {
    if !["Crater Lake.map", "A Layered Approach.map"].iter().all(|map| skirmish::maps_dir().join(map).exists()) { return; }
    let dir = std::env::temp_dir().join(format!("shc-lan-menus-{}", std::process::id())); // the host's mods are saved there
    std::fs::create_dir_all(&dir).unwrap();
    skirmish::set_test_profile(&dir);
    let mut host = Menu::main();
    host.mp_click(A::Host);
    let Some(net) = host.mp.net.as_ref() else { panic!("host: {:?}", host.error) };
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], net.port()));
    let mut client = Menu::main();
    client.mp_click(A::Open);
    client.mp.found = vec![lan::Found { addr, name: "Host".into(), map: "Crater Lake".into(), players: 1, running: false, lost: vec![], hill: Some(0) }];
    let join = std::thread::spawn(move || { client.mp_click(A::Join(0)); client });
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(500) { host.mp_poll(); std::thread::sleep(Duration::from_millis(16)); }
    let mut client = join.join().unwrap();
    assert!(client.mp.net.is_some(), "client: {:?}", client.error);
    if let Screen::Lobby(l) = &mut host.screen { l.ais.push((4, 0)); } // the host adds Saladin
    // the host picks King of the Hill, Long on the Mods page
    let act = |m: &mut Menu, a: Act| { m.hits = vec![([0.0, 0.0, 1.0, 1.0], a)]; m.click([0.5, 0.5]) };
    act(&mut host, Act::Lobby(lobby::A::ModsOpen));
    act(&mut host, Act::Lobby(lobby::A::ModePick(crate::koth::TARGETS[2])));
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(6) {
        assert!(host.mp_poll().is_none());
        assert!(client.mp_poll().is_none());
        std::thread::sleep(Duration::from_millis(16));
    }
    assert_eq!(host.error, None);
    assert_eq!(client.error, None, "client lost the host");
    let Screen::Lobby(cl) = &client.screen else { panic!("client left the lobby") };
    assert_eq!(cl.ais, vec![(4, 0)], "client mirrors the host's AI");
    assert_eq!(cl.hill, 600, "and its mode");
    // a client opens the page to read the rules, but can't pick
    act(&mut client, Act::Lobby(lobby::A::ModsOpen));
    act(&mut client, Act::Lobby(lobby::A::ModePick(0)));
    assert!(client.lst.mods && matches!(&client.screen, Screen::Lobby(l) if l.hill == 600), "client: read-only page");
    assert!(client.back().is_none() && !client.lst.mods, "Esc closes it");
    assert_eq!(client.mp_humans(), 2);
    // Two humans on a three-keep map: drag the host to the empty keep, then the guest to the first.
    let map = host.files.iter().position(|p| p.ends_with("A Layered Approach.map")).unwrap();
    act(&mut host, Act::Pick(map));
    act(&mut host, Act::DelAi(0));
    for (from, to) in [(0, 2), (1, 0)] {
        act(&mut host, Act::Keep(from));
        host.hits = vec![([0.0, 0.0, 1.0, 1.0], Act::Keep(to))];
        host.release([0.5, 0.5]);
    }
    let expected = Some([1, -10, 0, -10, -10, -10, -10, -10]);
    act(&mut host, Act::AddLord(4));
    assert!(matches!(&host.screen, Screen::Lobby(l) if l.keeps == Some([1, 2, 0, -10, -10, -10, -10, -10])));
    act(&mut host, Act::DelAi(0));
    let t0 = Instant::now();
    while !matches!(&client.screen, Screen::Lobby(l) if l.keeps == expected) {
        assert!(t0.elapsed() < Duration::from_secs(3), "client did not mirror the dragged shields");
        host.mp_poll();
        client.mp_poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    let Some(Go::Lan(h)) = host.mp_click_first(Act::Start).flatten() else { panic!("host Play") };
    let t0 = Instant::now();
    let mut started = None;
    while started.is_none() && t0.elapsed() < Duration::from_secs(3) { started = client.mp_poll(); std::thread::sleep(Duration::from_millis(16)); }
    let Some(Go::Lan(c)) = started else { panic!("client missed the start") };
    assert_eq!(h.lobby.keeps, expected);
    assert_eq!(c.lobby.keeps, expected);
    // Compare actual castle tiles against the map's default three-player order.
    let mut default = h.lobby.clone();
    default.keeps = None;
    default.humans.push(lan::Human::default());
    let tiles = |l, me, seed| {
        let game = crate::live::Live::from_mem(lan::game(l, me, seed).unwrap());
        [1, 2, 3].map(|p| game.keep_of(p))
    };
    let [Some(first), Some(_), Some(third)] = tiles(&default, 1, h.seed) else { panic!("missing default keeps") };
    for peer in [&h, &c] {
        assert_eq!(tiles(&peer.lobby, peer.net.me, peer.seed), [Some(third), Some(first), None]);
    }
}

/// The round table in a LAN lobby: every human and AI has a seat, the host allies a guest with himself or with an AI by
/// clicks or a drag, the guest's screen and the started game follow; a player who leaves dissolves his team.
#[cfg(feature = "live")]
#[test]
fn lan_teams() {
    if !skirmish::maps_dir().join("Crater Lake.map").exists() { return; }
    let act = |m: &mut Menu, a: Act| { m.hits = vec![([0.0, 0.0, 1.0, 1.0], a)]; m.click([0.5, 0.5]) };
    let mut host = Menu::main();
    host.mp = Mp { net: Some(lan::Net::test_host()), ..Default::default() };
    host.mp_open_lobby(Some("Crater Lake.map"));
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], host.mp.net.as_ref().unwrap().port()));
    let join = std::thread::spawn(move || lan::Net::join(addr, "Gast"));
    let t0 = Instant::now();
    while !join.is_finished() && t0.elapsed() < Duration::from_secs(5) { host.mp_poll(); std::thread::sleep(Duration::from_millis(5)); }
    let mut client = Menu::main();
    client.mp = Mp { net: Some(join.join().unwrap().expect("join")), ..Default::default() };
    client.mp_open_lobby(Some("Crater Lake.map"));
    let of = |m: &Menu| { let Screen::Lobby(l) = &m.screen else { panic!("left the lobby") }; teams(m.mp.net.as_ref(), l) };
    let sync = |host: &mut Menu, client: &mut Menu| {
        let t0 = Instant::now();
        loop {
            host.mp_poll();
            client.mp_poll();
            if of(host) == of(client) { return of(host); }
            assert!(t0.elapsed() < Duration::from_secs(5), "host {:?}, client {:?}", of(host), of(client));
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // host 0, guest 1, the Rat 2
    act(&mut host, Act::TeamsOpen);
    act(&mut host, Act::TeamFace(1));
    act(&mut host, Act::TeamFace(0));
    assert_eq!((of(&host), host.error.is_some()), (vec![0, 0], true), "two allies and nobody to fight: says why");
    act(&mut host, Act::AddLord(0));
    act(&mut host, Act::TeamFace(1));
    act(&mut host, Act::TeamFace(0));
    assert_eq!((sync(&mut host, &mut client), &host.error), (vec![1, 1, 0], &None), "the two humans");
    act(&mut client, Act::TeamsOpen);
    act(&mut client, Act::TeamFace(1));
    assert!(client.teams_open && client.team_pick.is_none(), "a guest looks, the host seats");
    // dragged: the guest onto the centre button, then the Rat onto the guest
    for (from, to) in [(Act::TeamFace(1), Act::TeamCancel), (Act::TeamFace(2), Act::TeamFace(1))] {
        act(&mut host, from);
        host.hits = vec![([0.0, 0.0, 1.0, 1.0], to)];
        host.release([0.5, 0.5]);
        assert!(host.team_pick.is_none(), "dropped");
    }
    act(&mut host, Act::AddLord(4));
    assert_eq!(sync(&mut host, &mut client), [0, 1, 1, 0], "guest + Rat against the host and Saladin");
    let Some(Go::Lan(g)) = host.mp_click_first(Act::Start).flatten() else { panic!("Play") };
    let m = lan::game(&g.lobby, 1, g.seed).unwrap();
    let t: Vec<i32> = (0..4u64).map(|k| m.i32(0x1837ebed0 + k * 4)).collect();
    assert!(t[1] == t[2] && t[0] != t[1] && t[3] != t[1] && t[0] != t[3], "the sim's teams {t:?}");
}

/// The guest leaves a team of two: the other member stands alone again.
#[cfg(feature = "live")]
#[test]
fn lan_team_leaver() {
    if !skirmish::maps_dir().join("Crater Lake.map").exists() { return; }
    let mut host = Menu::main();
    host.mp = Mp { net: Some(lan::Net::test_host()), ..Default::default() };
    host.mp_open_lobby(Some("Crater Lake.map"));
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], host.mp.net.as_ref().unwrap().port()));
    let join = std::thread::spawn(move || lan::Net::join(addr, "Gast"));
    let t0 = Instant::now();
    while !join.is_finished() && t0.elapsed() < Duration::from_secs(5) { host.mp_poll(); std::thread::sleep(Duration::from_millis(5)); }
    let guest = join.join().unwrap().expect("join");
    if let Screen::Lobby(l) = &mut host.screen { l.ais = vec![(0, 1), (4, 0)]; }
    host.mp.net.as_mut().unwrap().lobby.humans[1].team = 1;
    host.team_pick = Some(3);
    drop(guest);
    let t0 = Instant::now();
    while host.mp_humans() > 1 && t0.elapsed() < Duration::from_secs(5) { host.mp_poll(); std::thread::sleep(Duration::from_millis(5)); }
    host.mp_poll();
    assert!(matches!(&host.screen, Screen::Lobby(l) if l.ais == [(0, 0), (4, 0)]));
    assert!(host.mp_humans() == 1 && host.team_pick.is_none());
}

/// A LAN lobby follows its host: a player who joins while the host is off the lobby (picking a saved game) gets in
/// and shows in the host's player list; the host's map, mode and rules reach the client, whose map list scrolls to
/// the map. Test ports (lan::Net::test_host).
#[cfg(feature = "live")]
#[test]
fn lan_lobby_follows_host() {
    if !skirmish::maps_dir().join("Crater Lake.map").exists() { return; }
    let dir = std::env::temp_dir().join(format!("shc-lan-browse-{}", std::process::id())); // the host's mods are saved there
    std::fs::create_dir_all(&dir).unwrap();
    skirmish::set_test_profile(&dir);
    let act = |m: &mut Menu, a: Act| { m.hits = vec![([0.0, 0.0, 1.0, 1.0], a)]; m.click([0.5, 0.5]) };
    let mut host = Menu::main();
    host.mp = Mp { net: Some(lan::Net::test_host()), ..Default::default() };
    host.mp_open_lobby(None);
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], host.mp.net.as_ref().unwrap().port()));
    act(&mut host, Act::LoadList);
    assert!(matches!(host.screen, Screen::Load));
    let join = std::thread::spawn(move || lan::Net::join(addr, "Gast"));
    let t0 = Instant::now();
    while !join.is_finished() && t0.elapsed() < Duration::from_secs(5) { host.mp_poll(); std::thread::sleep(Duration::from_millis(5)); }
    let net = join.join().unwrap().expect("join while the host picks a save");
    act(&mut host, Act::Back);
    assert!(matches!(host.screen, Screen::Lobby(_)));
    assert_eq!(host.mp_humans(), 2, "the host sees the player");
    let mut client = Menu::main();
    let map = net.lobby.map.clone();
    client.mp = Mp { net: Some(net), ..Default::default() };
    client.mp_open_lobby(Some(&map));
    // Both sides browse locally. Even a search with no matches must not change the game.
    for menu in [&mut client, &mut host] {
        act(menu, Act::Lobby(lobby::A::Search));
        for _ in 0..10 { menu.key("Z"); }
        menu.lobby_rebuild(None, &skirmish::maps_dir().join(&map));
        assert!(menu.files.is_empty());
        assert!(matches!(&menu.screen, Screen::Lobby(l) if l.map.ends_with(&map)));
    }
    act(&mut host, Act::Lobby(lobby::A::Reset));
    host.lobby_rebuild(None, &skirmish::maps_dir().join(&map));
    // a map far down the list, King of the Hill Short, the competitive start
    let far = host.files.len() - 3;
    act(&mut host, Act::Pick(far));
    act(&mut host, Act::Lobby(lobby::A::ModePick(crate::koth::TARGETS[0])));
    act(&mut host, Act::Lobby(lobby::A::Competitive));
    let Screen::Lobby(h) = &host.screen else { unreachable!() };
    let h = h.clone();
    let same = |c: &Menu| matches!(&c.screen, Screen::Lobby(l) if (&l.map, l.hill, l.competitive) == (&h.map, h.hill, h.competitive));
    let t0 = Instant::now();
    while !same(&client) && t0.elapsed() < Duration::from_secs(5) { host.mp_poll(); client.mp_poll(); std::thread::sleep(Duration::from_millis(5)); }
    assert!(same(&client), "the client shows the host's map, mode and rules");
    act(&mut client, Act::Pick(0));
    assert!(same(&client), "only the host can select a map");
    let sel = client.files.iter().position(|f| *f == h.map);
    assert!(sel.is_some_and(|i| (client.scroll..client.scroll + LIST_ROWS).contains(&i)), "its list shows the map: row {sel:?}, scroll {}", client.scroll);
    let mut next = Menu::main();
    next.mp = Mp { net: Some(lan::Net::test_host()), ..Default::default() };
    next.mp_open_lobby(None);
    assert!(matches!(&next.screen, Screen::Lobby(l) if (l.hill, l.extended, l.competitive) == (h.hill, false, true)), "the next game he hosts starts with his mods");
}

/// The address field: typed keys (as keys.rs names them) become "127.0.0.1:port", Return joins that host's lobby.
/// The LAN lobby's Load list has only the multiplayer saves (.msv), newest first.
#[test]
fn lan_load_list_msv() {
    let dir = std::env::temp_dir().join(format!("shc-mpsaves-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["single.sav", "old.msv", "replay.shcreplay"] { std::fs::write(dir.join(f), b"x").unwrap(); }
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(dir.join("new.MSV"), b"x").unwrap();
    assert_eq!(Menu::mp_saves(&dir), vec![dir.join("new.MSV"), dir.join("old.msv")]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "live")]
#[test]
fn join_by_address() {
    let mut host = Menu::main();
    host.mp_click(A::Host);
    let port = host.mp.net.as_ref().expect("host").port();
    let mut client = Menu::main();
    client.mp_click(A::Open);
    client.mp_click(A::Type);
    assert!(client.capturing(), "keys go to the field");
    assert!(client.back().is_none() && !client.capturing() && matches!(client.screen, Screen::Mp(T::Lan)), "Esc closes the field");
    client.mp_click(A::Type);
    let mut keys: Vec<String> = "127.0.0.1".chars().map(|c| if c == '.' { "Period".into() } else { format!("Alpha{c}") }).collect();
    keys.push("Semicolon".into());
    keys.extend(port.to_string().chars().map(|c| format!("Keypad{c}")));
    keys.extend(["Alpha9".into(), "Backspace".into()]);
    for k in &keys { client.key(k); }
    assert_eq!(client.mp.addr, format!("127.0.0.1:{port}"));
    let join = std::thread::spawn(move || { client.key("Return"); client });
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(800) { host.mp_poll(); std::thread::sleep(Duration::from_millis(10)); }
    let client = join.join().unwrap();
    assert!(client.mp.net.is_some(), "joined: {:?}", client.error);
    assert!(!client.capturing());
    assert_eq!(host.mp_humans(), 2);
}
