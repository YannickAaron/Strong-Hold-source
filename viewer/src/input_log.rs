//! Opt-in diagnostics. Both threads share one time base. Buffer writes and checkpoint about
//! once per second so a crash leaves a partial log. Never record keyboard text or raw errors.
use crate::{macos, menu, ux, App, WindowEvent};
use std::{fmt, fmt::Write as _, io::{self, Write}, path::PathBuf, sync::{Mutex, atomic::{AtomicBool, Ordering::Relaxed}},
    time::{Duration, Instant, SystemTime}};
use winit::platform::macos::WindowExtMacOS;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_secs(120);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static LOG: Mutex<Option<Recording>> = Mutex::new(None);
const PREFIX: &str = "Strong Hold Diagnostics ";

fn folder() -> PathBuf { crate::paths::home().join("Library/Logs") }

fn latest(dir: &std::path::Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().filter_map(|entry| {
        let name = entry.file_name();
        let name = name.to_str()?;
        let id = name.strip_prefix(PREFIX).or_else(|| name.strip_prefix("Strong Hold Input "))?.strip_suffix(".log")?.parse::<u64>().ok()?;
        entry.file_type().ok()?.is_file().then(|| (id, entry.path()))
    }).max().map(|(_, path)| path)
}

struct Recording {
    start: Instant,
    checkpoint: Instant,
    path: PathBuf,
    file: io::BufWriter<std::fs::File>,
    line: String,
    bytes: usize,
    failed: bool,
}

impl Recording {
    fn new(dir: &std::path::Path) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::create_dir_all(dir)?;
        let id = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis();
        let path = dir.join(format!("{PREFIX}{id}.log"));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        let mut text = format!("Strong Hold {} diagnostics v2; elapsed us; window points from top left; native=AppKit position/button mask; sim left=0 idle/1 press/2 held/3 release; first 8 unit IDs shown; camera=before->requested->limited\n", crate::update::VERSION);
        // Fixed allowlist: model and OS version/build, never host name or serial number.
        if let Ok(o) = std::process::Command::new("/usr/sbin/sysctl").args(["hw.model", "kern.osproductversion", "kern.osversion", "hw.memsize", "hw.logicalcpu", "machdep.cpu.brand_string"]).output() {
            text.push_str(&String::from_utf8_lossy(&o.stdout));
        }
        file.write_all(text.as_bytes())?;
        let start = Instant::now();
        Ok(Self { start, checkpoint: start, path, file: io::BufWriter::with_capacity(256 * 1024, file), line: String::new(), bytes: text.len(), failed: false })
    }

    fn line(&mut self, args: fmt::Arguments) {
        self.line.clear();
        let _ = writeln!(self.line, "{} {args}", self.start.elapsed().as_micros());
        self.bytes += self.line.len();
        self.failed |= self.file.write_all(self.line.as_bytes()).is_err();
    }

    fn checkpoint(&mut self) -> bool {
        if self.checkpoint.elapsed() < Duration::from_secs(1) { return false; }
        self.checkpoint = Instant::now();
        self.failed |= self.file.flush().is_err();
        true
    }

    fn limit(&self) -> Option<&'static str> {
        if self.failed { Some("write_error") }
        else if self.bytes >= MAX_BYTES { Some("size") }
        else if self.start.elapsed() >= MAX_TIME { Some("timeout") }
        else { None }
    }

    fn save(mut self, reason: &str) -> io::Result<PathBuf> {
        self.line(format_args!("stop reason={reason}"));
        self.file.flush()?;
        if self.failed { return Err(io::Error::other("incomplete diagnostic log")); }
        Ok(self.path)
    }
}

// Never interpolate raw log lines, file names, settings or player-supplied values in a URL.
// Only the app version and counts/times derived from reviewed event types go to the draft.
fn issue_url(text: &str) -> String {
    let version = text.lines().next().and_then(|l| l.strip_prefix("Strong Hold "))
        .and_then(|l| l.split_whitespace().next()).filter(|v| v.len() <= 20 && v.bytes().all(|c| c.is_ascii_digit() || c == b'.'))
        .unwrap_or("unknown");
    let (mut frames, mut ticks, mut clicks, mut seconds, mut saved) = (0, 0, 0, 0., false);
    let mut marks = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(us) = it.next().and_then(|t| t.parse::<u64>().ok()) else { continue };
        seconds = us as f64 / 1e6;
        match it.next() {
            Some("draw") => frames += 1,
            Some("step") => ticks += 1,
            Some("send_press") => clicks += 1,
            Some("MARK") if marks.len() < 12 => marks.push(format!("{seconds:.1}s")),
            Some("stop") => saved = true,
            _ => {}
        }
    }
    let marks = if marks.is_empty() { "none".into() } else { marks.join(", ") };
    let status = if saved { "saved" } else { "interrupted" };
    let body = format!("### What happened?\n\n\n### What did you expect?\n\n\n### How can we reproduce it?\n\n\n### Diagnostics\nStrong Hold {version} for Mac | {seconds:.1}s ({status}) | {frames} frames | {ticks} game ticks | {clicks} map presses\nProblem marks: {marks}\n\n<!-- Drag the reviewed .log file from Finder here. This issue and its attachments will be public. -->\n");
    draft(&body)
}

/// The page of a new public issue with this text filled in. Nothing is posted until the player does it there.
pub fn draft(body: &str) -> String {
    let mut url = String::from("https://github.com/YannickAaron/Strong-Hold/issues/new?body=");
    for b in body.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { url.push(b as char); }
        else { let _ = write!(url, "%{b:02X}"); }
    }
    url
}

/// A file in Finder, a page in the browser.
pub fn show(path: &std::path::Path) -> std::io::Result<()> { std::process::Command::new("/usr/bin/open").arg("-R").arg(path).spawn().map(|_| ()) }
pub fn browse(url: &str) -> std::io::Result<()> { std::process::Command::new("/usr/bin/open").arg(url).spawn().map(|_| ()) }

pub fn active() -> bool { ACTIVE.load(Relaxed) }

pub fn record(args: fmt::Arguments) {
    if let Some(log) = LOG.lock().unwrap().as_mut().filter(|l| l.limit().is_none()) { log.line(args); }
}

impl App {
    pub fn diagnostics_tick(&mut self) {
        if !active() { return; }
        let (limit, sample) = {
            let mut slot = LOG.lock().unwrap();
            let Some(log) = slot.as_mut() else { return };
            (log.limit(), log.checkpoint())
        };
        if let Some(reason) = limit { self.stop_input_log(reason); }
        else if sample { self.log_game_status(); }
    }

    pub fn log_game_status(&self) {
        use crate::update::{self, Install, Status};
        let screen = self.menu.as_ref().map(menu::Menu::diagnostic_screen);
        let update = match update::status() {
            Status::Idle => "idle", Status::Checking => "checking", Status::Latest(_) => "current",
            Status::Newer(_) => "available", Status::Offline => "offline",
        };
        let install = match update::install_state() {
            Install::Idle => "idle", Install::Busy(_, _) => "busy", Install::Ready(_) => "ready", Install::Failed(_) => "failed",
        };
        input_log!("status frame={} screen={screen:?} error={} intro={} editor={} campaign={:?} trail={:?} tutorial={} scenario={} solo={} skirmish={} update={update} install={install} music={:?} speech={:?}",
            self.frames, self.menu.as_ref().is_some_and(|m| m.error.is_some()), self.intro.is_some(), self.editor.is_some(),
            self.campaign, self.trail, self.tutorial.is_some(), self.scenario.is_some(), self.solo.is_some(), self.last_lobby.is_some(),
            crate::audio::music_state(), crate::audio::speech_state());
        if let Some(p) = &self.play {
            input_log!("game tick={:?} rate={} playing={} fast={} frame_ms={:.2} tick_ms={:.2} rotation={} sprites={} misses={} units={} tool={:?}",
                p.live.as_ref().map(|l| l.tick), p.rate, p.playing, p.ff, p.frame_s*1000., p.tick_s*1000., p.world.rot,
                p.world.objs.len(), p.misses.lock().unwrap().values().map(|&n| u64::from(n)).sum::<u64>(), p.world.drawn.len(), self.ui.as_ref().and_then(|u| u.selected_mapper()));
            if let Some(h) = p.huds.last() {
                input_log!("hud mode={}/{} structure={}/{} year={} month={} population={}/{} popularity={} gold={} resources={:?} workers={} vacancies={} tax={} ration={} end={}",
                    h.app_mode, h.app_sub_mode, h.in_structure, h.in_structure_type, h.year, h.month, h.population, h.housing_cap,
                    h.popularity, h.gold, h.resources, h.workers_have, h.job_vacancies, h.tax_rate, h.rationing, h.end.is_some());
            }
        }
        #[cfg(feature = "live")]
        {
            input_log!("session replay={} loading={}", self.rp.is_some(), self.loading.in_progress());
            crate::lan::log_diagnostics();
        }
    }

    pub fn start_input_log(&mut self) {
        let Ok(log) = Recording::new(&folder()) else {
            self.ux.note("Could not create a diagnostic log in ~/Library/Logs");
            return;
        };
        *LOG.lock().unwrap() = Some(log);
        ACTIVE.store(true, Relaxed);
        let monitor = !crate::scripted() && self.gfx.as_ref().and_then(|g| macos::monitor_mouse(&g.window)).is_some();
        input_log!("start appkit_monitor={monitor}");
        macos::set_check(macos::Check::InputLog, true);
        self.ux.note("Recording for up to 2 min. Cmd+Shift+B marks a problem. Cmd+Shift+I saves.");
        self.log_input_settings();
        self.log_game_status();
    }

    pub fn stop_input_log(&mut self, reason: &str) {
        ACTIVE.store(false, Relaxed);
        macos::stop_monitor_mouse();
        macos::set_check(macos::Check::InputLog, false);
        let Some(log) = LOG.lock().unwrap().take() else { return };
        match log.save(reason) {
            Ok(path) => {
                println!("Diagnostics: {}", path.display());
                self.ux.note("Log saved. Find it in Help > Show Latest Diagnostic Log.");
                if reason == "manual" && !crate::scripted() {
                    self.report_problem(true);
                }
            }
            Err(e) => {
                eprintln!("Saving input diagnostics failed: {e}");
                self.ux.note("Diagnostic log incomplete. Check free disk space and permissions.");
            }
        }
    }

    pub fn show_input_log(&mut self) {
        if active() {
            self.stop_input_log("finder");
        }
        if let Some(path) = latest(&folder()) {
            self.reveal_input_log(path);
        } else {
            self.ux.note("No logs yet. Press Cmd+Shift+I to record.");
        }
    }

    pub fn report_problem(&mut self, review: bool) {
        if active() { self.stop_input_log("manual"); return; }
        if let Some(g) = &self.gfx {
            macos::report_sheet(&g.window, review, latest(&folder()).is_some());
        }
    }

    pub fn draft_issue(&mut self) {
        use std::io::Read;
        let Some(path) = latest(&folder()) else { self.ux.note("No diagnostic log found."); return };
        let mut text = String::new();
        let _ = std::fs::File::open(&path).and_then(|f| f.take((MAX_BYTES + 4096) as u64).read_to_string(&mut text));
        if browse(&issue_url(&text)).is_err() {
            self.ux.note("Could not open GitHub. You can still share the log privately.");
        }
        self.reveal_input_log(path);
    }

    fn reveal_input_log(&mut self, path: PathBuf) {
        if show(&path).is_err() {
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
        input_log!("system gpu={:?} backend={:?} format={:?} german={} pause_background={} volumes={:?}",
            g.adapter_info.name, g.adapter_info.backend, g.config.format, crate::lang::german(), ux::pause_in_background(), crate::skirmish::Settings::load().volumes());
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
        input_log!("frame {} tick={:?} playing={} rate={} dt_ms={:.2} cursor={:?} native={native:?} in={} down={} dragging={} zoom={} edges={} arrows={:?} camera={before:?}->{requested:?}->{:?} lock_pin={:?}",
            self.frames + 1, l.map(|l| l.tick), p.playing, p.rate, dt * 1000., c.cursor, c.cursor_in,
            self.ui.as_ref().is_some_and(|u| u.down), l.is_some_and(|l| l.outline.start.is_some()), c.zoom, edges, c.keys, c.off, c.lock_pin);
    }
}

#[test]
fn recording_limits_and_save() {
    let dir = std::env::temp_dir().join(format!("stronghold-log-test-{}", std::process::id()));
    let mut r = Recording::new(&dir).unwrap();
    assert_eq!(r.limit(), None);
    r.line(format_args!("MARK frame=12"));
    r.checkpoint -= Duration::from_secs(2);
    assert!(r.checkpoint());
    assert!(std::fs::read_to_string(&r.path).unwrap().contains(" MARK frame=12"));
    r.bytes = MAX_BYTES;
    assert_eq!(r.limit(), Some("size"));
    r.bytes = 0;
    r.start -= MAX_TIME;
    assert_eq!(r.limit(), Some("timeout"));
    let path = r.save("timeout").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(dir.join("Strong Hold.log"), "").unwrap();
    std::fs::write(dir.join("Strong Hold Input 1.log"), "").unwrap();
    assert_eq!(latest(&dir), Some(path));
    std::fs::remove_dir_all(dir).unwrap();
    assert!(text.contains(" MARK frame=12\n") && text.ends_with(" stop reason=timeout\n"));
}

#[test]
fn draft_only_contains_aggregates() {
    let url = issue_url("Strong Hold 0.25.2 diagnostics\nhw.model: PRIVATE\n1200000 MARK PRIVATE\n1300000 draw 2\n1300020 step tick=144\n1400000 stop reason=manual");
    assert!(url.starts_with("https://github.com/YannickAaron/Strong-Hold/issues/new?body="));
    assert!(url.contains("0.25.2") && url.contains("1.2s") && url.contains("1%20frames") && url.contains("saved"));
    assert!(!url.contains("PRIVATE") && !url.contains("144"));
    let url = issue_url("Strong Hold 1.0&PRIVATE=x\n42 status");
    assert!(url.contains("interrupted") && !url.contains("PRIVATE"));
}
