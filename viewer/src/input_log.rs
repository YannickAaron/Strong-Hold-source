//! Help > Record Input Diagnostics. Both threads share one time base. Keep the bounded trace
//! in memory until stop so disk writes don't perturb mouse timing. Never record keyboard text.
use crate::{macos, menu, ux, App, WindowEvent};
use std::{fmt, fmt::Write as _, io, path::PathBuf, sync::{Mutex, atomic::{AtomicBool, Ordering::Relaxed}},
    time::{Duration, Instant, SystemTime}};
use winit::platform::macos::WindowExtMacOS;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_secs(120);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static LOG: Mutex<Option<Recording>> = Mutex::new(None);
const PREFIX: &str = "Strong Hold Input ";

fn folder() -> PathBuf { crate::paths::home().join("Library/Logs") }

fn latest(dir: &std::path::Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().filter_map(|entry| {
        let name = entry.file_name();
        let id = name.to_str()?.strip_prefix(PREFIX)?.strip_suffix(".log")?.parse::<u64>().ok()?;
        entry.file_type().ok()?.is_file().then(|| (id, entry.path()))
    }).max().map(|(_, path)| path)
}

struct Recording {
    start: Instant,
    text: String,
}

impl Recording {
    fn new() -> Self {
        let mut text = format!("Strong Hold {} input diagnostics v1; elapsed us; window points from top left; native=AppKit position/button mask; sim left=0 idle/1 press/2 held/3 release; first 8 unit IDs shown; camera=before->requested->limited\n", crate::update::VERSION);
        // Fixed allowlist: model and OS version/build, never host name or serial number.
        if let Ok(o) = std::process::Command::new("/usr/sbin/sysctl").args(["hw.model", "kern.osproductversion", "kern.osversion"]).output() {
            text.push_str(&String::from_utf8_lossy(&o.stdout));
        }
        Self { start: Instant::now(), text }
    }

    fn line(&mut self, args: fmt::Arguments) {
        let _ = writeln!(self.text, "{} {args}", self.start.elapsed().as_micros());
    }

    fn limit(&self) -> Option<&'static str> {
        if self.text.len() >= MAX_BYTES { Some("size") }
        else if self.start.elapsed() >= MAX_TIME { Some("timeout") }
        else { None }
    }

    fn save(mut self, reason: &str, dir: &std::path::Path) -> io::Result<PathBuf> {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        self.line(format_args!("stop reason={reason}"));
        std::fs::create_dir_all(dir)?;
        let id = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis();
        let path = dir.join(format!("{PREFIX}{id}.log"));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        file.write_all(self.text.as_bytes())?;
        Ok(path)
    }
}

pub fn active() -> bool { ACTIVE.load(Relaxed) }

pub fn record(args: fmt::Arguments) {
    if let Some(log) = LOG.lock().unwrap().as_mut().filter(|l| l.limit().is_none()) { log.line(args); }
}

pub fn limit() -> Option<&'static str> {
    if !active() { return None; }
    LOG.lock().unwrap().as_ref()?.limit()
}

impl App {
    pub fn start_input_log(&mut self) {
        let log = Recording::new();
        *LOG.lock().unwrap() = Some(log);
        ACTIVE.store(true, Relaxed);
        let monitor = !crate::scripted() && self.gfx.as_ref().and_then(|g| macos::monitor_mouse(&g.window)).is_some();
        input_log!("start appkit_monitor={monitor}");
        macos::set_check(macos::Check::InputLog, true);
        self.ux.note("Recording input for up to 2 min. Cmd+Shift+B marks a problem. Cmd+Shift+I saves.");
        self.log_input_settings();
    }

    pub fn stop_input_log(&mut self, reason: &str) {
        ACTIVE.store(false, Relaxed);
        macos::stop_monitor_mouse();
        macos::set_check(macos::Check::InputLog, false);
        let Some(log) = LOG.lock().unwrap().take() else { return };
        match log.save(reason, &folder()) {
            Ok(path) => {
                println!("Input diagnostics: {}", path.display());
                self.ux.note("Input log saved in ~/Library/Logs");
                // Only an explicit stop should take focus away from the game.
                if reason == "manual" && !crate::scripted() {
                    self.reveal_input_log(path);
                }
            }
            Err(e) => {
                eprintln!("Saving input diagnostics failed: {e}");
                self.ux.note("Could not save input log. Check free disk space and permissions.");
            }
        }
    }

    pub fn show_input_log(&mut self) {
        if active() {
            self.stop_input_log("manual");
        } else if let Some(path) = latest(&folder()) {
            self.reveal_input_log(path);
        } else {
            self.ux.note("No input logs yet. Press Cmd+Shift+I to record.");
        }
    }

    fn reveal_input_log(&mut self, path: PathBuf) {
        if std::process::Command::new("/usr/bin/open").arg("-R").arg(path).spawn().is_err() {
            self.ux.note("Find your input log in ~/Library/Logs");
        }
    }

    pub fn log_input_settings(&self) {
        let Some(g) = &self.gfx else { return };
        let w = &g.window;
        input_log!("window px={:?} scale={} refresh_mHz={:?} fullscreen={} simple={} presentation={:#x} present={:?} focused={} scripted={}",
            crate::win_size(w), w.scale_factor(), w.current_monitor().and_then(|m| m.refresh_rate_millihertz()),
            w.fullscreen().is_some(), w.simple_fullscreen(), macos::presentation_bits(), g.config.present_mode, ux::focused(), crate::scripted());
        input_log!("settings lock={} push={} speed={} sh1={} pan={} ui_pct={}",
            menu::opt("LockCursor", false), menu::opt("PushMapScrolling", true), menu::opt_num("ScrollSpeed", 5.),
            menu::sh1_rts(), ux::trackpad_pan(), ux::ui_scale_pct());
    }

    /// Whitelist event types. In particular, never dump arbitrary WindowEvents (keys, file paths, IME).
    pub fn log_input_event(&self, ev: &WindowEvent) {
        match ev {
            WindowEvent::Focused(on) => input_log!("focus {on}"),
            WindowEvent::Occluded(hidden) => input_log!("hidden {hidden}"),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.log_input_settings(),
            WindowEvent::CursorEntered { .. } => input_log!("enter"),
            WindowEvent::CursorLeft { .. } => input_log!("leave cursor={:?}", self.cam.cursor),
            WindowEvent::CursorMoved { position, .. } => {
                let p = position.to_logical::<f32>(self.gfx.as_ref().map_or(1., |g| g.window.scale_factor()));
                input_log!("move {} {}", p.x, p.y);
            }
            WindowEvent::MouseInput { button, state, .. } => {
                let c = self.cam.cursor;
                input_log!("button {button:?} {state:?} cursor={c:?} in={} menu={} intro={} live={} frame={} hud={} tutorial={} stats={} end={} editor={}",
                    self.cam.cursor_in, self.menu.is_some(), self.intro.is_some(), self.live(), self.frames,
                    self.ui.as_ref().is_some_and(|u| u.over(c)), self.on_tutorial(), self.stats.over(c), self.end.over(c), self.editor.is_some());
            }
            WindowEvent::MouseWheel { delta, phase, .. } => input_log!("wheel {delta:?} {phase:?} pan={}", ux::trackpad_pan()),
            WindowEvent::PinchGesture { delta, phase, .. } => input_log!("pinch {delta} {phase:?}"),
            _ => {}
        }
    }

    pub fn log_input_frame(&self, before: [f32; 2], requested: [f32; 2], dt: f32, edges: bool) {
        let (Some(p), Some(g)) = (&self.play, &self.gfx) else { return };
        let native = if ux::focused() && !crate::scripted() { macos::pointer(&g.window) } else { None };
        let c = &self.cam;
        let l = p.live.as_ref();
        input_log!("frame {} tick={:?} playing={} rate={} dt_ms={:.2} cursor={:?} native={native:?} in={} down={} dragging={} zoom={} edges={} arrows={:?} camera={before:?}->{requested:?}->{:?}",
            self.frames + 1, l.map(|l| l.tick), p.playing, p.rate, dt * 1000., c.cursor, c.cursor_in,
            self.ui.as_ref().is_some_and(|u| u.down), l.is_some_and(|l| l.press_w.is_some()), c.zoom, edges, c.keys, c.off);
    }
}

#[test]
fn recording_limits_and_save() {
    let mut r = Recording::new();
    assert_eq!(r.limit(), None);
    r.line(format_args!("MARK frame=12"));
    r.start -= MAX_TIME;
    assert_eq!(r.limit(), Some("timeout"));
    let dir = std::env::temp_dir().join(format!("stronghold-log-test-{}", std::process::id()));
    let path = r.save("timeout", &dir).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(dir.join("Strong Hold.log"), "").unwrap();
    std::fs::write(dir.join("Strong Hold Input 1.log"), "").unwrap();
    assert_eq!(latest(&dir), Some(path));
    std::fs::remove_dir_all(dir).unwrap();
    assert!(text.contains(" MARK frame=12\n") && text.ends_with(" stop reason=timeout\n"));
    let mut r = Recording::new();
    r.text = "x".repeat(MAX_BYTES);
    assert_eq!(r.limit(), Some("size"));
}
