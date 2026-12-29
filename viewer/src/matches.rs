//! Matches against Lord David that are kept to learn from (ours), solo and LAN alike: the last fifty stay on this computer
//! as replays (Saves/Replays/David), until somebody chooses to share one. `david lessons --matches` and `david study` play
//! them again. A replay holds the map, the state of the game at the start and everybody's orders; no name, no chat and no
//! folder of the player.
use crate::{game_replay::{Info, Replay, Tap}, lindschied, live::Live, saves};
use std::{path::{Path, PathBuf}, sync::Mutex};

const KEPT: usize = 50;
/// Shorter ones teach nothing: two minutes.
const SHORTEST: i32 = 4800;

pub fn dir() -> PathBuf { saves::replays_dir().join("David") }

/// The kept matches, the oldest first (the name ends with the time).
pub fn list() -> Vec<PathBuf> { list_in(&dir()) }
fn list_in(dir: &Path) -> Vec<PathBuf> {
    let time = |p: &Path| p.file_stem().and_then(|s| s.to_str()?.rsplit('-').next()?.parse::<u64>().ok());
    let mut v: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| saves::is_replay(p)).filter_map(|p| Some((time(&p)?, p))).collect();
    v.sort();
    v.into_iter().map(|e| e.1).collect()
}

/// The sim thread: with every autosave, so that a crash costs minutes and not the match, and when the match is `over` or the
/// player leaves. In a LAN match every computer keeps its own.
pub fn keep(l: &mut Live, over: bool) {
    let (me, now) = (l.me, l.tick());
    let Some(lord) = (1..=8).filter(|&p| p != me).filter_map(|p| crate::custom_lords::in_game(p as usize)).find(|c| c.name == lindschied::NAME) else { return };
    if !lindschied::enabled(lindschied::KEEP) { return; }
    let result = match crate::endgame::outcome(l.mem()) { 1 => "won", 0 => "left", 3 => "watched", _ => "lost" };
    let Some(mut tap) = l.tap.take() else { return };
    if let Tap::Rec(r) = &mut tap {
        if let Some((mut rep, frames)) = r.cut(l.mem()).filter(|c| now - c.0.start_tick >= SHORTEST) {
            let path = r.kept.get_or_insert_with(|| dir().join(saves::replay_path(&rep.map).file_name().unwrap())).clone();
            rep.about = format!("app={}\nlord={} {}\nresult={result}\n", env!("CARGO_PKG_VERSION"), lindschied::NAME, lord.version);
            let end = over.then(|| l.mem().clone());
            let work = move || write(rep, &frames, end, &path);
            if over { work() } else { std::thread::spawn(work); }
        }
    }
    l.tap = Some(tap);
}

/// Whole or not at all, with a picture of the `end`; the oldest make room.
fn write(rep: Replay, frames: &[u8], end: Option<shc_sim::mem::Mem>, path: &Path) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(rep) = rep.with(frames) else { return };
    // an earlier, shorter one that had to wait for its turn
    if Info::read(path).is_some_and(|i| i.ticks > rep.ticks() as i32) { return; }
    let part = path.with_extension("part");
    let done = match end { Some(m) => crate::game_replay::write_with_preview(rep, m, &part, true), None => rep.write_as(&part, true) };
    match done.and_then(|_| std::fs::rename(&part, path)) {
        Ok(()) => for old in list_in(path.parent().unwrap()).iter().rev().skip(KEPT) { let _ = std::fs::remove_file(old); },
        Err(e) => { eprintln!("match {}: {e}", path.display()); let _ = std::fs::remove_file(part); }
    }
}

/// The newest kept match as a zip next to the others (GitHub takes no other files), and the draft of a public post to drop
/// it on. Nothing is sent from here.
#[cfg(target_os = "macos")]
pub fn share() -> Result<(PathBuf, String), String> {
    let newest = list().pop().ok_or("No match against David kept yet. Play one of at least two minutes.")?;
    let info = crate::game_replay::Info::read(&newest).ok_or("That match is damaged.")?;
    let zip = newest.with_extension("zip");
    let name = newest.file_name().unwrap().to_string_lossy().into_owned();
    let data = std::fs::read(&newest).map_err(|e| e.to_string())?;
    std::fs::write(&zip, crate::lord_share::zip(&[(&name, &data)])).map_err(|e| format!("{}: {e}", zip.display()))?;
    let body = format!("### A match against {}\n\nMap: {}\nLength: {}:{:02} minutes at normal speed\nResult: {}\nStrong Hold {}\n\n### What did he do well, what was silly?\n\n\n<!-- Drag {} from Finder here. It holds the map and every order of the match, no name and no chat. This post and its file will be public, and may be used to train David. -->\n",
        info.lord, info.map, info.ticks / 2400, info.ticks / 40 % 60, info.result, info.app, zip.file_name().unwrap().to_string_lossy());
    Ok((zip, crate::input_log::draft(&body)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Nothing is drawn: it took nine tenths of the time.
    const UNSEEN: Option<[i32; 4]> = Some([0, 0, 0, -1]);

    /// A match goes into the folder and comes out the same, first with an autosave and then whole when it is over; the oldest
    /// make room; the zip holds the newest one.
    #[test]
    fn kept_matches_play_again_and_rotate() {
        let map = crate::skirmish::maps_dir().join("Crater Lake.map");
        if !map.exists() { return; } // needs the game install
        let home = crate::lindschied_check::folder("kept", &[1, 2, 3, 4, 5, 6, 7, 8]);
        crate::skirmish::set_test_profile(home.clone());
        crate::custom_lords::rescan();
        assert!(dir().starts_with(&home), "never among the player's own saves");
        #[cfg(target_os = "macos")]
        assert!(share().is_err(), "nothing kept yet");
        std::fs::create_dir_all(dir()).unwrap();
        for k in 0..KEPT { std::fs::write(dir().join(format!("Old-{k}.shcreplay")), b"x").unwrap(); }
        let david = crate::custom_lords::BASE + crate::custom_lords::names().iter().position(|n| n == lindschied::NAME).unwrap();
        let lobby = crate::skirmish::Lobby { ais: vec![(david, 0)], seed: 7, ..crate::skirmish::Lobby::new(map) };
        let mut l = Live::from_mem(crate::skirmish::start(&lobby).unwrap());
        l.view = UNSEEN;
        let first = l.tick();
        for _ in 0..200 { l.step(); }
        keep(&mut l, true);
        assert!(list()[0].ends_with("Old-0.shcreplay"), "too short to learn from");
        for _ in 200..SHORTEST { l.step(); }
        keep(&mut l, false);
        let start = std::time::Instant::now();
        while list().last().unwrap().ends_with(format!("Old-{}.shcreplay", KEPT - 1)) { assert!(start.elapsed().as_secs() < 60); std::thread::sleep(std::time::Duration::from_millis(20)); }
        let path = list().pop().unwrap();
        assert_eq!(Info::read(&path).unwrap().ticks, SHORTEST, "what a crash would leave");
        for _ in 0..200 { l.step(); }
        keep(&mut l, true);
        let kept = list();
        assert!(kept.len() == KEPT && kept.last() == Some(&path) && !kept[0].ends_with("Old-0.shcreplay"));
        let info = Info::read(&path).unwrap();
        assert_eq!((info.map.as_str(), info.app.as_str(), info.result.as_str(), info.ticks), ("Crater Lake", env!("CARGO_PKG_VERSION"), "left", l.tick() - first));
        assert!(info.lord.starts_with(lindschied::NAME));
        same_match(&path, &l, &["/Users/", "/home/", &home.to_string_lossy()]);
        // `david lessons --matches` waits so long for the lords to walk in
        let (mut start, _) = crate::game_replay::open(&path).unwrap();
        start.view = UNSEEN;
        for _ in 0..900 { start.step(); }
        assert_eq!(crate::lindschied_check::people(start.mem_ref()), [1], "the player is in it");
        #[cfg(target_os = "macos")]
        {
            let (zip, url) = share().unwrap();
            assert!(zip.exists() && url.contains("issues/new?") && url.contains("Crater%20Lake"));
        }
        crate::custom_lords::set_in_game(2, None);
        std::fs::remove_dir_all(home).unwrap();
    }

    /// The file plays to the state `l` is in, and none of the words is in it.
    pub fn same_match(path: &Path, l: &Live, words: &[&str]) {
        let (mut again, _) = crate::game_replay::open(path).unwrap();
        again.view = UNSEEN;
        while matches!(&again.tap, Some(Tap::Play(p)) if !p.done()) { again.step(); }
        assert_eq!(crate::game_replay::state_hash(again.mem_ref()), crate::game_replay::state_hash(l.mem_ref()), "the same match");
        let state = crate::game_replay::restore(&Replay::read(path).unwrap().start);
        let bytes = state.slice(shc_sim::mem::BASE, (shc_sim::mem::END - shc_sim::mem::BASE) as usize);
        for word in words {
            let wide: Vec<u8> = word.encode_utf16().flat_map(u16::to_le_bytes).collect();
            for w in [word.as_bytes(), &wide] { assert!(!bytes.windows(w.len()).any(|b| b == w), "{word} is in the file"); }
        }
    }
}
