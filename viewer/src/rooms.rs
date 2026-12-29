//! The viewer's side of the package `mods/interiors` (Lionbanner's rooms inside the game's buildings): gets it (his zip
//! from his GitHub page, or one the player has), loads it when it is switched on, tells it what is on the map and under
//! the mouse, and draws what it answers. Nothing of his is in the app, and the sim never hears of it.
use crate::{menu, replay, App, Gfx, Play, Tri, Vert};
use shc_interiors::{self as package, Look, Picture, Rooms, Tile};
use std::path::{Path, PathBuf};
use std::sync::{mpsc::{channel, Receiver}, Mutex};

/// settings.cfg: the rooms are shown (once installed).
const ON: &str = "NativeInteriors";

fn dir() -> PathBuf { crate::skirmish::profile_dir().join("Mods").join("Interiors") }
pub fn installed() -> bool { Rooms::installed(&dir()) }
pub fn on() -> bool { menu::opt(ON, true) }
pub fn toggle() -> std::io::Result<()> { menu::set_opt(ON, !on()) }

/// The download running now (0..1), why the last try failed, and how often it was installed (a new one is loaded).
#[derive(Clone)]
struct Status { getting: Option<f32>, error: Option<String>, installs: u32 }
static STATUS: Mutex<Status> = Mutex::new(Status { getting: None, error: None, installs: 0 });
fn status() -> Status { STATUS.lock().unwrap().clone() }

fn install(zip: &Path, dir: &Path) {
    let r = std::fs::read(zip).map_err(|e| format!("{}: {e}", zip.display())).and_then(|z| package::install(&z, dir));
    let mut s = STATUS.lock().unwrap();
    s.installs += r.is_ok() as u32;
    s.error = r.err();
}

/// A zip the player chose or dropped on the window; false = not this package's.
pub fn import(zip: &Path) -> bool {
    let ours = std::fs::read(zip).is_ok_and(|z| package::is_ours(&z));
    if ours { install(zip, &dir()); }
    ours
}

/// The zip from the file picker; another one is refused in the mod's row.
pub fn chosen(zip: &Path) {
    if !import(zip) { STATUS.lock().unwrap().error = Some("This is not Lionbanner's Building Interiors.".into()); }
}

/// Downloads his release in the background and installs it.
pub fn get() {
    if STATUS.lock().unwrap().getting.replace(0.0).is_some() { return; }
    let a = crate::update::Asset { file: package::FILE.into(), size: package::SIZE, sha: package::SHA256.into(), url: package::URL.into(), ..Default::default() };
    let dir = dir();
    std::thread::spawn(move || {
        let file = crate::paths::app_data().join("downloads").join(&a.file);
        match crate::update::download(&a, &file, &|p| STATUS.lock().unwrap().getting = Some(p)) {
            Ok(()) => install(&file, &dir),
            Err(e) => STATUS.lock().unwrap().error = Some(e),
        }
        let _ = std::fs::remove_file(&file);
        STATUS.lock().unwrap().getting = None;
    });
}

/// The package in a running app.
#[derive(Default)]
pub struct Hook {
    rooms: Option<Rooms>,
    /// Its sheet's bind group in `Gfx::groups`, and the sheet's size.
    sheet: (u32, [f32; 2]),
    loading: Option<Receiver<Result<Rooms, String>>>,
    /// The `Status::installs` that is loaded or loading.
    tried: Option<u32>,
    /// Something of it moved: the map's objects and changed tiles are drawn anew this frame.
    pub redraw: bool,
}

/// The map as the package sees it.
struct Map<'a> { app: &'a App, play: &'a Play }
impl package::World for Map<'_> {
    fn tile(&self, x: i32, y: i32) -> Option<Tile<'_>> {
        let n = replay::N as i32;
        if !(0..n).contains(&x) || !(0..n).contains(&y) { return None; }
        let r = &self.play.world.tiles[(y * n + x) as usize];
        if matches!(r[3], 0 | 38) { return None; }
        let s = self.play.gm.tile(r[3], r[4], r[6]).0?;
        Some(Tile { sprite: &self.app.names[s], tall: self.app.sprites[s].h, lift: r[5] as f32 * 2.0, site: r[15] != 0 })
    }
}

/// Tile i of an open building (Tiles::tris): its look and the sprite of the ground under it.
pub fn tile(rooms: &Rooms, w: &replay::World, gm: &replay::Gm, i: usize) -> Option<(f32, Option<usize>)> {
    let Look { alpha, ground } = rooms.look((i % replay::N) as i32, (i / replay::N) as i32)?;
    Some((alpha, ground.and_then(|(x, y)| { let r = &w.tiles[y as usize * replay::N + x as usize]; gm.tile(r[3], r[4], r[6]).0 })))
}

impl Hook {
    pub fn loaded(&self) -> Option<&Rooms> { self.rooms.as_ref() }

    /// Would object sprite `s` at `pos` in map row `row` hang in an open room (App::rebuild_objs)?
    pub fn hides(&mut self, names: &[String], sprites: &[crate::Sprite], s: usize, pos: [f32; 2], row: i32) -> bool {
        let Some(r) = self.rooms.as_mut().filter(|r| r.any()) else { return false };
        let q = &sprites[s];
        let (x, y) = (pos[0] - q.px * q.w, pos[1] + q.py * q.h);
        r.hides(&names[s], [x, y - q.h, x + q.w, y], row)
    }
}

impl App {
    /// Every frame of a game: what is under the mouse, and what opens or closes for it.
    pub fn rooms_frame(&mut self, dt: f32) {
        self.rooms_load();
        let Some(mut rooms) = self.rooms.rooms.take() else { return };
        if let Some(mut p) = self.play.take() {
            let busy = !on() || self.menu.is_some() || self.end.scoring() || self.cam.drag || self.drag_from.is_some() || !self.cam.cursor_in && !crate::scripted()
                || self.ui.as_ref().is_some_and(|u| u.over(self.cam.cursor) || u.selected_mapper().is_some());
            let under = (!busy).then(|| {
                let [x, y] = self.cam.tile_at(p.world.rot);
                let (x, y) = replay::to_west_pub(p.world.rot, x as i16, y as i16);
                (x as i32, y as i32)
            });
            let changed = rooms.step(&Map { app: self, play: &p }, (p.world.rot / 2).rem_euclid(4) as usize, under, dt);
            self.rooms.redraw |= rooms.any() || !changed.is_empty();
            p.dirty.extend(changed.into_iter().map(|(x, y)| y as usize * replay::N + x as usize));
            self.play = Some(p);
        }
        self.rooms.rooms = Some(rooms);
    }

    /// Loads the package off the UI thread once it is there and switched on, and its sheet onto the graphics card.
    fn rooms_load(&mut self) {
        let installs = status().installs;
        if on() && self.rooms.tried != Some(installs) && self.rooms.loading.is_none() && installed() {
            self.rooms.tried = Some(installs);
            let ((tx, rx), dir) = (channel(), dir());
            std::thread::spawn(move || { let _ = tx.send(Rooms::load(&dir)); });
            self.rooms.loading = Some(rx);
        }
        let Some(rx) = &self.rooms.loading else { return };
        // scripted runs click and shoot by frame number
        let Some(r) = (if crate::scripted() { rx.recv().ok() } else { rx.try_recv().ok() }) else { return };
        self.rooms.loading = None;
        match (r, &mut self.gfx) {
            (Ok(mut r), Some(g)) => {
                let ([w, h], pixels) = r.take_sheet();
                let group = sheet_group(g, w, h, &pixels);
                // a new version takes the old one's place
                let i = if self.rooms.sheet.0 > 0 { g.groups[self.rooms.sheet.0 as usize] = group; self.rooms.sheet.0 } else { g.groups.push(group); g.groups.len() as u32 - 1 };
                self.rooms.sheet = (i, [w as f32, h as f32]);
                if self.rooms.rooms.replace(r).is_some() { // whatever was open closes at once
                    if let Some(p) = &mut self.play { p.dirty.extend(0..replay::N * replay::N); }
                }
            }
            (Ok(_), None) => {}
            (Err(e), _) => eprintln!("rooms: {e}"),
        }
    }

    /// The open rooms' pictures: (row, layer within the row, triangles).
    pub(crate) fn rooms_draw(&mut self, gm: &replay::Gm) -> Vec<(i32, i32, Vec<Tri>)> {
        let Some(pieces) = self.rooms.rooms.as_mut().filter(|r| r.any()).map(Rooms::draw) else { return vec![] };
        let (group, [tw, th]) = self.rooms.sheet;
        pieces.into_iter().map(|p| {
            let (color, mut out) = ([1.0, 1.0, 1.0, p.alpha], vec![]);
            match p.picture {
                Picture::Sheet(r) => {
                    let [x, y, w, h] = r.map(|v| v as f32);
                    let v = |i: f32, j: f32| Vert { pos: [p.at[0] + i * w, p.at[1] + j * h], uv: [(x + i * w) / tw, (y + j * h) / th], color, team: [0.0; 4] };
                    out.extend([(group, [v(0.0, 0.0), v(1.0, 0.0), v(1.0, 1.0)]), (group, [v(0.0, 0.0), v(1.0, 1.0), v(0.0, 1.0)])]);
                }
                Picture::Game(name, k) => if let Some(s) = gm.named(&name) { self.push_c(&mut out, s, p.at, k, color, [0.0; 4]); }
            }
            (p.row, p.layer, out)
        }).collect()
    }
}

fn sheet_group(g: &Gfx, w: u32, h: u32, px: &[u8]) -> wgpu::BindGroup {
    use wgpu::util::DeviceExt;
    let d = &g.device;
    let tex = |w, h, format, px: &[u8]| d.create_texture_with_data(&g.queue, &wgpu::TextureDescriptor {
        label: Some("rooms"), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1,
        dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[],
    }, Default::default(), px).create_view(&Default::default());
    let sampler = d.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
    crate::loader::group(d, &g.pipeline.get_bind_group_layout(0), &g.screen_buf, &sampler, &tex(w, h, wgpu::TextureFormat::Rgba8UnormSrgb, px), &tex(1, 1, wgpu::TextureFormat::Rgba8Unorm, &[0, 0, 0, 255]))
}

/// Its author's website, and as the Mods page writes it.
pub fn website() -> (&'static str, &'static str) { (package::WEBSITE, package::WEBSITE.trim_start_matches("https://").trim_end_matches('/')) }

/// Text and button of its row on the Mods page (menu/extras.rs).
pub fn row() -> (String, bool, Option<&'static str>) {
    let s = status();
    match (s.getting, installed()) {
        (Some(f), _) => (crate::lang::trf("Downloading: {} %", &[&((f * 100.0) as i32)]), true, None),
        (None, true) => ("Rest the mouse on a building to look inside. By Lionbanner. Only you see it, it changes no rules.".into(), true, None),
        (None, false) => match s.error {
            Some(e) => (crate::lang::trf("Not installed: {}", &[&e]), false, Some("Get")),
            None => ("Rest the mouse on a building to look inside. By Lionbanner: Get downloads it from his GitHub page (65 MB).".into(), true, Some("Get")),
        },
    }
}
