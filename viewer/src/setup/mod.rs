//! First run: make sure the game's data is here before anything loads it. The app carries none of Firefly's files:
//! it reads the user's own copy (CrossOver/Steam install, a chosen folder, or a fresh download from Steam with their
//! account, steam.rs) and exports what the viewer, audio and sim read (extract/, ~3 min). macOS: a setup window
//! (window.rs), Linux: a smaller one for the copy Steam installed there (first_start.rs); then the app restarts itself into
//! the game. Windows: the export runs in the terminal.
pub mod steam;
#[cfg(target_os = "macos")]
pub mod window;
#[cfg(target_os = "linux")]
mod first_start;

use std::path::{Path, PathBuf};
use crate::paths;

pub struct Dirs { pub cache: PathBuf, pub audio: PathBuf }

pub fn dirs() -> Dirs {
    Dirs { cache: crate::cache_dir(), audio: std::env::var_os("SHC_AUDIO").map(PathBuf::from).unwrap_or_else(|| paths::cache("shc-audio")) }
}

/// A folder holding the game (the one with `<game>_Data`), with the files the export and the game read.
pub fn is_game(g: &Path) -> bool {
    let d = g.join(shc_extract::GAME_DATA);
    d.join("resources.assets").is_file() && d.join("StreamingAssets/Maps").is_dir() && d.join("Managed/Assembly-CSharp.dll").is_file()
}

/// The game folder for a folder the user picked: the game folder itself, its _Data folder, or a folder holding it.
pub fn game_in(p: &Path) -> Option<PathBuf> {
    [p.to_path_buf(), p.parent().map(Path::to_path_buf).unwrap_or_default(), p.join("Stronghold Crusader Definitive Edition")]
        .into_iter().find(|g| is_game(g))
}

/// A copy already on this machine: SHC_GAME / the chosen folder / an earlier download / Steam's (CrossOver's).
pub fn find_game() -> Option<PathBuf> { Some(paths::game()).filter(|g| is_game(g)).or_else(|| paths::steam_game().filter(|g| is_game(g))) }

fn ready(d: &Dirs) -> bool { shc_extract::is_complete(&d.cache) && is_game(&paths::game()) }

/// Called first in main. Returns when the game's data is ready (possibly after restarting the process).
pub fn ensure() {
    ensure_with(&dirs(), ensure_exports);
}

/// A first terminal export creates dll/ in this process. Check afterwards, leaving the sim's
/// SHC_SIM_DATA and checkout fallbacks intact for developer caches without that directory.
fn ensure_with(d: &Dirs, prepare: impl FnOnce(&Dirs)) {
    prepare(d);
    #[cfg(feature = "live")]
    if d.cache.join("dll").is_dir() { shc_sim::data::set_dir(d.cache.join("dll")); }
}

fn ensure_exports(d: &Dirs) {
    // iOS: the Mac's IPA builder ran this setup and packed its exports into the app; nothing to download or export here
    if cfg!(target_os = "ios") { return; }
    // the main menu's "New game files available — Download" (start_update): the setup window in update mode, then the game
    #[cfg(target_os = "macos")]
    if let Ok(request) = std::env::var("SHC_SETUP_UPDATE") {
        let todo = if request == "1" { update_todo() } else { Update::language(&request) };
        if let Some(u) = todo { if !window::run(d, Some(&u)) { std::process::exit(0); } }
        restart("SHC_SETUP_UPDATE", None);
    }
    #[cfg(target_os = "macos")]
    std::thread::spawn(|| { let _ = PENDING.set(update_todo()); });
    // SHC_CACHE: a developer's own export folder (re/scripts/export_*.py or `extract`): never re-exported
    if std::env::var_os("SHC_CACHE").is_some() || ready(d) { colour_atlases(d); *MORE.lock().unwrap() = more(d); drop_sc2(d); return; }
    if std::env::var_os("SHC_SETUP_DONE").is_some() {
        eprintln!("setup: finished but the data still isn't complete ({}); giving up", d.cache.display());
        std::process::exit(1);
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        #[cfg(target_os = "macos")]
        let ready = window::run(d, None);
        #[cfg(target_os = "linux")]
        let ready = first_start::run(d);
        if !ready { std::process::exit(0); }
        // a fresh process for the game: winit starts its own NSApplication launch cleanly, and allows one event loop per process
        restart("SHC_SETUP_DONE", Some("1"));
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let Some(g) = find_game() else {
            eprintln!("Stronghold Crusader: Definitive Edition not found. Install it with Steam (or set SHC_GAME to its folder), then start again.");
            std::process::exit(1);
        };
        eprintln!("First start: reading the game's files from {} (a few minutes, once)", g.display());
        if let Err(e) = shc_extract::run(&g, &d.cache, &d.audio, &mut |l, f| eprint!("\r{:3.0}% {l:30}", f * 100.0)) {
            eprintln!("\nsetup failed: {e}");
            std::process::exit(1);
        }
        eprintln!();
    }
}

/// This process again, with env `k` set to `v` (None: removed).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn restart(k: &str, v: Option<&str>) -> ! {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args(std::env::args_os().skip(1));
    match v { Some(v) => { c.env(k, v); } None => { c.env_remove(k); } }
    eprintln!("setup: restart failed: {}", c.exec());
    std::process::exit(1);
}

/// Every file steam_files.txt picks from the pinned build (steam::DEPOTS), "<bytes> <path>"; the test
/// `steam_index_current` checks it against the CrossOver install (SHC_WRITE_INDEX=1 rewrites it). Names and sizes only.
const INDEX: &str = include_str!("../../steam_index.txt");

/// The build the setup's Steam download is (written after each download): DEPOTS' manifests, or "latest".
fn build_file() -> PathBuf { paths::downloaded().join(".strong_hold_build") }
fn pinned_build() -> String { steam::DEPOTS.map(|d| d.1).join(" ") }
pub fn mark_build(pinned: bool) { let _ = std::fs::write(build_file(), if pinned { pinned_build() } else { "latest".into() }); }

/// What the setup's Steam download lacks after an app update added files to steam_files.txt (or moved DEPOTS).
pub struct Update {
    /// Missing (or wrong-sized) files, manifest paths.
    pub files: Vec<String>,
    pub bytes: u64,
    /// The download is an older pinned build: everything is refreshed (DepotDownloader fetches only what changed).
    pub new_build: bool,
    pub locale: Option<&'static str>,
}

impl Update {
    fn language(request: &str) -> Option<Self> {
        let locale = crate::lang::OURS.into_iter().find(|code| code.eq_ignore_ascii_case(request))?;
        Some(Self { files: Vec::new(), bytes: 0, new_build: false, locale: Some(locale) })
    }
}

#[cfg(any(target_os = "macos", test))]
const LANGUAGE_FILES: &str = "Assets/Text/crusader.txt\nregex:^Stronghold Crusader Definitive Edition_Data/Assets/GUI/Speech/\n";

/// Keep each pack separate from the base installation, including imported Steam folders.
pub fn pack_dir(locale: &str) -> PathBuf {
    paths::app_data().join("Languages").join(locale)
}

/// Only use voice files paired with the requested translation.
pub fn speech_in(game: &Path, locale: &str) -> Option<PathBuf> {
    use std::io::BufRead;
    let speech = game.join(shc_extract::GAME_DATA).join("Assets/GUI/Speech");
    let mut lines = std::fs::read_dir(speech.join("Scribe")).ok()?.flatten();
    if !lines.any(|f| f.path().extension().is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))) {
        return None;
    }
    let text = std::fs::File::open(game.join("Assets/Text/crusader.txt")).ok()?;
    let language = std::io::BufReader::new(text).lines().next()?.ok()?;
    language.trim().eq_ignore_ascii_case(locale).then_some(speech)
}

/// Only publish a completed download. Cancelled downloads stay in the staging folder for a retry.
fn install_pack(staging: &Path, destination: &Path, code: &str) -> Result<(), String> {
    let texts = shc_extract::ui::texts(&staging.join("Assets/Text/crusader.txt"));
    let valid = texts.is_ok_and(|(lang, rows)| lang == code && !rows.is_empty());
    if !valid || (code != "enUS" && speech_in(staging, code).is_none()) {
        return Err("Steam did not download the expected language files. Try again.".into());
    }
    std::fs::rename(staging, destination).map_err(|e| crate::lang::trf("Could not install the language files: {}", &[&e]))
}

pub fn start_language() {
    #[cfg(target_os = "macos")]
    restart("SHC_SETUP_UPDATE", Some(&crate::lang::locale()));
    // Steam itself runs here: the language is one of the game's properties there
    #[cfg(target_os = "linux")]
    crate::update::open_url(format!("steam://gameproperties/{}", steam::APP));
}

/// None when the game comes from elsewhere (CrossOver, a chosen folder, SHC_GAME: those have every file) or is complete.
pub fn update_todo() -> Option<Update> {
    let g = paths::downloaded();
    if paths::game() != g || !is_game(&g) { return None; }
    // ponytail: no marker = downloaded by a release before markers existed; their DEPOTS are today's
    let build = std::fs::read_to_string(build_file()).map(|s| s.trim().to_string()).unwrap_or_else(|_| pinned_build());
    let (pinned, latest) = (build == pinned_build(), build == "latest");
    let mut u = Update { files: vec![], bytes: 0, locale: None, new_build: !pinned && !latest };
    for (size, path) in INDEX.lines().filter_map(|l| l.split_once(' ')).filter_map(|(n, p)| Some((n.parse::<u64>().ok()?, p))) {
        // sizes only hold for the pinned build; a "latest" copy only needs the file to be there
        let have = std::fs::metadata(g.join(path)).is_ok_and(|m| latest || m.len() == size);
        if !have { u.files.push(path.to_string()); u.bytes += size; }
    }
    (u.new_build || !u.files.is_empty()).then_some(u)
}

static PENDING: std::sync::OnceLock<Option<Update>> = std::sync::OnceLock::new();

/// The main menu's notice: what an update would fetch (worked out in the background at start).
pub fn pending() -> Option<&'static Update> { PENDING.get()?.as_ref() }

/// The notice's Download: restart into the setup window's update mode.
pub fn start_update() {
    #[cfg(target_os = "macos")]
    restart("SHC_SETUP_UPDATE", Some("1"));
}

/// DepotDownloader's -filelist for exactly `files`.
pub fn filelist(files: &[String]) -> String {
    let esc = |p: &str| p.chars().fold(String::new(), |mut s, c| { if r"\.+*?()|[]{}^$#".contains(c) { s.push('\\'); } s.push(c); s });
    files.iter().map(|f| format!("regex:^{}$\n", esc(f))).collect()
}

static MORE: std::sync::Mutex<Option<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(None);
/// The IPA builder (ipa.rs): until ensure()'s background videos (`more`) are all there.
#[cfg(target_os = "macos")]
pub fn wait_more() { if let Some(h) = MORE.lock().unwrap().take() { let _ = h.join(); } }

/// Files added to the export after the first release (extract::video::export_more: the minimap's character / event /
/// lord videos, the mission-over videos), made in the background on an export that lacks them; the game runs
/// meanwhile and shows each one once its file is there. Never a full re-setup. Returns the thread (tests join it).
/// ponytail: a second app instance would redo the same files (each lands whole: .part + rename).
pub fn more(d: &Dirs) -> Option<std::thread::JoinHandle<()>> {
    if !shc_extract::is_complete(&d.cache) { return None; }
    let data = find_game()?.join(shc_extract::GAME_DATA);
    let out = d.cache.join("video");
    if shc_extract::video::more_todo(&data, &out).is_empty() { return None; }
    Some(std::thread::spawn(move || {
        // utility QoS (its worker threads inherit it): the game's frames come first
        #[cfg(target_os = "macos")]
        unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0); }
        let t = std::time::Instant::now();
        let r = shc_extract::video::export_more(&data, &out, &mut |k, n| if k < n { eprintln!("setup: more videos {}/{n}", k + 1) });
        match r { Ok(()) => eprintln!("setup: more videos done in {:.0} s", t.elapsed().as_secs_f32()), Err(e) => eprintln!("setup: more videos: {e}") }
    }))
}

/// Exports made before the player-colour UI atlases (shc_extract::ui::ATLASES[1..], MainViewModel.UpdateUITroopSprites'
/// sprites) lack them: added here once (~0.5 s), before the HUD loads. A failure only logs: the HUD then draws the default colour.
fn colour_atlases(d: &Dirs) {
    let (ui, names) = (d.cache.join("ui"), &shc_extract::ui::ATLASES[1..]);
    if !ui.join("rects.tsv").is_file() || names.iter().all(|a| ui.join(format!("{a}.tsv")).is_file()) { return; }
    let Some(data) = find_game().map(|g| g.join(shc_extract::GAME_DATA)) else { return };
    match shc_extract::ui::noesis(&data).and_then(|x| shc_extract::ui::atlases(&data, &x, &ui, names)) {
        Ok(()) => eprintln!("setup: added the player-colour UI atlases"),
        Err(e) => eprintln!("setup: player-colour UI atlases: {e}"),
    }
}

/// Up to 0.11 the app rendered Crusader 2's Sassanid Knight from the player's SC2 install into the export; it no longer
/// reads Crusader 2. Takes those rows and files back out of the cache (cheap when they are gone: one small read).
fn drop_sc2(d: &Dirs) {
    match shc_extract::sc2::drop_export(&d.cache) {
        Ok(true) => eprintln!("setup: removed the old Crusader 2 units from the export"),
        Ok(false) => {}
        Err(e) => eprintln!("setup: removing the old Crusader 2 units: {e}"),
    }
}

/// Free bytes on the disk holding `p` (its nearest existing ancestor).
pub fn free_bytes(p: &Path) -> Option<u64> {
    let p = p.ancestors().find(|a| a.exists())?;
    #[cfg(unix)]
    {
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 { return None; }
        Some(s.f_bavail as u64 * s.f_frsize as u64)
    }
    #[cfg(not(unix))]
    { let _ = p; None }
}

/// Can we reach Steam? (3 s)
pub fn online() -> bool {
    use std::net::ToSocketAddrs;
    ("api.steampowered.com", 443).to_socket_addrs().ok().and_then(|mut a| a.next())
        .is_some_and(|a| std::net::TcpStream::connect_timeout(&a, std::time::Duration::from_secs(3)).is_ok())
}

/// Bytes the setup needs: download (6.2 GB) + exports (3.1 GB, 0.9 of it the minimap / mission-over videos), or the exports alone.
pub fn needed(download: bool) -> u64 { if download { 9_500_000_000 } else { 3_400_000_000 } }

/// 24-bit BMP (NSImage reads it; no image crate needed): `px(x, y)` -> rgb, rows top-down.
pub fn bmp(w: usize, h: usize, px: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
    let row = (w * 3 + 3) & !3;
    let size = 54 + row * h;
    let mut b = Vec::with_capacity(size);
    b.extend_from_slice(b"BM");
    for v in [size as u32, 0, 54, 40, w as u32, h as u32] { b.extend_from_slice(&v.to_le_bytes()); }
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    for v in [0u32, (row * h) as u32, 2835, 2835, 0, 0] { b.extend_from_slice(&v.to_le_bytes()); }
    for y in (0..h).rev() {
        for x in 0..w { let [r, g, bl] = px(x, y); b.extend_from_slice(&[bl, g, r]); }
        b.resize(b.len() + row - w * 3, 0);
    }
    b
}

#[cfg(feature = "live")]
#[test]
fn sim_data_after_first_export_and_restart() {
    // The sim remembers its directory for the process lifetime. Exercise its first read in a
    // fresh process each time, so neither the checkout nor other tests can mask a missed export.
    const CASE: &str = "SHC_TEST_SIM_DATA_CASE";
    if let Ok(case) = std::env::var(CASE) {
        ensure_with(&dirs(), |d| {
            if case == "cold" {
                std::fs::create_dir(d.cache.join("dll")).unwrap();
                std::fs::write(d.cache.join("dll/probe"), "export").unwrap();
            }
        });
        let expected = if case == "fallback" { "developer" } else { "export" };
        assert_eq!(shc_sim::data::read("probe"), expected.as_bytes());
        return;
    }
    let cache = std::env::temp_dir().join(format!("shc-setup-{}", std::process::id()));
    std::fs::create_dir(&cache).unwrap();
    std::fs::write(cache.join("probe"), "developer").unwrap();
    for case in ["fallback", "cold", "warm"] {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "setup::sim_data_after_first_export_and_restart"])
            .env(CASE, case).env("SHC_CACHE", &cache).env("SHC_SIM_DATA", &cache).output().unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && log.contains("1 passed"), "{case}: {log}\n{}", String::from_utf8_lossy(&out.stderr));
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn update_filelist() {
    let mut lines = LANGUAGE_FILES.lines();
    assert_eq!(lines.next(), Some("Assets/Text/crusader.txt"));
    let speech = regex::Regex::new(lines.next().unwrap().strip_prefix("regex:").unwrap()).unwrap();
    let gui = format!("{}/Assets/GUI", shc_extract::GAME_DATA);
    assert!(speech.is_match(&format!("{gui}/Speech/Scribe/sample.wav")));
    assert!(!speech.is_match(&format!("{gui}/EnglishSpeech/Scribe/sample.wav")));
    assert!(lines.next().is_none());
    assert_eq!(filelist(&["A b/c(1).webm".into(), "x".into()]), "regex:^A b/c\\(1\\)\\.webm$\nregex:^x$\n");
    let r = INDEX.lines().next().unwrap();
    assert!(r.split_once(' ').is_some_and(|(n, p)| n.parse::<u64>().is_ok() && !p.is_empty()), "{r}");
}

/// steam_index.txt = steam_files.txt applied to the CrossOver install, when that is the pinned build.
#[test]
#[cfg(target_os = "macos")]
fn steam_index_current() {
    let Some(g) = paths::steam_game() else { return eprintln!("skipped: no CrossOver install") };
    let acf = std::fs::read_to_string(g.join("../../appmanifest_3024040.acf")).unwrap_or_default();
    if !steam::DEPOTS.iter().all(|d| acf.contains(&format!("\"manifest\"\t\t\"{}\"", d.1))) { return eprintln!("skipped: CrossOver has another build"); }
    let res: Vec<regex::Regex> = include_str!("../../steam_files.txt").lines().filter_map(|l| l.strip_prefix("regex:"))
        .map(|r| regex::RegexBuilder::new(r).case_insensitive(true).build().unwrap()).collect(); // DepotDownloader: IgnoreCase
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() { walk(&p, out) } else { out.push(p) }
        }
    }
    let mut all = vec![];
    walk(&g, &mut all);
    let mut rows: Vec<(String, u64)> = all.iter().filter_map(|p| {
        let rel = p.strip_prefix(&g).ok()?.to_string_lossy().into_owned();
        res.iter().any(|r| r.is_match(&rel)).then(|| (rel, p.metadata().unwrap().len()))
    }).collect();
    rows.sort();
    let want: String = rows.iter().map(|(p, n)| format!("{n} {p}\n")).collect();
    if std::env::var_os("SHC_WRITE_INDEX").is_some() { std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/steam_index.txt"), &want).unwrap(); }
    else { assert!(INDEX == want, "steam_index.txt is stale: SHC_WRITE_INDEX=1 cargo test steam_index_current"); }
}

#[test]
fn bmp_layout() {
    let b = bmp(3, 2, |x, y| [x as u8, y as u8, 7]);
    assert_eq!(b.len(), 54 + 12 * 2);
    assert_eq!(&b[54..57], &[7, 1, 0]); // first stored row = bottom row (y 1), BGR
}

#[test]
fn language_pack_install() {
    let request = Update::language("plPL").unwrap();
    assert_eq!(request.locale, Some("plPL"));
    assert_eq!(Update::language("DEde").unwrap().locale, Some("deDE"));
    assert!(Update::language("../plPL").is_none());
    let root = std::env::temp_dir().join(format!("shc-pack-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let staging = root.join("plPL.partial");
    let dest = root.join("plPL");
    let text = staging.join("Assets/Text/crusader.txt");
    std::fs::create_dir_all(text.parent().unwrap()).unwrap();
    std::fs::write(&text, "plPL\r\n>>TEXTSTART\r\n>>1\r\nPróba\r\n").unwrap();
    assert!(install_pack(&staging, &dest, "plPL").is_err());
    assert!(!dest.exists() && text.is_file()); // retry uses the same staging folder
    let voices = staging.join(shc_extract::GAME_DATA).join("Assets/GUI/Speech/Scribe");
    std::fs::create_dir_all(&voices).unwrap();
    std::fs::write(voices.join("sample.wav"), []).unwrap();
    assert!(install_pack(&staging, &dest, "deDE").is_err());
    install_pack(&staging, &dest, "plPL").unwrap();
    assert!(!staging.exists());
    assert!(speech_in(&dest, "plPL").is_some());
    // An interrupted second download must leave the working pack intact.
    assert!(install_pack(&staging, &dest, "plPL").is_err());
    assert!(speech_in(&dest, "plPL").is_some());
    assert!(speech_in(&dest, "deDE").is_none());
    std::fs::remove_dir_all(root).unwrap();
}
