//! Where the game and our own files live, per OS. The SHC_* env vars still win at the call sites (SHC_MAPS, SHC_SAVES,
//! SHC_CACHE, SHC_AUDIO, SHC_PROFILE), plus SHC_GAME for the game's install folder.
//! - Every OS: the game the first-run setup downloaded (app_data()/game) wins; the exports (shc-viewer, shc-audio) live
//!   in app_data() too, so the OS never purges them.
//! - macOS: else the game in CrossOver's "Steam" bottle; our files in ~/Library/Application Support.
//! - Linux: the game in Steam (it runs through Proton, app 3024040: install under steamapps/common, its LocalLow folder
//!   in the Proton prefix), in any of Steam's libraries (another drive, the Steam Deck's SD card); our files in
//!   $XDG_DATA_HOME (~/.local/share).
//! - Windows: Steam's default library, the real LocalLow; our files in %APPDATA%.
//! shortcut: Windows and macOS look into Steam's main folder only, not into its other libraries: set SHC_GAME.

use std::path::PathBuf;

const GAME: &str = "Stronghold Crusader Definitive Edition";
const APP: &str = "Strong Hold";
const STEAM_APP: &str = "3024040"; // SteamManager.AppID

/// `fs::write` through a temp file and a rename: a crash or a full disk mid-write leaves the old file whole, never an
/// empty or half one (saves, settings.cfg with the campaign progress, maps).
pub fn write_atomic(path: &std::path::Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".part");
    std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path)).inspect_err(|_| { let _ = std::fs::remove_file(&tmp); })
}

fn env_dir(k: &str) -> Option<PathBuf> { std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from) }
pub fn home() -> PathBuf { env_dir("HOME").or_else(|| env_dir("USERPROFILE")).unwrap_or_default() }

/// Steam's folder: the first candidate that has the game, else the first.
fn steam() -> PathBuf {
    let roots = steam_roots();
    roots.iter().find(|r| r.join("steamapps/common").join(GAME).is_dir()).unwrap_or(&roots[0]).clone()
}
/// Steam Workshop item folders of DE (steamapps/workshop/content/<app id>/<item>), what
/// Platform_Workshop.GetListOfSubscribedItemsPaths returns: under the Steam roots and next to the game's steamapps.
pub fn workshop_items() -> Vec<PathBuf> {
    let game = game();
    let apps = steam_roots().into_iter().map(|r| r.join("steamapps")).chain(game.parent().and_then(|c| c.parent()).map(PathBuf::from));
    let mut v: Vec<PathBuf> = apps.map(|a| a.join("workshop/content").join(STEAM_APP))
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir())).collect();
    v.sort();
    v.dedup();
    v
}
fn steam_roots() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    let roots = vec![home().join("Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam")];
    #[cfg(windows)]
    let roots = vec![PathBuf::from(r"C:\Program Files (x86)\Steam"), PathBuf::from(r"C:\Program Files\Steam")];
    #[cfg(not(any(target_os = "macos", windows)))]
    let roots = {
        let main = [".steam/steam", ".local/share/Steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam", "snap/steam/common/.local/share/Steam"].map(|d| home().join(d));
        // ~/.steam/steam is a link to one of the others: each folder once
        let mut all: Vec<PathBuf> = vec![];
        for r in main.iter().cloned().chain(main.iter().flat_map(|r| libraries(&std::fs::read_to_string(r.join("steamapps/libraryfolders.vdf")).unwrap_or_default()))) {
            if let Some(r) = r.canonicalize().ok().filter(|r| !all.contains(r)) { all.push(r); }
        }
        if all.is_empty() { main.into() } else { all }
    };
    roots
}

/// The library folders in Steam's libraryfolders.vdf: its `"path"  "/run/media/deck/SD"` lines.
#[cfg(any(test, not(any(target_os = "macos", windows))))]
fn libraries(vdf: &str) -> Vec<PathBuf> {
    vdf.lines().filter_map(|l| Some(l.trim().strip_prefix("\"path\"")?.trim().strip_prefix('"')?.strip_suffix('"')?.replace("\\\\", "\\").into())).collect()
}

/// The game's install folder: SHC_GAME, else the setup's download, else Steam's (CrossOver's on macOS).
/// iOS: the files the game reads at runtime, packed into the app by the Mac's IPA builder (ipa.rs).
pub fn game() -> PathBuf {
    #[cfg(target_os = "ios")]
    if let Some(g) = env_dir("SHC_GAME").or_else(|| Some(bundle().join("game"))) { return g; }
    let has = |g: &PathBuf| g.join(format!("{GAME}_Data")).is_dir();
    env_dir("SHC_GAME").or_else(|| Some(downloaded()).filter(has))
        .or_else(|| std::fs::read_to_string(chosen_file()).ok().map(|s| PathBuf::from(s.trim())).filter(has))
        .unwrap_or_else(|| steam().join("steamapps/common").join(GAME))
}
/// The game folder the user picked in setup ("I have the game files…"), one line.
pub fn chosen_file() -> PathBuf { app_data().join("game_path.txt") }
/// Where the first-run setup puts the game it downloads from Steam.
pub fn downloaded() -> PathBuf { app_data().join("game") }
/// Steam's copy of the game, if installed there (macOS: in the CrossOver bottle "Steam").
pub fn steam_game() -> Option<PathBuf> { Some(steam().join("steamapps/common").join(GAME)).filter(|g| g.join(format!("{GAME}_Data")).is_dir()) }
/// The game's StreamingAssets: Maps, Help, ...
pub fn streaming_assets() -> PathBuf { game().join(format!("{GAME}_Data/StreamingAssets")) }

/// The real game's own folder (Unity's LocalLow: settings.cfg, Saves, user Maps).
pub fn game_user() -> PathBuf {
    let tail = format!("AppData/LocalLow/Firefly Studios/{GAME}");
    #[cfg(target_os = "macos")]
    return home().join("Library/Application Support/CrossOver/Bottles/Steam/drive_c/users/crossover").join(tail);
    #[cfg(windows)]
    return home().join(tail);
    // Proton's folder for the game isn't always in the library that holds the game
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let prefix = format!("steamapps/compatdata/{STEAM_APP}/pfx");
        let root = steam_roots().into_iter().find(|r| r.join(&prefix).is_dir()).unwrap_or_else(steam);
        return root.join(prefix).join("drive_c/users/steamuser").join(tail);
    }
}

/// Our export folder `name` (shc-viewer, shc-audio): written once by the first-run setup.
/// iOS: inside the app (read-only), packed by the Mac's IPA builder.
pub fn cache(name: &str) -> PathBuf {
    #[cfg(target_os = "ios")]
    return bundle().join(name);
    #[cfg(not(target_os = "ios"))]
    app_data().join(name)
}

/// iOS: the .app folder (the binary sits at its top).
#[cfg(target_os = "ios")]
pub fn bundle() -> PathBuf { std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf())).unwrap_or_default() }

/// Our own data folder (settings.cfg, campaign progress, saves).
pub fn app_data() -> PathBuf {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    return home().join("Library/Application Support").join(APP);
    #[cfg(windows)]
    return env_dir("APPDATA").unwrap_or_else(|| home().join("AppData/Roaming")).join(APP);
    #[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
    return env_dir("XDG_DATA_HOME").unwrap_or_else(|| home().join(".local/share")).join(APP);
}

/// Started from the .app (Finder): what the bundle's shell script did before 0.8.1 (a script in the bundle made
/// Microsoft Defender's ML guess "trojan"): move the pre-rename folder over, saves in app_data()/Saves, stdout and
/// stderr into ~/Library/Logs/Strong Hold.log. Set env vars win (tests); `cargo run` keeps the terminal.
#[cfg(target_os = "macos")]
pub fn app_bundle_start() {
    use std::os::fd::AsRawFd;
    if !std::env::current_exe().is_ok_and(|e| e.to_string_lossy().contains(".app/Contents/MacOS/")) { return; }
    // Renamed from "Stronghold Crusader (Rust)" after v0.1.1, per entry so an existing "Strong Hold" folder doesn't
    // block it (ponytail: drop after a few more releases)
    let (old, new) = (home().join("Library/Application Support/Stronghold Crusader (Rust)"), app_data());
    if let Ok(rd) = std::fs::read_dir(&old) {
        let _ = std::fs::create_dir_all(&new);
        for e in rd.flatten() { if !new.join(e.file_name()).exists() { let _ = std::fs::rename(e.path(), new.join(e.file_name())); } }
        let _ = std::fs::remove_file(old.join("update_check.txt"));
        let _ = std::fs::remove_dir(&old);
    }
    if std::env::var_os("SHC_SAVES").is_none() { std::env::set_var("SHC_SAVES", app_data().join("Saves")); }
    let _ = std::fs::create_dir_all(std::env::var_os("SHC_SAVES").unwrap());
    let logs = home().join("Library/Logs");
    let _ = std::fs::create_dir_all(&logs);
    if let Ok(f) = std::fs::File::create(logs.join("Strong Hold.log")) {
        unsafe extern "C" { fn dup2(from: i32, to: i32) -> i32; }
        unsafe { dup2(f.as_raw_fd(), 1); dup2(f.as_raw_fd(), 2); } // the fds stay open after `f` drops
    }
}
/// iOS: saves in the app's own container (HOME is the sandbox there). Linux: in our own folder, not among the original's.
#[cfg(any(target_os = "ios", target_os = "linux"))]
pub fn app_bundle_start() {
    if std::env::var_os("SHC_SAVES").is_none() { std::env::set_var("SHC_SAVES", app_data().join("Saves")); }
    let _ = std::fs::create_dir_all(std::env::var_os("SHC_SAVES").unwrap());
    // stdout/stderr (panics included) go nowhere on iOS and from a Linux desktop: into app_data()/Strong Hold.log, like the
    // Mac app's log. A terminal, or a file or pipe somebody chose, keeps them.
    #[cfg(target_os = "linux")]
    {
        use std::{io::IsTerminal, os::unix::fs::FileTypeExt};
        let nowhere = |fd: &str| std::fs::metadata(fd).is_ok_and(|m| m.file_type().is_socket() || m.file_type().is_char_device());
        if std::io::stdout().is_terminal() || !nowhere("/proc/self/fd/1") { return; }
    }
    use std::os::fd::AsRawFd;
    if let Ok(f) = std::fs::File::create(log_file()) {
        unsafe extern "C" { fn dup2(from: i32, to: i32) -> i32; }
        unsafe { dup2(f.as_raw_fd(), 1); dup2(f.as_raw_fd(), 2); }
    }
}
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux")))]
pub fn app_bundle_start() {}
#[cfg(any(target_os = "ios", target_os = "linux"))]
pub fn log_file() -> PathBuf { app_data().join("Strong Hold.log") }

/// The name of bundle_linux.sh's desktop entry, by which the desktop finds a window's icon.
#[cfg(target_os = "linux")]
pub fn named(a: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    winit::platform::wayland::WindowAttributesExtWayland::with_name(a, "strong-hold", "strong-hold") // X11's too
}

/// The app can't go on: says why and ends. Linux: in a dialog of the desktop too, whichever it has (no window of ours works here).
pub fn fatal(why: &str) -> ! {
    eprintln!("{why}");
    #[cfg(target_os = "linux")]
    for (tool, args) in [("zenity", &["--error", "--no-markup", "--text"][..]), ("kdialog", &["--error"]), ("notify-send", &["Strong Hold"])] {
        if std::process::Command::new(tool).args(args).arg(why).status().is_ok() { break; }
    }
    std::process::exit(1)
}

/// Tests: a save of the real game's (e.g. "Crater Lake-1test.sav").
#[allow(dead_code)]
pub fn test_save(name: &str) -> String { game_user().join("Saves").join(name).to_string_lossy().into_owned() }

#[test]
fn steam_libraries() {
    let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"/home/deck/.local/share/Steam\"\n\t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"/run/media/deck/SD card\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"3024040\"\t\t\"6200000000\"\n\t\t}\n\t}\n}\n";
    assert_eq!(libraries(vdf), [PathBuf::from("/home/deck/.local/share/Steam"), PathBuf::from("/run/media/deck/SD card")]);
    assert!(libraries("").is_empty());
}

/// macOS keeps today's paths exactly.
#[test]
#[cfg(target_os = "macos")]
fn mac_paths_unchanged() {
    let h = home().to_string_lossy().into_owned();
    let bottle = format!("{h}/Library/Application Support/CrossOver/Bottles/Steam/drive_c");
    if std::env::var_os("SHC_GAME").is_none() && !downloaded().is_dir() {
        assert_eq!(streaming_assets().join("Maps"), PathBuf::from(format!("{bottle}/Program Files (x86)/Steam/steamapps/common/{GAME}/{GAME}_Data/StreamingAssets/Maps")));
    }
    assert_eq!(game_user().join("Saves"), PathBuf::from(format!("{bottle}/users/crossover/AppData/LocalLow/Firefly Studios/{GAME}/Saves")));
    assert_eq!(cache("shc-viewer"), PathBuf::from(format!("{h}/Library/Application Support/{APP}/shc-viewer")));
    assert_eq!(app_data(), PathBuf::from(format!("{h}/Library/Application Support/{APP}")));
}
