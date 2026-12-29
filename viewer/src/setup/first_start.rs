//! The first start on Linux: finds the game Steam installed (through Proton) and exports what the app reads, with a progress
//! bar. Not found, no space or another version of the game: says so, with the folder picker, Steam and Check Again. No sign-in
//! and no download as on the Mac (window.rs): Steam itself runs here.
//! The window is drawn into a picture on the CPU with a font of the system: the game's font is only there after the export.
use super::Dirs;
use crate::paths;
use std::{path::PathBuf, sync::{mpsc, Arc, Mutex}, time::{Duration, Instant}};
use winit::{application::ApplicationHandler, dpi::LogicalSize, event::{ElementState, MouseButton, WindowEvent}, event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, NamedKey}, window::{Window, WindowId}};

const W: f32 = 680.0;
const H: f32 = 380.0;
const TITLE: &str = "Strong Hold: First-Time Setup";
type Rgb = [u8; 3];
const LEATHER: Rgb = [31, 22, 14];
const GOLD: Rgb = [219, 181, 97];
const PARCHMENT: Rgb = [237, 224, 194];
const CRIMSON: Rgb = [140, 31, 23];
const BROWN: Rgb = [74, 55, 36];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act { Choose, Steam, Again, Quit }
impl Act {
    fn label(self) -> &'static str { match self { Act::Choose => "Choose Game Folder…", Act::Steam => "Open Steam", Act::Again => "Check Again", Act::Quit => "Quit" } }
}

/// What the export says: step, 0..1, and how it ended.
type Progress = Arc<Mutex<(String, f32, Option<Result<(), String>>)>>;

/// The text and its buttons, the most likely one first; or the export at work.
enum Stage { Ask(String, Vec<Act>), Export(Progress) }

/// Until the data is ready (true) or the player gives up (false).
pub fn run(d: &Dirs) -> bool {
    let mut s = Setup { cache: d.cache.clone(), audio: d.audio.clone(), stage: Stage::Ask(String::new(), vec![]), font: font(), gfx: None, focus: 0, cursor: [-1.0; 2],
        shown: String::new(), picked: mpsc::channel(), done: false };
    s.check();
    let el = EventLoop::new().unwrap_or_else(|e| paths::fatal(&format!("Strong Hold needs a desktop to run on: {e}")));
    el.run_app(&mut s).unwrap_or_else(|e| paths::fatal(&e.to_string()));
    s.done
}

struct Setup {
    cache: PathBuf,
    audio: PathBuf,
    stage: Stage,
    font: Option<fontdue::Font>,
    gfx: Option<Gfx>,
    /// The button Return presses (Tab goes on), and the mouse in the window's units.
    focus: usize,
    cursor: [f32; 2],
    /// The progress line on the screen.
    shown: String,
    picked: (mpsc::Sender<Option<PathBuf>>, mpsc::Receiver<Option<PathBuf>>),
    done: bool,
}

struct Gfx { window: Arc<Window>, surface: wgpu::Surface<'static>, device: wgpu::Device, queue: wgpu::Queue, config: wgpu::SurfaceConfiguration, blit: wgpu::util::TextureBlitter }

/// What stands in the way, in words; None: the export can start. `free`: bytes on the disk.
fn obstacle(found: bool, free: Option<u64>) -> Option<(String, Vec<Act>)> {
    let need = super::needed(false);
    if !found {
        return Some(("Strong Hold plays with the graphics, sounds and maps of your own copy of Stronghold Crusader: Definitive Edition, and it isn't in your Steam library on this computer yet.\n\n\
            Install it with Steam, then press Check Again. If you have the game's folder from another computer, choose it.".into(), vec![Act::Steam, Act::Choose, Act::Again]));
    }
    let free = free.filter(|&f| f < need)?;
    Some((format!("Not enough disk space: {:.1} GB are free, setup needs about {:.1} GB.", free as f64 / 1e9, need as f64 / 1e9), vec![Act::Again, Act::Quit]))
}

/// A failed export, in words.
fn failure(e: &str) -> (String, Vec<Act>) {
    if e.contains("game version") {
        return ("This copy of the game is a different version than the one this app was made for. A newer version of this app will support it.".into(), vec![Act::Again, Act::Choose, Act::Quit]);
    }
    (format!("Couldn't read the game's files: {e}\n\nDetails: {}", paths::log_file().display()), vec![Act::Again, Act::Choose, Act::Quit])
}

impl Setup {
    /// Looks for the game; starts the export if nothing is in the way.
    fn check(&mut self) {
        let game = super::find_game();
        self.focus = 0;
        if let Some((why, acts)) = obstacle(game.is_some(), super::free_bytes(&paths::app_data())) { self.stage = Stage::Ask(why, acts); return; }
        let game = game.unwrap();
        println!("setup: reading the game's files from {}", game.display());
        let state: Progress = Arc::new(Mutex::new(("Starting".into(), 0.0, None)));
        let (s, cache, audio) = (state.clone(), self.cache.clone(), self.audio.clone());
        std::thread::spawn(move || {
            let r = shc_extract::run(&game, &cache, &audio, &mut |l, f| { let mut g = s.lock().unwrap(); (g.0, g.1) = (l.to_string(), f); });
            if let Err(e) = &r { eprintln!("setup: export failed: {e}"); }
            s.lock().unwrap().2 = Some(r.map_err(|e| e.to_string()));
        });
        self.stage = Stage::Export(state);
    }

    fn act(&mut self, a: Act, el: &ActiveEventLoop) {
        match a {
            Act::Quit => el.exit(),
            Act::Again => self.check(),
            Act::Steam => crate::update::open_url(format!("steam://install/{}", super::steam::APP)),
            Act::Choose => {
                let tx = self.picked.0.clone();
                // on a thread of its own: a window that stops answering is reported as hung
                std::thread::spawn(move || tx.send(rfd::FileDialog::new().set_title("Choose the \"Stronghold Crusader Definitive Edition\" folder").pick_folder()));
            }
        }
        self.redraw();
    }

    /// The folder the player chose.
    fn chosen(&mut self, p: PathBuf) {
        match super::game_in(&p) {
            Some(g) => match std::fs::create_dir_all(paths::app_data()).and_then(|_| std::fs::write(paths::chosen_file(), g.to_string_lossy().as_bytes())) {
                Ok(()) => self.check(),
                Err(e) => self.stage = Stage::Ask(format!("{}: {e}", paths::chosen_file().display()), vec![Act::Choose, Act::Quit]),
            },
            None => self.stage = Stage::Ask("That folder doesn't hold the game. Choose the one named \"Stronghold Crusader Definitive Edition\".".into(), vec![Act::Choose, Act::Steam, Act::Again]),
        }
        self.focus = 0;
        self.redraw();
    }

    fn redraw(&self) { if let Some(g) = &self.gfx { g.window.request_redraw(); } }

    /// The buttons with their places, from the right edge, the first one rightmost.
    fn buttons(&self) -> Vec<(Act, [f32; 4])> {
        let Stage::Ask(_, acts) = &self.stage else { return vec![] };
        let mut x = W - 40.0;
        acts.iter().map(|&a| {
            let w = (width(self.font.as_ref(), a.label(), 15.0) + 36.0).max(110.0);
            x -= w;
            let r = [x, H - 64.0, x + w, H - 28.0];
            x -= 10.0;
            (a, r)
        }).collect()
    }
    fn hit(&self) -> Option<Act> {
        let [x, y] = self.cursor;
        self.buttons().into_iter().find(|(_, r)| x >= r[0] && x < r[2] && y >= r[1] && y < r[3]).map(|b| b.0)
    }

    fn paint(&self, w: u32, h: u32, scale: f32) -> Canvas<'_> {
        let mut c = Canvas { px: [LEATHER[0], LEATHER[1], LEATHER[2], 255].repeat((w * h) as usize), w, h, s: scale, at: [(w as f32 - W * scale) / 2.0, (h as f32 - H * scale) / 2.0], font: self.font.as_ref() };
        c.text("STRONGHOLD CRUSADER", 40.0, 62.0, 32.0, GOLD);
        c.text("Definitive Edition, on Linux. First-time setup.", 41.0, 90.0, 16.0, PARCHMENT);
        let mut y = 136.0;
        let body = match &self.stage { Stage::Ask(t, _) => t, Stage::Export(_) => "Preparing the graphics, sounds, maps and videos from your copy of the game. This takes a few minutes, once." };
        for l in wrap(self.font.as_ref(), body, 16.0, W - 80.0) { c.text(&l, 41.0, y, 16.0, PARCHMENT); y += 22.0; }
        if let Stage::Export(p) = &self.stage {
            let f = p.lock().unwrap().1;
            c.fill([40.0, 210.0, W - 40.0, 226.0], BROWN);
            c.fill([40.0, 210.0, 40.0 + (W - 80.0) * f.clamp(0.0, 1.0), 226.0], GOLD);
            c.text(&self.shown, 41.0, 252.0, 15.0, GOLD);
        }
        let over = self.hit();
        for (i, (a, r)) in self.buttons().into_iter().enumerate() {
            if i == self.focus || over == Some(a) { c.fill([r[0] - 2.0, r[1] - 2.0, r[2] + 2.0, r[3] + 2.0], GOLD); }
            c.fill(r, if i == 0 { CRIMSON } else { BROWN });
            c.text(a.label(), (r[0] + r[2] - width(self.font.as_ref(), a.label(), 15.0)) / 2.0, r[1] + 23.0, 15.0, PARCHMENT);
        }
        c
    }

    fn draw(&mut self) {
        let Some(g) = &self.gfx else { return };
        let frame = match g.surface.get_current_texture() {
            Ok(f) => f,
            Err(_) => { g.surface.configure(&g.device, &g.config); g.window.request_redraw(); return }
        };
        let c = self.paint(g.config.width, g.config.height, g.window.scale_factor() as f32);
        let size = wgpu::Extent3d { width: c.w, height: c.h, depth_or_array_layers: 1 };
        // the colours as they are, whether the screen's format converts them or not
        let format = if g.config.format.is_srgb() { wgpu::TextureFormat::Rgba8UnormSrgb } else { wgpu::TextureFormat::Rgba8Unorm };
        let t = g.device.create_texture(&wgpu::TextureDescriptor { label: Some("setup"), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
        g.queue.write_texture(t.as_image_copy(), &c.px, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(c.w * 4), rows_per_image: None }, size);
        let mut enc = g.device.create_command_encoder(&Default::default());
        g.blit.copy(&g.device, &mut enc, &t.create_view(&Default::default()), &frame.texture.create_view(&Default::default()));
        g.queue.submit([enc.finish()]);
        g.window.pre_present_notify();
        frame.present();
    }
}

impl ApplicationHandler for Setup {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gfx.is_some() { return; }
        let attrs = Window::default_attributes().with_title(TITLE).with_inner_size(LogicalSize::new(W, H)).with_resizable(false);
        let window = Arc::new(el.create_window(paths::named(attrs)).unwrap_or_else(|e| paths::fatal(&e.to_string())));
        // the same graphics card and demands as the game's: better to hear now that it won't do than after the export
        let (surface, adapter, device, queue) = pollster::block_on(crate::open_gpu(&window));
        let size = window.inner_size();
        let config = surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).expect("the adapter fits the surface");
        surface.configure(&device, &config);
        let blit = wgpu::util::TextureBlitter::new(&device, config.format);
        self.gfx = Some(Gfx { window, surface, device, queue, config, blit });
        self.redraw();
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, ev: WindowEvent) {
        let n = self.buttons().len();
        match ev {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(size) => if let Some(g) = &mut self.gfx {
                (g.config.width, g.config.height) = (size.width.max(1), size.height.max(1));
                g.surface.configure(&g.device, &g.config);
                g.window.request_redraw();
            },
            WindowEvent::CursorMoved { position, .. } => if let Some(g) = &self.gfx {
                let (s, was) = (g.window.scale_factor() as f32, self.hit());
                self.cursor = [(position.x as f32 - (g.config.width as f32 - W * s) / 2.0) / s, (position.y as f32 - (g.config.height as f32 - H * s) / 2.0) / s];
                if self.hit() != was { self.redraw(); }
            },
            WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Left, .. } => if let Some(a) = self.hit() { self.act(a, el) },
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() && !event.repeat => match event.logical_key {
                Key::Named(NamedKey::Tab) if n > 0 => { self.focus = (self.focus + 1) % n; self.redraw(); }
                Key::Named(NamedKey::Enter | NamedKey::Space) => if let Some(&(a, _)) = self.buttons().get(self.focus) { self.act(a, el) },
                _ => {}
            },
            _ => {}
        }
    }

    /// 20 times a second: the picker's answer, how far the export is.
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Ok(Some(p)) = self.picked.1.try_recv() { self.chosen(p); }
        if let Stage::Export(p) = &self.stage {
            let (step, f, end) = p.lock().unwrap().clone();
            match end {
                Some(Ok(())) => { self.done = true; return el.exit(); }
                Some(Err(e)) => { let (why, acts) = failure(&e); (self.stage, self.focus) = (Stage::Ask(why, acts), 0); self.redraw(); }
                None => {
                    let line = format!("{step}…  {:.0} %", f * 100.0);
                    if line != self.shown {
                        self.shown = line;
                        if let Some(g) = &self.gfx { g.window.set_title(&format!("{TITLE} · {:.0} %", f * 100.0)); }
                        self.redraw();
                    }
                }
            }
        }
        el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50)));
    }
}

// ---------------------------------------------------------------- drawing

/// The desktop's font by fontconfig, else the first one that opens. None: the window title still tells how far it is.
fn font() -> Option<fontdue::Font> {
    let open = |p: &std::path::Path| fontdue::Font::from_bytes(std::fs::read(p).ok()?, Default::default()).ok();
    let named = std::process::Command::new("fc-match").args(["-f", "%{file}", "sans"]).output().ok().map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()));
    if let Some(f) = named.as_deref().and_then(open) { return Some(f); }
    let mut dirs = vec![PathBuf::from("/usr/share/fonts"), paths::home().join(".local/share/fonts")];
    while let Some(d) = dirs.pop() {
        for p in std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()) {
            if p.is_dir() { dirs.push(p) }
            else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf")) { if let Some(f) = open(&p) { return Some(f); } }
        }
    }
    eprintln!("setup: no font found, the window stays without text");
    None
}

fn width(font: Option<&fontdue::Font>, s: &str, size: f32) -> f32 { font.map_or(0.0, |f| s.chars().map(|c| f.metrics(c, size).advance_width).sum()) }

/// Lines of at most `w`, broken at spaces; `\n` starts a new one.
fn wrap(font: Option<&fontdue::Font>, s: &str, size: f32, w: f32) -> Vec<String> {
    let mut out = vec![];
    for p in s.split('\n') {
        let mut line = String::new();
        for word in p.split(' ') {
            let longer = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if !line.is_empty() && width(font, &longer, size) > w { out.push(std::mem::replace(&mut line, word.to_string())); } else { line = longer; }
        }
        out.push(line);
    }
    out
}

/// RGBA pixels, `s` per unit of the layout, which starts at pixel `at`.
struct Canvas<'a> { px: Vec<u8>, w: u32, h: u32, s: f32, at: [f32; 2], font: Option<&'a fontdue::Font> }

impl Canvas<'_> {
    fn blend(&mut self, x: i32, y: i32, c: Rgb, a: u8) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 { return; }
        let i = (y as usize * self.w as usize + x as usize) * 4;
        for k in 0..3 { self.px[i + k] = ((self.px[i + k] as u32 * (255 - a as u32) + c[k] as u32 * a as u32) / 255) as u8; }
    }
    fn fill(&mut self, r: [f32; 4], c: Rgb) {
        let [x0, y0, x1, y1] = [0, 1, 2, 3].map(|k| (r[k] * self.s + self.at[k % 2]).round() as i32);
        for y in y0..y1 { for x in x0..x1 { self.blend(x, y, c, 255); } }
    }
    /// `y`: the line the letters stand on.
    fn text(&mut self, s: &str, x: f32, y: f32, size: f32, c: Rgb) {
        let Some(font) = self.font else { return };
        let (mut x, y) = (x * self.s + self.at[0], (y * self.s + self.at[1]).round() as i32);
        for ch in s.chars() {
            let (m, cover) = font.rasterize(ch, size * self.s);
            let (left, top) = (x.round() as i32 + m.xmin, y - m.height as i32 - m.ymin);
            for (i, &a) in cover.iter().enumerate() { self.blend(left + (i % m.width) as i32, top + (i / m.width) as i32, c, a); }
            x += m.advance_width;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_stands_in_the_way() {
        let gb = |n: u64| Some(n * 1_000_000_000);
        assert_eq!(obstacle(true, gb(10)), None);
        assert_eq!(obstacle(true, None), None, "a disk that doesn't tell is no reason to stop");
        assert_eq!(obstacle(false, gb(10)).unwrap().1, [Act::Steam, Act::Choose, Act::Again]);
        let (why, acts) = obstacle(true, gb(1)).unwrap();
        assert!(why.contains("1.0 GB are free") && acts == [Act::Again, Act::Quit], "{why}");
        assert!(failure("CrusaderDE.dll is not the game version this build of the port supports").0.contains("different version"));
        assert!(failure("disk on fire").0.contains("disk on fire"));
    }

    #[test]
    fn lines_and_letters() {
        let Some(f) = font() else { return }; // a machine without fonts
        let lines = wrap(Some(&f), "one two three four five six\n\nseven", 16.0, 80.0);
        assert!(lines.len() > 4 && lines.iter().all(|l| width(Some(&f), l, 16.0) <= 80.0), "{lines:?}");
        assert_eq!(lines.join(" ").split_whitespace().count(), 7);
        let mut c = Canvas { px: vec![0; 100 * 40 * 4], w: 100, h: 40, s: 2.0, at: [0.0; 2], font: Some(&f) };
        c.text("Mg", 45.0, 15.0, 12.0, GOLD); // runs over the right edge
        assert!(c.px.iter().any(|&b| b > 100));
    }
}
