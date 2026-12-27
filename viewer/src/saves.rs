//! Saves around the native save writer (ours): the Load screen's browser (preview, map, date, play time from the
//! .sav header without loading it), quick save / load, autosave rotation, and saving on a copy of the sim memory in
//! the background (`save_game` takes ~1-2 s; the game must not stall).
use crate::skirmish::{crossover_saves, list, saves_dir};
use std::{fs, io, sync::Mutex};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Autosave every this many stepping ticks (5 minutes at the default 40 ticks/s); `SHC_AUTOSAVE_TICKS` overrides.
pub fn autosave_ticks() -> i32 { std::env::var("SHC_AUTOSAVE_TICKS").ok().and_then(|v| v.parse().ok()).filter(|&n| n != 0).unwrap_or(12_000) }
/// Autosaves kept.
pub const AUTOSAVES: usize = 5;

pub fn quick_path() -> PathBuf { saves_dir().join("Quicksave.sav") }

/// The trail or campaign mission a save is from (the sim memory doesn't say which): `<save>.mission` next to it,
/// "trail <trail> <mission> <difficulty>" / "campaign <mission> <difficulty>". A loaded save then still records its
/// win (next mission unlocked) and Continue goes on to the next mission instead of the main menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mission { Trail(i32, i32, i32), Campaign(i32, i32) }

impl Mission {
    pub fn sidecar(save: &Path) -> PathBuf { let mut s = save.as_os_str().to_owned(); s.push(".mission"); s.into() }
    pub fn read_beside(save: &Path) -> Option<Mission> { std::fs::read_to_string(Self::sidecar(save)).ok().and_then(|s| Self::decode(&s)) }
    fn encode(self) -> String {
        match self { Mission::Trail(t, id, d) => format!("trail {t} {id} {d}\n"), Mission::Campaign(id, d) => format!("campaign {id} {d}\n") }
    }
    fn decode(s: &str) -> Option<Mission> {
        let mut w = s.split_whitespace();
        let kind = w.next()?;
        let n: Vec<i32> = w.map(|v| v.parse().ok()).collect::<Option<_>>()?;
        match (kind, n.as_slice()) { ("trail", &[t, id, d]) => Some(Mission::Trail(t, id, d)), ("campaign", &[id, d]) => Some(Mission::Campaign(id, d)), _ => None }
    }
}
pub fn replays_dir() -> PathBuf { saves_dir().join("Replays") }
pub fn is_replay(p: &Path) -> bool { p.extension().is_some_and(|e| e == "shcreplay") }

fn secs() -> u64 { SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
/// A file name from a map name (no path separators).
fn clean(s: &str) -> String { s.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect::<String>().trim().to_string() }

pub fn autosave_path() -> PathBuf { saves_dir().join(format!("Autosave-{}.sav", secs())) }

/// An internet match kept because its host is gone (lan.rs).
pub fn online_path(map: &str) -> PathBuf {
    #[cfg(test)]
    assert!(crate::skirmish::has_test_profile(), "a test whose host goes: set_test_profile, or it writes among the player's saves");
    saves_dir().join(format!("{} online-{}.msv", clean(map.trim_end_matches(".map")), secs()))
}

/// Only prune after a successful save. Always keep the save just published, even if the clock moved back.
fn rotate(saved: &Path) {
    let Some(dir) = saved.parent() else { return };
    // only ours (`Autosave-<unix secs>`): a player's own "Autosave-mine" save is never rotated away
    let time = |p: &PathBuf| p.file_stem().and_then(|s| s.to_str()?.strip_prefix("Autosave-")?.parse::<u64>().ok());
    let mut old: Vec<(u64, PathBuf)> = list(dir, "sav").into_iter().filter(|p| p != saved).filter_map(|p| Some((time(&p)?, p))).collect();
    old.sort(); // the name carries the time
    for (_, p) in old.iter().rev().skip(AUTOSAVES - 1) {
        if let Err(e) = delete(p) { eprintln!("rotate {}: {e}", p.display()); }
    }
}

pub fn replay_path(map: &str) -> PathBuf {
    replays_dir().join(format!("{}-{}.shcreplay", if map.is_empty() { "Game".into() } else { clean(map) }, secs()))
}

/// The metadata belonging to one memory snapshot. Absence removes a previous generation's sidecar.
#[derive(Default)]
pub(crate) struct Sidecars {
    extended: bool,
    pub hill: Option<crate::koth::Hill>,
    pub mission: Option<Mission>,
    pub learning: Option<String>,
}

fn learning_path(path: &Path) -> PathBuf {
    let mut file=path.as_os_str().to_owned();
    file.push(".david");
    file.into()
}

impl Sidecars {
    fn files(&self, path: &Path) -> [(PathBuf, Option<String>); 4] {
        [(crate::extended::sidecar(path), self.extended.then(|| "1".into())),
         (crate::koth::Hill::sidecar(path), self.hill.as_ref().map(crate::koth::Hill::encode)),
         (learning_path(path), self.learning.clone()),
         (Mission::sidecar(path), self.mission.map(Mission::encode))]
    }
}

/// Read one generation under the same reservation used by save, rotation and delete.
/// A replacement after this point cannot change the sidecars returned to the UI.
fn read_snapshot(path: &Path) -> io::Result<(Vec<u8>, Sidecars)> {
    let _guard = Pending::reserve(path.to_owned())?;
    let bytes = fs::read(path)?;
    let sidecars = Sidecars {
        extended: crate::extended::read_beside(path),
        hill: crate::koth::Hill::read_beside(path),
        mission: Mission::read_beside(path),
        learning: fs::metadata(learning_path(path)).ok().filter(|s| s.is_file() && s.len()<=4096)
            .and_then(|_|fs::read_to_string(learning_path(path)).ok()),
    };
    Ok((bytes, sidecars))
}

#[cfg(feature = "live")]
pub fn load_with(path: &Path, decode: impl FnOnce(&[u8]) -> Result<shc_sim::mem::Mem, String>)
    -> Result<(shc_sim::mem::Mem, Sidecars), String>
{
    let (bytes, sidecars) = read_snapshot(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut m = decode(&bytes)?;
    // Keep Extended markers recovered by the sim when the sidecar is missing.
    if sidecars.extended { shc_sim::ext::set(&mut m, true); }
    Ok((m, sidecars))
}

#[cfg(feature = "live")]
pub fn load(path: &Path) -> Result<(shc_sim::mem::Mem, Sidecars), String> {
    load_with(path, |bytes| {
        let mut m = shc_sim::mem::Mem::default();
        shc_sim::world::load_save(&mut m, bytes).map_err(|e| format!("{}: {e:?}", path.display()))?;
        Ok(m)
    })
}

/// Stage everything on the same filesystem. Only the small sidecars need backups: the final
/// rename replaces the main file atomically. Roll back ordinary I/O errors, not process crashes.
fn publish(path: &Path, bytes: &[u8], sidecars: &Sidecars) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let stage = dir.join(format!(".save-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&stage)?;
    let main = stage.join("game");
    let files = sidecars.files(path);
    let mut undo = Vec::new();
    let result = (|| {
        fs::write(&main, bytes)?;
        for (i, (_, data)) in files.iter().enumerate() {
            if let Some(data) = data { fs::write(stage.join(i.to_string()), data)?; }
        }
        for (i, (dest, data)) in files.iter().enumerate() {
            let backup = stage.join(format!("old-{i}"));
            let existed = match fs::symlink_metadata(dest) {
                Ok(m) if m.is_file() => {
                    fs::rename(dest, &backup)?;
                    undo.push((dest, Some(backup)));
                    true
                }
                Ok(_) => return Err(io::Error::other(format!("{} is not a file", dest.display()))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(e),
            };
            if data.is_some() {
                fs::rename(stage.join(i.to_string()), dest)?;
                if !existed { undo.push((dest, None)); }
            }
        }
        fs::rename(&main, path)
    })();
    if let Err(e) = &result {
        let mut failed = None;
        for (dest, backup) in undo.into_iter().rev() {
            let r = match backup { Some(old) => fs::rename(old, dest), None => fs::remove_file(dest) };
            if let Err(err) = r { failed = Some(err); }
        }
        if let Some(err) = failed {
            return Err(io::Error::other(format!("{e}; rollback failed: {err}; backups in {}", stage.display())));
        }
    }
    if let Err(e) = fs::remove_dir_all(&stage) { eprintln!("clean up {}: {e}", stage.display()); }
    result
}

/// A failed main-file deletion must leave its metadata intact. Replays have no sidecars.
pub fn delete(path: &Path) -> io::Result<()> {
    let _guard = Pending::reserve(path.to_owned())?;
    fs::remove_file(path)?;
    if is_replay(path) { return Ok(()); }
    let mut result = Ok(());
    for (p, _) in Sidecars::default().files(path) {
        if let Err(e) = fs::remove_file(&p) {
            if e.kind() != io::ErrorKind::NotFound { result = Err(io::Error::new(e.kind(), format!("{}: {e}", p.display()))); }
        }
    }
    result
}

/// Reserve before sending the command to the sim, through publication and rotation. Dropping
/// an undelivered command or unwinding a worker also releases its reservation.
pub struct Pending(PathBuf);
static PENDING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
fn same_path(p: &Path, q: &Path) -> bool {
    p == q || (cfg!(any(target_os = "macos", target_os = "ios", windows)) && p.to_string_lossy().to_lowercase() == q.to_string_lossy().to_lowercase())
}
pub fn pending(p: &Path) -> bool { PENDING.lock().unwrap().iter().any(|q| same_path(p, q)) }

impl Pending {
    /// Manual and quick LAN saves use the lobby's .msv suffix. Autosaves keep their .sav path.
    pub fn manual(path: &Path, multiplayer: bool) -> io::Result<Self> {
        Self::reserve(if multiplayer { path.with_extension("msv") } else { path.to_owned() })
    }

    pub fn reserve(path: PathBuf) -> io::Result<Self> {
        let mut paths = PENDING.lock().unwrap();
        if paths.iter().any(|p| same_path(p, &path)) {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "Save already in progress"));
        }
        paths.push(path.clone());
        Ok(Self(path))
    }

    fn write(&self, bytes: &[u8], sidecars: &Sidecars, auto: bool) -> io::Result<()> {
        static ROTATION: Mutex<()> = Mutex::new(());
        let _lock = auto.then(|| ROTATION.lock().unwrap());
        publish(&self.0, bytes, sidecars)?;
        if auto { rotate(&self.0); }
        Ok(())
    }

    /// DLL_SaveSaveGame on a copy: only the snapshot (~60 ms) is taken on the sim thread.
    #[cfg(feature = "live")]
    pub fn save(self, m: &shc_sim::mem::Mem, elapsed_ms: u32, hill: Option<crate::koth::Hill>, mission: Option<Mission>, learning: Option<String>, auto: bool) {
        let path = self.0.clone();
        let sidecars = Sidecars { extended: shc_sim::ext::on(m), hill, mission, learning };
        let mut c = m.clone();
        crate::achievements::to_save(&mut c); // the store counters into header block 4 (DE's DLL_SetAchValues)
        let worker = std::thread::Builder::new().spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.write(&shc_sim::save::save_game(&mut c, elapsed_ms), &sidecars, auto)
            })).unwrap_or_else(|e| Err(io::Error::other(crate::skirmish::panic_text(e))));
            report(&self.0, result, auto);
        });
        if let Err(e) = worker { report(&path, Err(e), auto); }
    }
}

impl Drop for Pending {
    fn drop(&mut self) { PENDING.lock().unwrap().retain(|p| *p != self.0); }
}

static NOTICES: Mutex<std::collections::VecDeque<(PathBuf, io::Result<()>)>> = Mutex::new(std::collections::VecDeque::new());
pub fn take_notice() -> Option<String> {
    let (path, result) = NOTICES.lock().unwrap().pop_front()?;
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    Some(match result {
        Ok(()) => crate::lang::trf("Saved {}", &[&name]),
        Err(e) => crate::lang::trf("Can't save: {}", &[&format!("{name}: {e}")]),
    })
}

pub fn report(path: &Path, result: io::Result<()>, auto: bool) {
    match &result {
        Ok(()) => {
            input_log!("save ok");
            println!("saved {}", path.display());
            *SHOWN.lock().unwrap() = None; // an open browser may still show the overwritten preview
            if auto { return; }
        }
        Err(e) => {
            input_log!("save error={:?}", e.kind());
            eprintln!("save {}: {e}", path.display());
        }
    }
    NOTICES.lock().unwrap().push_back((path.to_owned(), result));
}

/// `v` plus the pending saves with extension `ext` in `dir` it doesn't hold yet.
fn with_pending(mut v: Vec<PathBuf>, dir: &Path, ext: &str) -> Vec<PathBuf> {
    for p in PENDING.lock().unwrap().iter() {
        if p.parent() == Some(dir) && p.extension().is_some_and(|e| e == ext) && !v.iter().any(|q| same_path(p, q)) { v.push(p.clone()); }
    }
    v
}

/// What the Load screen shows for a file.
#[derive(Clone, Debug, Default)]
pub struct Entry {
    pub map: String,
    pub date: Option<SystemTime>,
    pub play_ms: u64,
    pub ticks: i32,                // replays: length
    pub preview: Option<Vec<u8>>,  // 200×200 RGBA
}

impl Entry {
    /// "Quick save" / "Autosave" / "Replay" / "" (a plain save).
    pub fn kind(p: &Path) -> &'static str {
        let n = p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        if is_replay(p) { "Replay" } else if n.starts_with("Autosave-") { "Autosave" } else if n == "Quicksave.sav" { "Quick save" } else { "" }
    }
    pub fn date_text(&self) -> String {
        let Some(d) = self.date else { return String::new() };
        let s = d.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) + tz();
        let (days, rem) = (s.div_euclid(86400), s.rem_euclid(86400));
        let (y, mo, da) = civil(days);
        const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        format!("{da} {} {y} {:02}:{:02}", M[(mo - 1) as usize], rem / 3600, rem / 60 % 60)
    }
    pub fn play_text(&self) -> String { hms(self.play_ms) }
}

/// h:mm:ss (or m:ss).
pub fn hms(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// The local UTC offset in seconds. ponytail: std has no time zones; `date +%z` once (UTC if that fails).
pub fn tz() -> i64 {
    static T: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *T.get_or_init(|| {
        let o = std::process::Command::new("date").arg("+%z").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        let v: i64 = o.trim_start_matches(['+', '-']).parse().unwrap_or(0);
        (v / 100 * 3600 + v % 100 * 60) * if o.starts_with('-') { -1 } else { 1 }
    })
}

/// Days since 1970-01-01 → (year, month, day) (H. Hinnant's civil_from_days).
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

static SHOWN: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// The Load screen shows `p` now: true when that is a change (its preview needs uploading).
pub fn shown(p: &Path) -> bool {
    let mut l = SHOWN.lock().unwrap();
    if l.as_deref() == Some(p) { return false; }
    *l = Some(p.to_path_buf());
    true
}

/// The Load screen's files, newest first: own saves (quick, auto, plain), the real game's when they are a different
/// folder, and replays.
pub fn files() -> Vec<PathBuf> {
    *SHOWN.lock().unwrap() = None; // a reopened screen uploads its preview again
    let mut v = with_pending(list(&saves_dir(), "sav"), &saves_dir(), "sav"); // a save just made, still writing, too
    if saves_dir() != crossover_saves() { v.extend(list(&crossover_saves(), "sav")); }
    v.extend(list(&replays_dir(), "shcreplay"));
    sort(&mut v, 1, false);
    v
}

/// The Save dialog's list: the .sav files in our save folder (quick / auto saves too: they can be overwritten).
pub fn own_saves() -> Vec<PathBuf> {
    *SHOWN.lock().unwrap() = None;
    with_pending(list(&saves_dir(), "sav"), &saves_dir(), "sav")
}

/// The browser's Delete: only files in our save folder (incl. Replays); the real game's folder, when it is another
/// one (SHC_SAVES), stays read-only.
pub fn deletable(p: &Path) -> bool { p.starts_with(saves_dir()) }

/// Sorts a list like HUD_LoadSaveRequester's column headers: `by` 0 = name (case-insensitive), 1 = date; `asc`.
pub fn sort(v: &mut [PathBuf], by: u8, asc: bool) {
    let t = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or_else(|_| SystemTime::now()); // pending = now
    let n = |p: &PathBuf| p.file_stem().map_or(String::new(), |s| s.to_string_lossy().to_lowercase());
    if by == 0 { v.sort_by_key(n) } else { v.sort_by_key(t) }
    if !asc { v.reverse() }
}

/// The Save dialog's file for a typed name: `<saves>/<name>.sav`, characters a file name can't hold replaced
/// (FileNameValidationTextBox drops them as they're typed). None = nothing left of the name.
pub fn path_for(name: &str) -> Option<PathBuf> {
    let n = clean(name);
    (!n.is_empty()).then(|| saves_dir().join(format!("{n}.sav")))
}

/// A file's entry, cached by path + modification time (the Load screen asks every frame).
pub fn entry(p: &Path) -> Entry {
    use std::{collections::HashMap, sync::Mutex};
    static CACHE: Mutex<Option<HashMap<PathBuf, (Option<SystemTime>, Entry)>>> = Mutex::new(None);
    let date = std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut c = CACHE.lock().unwrap();
    let c = c.get_or_insert_with(HashMap::new);
    if let Some((d, e)) = c.get(p) { if *d == date { return e.clone(); } }
    let mut e = if is_replay(p) { replay_entry(p) } else { sav_entry(p) }.unwrap_or_default();
    e.date = date;
    c.insert(p.to_path_buf(), (date, e.clone()));
    e
}

#[cfg(feature = "live")]
fn replay_entry(p: &Path) -> Option<Entry> {
    let i = crate::game_replay::Info::read(p)?;
    let preview = (!i.preview.is_empty()).then(|| block0_rgba(&i.preview)).flatten();
    Some(Entry { map: i.map, play_ms: i.play_ms, ticks: i.ticks, preview, date: None })
}
#[cfg(not(feature = "live"))]
fn replay_entry(_: &Path) -> Option<Entry> { None }

/// Header block 0 (packed palette + 200×200 indices) → RGBA.
fn block0_rgba(b: &[u8]) -> Option<Vec<u8>> {
    shc_formats::map::MapFile { version: -1, header_blocks: vec![b.to_vec()], sections: vec![], broken: vec![] }.preview_rgba()
}

/// A .sav's header: preview (block 0), map name (block 4), play time (section 1126), without reading the sections.
/// Layout: formats/src/map.rs.
fn sav_entry(p: &Path) -> Option<Entry> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(p).ok()?;
    let mut head = vec![0u8; 512 << 10];
    let n = f.read(&mut head).ok()?;
    head.truncate(n);
    let le = |b: &[u8], i: usize| -> Option<i32> { Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?)) };
    let mut pos = 4;
    let mut blocks = vec![];
    if le(&head, 0)? < 0 {
        for i in 0..7 {
            let len = le(&head, pos)? as usize;
            pos += 4;
            if len == 0 { break; }
            blocks.push(head.get(pos..pos + len)?.to_vec());
            pos += len + if i == 6 { 4 } else { 0 };
        }
    }
    let map = shc_formats::map::MapFile { version: -1, header_blocks: blocks, sections: vec![], broken: vec![] };
    let mut e = Entry { preview: map.preview_rgba(), map: map.file_name().unwrap_or_default(), ..Default::default() };
    if let Some(stem) = Path::new(&e.map).file_stem() { e.map = stem.to_string_lossy().into_owned(); }
    // directory: [i32 dir_size][7 i32][5 arrays of n i32: size, packed size, type, packed?, offset], then the data
    let dir_size = le(&head, pos)? as usize;
    let dir = head.get(pos + 4..pos + dir_size)?;
    let k = dir_size.checked_sub(4 + 28)? / 20; // a corrupt size: no play time, not a panic
    let field = |arr: usize, i: usize| le(dir, 28 + (arr * k + i) * 4);
    let count = (le(dir, 4)? as usize).min(k);
    if let Some(i) = (0..count).find(|&i| field(2, i) == Some(1126)) {
        if field(3, i)? == 0 {
            let mut b = [0u8; 4];
            f.seek(SeekFrom::Start((pos + dir_size) as u64 + field(4, i)? as u64)).ok()?;
            f.read_exact(&mut b).ok()?;
            e.play_ms = u32::from_le_bytes(b) as u64;
        }
    }
    Some(e)
}

#[cfg(test)]
pub fn wait(path: &Path) {
    let start = std::time::Instant::now();
    while pending(path) {
        assert!(start.elapsed().as_secs() < 30, "still saving {}", path.display());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(test)]
fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("shc-save-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    dir
}

#[cfg(test)]
fn metadata() -> Sidecars {
    Sidecars { extended: true, hill: Some(crate::koth::Hill { target: 300, ..Default::default() }), mission: Some(Mission::Campaign(7, 2)), learning: None }
}

#[test]
fn failed_overwrite_restores_sidecars_and_cleans_stage() {
    let dir = test_dir("rollback");
    let path = dir.join("old.sav");
    publish(&path, b"old", &metadata()).unwrap();
    // Fail on the last sidecar after the other two have been moved aside.
    let mission = Mission::sidecar(&path);
    fs::remove_file(&mission).unwrap();
    fs::create_dir(&mission).unwrap();
    assert!(Pending::reserve(path.clone()).unwrap().write(b"new", &Sidecars::default(), false).is_err());
    assert!(!pending(&path));
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert!(crate::extended::read_beside(&path));
    assert_eq!(crate::koth::Hill::read_beside(&path), metadata().hill);
    assert!(mission.is_dir());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 4);
    // Fail at the final rename: remove newly installed sidecars and restore replaced ones.
    fs::remove_dir(&mission).unwrap();
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let mut new = metadata();
    new.hill.as_mut().unwrap().target = 600;
    assert!(publish(&path, b"new", &new).is_err());
    assert!(!mission.exists());
    assert_eq!(crate::koth::Hill::read_beside(&path), metadata().hill);
    assert!(delete(&path).is_err());
    assert!(crate::extended::read_beside(&path));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pending_excludes_overwrite_and_delete() {
    let dir = test_dir("pending");
    let path = dir.join("Quick.sav");
    let target = path.with_extension("msv");
    let save = Pending::manual(&path, true).unwrap();
    assert!(pending(&target) && !pending(&path));
    assert!(Pending::reserve(target.clone()).is_err());
    save.write(b"old", &metadata(), false).unwrap();
    assert_eq!(read_snapshot(&target).err().unwrap().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(delete(&target).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert!(pending(&target));
    drop(save);
    assert!(!pending(&target));
    let (bytes, saved) = read_snapshot(&target).unwrap();
    Pending::reserve(target.clone()).unwrap().write(b"new", &Sidecars::default(), false).unwrap();
    assert_eq!(bytes, b"old");
    assert!(saved.extended);
    assert_eq!((saved.hill, saved.mission), (metadata().hill, metadata().mission));
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    publish(&target, b"new", &metadata()).unwrap();
    delete(&target).unwrap();
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::remove_dir(dir).unwrap();
}

/// Autosave rotation: the 5 newest are kept, whatever else is in the folder stays.
#[test]
fn autosave_rotation() {
    let dir = test_dir("rotate");
    std::fs::write(dir.join("Mine.sav"), b"x").unwrap();
    std::fs::write(dir.join("Autosave-mine.sav"), b"x").unwrap(); // a player's own name: never rotated
    for t in [900, 1000, 99, 5000, 7] {
        let p = dir.join(format!("Autosave-{t}.sav"));
        Pending::reserve(p).unwrap().write(b"x", &metadata(), true).unwrap();
    }
    let oldest = dir.join("Autosave-7.sav");
    let next = dir.join("Autosave-60000.sav");
    fs::create_dir(Mission::sidecar(&next)).unwrap();
    assert!(Pending::reserve(next.clone()).unwrap().write(b"new", &metadata(), true).is_err());
    assert!(!next.exists() && !pending(&next) && oldest.exists());
    for (p, data) in metadata().files(&oldest) { assert_eq!(p.exists(),data.is_some()); }
    fs::remove_dir(Mission::sidecar(&next)).unwrap();
    Pending::reserve(next.clone()).unwrap().write(b"new", &metadata(), true).unwrap();
    for (p, _) in metadata().files(&oldest) { assert!(!p.exists()); }
    Pending::reserve(next).unwrap().write(b"again", &metadata(), true).unwrap(); // same second
    let mut left: Vec<String> = list(&dir, "sav").iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, ["Autosave-1000.sav", "Autosave-5000.sav", "Autosave-60000.sav", "Autosave-900.sav", "Autosave-99.sav", "Autosave-mine.sav", "Mine.sav"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The game goes on at once; the worker writes a .sav the browser reads (preview, map, play time).
#[cfg(feature = "live")]
#[test]
fn background_save() {
    let map = crate::skirmish::maps_dir().join("Crater Lake.map");
    if !map.exists() { return; } // needs the game install
    let m = crate::skirmish::start(&crate::skirmish::Lobby { seed: 5, ..crate::skirmish::Lobby::new(map) }).unwrap();
    let dir = test_dir("background");
    let path = dir.join("new folder/game.sav");
    let t = std::time::Instant::now();
    let mission = Some(Mission::Campaign(3, 1));
    Pending::reserve(path.clone()).unwrap().save(&m, 61_000, None, mission, Some("weights".into()), false);
    println!("caller back after {:?}", t.elapsed());
    wait(&path);
    assert_eq!(Mission::read_beside(&path), mission);
    assert_eq!(read_snapshot(&path).unwrap().1.learning.as_deref(),Some("weights"));
    let e = entry(&path);
    assert_eq!((e.map.as_str(), e.preview.is_some(), e.play_ms), ("Crater Lake", true, 61_000));
    // A worker-side error reports failure, clears pending, and leaves the existing save playable.
    let old = fs::read(&path).unwrap();
    fs::create_dir(crate::koth::Hill::sidecar(&path)).unwrap();
    Pending::reserve(path.clone()).unwrap().save(&m, 62_000, None, None, None, false);
    wait(&path);
    assert_eq!(Mission::read_beside(&path), mission);
    assert!(fs::read(&path).unwrap() == old);
    let outcomes: Vec<_> = NOTICES.lock().unwrap().iter().filter(|(p, _)| p == &path).map(|(_, r)| r.is_ok()).collect();
    assert_eq!(outcomes, [true, false]);
    fs::remove_dir_all(&dir).unwrap();
}

/// Save dialog names and the browser's column sort.
#[test]
fn names_and_sort() {
    assert_eq!(path_for("  My Castle/2 ").map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).as_deref(), Some("My Castle_2.sav"));
    assert_eq!(path_for("   "), None);
    let dir = std::env::temp_dir().join(format!("shc-sort-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut v = vec![];
    for (n, age) in [("beta", 30), ("Alpha", 10), ("gamma", 20)] {
        let p = dir.join(format!("{n}.sav"));
        std::fs::write(&p, b"x").unwrap();
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(SystemTime::now() - std::time::Duration::from_secs(age)).unwrap();
        v.push(p);
    }
    let names = |v: &[PathBuf]| v.iter().map(|p| p.file_stem().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
    sort(&mut v, 0, true);
    assert_eq!(names(&v), ["Alpha", "beta", "gamma"]);
    sort(&mut v, 1, false);
    assert_eq!(names(&v), ["Alpha", "gamma", "beta"]); // newest first
    sort(&mut v, 1, true);
    assert_eq!(names(&v), ["beta", "gamma", "Alpha"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn civil_dates() {
    assert_eq!(civil(0), (1970, 1, 1));
    assert_eq!(civil(20746), (2026, 10, 20));
    assert_eq!(hms(3_725_000), "1:02:05");
    assert_eq!(hms(65_000), "1:05");
}

/// The real game's saves (if installed): every header parses, previews are 200×200, play times are sane.
#[test]
fn reads_save_headers() {
    let saves = list(&crossover_saves(), "sav");
    for p in &saves {
        let e = entry(p);
        println!("{}: map {:?}, play {}, preview {}, {}", p.display(), e.map, e.play_text(), e.preview.is_some(), e.date_text());
        assert!(e.preview.as_ref().is_some_and(|px| px.len() == 200 * 200 * 4), "{}: no preview", p.display());
        assert!(e.play_ms < 1000 * 3600 * 1000, "{}: play time {}", p.display(), e.play_ms);
    }
}

/// A trail / campaign save's mission round-trips next to it; a save of another game drops a stale one.
#[test]
fn mission_beside_save() {
    let dir = std::env::temp_dir().join(format!("shc-mission-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let save = dir.join("Trail 3.sav");
    for m in [Mission::Trail(0, 3, 2), Mission::Trail(13, 0, 1), Mission::Campaign(7, 4)] {
        publish(&save, b"x", &Sidecars { mission: Some(m), ..Default::default() }).unwrap();
        assert_eq!(Mission::read_beside(&save), Some(m));
    }
    publish(&save, b"x", &Sidecars::default()).unwrap();
    assert_eq!(Mission::read_beside(&save), None);
    publish(&save, b"x", &Sidecars::default()).unwrap(); // nothing to remove
    assert_eq!((Mission::decode("trail 1 2"), Mission::decode("campaign x 1"), Mission::decode("")), (None, None, None));
    std::fs::remove_dir_all(&dir).ok();
}
