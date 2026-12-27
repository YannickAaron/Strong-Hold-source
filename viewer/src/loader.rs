//! Start-up loading off the UI thread. `Atlases`: the map atlases' GPU upload (15 BC7 atlases + 14 masks, 1.3 GB)
//! on a worker thread, so the menu shows at once; `tables`: load_tables' parse of sprites.tsv cached as binary.
use std::sync::mpsc::{channel, Receiver};

/// Bytes per write_texture call: a memcpy into wgpu's staging memory, then the worker's own submit queues the GPU
/// copy, so a UI frame waits at most for one chunk's copy (not for 1.3 GB at its first submit).
const CHUNK: usize = 8 << 20;

/// Atlases compiled into the app, after the export's (our own art, not from any game: art/sassanid/PROVENANCE.md;
/// built by re/scripts/sassanid/build_atlas.py): name, BC7 colour (width, height as u32 LE, then a zlib stream), BC1
/// team-colour mask (zlib), sprites.tsv rows with atlas 0 = this atlas.
pub const BUNDLED: [(&str, &[u8], &[u8], &str); 1] = [("sassanid", include_bytes!("../assets/sassanid/sassanid.bc.z"),
    include_bytes!("../assets/sassanid/sassanid_m.bc.z"), include_str!("../assets/sassanid/sassanid.tsv"))];

/// A BUNDLED colour stream's (width, height).
pub fn bundled_size(colour: &[u8]) -> (u32, u32) {
    let u = |o: usize| u32::from_le_bytes(colour[o..o + 4].try_into().unwrap());
    (u(0), u(4))
}

/// A BUNDLED stream's raw BC blocks (the colour's after its 8-byte size).
pub fn inflate(z: &[u8]) -> Vec<u8> { miniz_oxide::inflate::decompress_to_vec_zlib(z).expect("bundled atlas") }

/// Appends the BUNDLED atlases and their sprites to the export's tables (the export's atlas indices stay).
pub fn bundle((atlases, sprites): &mut (Vec<crate::Atlas>, Vec<(String, crate::Sprite)>)) {
    for (name, colour, _, rows) in BUNDLED {
        let i = atlases.len() as u32;
        let (w, h) = bundled_size(colour);
        atlases.push(crate::Atlas { name: name.into(), w, h });
        sprites.extend(rows.lines().map(|l| { let (n, mut s) = crate::sprite_row(l); s.atlas += i; (n, s) }));
    }
}

/// The map atlases uploading on a worker thread (read, create_texture, write_texture in `CHUNK`s through the cloned
/// Device / Queue). Until an atlas is in, its slot in Gfx.groups is `placeholder` (transparent: nothing drawn).
pub struct Atlases { rx: Receiver<(usize, wgpu::BindGroup)>, pub placeholder: wgpu::BindGroup, done: usize, total: usize }

impl Atlases {
    /// `bgl` / `screen` / `sampler` / `black` (the no-mask texture) as init_gfx builds the sprite bind groups.
    pub fn start(device: &wgpu::Device, queue: &wgpu::Queue, bgl: &wgpu::BindGroupLayout, screen: &wgpu::Buffer, sampler: &wgpu::Sampler,
        black: &wgpu::TextureView, atlases: &[crate::Atlas]) -> Self {
        let clear = wgpu::util::DeviceExt::create_texture_with_data(device, queue, &wgpu::TextureDescriptor {
            label: Some("not loaded"), size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1,
            dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[],
        }, Default::default(), &[0; 4]).create_view(&Default::default());
        let placeholder = group(device, bgl, screen, sampler, &clear, black);
        // masks.tsv: atlas index, w, h, unity format (10 = DXT1, 12 = DXT5). Missing file = old export, no masks.
        let masks: Vec<(usize, u32, u32, u32)> = std::fs::read_to_string(crate::cache_dir().join("masks.tsv")).unwrap_or_default().lines()
            .map(|l| { let c: Vec<u32> = l.split('\t').map(|v| v.parse().unwrap()).collect(); (c[0] as usize, c[1], c[2], c[3]) }).collect();
        // every colour atlas is BC7 (DE's, and ours)
        let jobs: Vec<(String, u32, u32)> = atlases.iter().map(|a| (a.name.clone(), a.w, a.h)).collect();
        let (tx, rx) = channel();
        let dev = (device.clone(), queue.clone());
        let (bgl, screen, sampler, black, total) = (bgl.clone(), screen.clone(), sampler.clone(), black.clone(), jobs.len());
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            let read = |n: &str| std::fs::read(crate::cache_dir().join(format!("{n}.bc"))).unwrap(); // a custom lord's atlas: an absolute path
            for (i, (name, w, h)) in jobs.into_iter().enumerate() {
                let own = BUNDLED.iter().find(|b| b.0 == name);
                // a custom lord's atlas (custom_lords::add_sprites: a full path) has its BC1 mask next to it
                let custom = std::path::Path::new(&name).is_absolute() && std::path::Path::new(&format!("{name}_m.bc")).is_file();
                // the export's: BC, or ASTC in an "all devices" IPA (texfmt); ours and a custom lord's: BC, decoded
                // where the GPU can't read it
                let fit = |f, d: &[u8], w, h| { let (f, d) = crate::texfmt::fit(f, d, w, h); upload(&dev, &name, &d, w, h, f) };
                let mask = match own {
                    Some(b) => Some(fit(wgpu::TextureFormat::Bc1RgbaUnorm, &inflate(b.2), w, h)),
                    None if custom => Some(fit(wgpu::TextureFormat::Bc1RgbaUnorm, &read(&format!("{name}_m")), w, h)),
                    None => masks.iter().find(|m| m.0 == i).map(|&(_, mw, mh, f)| upload(&dev, &name, &read(&format!("{name}_m")), mw, mh, crate::texfmt::mask(f == 12))),
                };
                let tex = match own {
                    Some(b) => fit(wgpu::TextureFormat::Bc7RgbaUnormSrgb, &inflate(&b.1[8..]), w, h),
                    None if custom => fit(wgpu::TextureFormat::Bc7RgbaUnormSrgb, &read(&name), w, h),
                    None => upload(&dev, &name, &read(&name), w, h, crate::texfmt::colour()),
                };
                if tx.send((i, group(&dev.0, &bgl, &screen, &sampler, &tex, mask.as_ref().unwrap_or(&black)))).is_err() { return; }
            }
            println!("uploaded {total} atlases + {} masks in {:.2}s (worker thread)", masks.len(), t0.elapsed().as_secs_f32());
        });
        Atlases { rx, placeholder, done: 0, total }
    }

    /// Puts the atlases that finished since the last call into `groups`. Once per frame.
    pub fn take(&mut self, groups: &mut [wgpu::BindGroup]) {
        for (i, g) in self.rx.try_iter() { groups[i] = g; self.done += 1; }
    }
    /// 0..1 while uploading, None when all are in.
    pub fn progress(&self) -> Option<f32> { (self.done < self.total).then(|| self.done as f32 / self.total as f32) }
}

/// A sprite bind group as init_gfx makes them: screen uniform, atlas, sampler, team-colour mask.
pub fn group(d: &wgpu::Device, bgl: &wgpu::BindGroupLayout, screen: &wgpu::Buffer, sampler: &wgpu::Sampler, tex: &wgpu::TextureView, mask: &wgpu::TextureView) -> wgpu::BindGroup {
    d.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None, layout: bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: screen.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(tex) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(sampler) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(mask) },
        ],
    })
}

/// Raw blocks (BC / ASTC / RGBA8, texfmt) → texture, in `CHUNK`-sized bands of block rows. Unity row order = wgpu v
/// order (README).
fn upload(dq: &(wgpu::Device, wgpu::Queue), name: &str, data: &[u8], w: u32, h: u32, format: wgpu::TextureFormat) -> wgpu::TextureView {
    let (device, queue) = dq;
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(name), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[],
    });
    let (row, rows, _) = crate::texfmt::layout(format, w, h);
    let (row, bh) = (row as usize, format.block_dimensions().1);
    let band = (CHUNK / row).max(1) as u32;
    let mut y = 0;
    while y < rows {
        let n = band.min(rows - y);
        let off = y as usize * row;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: y * bh, z: 0 }, aspect: wgpu::TextureAspect::All },
            &data[off..off + n as usize * row],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row as u32), rows_per_image: Some(n) },
            wgpu::Extent3d { width: w, height: n * bh, depth_or_array_layers: 1 },
        );
        y += n;
        queue.submit([]);
        std::thread::sleep(std::time::Duration::from_millis(2)); // ponytail: fixed pacing (~4 GB/s ceiling); tune if the menu stutters
    }
    tex.create_view(&Default::default())
}

/// `load_tables`' result from `tables.bin` next to the export (written by `save`), when it was made from this
/// sprites.tsv / atlases.tsv (their length and hash). Text parsing of the 20 MB sprites.tsv: 0.18 s; this: ~0.03 s.
pub mod tables {
    use crate::{Atlas, Sprite};
    use std::hash::{Hash, Hasher};

    fn key(dir: &std::path::Path) -> Option<u64> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for f in ["atlases.tsv", "sprites.tsv"] { std::fs::read(dir.join(f)).ok()?.hash(&mut h); }
        Some(h.finish())
    }

    pub fn load(dir: &std::path::Path) -> Option<(Vec<Atlas>, Vec<(String, Sprite)>)> {
        let b = std::fs::read(dir.join("tables.bin")).ok()?;
        let mut r = Rd(&b, 0);
        if r.u64()? != key(dir)? { return None; }
        let atlases = (0..r.u32()?).map(|_| Some(Atlas { name: r.str()?, w: r.u32()?, h: r.u32()? })).collect::<Option<Vec<_>>>()?;
        let sprites = (0..r.u32()?).map(|_| {
            let name = r.str()?;
            let (atlas, [x, y, w, h, px, py]) = (r.u32()?, [r.f32()?, r.f32()?, r.f32()?, r.f32()?, r.f32()?, r.f32()?]);
            let mesh = (0..r.u32()?).map(|_| Some([r.f32()?, r.f32()?])).collect::<Option<Vec<_>>>()?;
            Some((name, Sprite { atlas, x, y, w, h, px, py, mesh }))
        }).collect::<Option<Vec<_>>>()?;
        Some((atlases, sprites))
    }

    /// Writes the cache; a read-only export (the .app's bundled copy) just keeps parsing.
    pub fn save(dir: &std::path::Path, (atlases, sprites): &(Vec<Atlas>, Vec<(String, Sprite)>)) {
        let Some(k) = key(dir) else { return };
        let mut o = k.to_le_bytes().to_vec();
        let s = |o: &mut Vec<u8>, s: &str| { o.extend((s.len() as u32).to_le_bytes()); o.extend(s.as_bytes()); };
        o.extend((atlases.len() as u32).to_le_bytes());
        for a in atlases { s(&mut o, &a.name); o.extend(a.w.to_le_bytes()); o.extend(a.h.to_le_bytes()); }
        o.extend((sprites.len() as u32).to_le_bytes());
        for (n, p) in sprites {
            s(&mut o, n);
            o.extend(p.atlas.to_le_bytes());
            for v in [p.x, p.y, p.w, p.h, p.px, p.py] { o.extend(v.to_le_bytes()); }
            o.extend((p.mesh.len() as u32).to_le_bytes());
            for v in p.mesh.iter().flatten() { o.extend(v.to_le_bytes()); }
        }
        let tmp = dir.join("tables.bin.tmp");
        if std::fs::write(&tmp, &o).is_ok() { let _ = std::fs::rename(tmp, dir.join("tables.bin")); }
    }

    struct Rd<'a>(&'a [u8], usize);
    impl Rd<'_> {
        fn take<const N: usize>(&mut self) -> Option<[u8; N]> { let v = self.0.get(self.1..self.1 + N)?.try_into().ok()?; self.1 += N; Some(v) }
        fn u32(&mut self) -> Option<u32> { self.take().map(u32::from_le_bytes) }
        fn u64(&mut self) -> Option<u64> { self.take().map(u64::from_le_bytes) }
        fn f32(&mut self) -> Option<f32> { self.take().map(f32::from_le_bytes) }
        fn str(&mut self) -> Option<String> {
            let n = self.u32()? as usize;
            let s = String::from_utf8(self.0.get(self.1..self.1 + n)?.to_vec()).ok()?;
            self.1 += n;
            Some(s)
        }
    }
}

#[cfg(feature = "live")]
use crate::{menu, skirmish, live, saves, achievements, engine_view};
#[cfg(feature = "live")]
use std::path::PathBuf;

/// Everything needed to finish the start is captured at the click, including which mission
/// the briefing belongs to. Menu navigation can continue while the worker is running.
#[cfg(feature = "live")]
pub(crate) enum Request {
    Skirmish(skirmish::Lobby),
    Load(PathBuf),
    Mission { id: i32, from_story: bool },
    ChangeDifficulty { id: i32, difficulty: i32 },
    FreeBuild(PathBuf, skirmish::FreeBuild),
    Scenario(PathBuf, i32),
    Trail(i32, i32, i32),
    Tutorial,
}

#[cfg(feature = "live")]
type Prepared = Result<(Request, shc_sim::mem::Mem, saves::Sidecars), StartError>;

#[cfg(feature = "live")]
#[derive(Debug)]
struct StartError { message: String, fallback_menu: bool }

#[cfg(feature = "live")]
impl Request {
    fn prepare(self) -> Prepared {
        let mut saved = saves::Sidecars::default();
        let m = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match &self {
            Self::Skirmish(l) => skirmish::start(l),
            Self::Load(f) => {
                let (m, sidecars) = saves::load(f)?;
                saved = sidecars;
                crate::custom_lords::restore(&m);
                Ok(m)
            }
            Self::Mission { id, .. } => skirmish::start_mission(*id, 1),
            Self::ChangeDifficulty { id, difficulty } => skirmish::start_mission(*id, *difficulty),
            Self::FreeBuild(map, fb) => skirmish::start_solo(map, fb, None),
            Self::Scenario(map, d) => skirmish::start_solo(map, &Default::default(), Some(*d)),
            Self::Trail(t, id, d) => menu::trail_menu::start(*t, *id, *d),
            Self::Tutorial => skirmish::start_tutorial(),
        })).unwrap_or_else(|e| Err(skirmish::panic_text(e))).map_err(|message| StartError {
            message, fallback_menu: matches!(self, Self::Trail(..) | Self::Tutorial | Self::Skirmish(_)),
        })?;
        Ok((self, m, saved))
    }
}

/// Only one background start at a time. Inline starts never consume the pending result.
#[derive(Default)]
pub struct Loading {
    #[cfg(feature = "live")]
    job: Option<(Receiver<Prepared>, std::time::Instant)>,
}
#[cfg(feature = "live")]
impl Loading {
    pub fn in_progress(&self) -> bool { self.job.is_some() }

    fn start(&mut self, request: Request, inline: bool) -> Option<Prepared> {
        if inline { return Some(request.prepare()); }
        if self.in_progress() { return None; }
        let (tx, rx) = channel();
        input_log!("loading start");
        std::thread::spawn(move || {
            let result = request.prepare();
            crate::audio::forward(shc_sim::sound::drain()); // setup sounds are thread-local
            let _ = tx.send(result);
        });
        self.job = Some((rx, std::time::Instant::now()));
        None
    }

    fn poll(&mut self) -> Option<Prepared> {
        use std::sync::mpsc::TryRecvError;
        let (rx, t0) = self.job.as_ref()?;
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(StartError { message: "Game setup stopped unexpectedly".into(), fallback_menu: false }),
        };
        input_log!("loading finished ok={} ms={}", result.is_ok(), t0.elapsed().as_millis());
        println!("game setup on the worker thread: {:.2}s", t0.elapsed().as_secs_f32());
        self.job = None;
        Some(result)
    }
}

/// Initial viewer state. The default is a running game at the configured speed.
/// A saved campaign/trail's identity comes from Live::mission, independently of a briefing.
#[derive(Default)]
pub(crate) struct Session {
    pub cam: Option<(i16, i16)>,
    pub paused: bool,
    pub rate: Option<f32>,
    pub actions: Vec<[i32; 3]>,
    pub lobby: Option<crate::skirmish::Lobby>,
    pub trail: Option<(i32, i32, i32)>, // LAN co-op and --trail have no mission sidecar
    pub solo: Option<(std::path::PathBuf, Option<i32>)>, // None difficulty = Free Build
    pub tutorial: bool,
    pub editor: Option<crate::menu::editor::Hud>,
}

#[cfg(feature = "live")]
const HIDE: [i32; 3] = [1045, 1, 1];
#[cfg(feature = "live")]
const BEGIN: [[i32; 3]; 2] = [[1045, 0, 0], [1071, 0, 0]]; // show objectives, then reset time

#[cfg(feature = "live")]
impl crate::App {
    pub(crate) fn menu_start(&mut self, request: Request) {
        let inline = crate::scripted() || matches!(request, Request::Tutorial);
        self.begin_start(request, inline);
    }

    pub(crate) fn begin_start(&mut self, request: Request, inline: bool) {
        if let Some(result) = self.loading.start(request, inline) { self.finish_start(result); }
    }

    /// Start on the initial briefing. A mid-game briefing uses Go::Resume without these actions.
    pub(crate) fn begin_briefing(&mut self, difficulty: i32) {
        if !crate::scripted() && self.loading.in_progress() { return; }
        if let Some((id, ..)) = self.campaign.filter(|&(_, d, _)| d != difficulty) {
            self.menu_start(Request::ChangeDifficulty { id, difficulty });
            return;
        }
        self.menu = None;
        if let Some(p) = &mut self.play {
            if let Some(l) = &p.live { for a in BEGIN { l.send(live::Cmd::Action(a)); } }
            p.playing = true;
        }
    }

    /// Only successful preparation replaces a session. Both execution paths finish here on the UI thread.
    fn finish_start(&mut self, result: Prepared) {
        let (request, m, saved) = match result {
            Ok(start) => start,
            Err(e) => {
                if e.fallback_menu { self.menu.get_or_insert_with(menu::Menu::main); }
                if let Some(menu) = &mut self.menu { menu.error = Some(e.message); }
                else { eprintln!("game setup: {}", e.message); } // QuickLoad without a menu
                return;
            }
        };
        let mut session = Session::default();
        let mut briefing = None;
        let mut counters = None;
        let l = match request {
            Request::Load(_) => {
                counters = Some(achievements::saved_counters(&m));
                let mut l = live::Live::from_mem(m);
                l.hill = saved.hill;
                l.mission = saved.mission;
                if l.hill.is_none() && l.mission.is_none() {
                    l.learning=crate::opponent::Session::start(l.mem(),saved.learning.as_deref(),false);
                }
                l
            }
            Request::Skirmish(lobby) => {
                if lobby.competitive { session.rate = Some(skirmish::COMPETITIVE_SPEED as f32); }
                let hill = lobby.hill;
                session.lobby = Some(lobby);
                let mut live=live::Live::from_mem(m).with_hill(hill);
                if hill==0 { live.learning=crate::opponent::Session::start(live.mem(),None,true); }
                live
            }
            Request::Mission { id, from_story } => {
                briefing = Some(menu::Menu::briefing(id, from_story));
                session.campaign(m, id, 1)
            }
            Request::ChangeDifficulty { id, difficulty } => {
                let l = session.campaign(m, id, difficulty);
                session.actions.extend(BEGIN);
                session.paused = false;
                l
            }
            Request::Trail(t, id, d) => {
                briefing = menu::Menu::trail_brief(t, id, d, false); // None for co-op
                session.cam = engine_view(&m);
                session.paused = briefing.is_some();
                session.actions = menu::trail_menu::start_actions(t);
                let mut l = live::Live::from_mem(m);
                l.mission = Some(saves::Mission::Trail(t, id, d));
                l
            }
            Request::FreeBuild(map, _) => {
                session.cam = engine_view(&m);
                session.solo = Some((map, None));
                session.actions.push(HIDE);
                live::Live::from_mem(m)
            }
            Request::Scenario(map, d) => {
                briefing = Some(menu::Menu::scenario_briefing(map.clone(), d, false));
                session.cam = engine_view(&m);
                session.solo = Some((map, Some(d)));
                session.paused = true;
                session.actions.push(HIDE);
                live::Live::from_mem(m)
            }
            Request::Tutorial => {
                session.cam = engine_view(&m);
                session.tutorial = true;
                live::Live::from_mem(m)
            }
        };
        self.menu = briefing;
        self.start_live(l, session);
        if let Some(ach) = counters { achievements::save_loaded(ach); }
    }
}

#[cfg(feature = "live")]
impl Session {
    /// --mission also starts paused, but without opening a briefing.
    pub(crate) fn campaign(&mut self, m: shc_sim::mem::Mem, id: i32, d: i32) -> live::Live {
        self.cam = engine_view(&m);
        self.paused = true;
        self.actions.push(HIDE);
        let mut l = live::Live::from_mem(m);
        l.mission = Some(saves::Mission::Campaign(id, d));
        l
    }
}

impl crate::App {
    /// Once per frame: finished map atlases into the bind groups; a background game start that is in continues.
    pub(crate) fn loading_tick(&mut self) {
        if let Some(g) = &mut self.gfx {
            if let Some(l) = &mut g.loading { l.take(&mut g.groups); }
            if g.loading.as_ref().is_some_and(|l| l.progress().is_none()) { g.loading = None; }
        }
        #[cfg(feature = "live")]
        if let Some(result) = self.loading.poll() { self.finish_start(result); }
    }
}

#[cfg(all(test, feature = "live"))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait<T>(mut poll: impl FnMut() -> Option<T>) -> T {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(value) = poll() { return value; }
            assert!(Instant::now() < until, "startup stalled");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn failure_disconnect_and_retry() {
        let mut loading = Loading::default();
        let missing = || Request::Load(PathBuf::new());
        let inline = loading.start(missing(), true).unwrap().err().unwrap();
        assert!(!loading.in_progress());
        let (tx, rx) = channel();
        loading.job = Some((rx, Instant::now()));
        assert!(loading.poll().is_none() && loading.in_progress());
        drop(tx);
        assert!(loading.poll().unwrap().is_err());
        for _ in 0..2 {
            assert!(!loading.in_progress());
            assert!(loading.start(missing(), false).is_none());
            assert!(loading.in_progress());
            assert!(loading.start(Request::Load("second.sav".into()), false).is_none()); // ignored while busy
            let err = wait(|| loading.poll()).err().unwrap();
            assert_eq!(err.message, inline.message);
            assert!(loading.poll().is_none());
        }
    }

    fn app() -> Option<crate::App> {
        if !["sprites.tsv", "atlases.tsv"].iter().all(|f| crate::cache_dir().join(f).is_file()) { return None; }
        skirmish::set_test_profile(std::env::temp_dir().join("shc-session-start-test"));
        Some(crate::App::with_assets())
    }

    fn complete(app: &mut crate::App) {
        wait(|| { app.loading_tick(); (!app.loading.in_progress()).then_some(()) });
    }

    /// No UI tick or Run command between installation and this first frame. The startup
    /// commands alone must produce the paused redraw, at exactly the original world tick.
    fn paused_frame(app: &mut crate::App) {
        let p = app.play.as_mut().unwrap();
        assert!(!p.playing && app.menu.is_some());
        let worker = p.live.as_mut().unwrap();
        let tick = worker.tick;
        let first = wait(|| worker.frames().into_iter().next());
        assert_eq!((first.tick, first.hud.game_paused), (tick, 1));
    }

    #[test]
    fn campaign_inline_and_worker_start_paused() {
        if !skirmish::maps_dir().join("crusaders_mission1a.map").exists() { return; }
        let Some(mut app) = app() else { return };
        for inline in [true, false] {
            app.begin_start(Request::Mission { id: 1, from_story: false }, inline);
            assert_eq!(app.loading.in_progress(), !inline);
            complete(&mut app);
            assert_eq!(app.campaign, Some((1, 1, false)));
            paused_frame(&mut app);
            app.begin_start(Request::Load(PathBuf::new()), inline);
            complete(&mut app);
            assert!(app.menu.as_ref().unwrap().error.is_some());
            assert!(!app.play.as_ref().unwrap().playing);
            assert_eq!(app.campaign, Some((1, 1, false)));
            if inline {
                app.begin_briefing(1); // same difficulty resumes the existing game
                assert!(app.menu.is_none() && app.play.as_ref().unwrap().playing && !app.loading.in_progress());
            }
        }
        app.begin_start(Request::ChangeDifficulty { id: 1, difficulty: 2 }, false);
        app.campaign = None; // navigation during the load must not change its captured identity
        complete(&mut app);
        assert_eq!(app.campaign, Some((1, 2, false)));
        assert!(app.menu.is_none() && app.play.as_ref().unwrap().playing);
        if skirmish::maps_dir().join("A New Land.map").exists() {
            app.begin_start(Request::Trail(0, 0, 1), false);
            complete(&mut app);
            assert!(app.campaign.is_none());
            assert_eq!(app.trail, Some((0, 0, 1, false)));
            paused_frame(&mut app);
        }
    }

    #[test]
    fn scenario_zero_is_distinct_from_free_build_and_competitive_start() {
        let Some((scenario, _)) = skirmish::solo_maps(1, false, true).into_iter().next() else { return };
        let Some((free, _)) = skirmish::solo_maps(3, false, true).into_iter().next() else { return };
        let Some(mut app) = app() else { return };
        app.begin_start(Request::Scenario(scenario.clone(), 0), true);
        paused_frame(&mut app);
        assert_eq!(app.scenario, Some((scenario, 0, false)));
        app.begin_start(Request::FreeBuild(free.clone(), Default::default()), true);
        assert_eq!(app.solo, Some((free, 0)));
        assert!(app.scenario.is_none() && app.menu.is_none() && app.play.as_ref().unwrap().playing);
        let map = skirmish::maps_dir().join("Crater Lake.map");
        if !map.is_file() { return; }
        let mut lobby = skirmish::Lobby::new(map);
        lobby.competitive = true;
        app.begin_start(Request::Skirmish(lobby), true);
        assert!(app.solo.is_none() && app.last_lobby.is_some());
        let p = app.play.as_mut().unwrap();
        assert_eq!(p.rate, skirmish::COMPETITIVE_SPEED as f32);
        let worker = p.live.as_mut().unwrap();
        assert_eq!(wait(|| worker.frames().into_iter().next()).hud.speed, p.rate);
    }
}

/// "Loading..." while a game start loads, "Loading graphics N %" while map atlases upload (bottom left).
pub fn overlay(l: &Loading, g: &crate::Gfx, ui: Option<&mut crate::hud::Ui>, mut hud: Vec<crate::hud::HudTri>) -> Vec<crate::hud::HudTri> {
    let Some(ui) = ui else { return hud };
    #[cfg(feature = "live")]
    let busy = l.job.is_some();
    #[cfg(not(feature = "live"))]
    let busy = { let _ = l; false };
    let gfx = g.loading.as_ref().and_then(|a| a.progress());
    if !busy && gfx.is_none() { return hud; }
    let sz = crate::win_size(&g.window).to_logical::<f32>(g.window.scale_factor());
    let s = crate::ux::hud_scale(sz.width, sz.height); // the HUD's scale (Ui::draw drops glyphs when ui.s changes)
    (ui.s, ui.w, ui.h) = (s, sz.width, sz.height);
    let text = match gfx { Some(p) if busy => format!("Loading...   graphics {:.0} %", p * 100.0), Some(p) => format!("Loading graphics {:.0} %", p * 100.0), None => "Loading...".into() };
    let (x, y) = (24.0 * s, sz.height - 24.0 * s);
    ui.panel(&mut hud, [x - 10.0 * s, y - 40.0 * s, x + 420.0 * s, y + 16.0 * s], s);
    ui.text_sh(&mut hud, &text, x, y, 26.0, 0.0, [0xef as f32 / 255.0, 0xf3 as f32 / 255.0, 0xc6 as f32 / 255.0, 1.0]);
    hud
}
