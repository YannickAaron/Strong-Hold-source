//! The map browser shared by skirmish, LAN and Sandbox, and the skirmish options and mode picker.
//! A child module of menu.rs: it draws with that file's helpers.
use super::*;
use crate::skirmish::{MapInfo, ADV};

/// The lobby's own clicks.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum A { Extreme(u8), Extended, AdvOpen, AdvClose, AdvEnable, Adv(usize), Remember, Sort(u8), Include(u8), Search, ClearSearch, ModeOpen, ModeClose, ModePick(i32), Completed, Competitive,
    Filter(Filter), Choose(Filter, i32), Fits, Reset, Scroll(i32), Thumb }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Filter { Players, Size, Balance, Outposts }

impl Filter {
    fn label(self, value: i32) -> String {
        use crate::lang::{tr, trf};
        match (self, value) {
            (Self::Players, 0) => tr("All players").into(),
            (Self::Players, n) => trf("{} players", &[&n]),
            (Self::Size, 0) => tr("All sizes").into(),
            (Self::Size, n) => trf("Size: {}", &[&n]),
            (Self::Balance, 0) => tr("Any balance").into(),
            (Self::Balance, n) => tr(if n > 0 { "Balanced" } else { "Unbalanced" }).into(),
            (Self::Outposts, 0) => tr("Any outposts").into(),
            (Self::Outposts, n) => tr(if n > 0 { "With outposts" } else { "No outposts" }).into(),
        }
    }
}

pub(super) const ROW_H: f32 = 32.0;
const BAR_W: f32 = 24.0;

#[derive(Clone, Copy)]
pub(super) struct MapGrid { pub top: f32, pub right: f32, pub rows: usize }
pub(super) const LOBBY_GRID: MapGrid = MapGrid { top: 485.0, right: 580.0, rows: LIST_ROWS };
pub(super) const SOLO_GRID: MapGrid = MapGrid { top: 191.0, right: 490.0, rows: SOLO_ROWS };

impl MapGrid {
    fn track(self) -> f32 { ROW_H * self.rows as f32 - 2.0 * BAR_W }
    fn thumb(self, count: usize) -> f32 {
        (self.track() * self.rows as f32 / count.max(self.rows) as f32).max(BAR_W)
    }
}

#[derive(Default)]
struct MapFilters {
    players: i32,
    size: i32,
    balance: i32,
    outposts: i32,
    fits: bool,
    popup: Option<Filter>,
}

impl MapFilters {
    fn value(&mut self, f: Filter) -> &mut i32 {
        match f {
            Filter::Players => &mut self.players, Filter::Size => &mut self.size,
            Filter::Balance => &mut self.balance, Filter::Outposts => &mut self.outposts,
        }
    }

    fn matches(&self, info: &MapInfo, needed: i32) -> bool {
        (self.players == 0 || info.players == self.players)
            && (self.size == 0 || info.size == self.size)
            && (self.balance == 0 || info.balanced == (self.balance > 0))
            && (self.outposts == 0 || info.outposts == (self.outposts > 0))
            && (!self.fits || info.players >= needed)
    }
}

/// The map list: every skirmish map found (path, info, user map), the search text (`typing`: the box has the
/// keyboard), the sort (FileListHeaderClickedHandler: 0 name, 1 date, 2 players, 3 size, 5 balanced; ascending?),
/// the include boxes (user, built-in), `adv` = the Advanced popup is open, `mode` = the game mode picker. `dirty`:
/// re-sort by the shown (translated) names at the next draw. The Sandbox screen: `solo` = its maps (the include boxes
/// applied), `completed` = Show Completed (Custom Scenarios: the type icon says won / not won).
pub struct List { all: Vec<(PathBuf, MapInfo, skirmish::MapSrc)>, pub filter: String, sort: u8, asc: bool, include: [bool; 3], pub typing: bool, pub dirty: bool, pub adv: bool,
    pub mode: bool, pub solo: Vec<(PathBuf, skirmish::SoloInfo)>, pub completed: bool,
    filters: MapFilters, needed: i32, wheel: f32, grab: Option<f32> }

impl Default for List {
    fn default() -> Self { List { all: vec![], filter: String::new(), sort: 0, asc: true, include: [true; 3], typing: false, dirty: false, adv: false, mode: false, solo: vec![], completed: false,
        filters: MapFilters::default(), needed: 2, wheel: 0.0, grab: None } }
}
impl List {
    pub(super) fn popup_open(&self) -> bool { self.filters.popup.is_some() }
    /// A map's info, also while the search hides it (the original keeps selectedMPHeader).
    pub fn info(&self, map: &std::path::Path) -> Option<&MapInfo> { self.all.iter().find(|e| e.0 == map).map(|e| &e.1) }
    /// The row's type icon (user / built-in / Workshop).
    pub fn icon(&self, map: &std::path::Path) -> &'static str { self.all.iter().find(|e| e.0 == map).map_or("ff", |e| e.2.icon()) }
}

/// MapFileManager.GetMultiplayerMaps: multiplayer maps (mapType 1) with room for you and an AI, the user Maps folders'
/// the game's and the Workshop items' (WorkshopMP), as the include boxes pick.
fn scan(include: [bool; 3]) -> Vec<(PathBuf, MapInfo, skirmish::MapSrc)> {
    skirmish::map_dirs(include).into_iter().flat_map(|(d, u)| skirmish::list(&d, "map").into_iter().map(move |p| (p, u)))
        .filter_map(|(p, u)| skirmish::map_info(&p).filter(|i| i.players >= 2).map(|i| (p, i, u))).collect()
}

fn modified(p: &std::path::Path) -> u64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

/// Match words in any order. The original filename still works with a translated title.
fn matching_name(ui: Option<&Ui>, path: &std::path::Path, filter: &str) -> Option<String> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = ui.map_or_else(|| stem.to_lowercase(), |ui| map_name(ui, path).to_lowercase());
    let matches = |s: &str| filter.split_whitespace().all(|word| s.contains(word));
    (matches(&name) || matches(&stem.to_lowercase())).then_some(name)
}

/// MultiplayerSetupData's enemy HP steps (advopt_enemy_hps 0..3).
const HPS: [&str; 4] = ["66%", "100%", "125%", "150%"];

impl Menu {
    /// FRONT_Multiplayer.Open(skirmishSetup): the map list with `l.map` selected (an empty path: Crater Lake, the map
    /// the setup port is verified on, else the first; the original starts with none).
    pub(super) fn open_lobby(&mut self, mut l: Lobby) {
        // Keep the LAN catalogue limited to the game's maps, as before. Both use the same browser.
        let all = scan(if self.mp.net.is_some() { [false, true, false] } else { [true; 3] });
        if !all.iter().any(|e| e.0 == l.map) {
            if self.mp.net.is_none() && !l.map.as_os_str().is_empty() {
                self.error = Some(format!("{} is not a skirmish map", l.map.file_stem().unwrap_or_default().to_string_lossy()));
                return;
            }
            match all.iter().find(|e| e.0.ends_with("Crater Lake.map")).or(all.first()) {
                Some(e) => l.map = e.0.clone(),
                None => { self.error = Some(format!("no maps in {}", skirmish::maps_dir().display())); return }
            }
        }
        let map = l.map.clone();
        self.open(Screen::Lobby(l), vec![]);
        self.lst = List { all, dirty: true, ..List::default() };
        self.lobby_rebuild(None, &map);
        if let Some(i) = self.files.iter().position(|f| *f == map) { self.select(i); }
    }

    /// Before the lobby draws: a changed search / sort / include rebuilds the list by the shown names.
    pub(super) fn lobby_refresh(&mut self, ui: &Ui, l: &Lobby) {
        let needed = (self.mp_humans() + l.ais.len()).max(2) as i32;
        if self.lst.needed != needed {
            self.lst.needed = needed;
            self.lst.dirty |= self.lst.filters.fits;
        }
        if std::mem::take(&mut self.lst.dirty) { self.lobby_rebuild(Some(ui), &l.map); }
    }

    /// populateMapList: `files` / `infos` = the maps whose shown name contains the search text (any case), sorted
    /// (MapFileManager.SortList by the lower-case name, the file date, players, size; balanced = by name, then
    /// balanced first); the selected `map` scrolled into view. `ui` None: file names (before the first draw).
    pub(super) fn lobby_rebuild(&mut self, ui: Option<&Ui>, map: &std::path::Path) {
        let f = self.lst.filter.to_lowercase();
        let mut v: Vec<_> = self.lst.all.iter()
            .filter(|e| self.lst.include[e.2 as usize] && self.lst.filters.matches(&e.1, self.lst.needed))
            .filter_map(|e| Some((matching_name(ui, &e.0, &f)?, e))).collect();
        let asc = self.lst.asc;
        let dir = |o: std::cmp::Ordering| if asc { o } else { o.reverse() };
        v.sort_by(|a, b| dir(a.0.cmp(&b.0)));
        match self.lst.sort {
            1 => v.sort_by_cached_key(|e| { let date = modified(&e.1 .0); if asc { date } else { u64::MAX - date } }),
            2 => v.sort_by(|a, b| dir(a.1 .1.players.cmp(&b.1 .1.players))),
            3 => v.sort_by(|a, b| dir(a.1 .1.size.cmp(&b.1 .1.size))),
            5 => v.sort_by(|a, b| dir(a.1 .1.balanced.cmp(&b.1 .1.balanced))),
            _ => {}
        }
        (self.files, self.infos) = v.into_iter().map(|(_, e)| (e.0.clone(), e.1.clone())).unzip();
        let sel = self.files.iter().position(|f| f == map);
        let max = self.files.len().saturating_sub(LIST_ROWS);
        self.scroll = sel.map_or(0, |i| i.saturating_sub(LIST_ROWS / 2).min(max));
        self.lst.wheel = 0.0;
        self.lst.grab = None;
    }

    /// FRONT_StandaloneMission.populateList: `files` / `solo` = the maps whose shown name contains the search text,
    /// sorted (SortList: 0 by name, 1 the file date, 3 the size); the selected map kept, else the first row
    /// (Update selects row 0); scrolled to it. `ui` None: file names (right after the scan).
    pub(super) fn solo_rebuild(&mut self, ui: Option<&Ui>) {
        let Screen::Solo(so) = &mut self.screen else { return };
        let keep = so.sel.and_then(|i| self.files.get(i).cloned());
        let f = self.lst.filter.to_lowercase();
        let mut v: Vec<_> = self.lst.solo.iter()
            .filter(|e| self.lst.filters.size == 0 || e.1.size == self.lst.filters.size)
            .filter_map(|e| Some((matching_name(ui, &e.0, &f)?, e))).collect();
        let asc = self.lst.asc;
        let dir = |o: std::cmp::Ordering| if asc { o } else { o.reverse() };
        v.sort_by(|a, b| dir(a.0.cmp(&b.0)));
        match self.lst.sort {
            1 => v.sort_by_cached_key(|e| { let date = modified(&e.1 .0); if asc { date } else { u64::MAX - date } }),
            3 => v.sort_by(|a, b| dir(a.1 .1.size.cmp(&b.1 .1.size))),
            _ => {}
        }
        (self.files, self.solo) = v.into_iter().map(|(_, e)| e.clone()).unzip();
        let sel = keep.as_ref().and_then(|k| self.files.iter().position(|f| f == k)).or((!self.files.is_empty()).then_some(0));
        let moved = sel.map(|i| &self.files[i]) != keep.as_ref();
        so.sel = sel;
        self.lst.grab = None;
        self.lst.wheel = 0.0;
        let max = self.files.len().saturating_sub(SOLO_ROWS);
        self.scroll = match sel {
            Some(i) if i < self.scroll || i >= self.scroll + SOLO_ROWS => i.saturating_sub(SOLO_ROWS / 2).min(max),
            _ => self.scroll.min(max),
        };
        if let Some(i) = sel.filter(|_| moved) { self.select_solo(i); }
        if sel.is_none() { (self.preview, self.brief) = (None, None); }
    }

    pub(crate) fn lobby_typing(&self) -> bool { self.lst.typing && matches!(self.screen, Screen::Lobby(_) | Screen::Solo(_)) }

    pub(crate) fn map_search_text(&mut self, text: &str) {
        let room = 32usize.saturating_sub(self.lst.filter.chars().count());
        self.lst.filter.extend(text.chars().filter(|c| !c.is_control()).take(room));
        self.lst.dirty = true;
    }

    /// The search box's keys (TextBox MaxLength 32); Return / Escape leave it.
    pub(super) fn lobby_key(&mut self, k: &str) {
        match k.split(',').next().unwrap_or("") {
            "Backspace" | "Delete" => { self.lst.filter.pop(); }
            "Return" | "KeypadEnter" | "Escape" | "Tab" => { self.lst.typing = false; return }
            _ => if let Some(c) = key_char(k) { self.map_search_text(&c.to_string()); },
        }
        self.lst.dirty = true;
    }

    /// Esc in the lobby: out of the search box, then the popup closes; false = not ours.
    pub(super) fn lobby_back(&mut self) -> bool {
        if self.lst.filters.popup.take().is_some() { return true; }
        if self.lst.typing { self.lst.typing = false; return true; }
        if self.lst.adv { self.lst.adv = false; return true; }
        if self.lst.mode { self.lst.mode = false; return true; }
        false
    }

    pub(super) fn reset_maps(&mut self) {
        self.lst.filters = MapFilters::default();
        self.lst.include = [true; 3];
        self.lst.filter.clear();
        self.lst.typing = false;
        (self.lst.sort, self.lst.asc) = (0, true);
        self.lst.dirty = true;
        if let Screen::Solo(so) = self.screen {
            if so.include != [true; 3] { self.open_solo(Solo { include: [true; 3], ..so }, false); }
        }
    }

    pub(super) fn lobby_click(&mut self, a: A) -> Option<Go> {
        // the map list's: the lobby's and the Sandbox screen's
        match a {
            A::Sort(c) => {
                // the same column again flips; name starts A-Z, the others high first
                (self.lst.sort, self.lst.asc) = if self.lst.sort == c { (c, !self.lst.asc) } else { (c, c == 0) };
                self.lst.dirty = true;
            }
            A::Search => self.lst.typing = true,
            A::ClearSearch => { self.lst.filter.clear(); self.lst.dirty = true; }
            A::Filter(f) => self.lst.filters.popup = (self.lst.filters.popup != Some(f)).then_some(f),
            A::Choose(f, value) => {
                *self.lst.filters.value(f) = value;
                self.lst.dirty = true;
            }
            A::Fits => { self.lst.filters.fits ^= true; self.lst.dirty = true; }
            A::Reset => self.reset_maps(),
            A::Scroll(delta) => self.scroll_maps(delta),
            A::Thumb => {}
            A::Completed => self.lst.completed = !self.lst.completed, // Completed_ValueChanged: only the icons change
            _ => {}
        }
        if matches!(a, A::Choose(..)) { self.lst.filters.popup = None; }
        let Screen::Lobby(l) = &mut self.screen else { return None };
        match a {
            A::Sort(_) | A::Search | A::ClearSearch | A::Completed | A::Filter(_) | A::Choose(..) | A::Fits | A::Reset | A::Scroll(_) | A::Thumb => {}
            // Settings_ExtremeTroops / Powers / PowerLord (skirmish: straight into MPsetupData); around the lord only
            // with the powers on, the powers off clear it
            A::Extreme(k) => {
                let k = k as usize;
                if k != 2 || l.extreme[1] { l.extreme[k] = !l.extreme[k]; }
                if !l.extreme[1] { l.extreme[2] = false; }
            }
            A::AdvOpen => self.lst.adv = true,
            A::AdvClose => self.lst.adv = false,
            A::AdvEnable => l.advanced = !l.advanced,
            // the toggles; enemy HP steps 66 → 100 → 125 → 150 % → 66
            A::Adv(i) => l.adv[i] = if i == 8 { (l.adv[i] + 1) % 4 } else { (l.adv[i] == 0) as i32 },
            A::Remember => {
                let mut cfg = skirmish::Settings::load();
                cfg.set("SkirmishPresets", l.presets());
                if let Err(e) = cfg.save() { self.error = Some(format!("settings.cfg: {e}")); }
            }
            A::Include(k) => {
                self.lst.include[k as usize] = !self.lst.include[k as usize];
                self.lst.dirty = true;
            }
            // the game mode picker (ours, koth::MODES); a LAN client only reads it (mp_menu.rs lets just open / close by)
            A::ModeOpen => self.lst.mode = true,
            A::ModeClose => self.lst.mode = false,
            A::ModePick(hill) => l.hill = hill,
            A::Extended => l.extended = !l.extended,
            // the start (ours): the lobby's starting goods or the competitive start (skirmish::competitive_start)
            A::Competitive => l.competitive = !l.competitive,
        }
        None
    }

    pub fn browsing_maps(&self) -> bool {
        matches!(self.screen, Screen::Solo(_)) ||
            (matches!(self.screen, Screen::Lobby(_)) && !self.add_ai && !self.teams_open && !self.lst.adv && !self.lst.mode)
    }

    pub(super) fn map_grid(&self) -> MapGrid { if matches!(self.screen, Screen::Solo(_)) { SOLO_GRID } else { LOBBY_GRID } }

    fn scroll_maps(&mut self, delta: i32) {
        self.scroll = self.scroll.saturating_add_signed(delta as isize).min(self.files.len().saturating_sub(self.map_grid().rows));
    }

    pub(super) fn map_wheel(&mut self, lines: f32) {
        if !self.browsing_maps() || self.lst.grab.is_some() || self.lst.filters.popup.is_some() { return; }
        // A trackpad sends many sub-row deltas. Keep the fraction in both directions.
        if self.lst.wheel * lines > 0.0 { self.lst.wheel = 0.0; }
        self.lst.wheel -= lines;
        self.scroll_maps(self.lst.wheel.trunc() as i32);
        self.lst.wheel = self.lst.wheel.fract();
    }

    pub(super) fn map_nav_key(&mut self, k: &str) {
        let delta = match k {
            "UpArrow" => -1, "DownArrow" => 1,
            "PageUp" => -(self.map_grid().rows as i32), "PageDown" => self.map_grid().rows as i32,
            "Home" => i32::MIN, "End" => i32::MAX,
            _ => return,
        };
        self.lst.filters.popup = None;
        self.scroll_maps(delta);
    }

    pub(super) fn map_press(&mut self, a: Act, c: [f32; 2], hit: [f32; 4]) {
        if !matches!(a, Act::Lobby(A::Filter(_))) { self.lst.filters.popup = None; }
        self.lst.grab = (a == Act::Lobby(A::Thumb)).then_some((c[1] - hit[1]) / self.s);
    }

    fn drag_map_thumb(&mut self, cursor: [f32; 2]) {
        let Some(grab) = self.lst.grab else { return };
        let grid = self.map_grid();
        let travel = grid.track() - grid.thumb(self.files.len());
        if travel <= 0.0 { return; }
        let y = (cursor[1] - self.o[1]) / self.s - grid.top - BAR_W - grab;
        self.scroll = ((y / travel).clamp(0.0, 1.0) * (self.files.len() - grid.rows) as f32).round() as usize;
    }

    pub(super) fn finish_map_drag(&mut self, cursor: [f32; 2]) -> bool {
        self.drag_map_thumb(cursor);
        self.lst.grab.take().is_some()
    }

    fn map_arrow(&self, out: &mut Vec<HudTri>, x: f32, y: f32, up: bool, color: [f32; 4]) {
        for i in 0..5 {
            let w = 1.0 + i as f32;
            let dy = (i as f32 - 2.0) * if up { 1.0 } else { -1.0 };
            Ui::fill(out, self.r(x - w, y + dy, w * 2.0, 1.1), color);
        }
    }

    fn map_scrollbar(&mut self, ui: &Ui, out: &mut Vec<HudTri>, cursor: [f32; 2]) {
        let grid = self.map_grid();
        let max = self.files.len().saturating_sub(grid.rows);
        let x = grid.right;
        let top = grid.top + BAR_W;
        let h = grid.thumb(self.files.len());
        let y = top + (grid.track() - h) * self.scroll as f32 / max.max(1) as f32;
        Ui::fill(out, self.r(x, top, BAR_W, grid.track()), [0.065, 0.018, 0.006, 0.88]);
        for (dy, delta, enabled) in [(grid.top, -1, self.scroll > 0), (top + grid.track(), 1, self.scroll < max)] {
            let p = self.r(x, dy, BAR_W, BAR_W);
            ui.glow_bar(out, p, enabled && Self::inside(p, cursor), false, [1.0; 4]);
            self.map_arrow(out, x + 12.0, dy + 12.0, delta < 0, if enabled { CREAM } else { DIM });
            if enabled { self.hits.push((p, Act::Lobby(A::Scroll(delta)))); }
        }
        if max == 0 { return; }
        let page = grid.rows as i32;
        self.hits.push((self.r(x, top, BAR_W, y - top), Act::Lobby(A::Scroll(-page))));
        self.hits.push((self.r(x, y + h, BAR_W, top + grid.track() - y - h), Act::Lobby(A::Scroll(page))));
        let p = self.r(x, y, BAR_W, h);
        let hot = self.lst.grab.is_some() || Self::inside(p, cursor);
        Ui::fill(out, self.r(x + 2.0, y, BAR_W - 4.0, h), if hot { CREAM } else { GOLD });
        Ui::fill(out, self.r(x + 3.0, y + 1.0, BAR_W - 6.0, h - 2.0), if hot { [0.55, 0.06, 0.01, 1.0] } else { [0.3, 0.025, 0.01, 1.0] });
        for dy in [-3.0, 0.0, 3.0] { Ui::fill(out, self.r(x + 7.0, y + h / 2.0 + dy, 10.0, 1.0), GOLD); }
        self.hits.push((p, Act::Lobby(A::Thumb)));
    }

    /// Constrain custom map names and long searches to their column, keeping the caret visible.
    pub(super) fn map_text(&self, ui: &mut Ui, out: &mut Vec<HudTri>, text: &str, x: f32, mid: f32, width: f32, size: f32, color: [f32; 4], tail: bool) {
        let start = out.len();
        let mut s = text.to_string();
        while self.label(ui, out, &s, x, mid, size, 0.0, color) > width * self.s && s.len() > '…'.len_utf8() {
            out.truncate(start);
            if tail { s.remove(0); } else {
                if s.ends_with('…') { s.pop(); }
                s.pop();
                s.push('…');
            }
        }
    }

    fn map_headers(&mut self, ui: &mut Ui, out: &mut Vec<HudTri>, cursor: [f32; 2]) {
        let grid = self.map_grid();
        let y = grid.top - 26.0;
        Ui::fill(out, self.r(52.0, y, grid.right + BAR_W - 52.0, 26.0), [0.125, 0.006, 0.0, 1.0]);
        let name = ui.text_of("TEXT_GAME_OPTIONS_028");
        let date = ui.text_of("TEXT_GAME_OPTIONS_029");
        let lobby = [(0, name.as_str(), 52.0, 258.0), (2, "Players", 310.0, 68.0),
            (3, "Size", 378.0, 52.0), (5, "Balance", 430.0, 68.0), (1, date.as_str(), 498.0, 80.0)];
        let solo = [(0, name.as_str(), 52.0, 304.0), (3, "Size", 356.0, 52.0), (1, date.as_str(), 408.0, 80.0)];
        let columns = if matches!(self.screen, Screen::Solo(_)) { &solo[..] } else { &lobby[..] };
        for &(sort, label, x, w) in columns {
            let p = self.r(x, y, w, 26.0);
            if Self::inside(p, cursor) && !self.lst.popup_open() { Ui::fill(out, p, [0.44, 0.04, 0.01, 1.0]); }
            let active = self.lst.sort == sort;
            // Leave room for the sort arrow even with longer translated headings.
            let room = w - if active { 16.0 } else { 0.0 };
            let at = if sort == 0 { 87.0 } else { x + room / 2.0 };
            let size = 14.0 * (room / ui.tw(label, 14.0)).min(1.0);
            self.label(ui, out, label, at, y + 13.0, size, if sort == 0 { 0.0 } else { 0.5 }, if active { GOLD } else { CREAM });
            if active { self.map_arrow(out, x + w - 9.0, y + 13.0, self.lst.asc, GOLD); }
            self.hits.push((p, Act::Lobby(A::Sort(sort))));
        }
    }

    pub(super) fn map_list_bar(&mut self, ui: &mut Ui, out: &mut Vec<HudTri>, cursor: [f32; 2]) {
        self.drag_map_thumb(cursor);
        self.map_scrollbar(ui, out, cursor);
        self.map_headers(ui, out, cursor);
        let grid = self.map_grid();
        let solo = if let Screen::Solo(so) = self.screen { Some(so) } else { None };
        let ink = [0.076, 0.017, 0.002, 1.0];
        let (y, width, count_x, count_y) = if solo.is_some() { (127.0, 175.0, 447.0, 666.0) } else { (390.0, 231.0, 365.0, 406.0) };
        let p = self.r(54.0, y, width, 32.0);
        widget(out, |o| Ui::text_field(o, p, self.lst.typing || Self::inside(p, cursor), self.s));
        self.hits.push((p, Act::Lobby(A::Search)));
        let search = if self.lst.typing { format!("{}|", self.lst.filter) }
            else if self.lst.filter.is_empty() { crate::lang::tr("Search maps").to_string() }
            else { self.lst.filter.clone() };
        self.map_text(ui, out, &search, 63.0, y + 16.0, width - 18.0, 17.0, CREAM, true);
        if !self.lst.filter.is_empty() {
            self.img_button(ui, out, ["UI-Buttons L009", "UI-Buttons L010", "UI-Buttons L009"], 55.0 + width, y, 32.0, 32.0, Some(Act::Lobby(A::ClearSearch)), cursor);
        }
        let n = self.files.len();
        let range = if n == 1 { crate::lang::trf("{} Map", &[&n]) }
            else if n <= grid.rows { crate::lang::trf("{} Maps", &[&n]) }
            else { format!("{}–{} / {n}", self.scroll + 1, self.scroll + grid.rows) };
        self.label(ui, out, &range, count_x, count_y, 15.0, 0.5, ink);
        if solo.is_none() {
            self.checkbox(out, 416.0, 396.0, self.lst.filters.fits, Some(Act::Lobby(A::Fits)));
            self.label(ui, out, &crate::lang::trf("Fits {}+", &[&self.lst.needed]), 441.0, 406.0, 15.0, 0.0, ink);
            self.hits.push((self.r(414.0, 390.0, 93.0, 32.0), Act::Lobby(A::Fits)));
        }
        self.button(ui, out, "Reset", grid.right - 72.0, y + 1.0, 94.0, 30.0, Act::Lobby(A::Reset), cursor);
        if n == 0 {
            let cx = (52.0 + grid.right) * 0.5;
            let cy = grid.top + grid.rows as f32 * ROW_H * 0.5;
            self.label(ui, out, "No maps match these filters", cx, cy - 20.0, 19.0, 0.5, ink);
            self.button(ui, out, "Show all maps", cx - 90.0, cy, 180.0, 32.0, Act::Lobby(A::Reset), cursor);
        }
        if self.mp.net.is_none() {
            let (left, mid) = if solo.is_some() { (63.0, 635.0) } else { (173.0, 723.0) };
            for (k, (icon, name)) in [("user", "Custom"), ("ff", "Built-in"), ("steam", "Workshop")].into_iter().enumerate() {
                let x = left + k as f32 * 145.0;
                let (on, a) = match solo {
                    Some(so) => (so.include[k], Act::Include(k as u8)),
                    None => (self.lst.include[k], Act::Lobby(A::Include(k as u8))),
                };
                self.checkbox(out, x, mid - 10.0, on, Some(a));
                ui.img_fit(out, icon, self.r(x + 23.0, mid - 14.0, 28.0, 28.0), [1.0; 4]);
                self.label(ui, out, name, x + 54.0, mid, 16.0, 0.0, ink);
                self.hits.push((self.r(x, mid - 15.0, 141.0, 30.0), a));
            }
        } else if self.mp.net.as_ref().is_some_and(|n| !n.is_host()) {
            self.label(ui, out, "The host chooses the map", 375.0, 723.0, 17.0, 0.5, ink);
        }
    }

    /// Draw last so the open menu covers the rows and receives their clicks.
    pub(super) fn map_filters(&mut self, ui: &mut Ui, out: &mut Vec<HudTri>, cursor: [f32; 2]) {
        let popup = self.lst.filters.popup;
        let grid = self.map_grid();
        let (left, top, filters): (_, _, &[Filter]) = if matches!(self.screen, Screen::Solo(_)) {
            (272.0, 128.0, &[Filter::Size])
        } else { (53.0, 426.0, &[Filter::Players, Filter::Size, Filter::Balance, Filter::Outposts]) };
        if popup.is_some() { self.hits.push((self.r(52.0, top + 30.0, grid.right + BAR_W - 52.0, grid.rows as f32 * ROW_H + 35.0), Act::Nop)); }
        for (i, &f) in filters.iter().enumerate() {
            let x = left + i as f32 * 138.0;
            let value = *self.lst.filters.value(f);
            let open = popup == Some(f);
            let p = self.r(x, top, 135.0, 30.0);
            ui.glow_bar(out, p, open || value != 0 || Self::inside(p, cursor), false, [1.0; 4]);
            let font = if value != 0 && f == Filter::Outposts && crate::lang::german() { 13.0 } else { 15.0 };
            self.label(ui, out, &f.label(value), x + 60.0, top + 15.0, font, 0.5, if value != 0 { GOLD } else { CREAM });
            self.map_arrow(out, x + 120.0, top + 15.0, open, GOLD);
            self.hits.push((p, Act::Lobby(A::Filter(f))));
            if !open { continue; }
            let options: &[i32] = match f {
                Filter::Players => &[0, 2, 3, 4, 5, 6, 7, 8],
                Filter::Size => &[0, 160, 200, 300, 400, 500, 600, 700, 800],
                _ => &[0, 1, -1],
            };
            let height = 24.0 * options.len() as f32;
            Ui::fill(out, self.r(x, top + 30.0, 135.0, height + 4.0), GOLD);
            Ui::fill(out, self.r(x + 1.0, top + 31.0, 133.0, height + 2.0), [0.077, 0.008, 0.002, 1.0]);
            for (j, &v) in options.iter().enumerate() {
                let y = top + 32.0 + j as f32 * 24.0;
                let p = self.r(x + 2.0, y, 131.0, 24.0);
                row(out, p, Self::inside(p, cursor), value == v);
                self.label(ui, out, &f.label(v), x + 67.5, y + 12.0, 15.0, 0.5, if value == v { GOLD } else { CREAM });
                self.hits.push((p, Act::Lobby(A::Choose(f, v))));
            }
        }
    }

    /// The options panel's toggles: Extreme Troops, Extreme Powers, Extreme Powers near the Lord (50 % without the
    /// powers), Allow Outposts (maps with outposts), the Advanced Skirmish Options button and, with them in use,
    /// "Advanced Options Enabled" above it. A LAN lobby: shown, not changeable (the LAN lobby does not carry them).
    /// Ours: the "Rules" heading over them, Extended rules, and the game mode button.
    pub(super) fn lobby_toggles(&mut self, ui: &mut Ui, out: &mut Vec<HudTri>, l: &Lobby, outposts: bool, cursor: [f32; 2]) {
        let lan = self.mp.net.is_some();
        let tick = |on: bool| if on { "UI-Buttons S100" } else { "UI-Buttons S043" };
        // two groups (ours): the game mode bottom left, the rule switches under a "Rules" heading
        self.small_caps(ui, out, "Rules", 1156.0, 411.0, 16.0, [0.0, 0.0, 0.0, 1.0]);
        let dy = if outposts { 34.0 } else { 40.0 }; // five rows above Advanced Skirmish Options with Allow Outposts
        for (k, key) in ["TEXT_SKIRMISH_MISC_018", "TEXT_SKIRMISH_MISC_017", "TEXT_SKIRMISH_MISC_015"].into_iter().enumerate() {
            let alpha = if k == 2 && !l.extreme[1] { 0.5 } else { 1.0 };
            let a = (!lan).then_some(Act::Lobby(A::Extreme(k as u8)));
            self.glow_at(ui, out, &ui.text_of(key), 1016.0, 419.0 + dy * k as f32, 280.0, Some((tick(l.extreme[k]), 250.0)), a, alpha, cursor);
        }
        if outposts {
            self.glow(ui, out, &ui.text_of("TEXT_SKIRMISH_MISC_019"), 1016.0, 419.0 + dy * 3.0, 280.0, Some(tick(l.outposts)), Some(Act::Outposts), cursor);
        }
        // the competitive start (ours): the humans get 100 wood and 100 bread, no gold (the gold line shows their 0)
        let y = 419.0 + dy * if outposts { 4.0 } else { 3.0 };
        self.glow(ui, out, "Competitive Start", 1016.0, y, 280.0, Some(tick(l.competitive)), self.mp_can_start().then_some(Act::Lobby(A::Competitive)), cursor);
        if l.advanced_on() { self.label(ui, out, &ui.text_of("TEXT_NEW_CTEXT_432"), 1156.0, 580.0, 14.0, 0.5, [0.0, 0.0, 0.0, 1.0]); }
        // the game mode (ours, koth.rs): a button that opens the picker (lobby_modes); the host's to change in a LAN
        // lobby (it travels with it), the clients read it
        let edit = self.mp.net.as_ref().is_none_or(|n| n.is_host());
        self.glow(ui, out, "", 657.0, 613.0, 345.0, None, Some(Act::Lobby(A::ModeOpen)), cursor);
        self.label(ui, out, &crate::lang::trf("Mode: {}", &[&crate::koth::mode_name(l.hill)]), 669.0, 628.0, 16.0, 0.0, [0.905, 0.73, 0.402, 1.0]);
        self.label(ui, out, if edit { "click to change" } else { "set by the host" }, 990.0, 628.0, 12.0, 1.0, [0.905, 0.73, 0.402, 0.7]);
        self.glow(ui, out, &ui.text_of("TEXT_NEW_CTEXT_396"), 1016.0, 589.0, 280.0, None, (!lan).then_some(Act::Lobby(A::AdvOpen)), cursor);
        // Extended rules (ours, shc_sim::ext): the host's to change in a LAN lobby, like the game mode. The label names
        // what it turns on (the user, 2026-10-26); custom lords' own rules don't depend on it
        self.glow(ui, out, "Extended: Sassanid Knight", 1016.0, 622.0, 280.0, Some(tick(l.extended)), self.mp_can_start().then_some(Act::Lobby(A::Extended)), cursor);
    }

    /// The game mode picker (ours): dimmed screen, a panel with one card per mode (koth::MODES: picture, name, how you
    /// win, the targets to pick from), the selected one ticked, Close; the hovered card's text in the bottom bar. A LAN
    /// client sees it read-only.
    pub(super) fn lobby_modes(&mut self, ui: &mut Ui, out: &mut Vec<HudTri>, l: &Lobby, cursor: [f32; 2]) {
        const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
        let edit = self.mp.net.as_ref().is_none_or(|n| n.is_host());
        let tick = |on: bool| if on { "UI-Buttons S100" } else { "UI-Buttons S043" };
        Ui::fill(out, self.r(0.0, 0.0, 1366.0, 768.0), [0.0, 0.0, 0.0, 0.667]);
        self.hits.push((self.r(0.0, 0.0, 1366.0, 768.0), Act::Lobby(A::ModeOpen))); // the dim swallows clicks
        let (px, py) = (233.0, 151.5);
        self.frame_with(out, px, py, 900.0, 465.0, true, "Panel_Corner_");
        self.small_caps(ui, out, "Game Mode", px + 450.0, py + 42.0, 30.0, BLACK);
        ui.img(out, "Panel_Divider", self.r(px + 150.0, py + 50.0, 600.0, 12.0), [1.0; 4]);
        let cur = crate::koth::MODES.iter().position(|m| m.3.contains(&l.hill)).unwrap_or(0);
        let mut help = None;
        for (k, &(name, how, pic, targets)) in crate::koth::MODES.iter().enumerate() {
            let (x, y, w, h) = (px + 30.0 + 430.0 * k as f32, py + 75.0, 410.0, 310.0);
            let p = self.r(x, y, w, h);
            if k == cur { Ui::fill(out, p, [0.356, 0.014, 0.002, 0.2]); } else if edit && Self::inside(p, cursor) { Ui::fill(out, p, [0.0, 0.0, 0.0, 0.08]); }
            if Self::inside(p, cursor) { help = Some(how.to_string()); }
            // the card picks its mode (the middle target unless already on it)
            let pick = if k == cur { l.hill } else { targets.get(targets.len() / 2).copied().unwrap_or(0) };
            if edit { self.hits.push((p, Act::Lobby(A::ModePick(pick)))); }
            ui.img_fit(out, pic, self.r(x + 12.0, y + 12.0, 70.0, 77.0), [1.0; 4]);
            self.label(ui, out, name, x + 95.0, y + 50.0, 24.0, 0.0, BLACK);
            if k == cur { ui.img_fit(out, tick(true), self.r(x + w - 41.0, y + 12.0, 29.0, 29.0), [1.0; 4]); } // an X would read "not allowed"
            self.para(ui, out, how, x + 15.0, y + 100.0, w - 30.0, 16.0, BLACK);
            for (j, &t) in targets.iter().enumerate() {
                let ry = y + 200.0 + 35.0 * j as f32;
                let text = crate::lang::trf("{}: {} points ({} min on the hill)", &[&crate::lang::tr(crate::koth::LENGTHS.get(j).copied().unwrap_or("")), &t, &(t / 60)]);
                self.glow_at(ui, out, &text, x + 15.0, ry, w - 30.0, Some((tick(l.hill == t), w - 70.0)), edit.then_some(Act::Lobby(A::ModePick(t))), 1.0, cursor);
                if Self::inside(self.r(x + 15.0, ry - 1.5, w - 30.0, 31.0), cursor) {
                    help = Some(crate::lang::trf("The first side to {} points wins: at least {} minutes alone on the hill.", &[&t, &(t / 60)]));
                }
            }
        }
        if !edit { self.label(ui, out, "The host picks the mode.", px + 30.0, py + 418.0, 16.0, 0.0, BLACK); }
        self.glow(ui, out, &ui.text_of("TEXT_NEW_TEXT_091"), px + 580.0, py + 403.5, 300.0, None, Some(Act::Lobby(A::ModeClose)), cursor);
        if let Some(h) = help {
            self.frame(out, 83.0, 698.0, 1200.0, 55.0, true);
            self.para(ui, out, &h, 108.0, 714.0, 1150.0, 18.0, BLACK);
        }
    }

    /// Show_MP_SkirmishAdvanced: dimmed screen, a 1000×465 BDR_SH1DEa panel (centred), the heading, "Enable Advanced
    /// Options", the 14 options in two columns of 380 px rows (50 % while not enabled; enemy HP cycles), Remember
    /// These Options (Settings_SkirmishPresets) and Close; the hovered option's description in the bar at the bottom
    /// (MPGame_Type_Description). ponytail: no Spectator Mode button (no spectating in a skirmish here).
    pub(super) fn lobby_advanced(&mut self, ui: &mut Ui, out: &mut Vec<HudTri>, l: &Lobby, cursor: [f32; 2]) {
        const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
        Ui::fill(out, self.r(0.0, 0.0, 1366.0, 768.0), [0.0, 0.0, 0.0, 0.667]);
        self.hits.push((self.r(0.0, 0.0, 1366.0, 768.0), Act::Lobby(A::AdvOpen))); // the dim swallows clicks
        let (px, py) = (183.0, 151.5);
        self.frame_with(out, px, py, 1000.0, 465.0, true, "Panel_Corner_");
        self.small_caps(ui, out, &ui.text_of("TEXT_NEW_CTEXT_396"), px + 500.0, py + 42.0, 30.0, BLACK);
        ui.img(out, "Panel_Divider", self.r(px + 200.0, py + 50.0, 600.0, 12.0), [1.0; 4]);
        // CheckBox_Template + its 16 px text, centred
        let text = ui.text_of("TEXT_NEW_CTEXT_397");
        let tw = ui.text(&mut vec![], &text, 0.0, 0.0, 16.0, 1.0, 0.0, 0.0, BLACK) / self.s;
        let x = px + 500.0 - (26.0 + tw) / 2.0;
        self.checkbox(out, x, py + 76.5, l.advanced, Some(Act::Lobby(A::AdvEnable)));
        self.label(ui, out, &text, x + 26.0, py + 86.5, 16.0, 0.0, BLACK);
        self.hits.push((self.r(x, py + 75.0, 26.0 + tw, 23.0), Act::Lobby(A::AdvEnable)));
        let alpha = if l.advanced { 1.0 } else { 0.5 }; // MPSettings_AdvSkirmish_Opacity
        let mut help = None;
        for (k, &(_, key, i)) in ADV.iter().enumerate() {
            let (x, y) = (px + if k < 7 { 60.0 } else { 560.0 }, py + 110.0 + 35.0 * (k % 7) as f32);
            let v = l.adv[i];
            let (label, tick) = match key {
                Some(key) => (ui.text_of(key), Some((if v > 0 { "UI-Buttons S100" } else { "UI-Buttons S043" }, 350.0))),
                None => (format!("{} {}", ui.text_of("TEXT_NEW_CTEXT_414"), HPS[v.clamp(0, 3) as usize]), None),
            };
            self.glow_at(ui, out, &label, x, y, 380.0, tick, Some(Act::Lobby(A::Adv(i))), alpha, cursor);
            // the description: the label's next text (lookUpText(n) = key n + 1), enemy HP's 415
            if Self::inside(self.r(x, y - 1.5, 380.0, 31.0), cursor) {
                help = Some(key.and_then(|k| k.rsplit('_').next()?.parse::<u32>().ok()).map_or("TEXT_NEW_CTEXT_415".to_string(), |n| format!("TEXT_NEW_CTEXT_{:03}", n + 1)));
            }
        }
        self.glow(ui, out, &ui.text_of("TEXT_NEW_CTEXT_430"), px + 20.0, py + 403.5, 300.0, None, Some(Act::Lobby(A::Remember)), cursor);
        self.glow(ui, out, &ui.text_of("TEXT_NEW_TEXT_091"), px + 680.0, py + 403.5, 300.0, None, Some(Act::Lobby(A::AdvClose)), cursor);
        if let Some(h) = help {
            self.frame(out, 83.0, 698.0, 1200.0, 55.0, true);
            self.para(ui, out, &ui.text_of(&h), 108.0, 714.0, 1150.0, 18.0, BLACK);
        }
    }
}

/// A typed key (keys.rs Unity name with modifiers) as a name / search character: letters (Shift = capitals),
/// digits, space, - and _.
pub(super) fn key_char(k: &str) -> Option<char> {
    let (code, shift) = (k.split(',').next().unwrap_or(""), k.contains("shift"));
    Some(match code {
        "Space" => ' ',
        "Minus" | "KeypadMinus" => if shift { '_' } else { '-' },
        _ => match code.strip_prefix("Alpha").or(code.strip_prefix("Keypad")).and_then(|d| d.parse::<u8>().ok()) {
            Some(d) if d < 10 => (b'0' + d) as char,
            _ if code.len() == 1 && code.as_bytes()[0].is_ascii_alphabetic() => {
                let c = code.chars().next()?;
                if shift { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }
            }
            _ => return None,
        },
    })
}

#[test]
fn map_search_accepts_translated_characters() {
    let mut m = Menu::main();
    m.map_search_text("HÜGEL \nSüd-");
    let path = std::path::Path::new("Süd-Tor am Hügel.map");
    assert!(matching_name(None, path, &m.lst.filter.to_lowercase()).is_some());
    m.lst.filter.clear();
    m.map_search_text("ŁĄKA WZGÓRZ");
    let path = std::path::Path::new("Zielona łąka wśród wzgórz.map");
    assert!(matching_name(None, path, &m.lst.filter.to_lowercase()).is_some());
    m.map_search_text(&"ą".repeat(32));
    assert_eq!(m.lst.filter.chars().count(), 32);
    m.lobby_key("Backspace");
    assert_eq!(m.lst.filter.chars().count(), 31);
}

#[test]
fn map_filters_keep_the_selected_map_and_positions() {
    use skirmish::MapSrc::{BuiltIn, User, Workshop};
    let mut m = Menu::main();
    let map = PathBuf::from("Old Fort.map");
    let keeps = Some([1, 0, -10, -10, -10, -10, -10, -10]);
    m.screen = Screen::Lobby(Lobby { keeps, ..Lobby::new(map.clone()) });
    let info = |players, size, balanced, outposts| MapInfo { players, size, balanced, outposts, keeps: [(0, 0); 8] };
    m.lst.all = vec![
        (map.clone(), info(2, 200, false, false), BuiltIn),
        ("River Crossing.map".into(), info(4, 400, true, true), User),
        ("River Bend.map".into(), info(4, 400, true, false), Workshop),
        ("River Ford.map".into(), info(6, 600, false, true), BuiltIn),
    ];
    m.lst.needed = 4;
    m.lobby_click(A::Fits);
    m.lobby_rebuild(None, &map);
    assert_eq!(m.files.len(), 3);
    m.lst.filter = "cro RIVER".into();
    m.lobby_rebuild(None, &map);
    assert_eq!(m.files, [PathBuf::from("River Crossing.map")]);
    m.lobby_click(A::ClearSearch);
    for (f, v) in [(Filter::Players, 4), (Filter::Size, 400), (Filter::Balance, 1), (Filter::Outposts, -1)] {
        m.lobby_click(A::Choose(f, v));
    }
    m.lobby_rebuild(None, &map);
    assert_eq!(m.files, [PathBuf::from("River Bend.map")]);
    m.lobby_click(A::Include(2));
    m.lobby_rebuild(None, &map);
    assert!(m.files.is_empty() && m.infos.is_empty());
    assert_eq!(m.lst.info(&map).unwrap().players, 2);
    assert!(matches!(&m.screen, Screen::Lobby(l) if l.map == map && l.keeps == keeps));
    m.lobby_click(A::Reset);
    m.lobby_rebuild(None, &map);
    assert_eq!(m.files.len(), 4);
    assert_eq!(m.scroll, 0);
}

#[test]
fn map_scroll_wheel_keys_and_drag() {
    let mut m = Menu::main();
    m.screen = Screen::Lobby(Lobby::new(PathBuf::new()));
    m.files.resize(50, PathBuf::new());
    let end = m.files.len() - LIST_ROWS;
    for _ in 0..4 { m.wheel(-0.25); }
    assert_eq!(m.scroll, 1);
    for _ in 0..4 { m.wheel(0.25); }
    assert_eq!(m.scroll, 0);
    m.key("PageDown");
    assert_eq!(m.scroll, LIST_ROWS);
    m.key("End");
    m.wheel(-1.0);
    assert_eq!(m.scroll, end);
    m.key("Home");
    m.lobby_click(A::Filter(Filter::Size));
    m.wheel(-1.0);
    assert_eq!(m.scroll, 0);
    m.back();
    assert!(!m.lst.popup_open() && m.browsing_maps());
    m.s = 0.75;
    m.o = [35.0, 40.0];
    let h = LOBBY_GRID.thumb(m.files.len());
    let thumb = m.r(LOBBY_GRID.right, LOBBY_GRID.top + BAR_W, BAR_W, h);
    let grab = [thumb[0] + 4.0, thumb[1] + 8.0];
    m.hits = vec![(thumb, Act::Lobby(A::Thumb))];
    m.click(grab);
    m.drag_map_thumb([grab[0], grab[1] + (LOBBY_GRID.track() - h) * m.s / 2.0]);
    assert_eq!(m.scroll, end / 2);
    m.release([0.0, 900.0]);
    assert_eq!(m.scroll, end);
    assert!(m.lst.grab.is_none());
    m.key("UpArrow");
    assert_eq!(m.scroll, end - 1);
}

/// The lobby: the search narrows the list (any case, by the shown name), the Name header flips the order, the
/// toggles and the Advanced popup edit the lobby (Remember stores them), Esc leaves the box, then the popup; the mode
/// picker sets King of the Hill.
#[test]
fn lobby_list_and_options() {
    let dir = std::env::temp_dir().join(format!("shc-lobby-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.cfg"), "||SETTINGS||\nPlayerColour:3\n||SETTINGS||\n").unwrap();
    skirmish::set_test_profile(&dir);
    let act = |m: &mut Menu, a: Act| { m.hits = vec![([0.0, 0.0, 1.0, 1.0], a)]; m.click([0.5, 0.5]) };
    let mut m = Menu::main();
    act(&mut m, Act::Skirmish);
    let Screen::Lobby(l) = &m.screen else { return }; // needs the game's maps
    assert_eq!(l.colour, 3, "your colour from Options");
    let n = m.files.len();
    if n < 3 { return; }
    act(&mut m, Act::Lobby(A::Search));
    assert!(m.capturing(), "the search box takes the keys");
    for k in ["c", "R", "a", "t"] { m.key(k); }
    m.lobby_rebuild(None, &PathBuf::new());
    assert!(!m.files.is_empty() && m.files.len() < n, "{} of {n}", m.files.len());
    assert!(m.files.iter().all(|f| f.file_stem().unwrap().to_string_lossy().to_lowercase().contains("crat")));
    act(&mut m, Act::Lobby(A::ClearSearch));
    m.lobby_rebuild(None, &PathBuf::new());
    let first = m.files[0].clone();
    act(&mut m, Act::Lobby(A::Sort(0)));
    m.lobby_rebuild(None, &PathBuf::new());
    assert_eq!(m.files.last(), Some(&first), "Name again: Z-A");
    assert!(!m.capturing(), "a click elsewhere leaves the box");
    act(&mut m, Act::Lobby(A::Search));
    assert!(m.back().is_none() && !m.capturing() && matches!(m.screen, Screen::Lobby(_)), "Esc leaves the box, not the lobby");
    act(&mut m, Act::Lobby(A::Extreme(2)));
    act(&mut m, Act::Lobby(A::Extreme(1)));
    act(&mut m, Act::Lobby(A::Extreme(2)));
    act(&mut m, Act::Lobby(A::AdvOpen));
    act(&mut m, Act::Lobby(A::AdvEnable));
    act(&mut m, Act::Lobby(A::Adv(8)));
    act(&mut m, Act::Lobby(A::Adv(12)));
    act(&mut m, Act::Lobby(A::Remember));
    let Screen::Lobby(l) = &m.screen else { panic!() };
    assert_eq!((l.extreme, l.advanced, l.adv[8], l.adv[12], l.advanced_on()), ([false, true, true], true, 2, 1, true), "around the lord needs the powers");
    assert_eq!(Lobby::from_settings(PathBuf::new()).adv, l.adv, "remembered");
    assert!(m.lst.adv && m.back().is_none() && !m.lst.adv, "Esc closes the popup");
    // the game mode picker: King of the Hill, Long; Esc closes the picker, not the lobby
    act(&mut m, Act::Lobby(A::ModeOpen));
    act(&mut m, Act::Lobby(A::ModePick(crate::koth::TARGETS[2])));
    assert!(m.lst.mode && matches!(&m.screen, Screen::Lobby(l) if l.hill == 600), "King of the Hill, Long");
    assert!(m.back().is_none() && !m.lst.mode && matches!(m.screen, Screen::Lobby(_)), "Esc closes the picker first");
    let mode = crate::lang::tr("King of the Hill");
    let length = crate::lang::tr("Long");
    assert_eq!(crate::koth::mode_name(600), format!("{mode} · {length}"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Sandbox lists: Size / Name / Date sort (name A-Z first, the others high first, again = the other way), the
/// search narrows by the shown name, the selected map stays selected; Show Completed (Custom Scenarios only) reads the
/// won maps from missions.cfg next to the campaign lines, which a recorded win keeps.
#[test]
fn solo_list_search_sort_completed() {
    let dir = std::env::temp_dir().join(format!("shc-solo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.cfg"), "||SETTINGS||\n||SETTINGS||\n").unwrap();
    std::fs::write(dir.join("missions.cfg"), "mission3:2\nSome Map:x\n").unwrap();
    skirmish::set_test_profile(&dir);
    let mut p = skirmish::Progress::load();
    assert_eq!((p.done.get(&3), p.maps.get("some map")), (Some(&2), Some(&1000)), "an unreadable difficulty = 1000");
    p.won_map(std::path::Path::new("/x/Some Map.map"), 1);
    p.won_map(std::path::Path::new("/x/Other.map"), 2);
    p.won_map(std::path::Path::new("/x/Other.map"), 1);
    p.save().unwrap();
    let back = skirmish::Progress::load();
    assert_eq!((back.done.get(&3), back.maps.get("some map"), back.maps.get("other")), (Some(&2), Some(&1), Some(&2)), "best kept, campaign kept");
    assert!(back.map_done(std::path::Path::new("Other.map")) && !back.map_done(std::path::Path::new("New.map")));

    let act = |m: &mut Menu, a: Act| { m.hits = vec![([0.0, 0.0, 1.0, 1.0], a)]; m.click([0.5, 0.5]) };
    let sel = |m: &Menu| match &m.screen { Screen::Solo(so) => so.sel.map(|i| m.files[i].clone()), _ => panic!() };
    let mut m = Menu::main();
    act(&mut m, Act::SoloOpen(true));
    let n = m.files.len();
    if n < 3 { return; } // needs the game's maps
    let names: Vec<String> = m.files.iter().map(|f| f.file_stem().unwrap().to_string_lossy().to_lowercase()).collect();
    assert!(names.windows(2).all(|w| w[0] <= w[1]), "opens A-Z");
    act(&mut m, Act::Pick(2));
    let picked = sel(&m);
    act(&mut m, Act::Lobby(A::Sort(3)));
    m.solo_rebuild(None);
    assert!(m.solo.windows(2).all(|w| w[0].size >= w[1].size), "Size: big first");
    assert_eq!(sel(&m), picked, "the selection follows its map");
    act(&mut m, Act::Lobby(A::Sort(1)));
    m.solo_rebuild(None);
    assert!(m.files.windows(2).all(|w| modified(&w[0]) >= modified(&w[1])), "Date: newest first");
    act(&mut m, Act::Lobby(A::Sort(0)));
    act(&mut m, Act::Lobby(A::Sort(0)));
    m.solo_rebuild(None);
    assert_eq!(m.files.first().map(|f| f.file_stem().unwrap().to_string_lossy().to_lowercase()), names.last().cloned(), "Name again: Z-A");
    // the search: three letters of a map's name, typed
    let part: String = names[n / 2].chars().filter(|c| c.is_ascii_alphabetic()).take(3).collect();
    act(&mut m, Act::Lobby(A::Search));
    assert!(m.capturing(), "the search box takes the keys");
    for c in part.chars() { m.key(&c.to_string()); }
    m.solo_rebuild(None);
    assert!(!m.files.is_empty() && m.files.len() <= n && m.files.iter().all(|f| f.file_stem().unwrap().to_string_lossy().to_lowercase().contains(&part)), "{part}");
    assert!(sel(&m).is_some_and(|s| m.files.contains(&s)), "a hidden selection moves to a shown row");
    assert!(m.back().is_none() && !m.capturing() && matches!(m.screen, Screen::Solo(_)), "Esc leaves the box, not the screen");
    act(&mut m, Act::Lobby(A::Completed));
    assert!(m.lst.completed);
    act(&mut m, Act::SoloNext);
    assert!(!m.lst.completed && m.lst.filter == part, "Free Build: no Show Completed; the search stays");
    act(&mut m, Act::Lobby(A::ClearSearch));
    m.solo_rebuild(None);
    assert!(m.lst.filter.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
