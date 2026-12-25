//! Matches against Lord David that are kept to learn from (ours): the last twenty stay on this computer as replays
//! (Saves/Replays/David), until somebody chooses to share one. `david lessons --matches` and `david study` play them again.
//! A replay holds the map, the state of the game at the start and every order; no name, no chat and no folder of the player.
use crate::{game_replay::{Recorder, Tap}, lindschied, live::Live, saves};
use std::path::{Path, PathBuf};

const KEPT: usize = 20;
/// Shorter ones teach nothing: two minutes.
const SHORTEST: i32 = 4800;

pub fn dir() -> PathBuf { saves::replays_dir().join("David") }

/// The kept matches, the oldest first (the name ends with the time).
pub fn list() -> Vec<PathBuf> {
    let time = |p: &Path| p.file_stem().and_then(|s| s.to_str()?.rsplit('-').next()?.parse::<u64>().ok());
    let mut v: Vec<_> = std::fs::read_dir(dir()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| saves::is_replay(p)).filter_map(|p| Some((time(&p)?, p))).collect();
    v.sort();
    v.into_iter().map(|e| e.1).collect()
}

/// The sim thread, when a match is over or the player leaves it.
pub fn keep(l: &mut Live) {
    let me = l.me;
    let Some(david) = (1..=8).find(|&p| p != me && crate::custom_lords::in_game(p as usize).is_some_and(|c| c.name == lindschied::NAME)) else { return };
    if !lindschied::enabled(lindschied::KEEP) || l.in_mp() || l.tick() < SHORTEST { return; }
    let m = l.mem().clone();
    let result = match crate::endgame::outcome(&m) { 1 => "won", 0 => "left", _ => "lost" };
    let Some(Tap::Rec(r)) = &mut l.tap else { return };
    let path = dir().join(saves::replay_path(&crate::game_replay::map_name(&m)).file_name().unwrap());
    let version = crate::custom_lords::in_game(david as usize).map_or(String::new(), |c| c.version);
    let about = format!("app={}\nlord={} {version}\nresult={result}\n", env!("CARGO_PKG_VERSION"), lindschied::NAME);
    save(r, m, path, about);
}

/// Written by a worker, whole or not at all; the oldest make room.
fn save(r: &mut Recorder, m: shc_sim::mem::Mem, path: PathBuf, about: String) {
    let Some(mut rep) = r.replay(&m) else { return };
    rep.about = about;
    let work = move || {
        let part = path.with_extension("part");
        match crate::game_replay::write_with_preview(rep, m, &part, true).and_then(|_| std::fs::rename(&part, &path)) {
            Ok(()) => for old in list().iter().rev().skip(KEPT) { let _ = std::fs::remove_file(old); },
            Err(e) => { eprintln!("match {}: {e}", path.display()); let _ = std::fs::remove_file(part); }
        }
    };
    if cfg!(test) { work() } else { std::thread::spawn(work); }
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
mod tests {
    use super::*;

    /// A match goes into the folder and comes out the same; the oldest make room; the zip holds the newest one.
    #[test]
    fn kept_matches_play_again_and_rotate() {
        let map = crate::skirmish::maps_dir().join("Crater Lake.map");
        if !map.exists() { return; } // needs the game install
        let home = std::env::temp_dir().join(format!("david-matches-{}", std::process::id()));
        crate::skirmish::set_test_profile(home.clone());
        assert!(dir().starts_with(&home), "never among the player's own saves");
        assert!(share().is_err(), "nothing kept yet");
        std::fs::create_dir_all(dir()).unwrap();
        for k in 0..KEPT { std::fs::write(dir().join(format!("Old-{k}.shcreplay")), b"x").unwrap(); }
        let lobby = crate::skirmish::Lobby { ais: vec![(3, 0)], seed: 7, ..crate::skirmish::Lobby::new(map) };
        let mut l = Live::from_mem(crate::skirmish::start(&lobby).unwrap());
        for _ in 0..200 { l.step(); }
        let m = l.mem_ref().clone();
        let Some(Tap::Rec(r)) = &mut l.tap else { panic!() };
        let path = dir().join("Crater Lake-5000.shcreplay");
        save(r, m, path.clone(), "app=9.9\nlord=David 2.4\nresult=won\n".into());
        let kept = list();
        assert!(kept.len() == KEPT && kept.last() == Some(&path) && !kept[0].ends_with("Old-0.shcreplay"));
        let info = crate::game_replay::Info::read(&path).unwrap();
        assert_eq!((info.map.as_str(), info.app.as_str(), info.result.as_str(), info.ticks), ("Crater Lake", "9.9", "won", 200));
        let (mut again, _) = crate::game_replay::open(&path).unwrap();
        for _ in 0..200 { again.step(); }
        assert_eq!(crate::game_replay::state_hash(again.mem_ref()), crate::game_replay::state_hash(l.mem_ref()), "the same match");
        let raw = shc_sim::mem::BASE;
        let start = crate::game_replay::Replay::read(&path).unwrap().start;
        let state = crate::game_replay::restore(&start);
        let bytes = state.slice(raw, (shc_sim::mem::END - raw) as usize);
        for word in [b"/Users/".as_slice(), b"/home/", home.to_string_lossy().as_bytes()] { assert!(!bytes.windows(word.len()).any(|w| w == word), "a folder of the player"); }
        let (zip, url) = share().unwrap();
        assert!(zip.exists() && url.contains("issues/new?") && url.contains("Crater%20Lake"));
        std::fs::remove_dir_all(home).unwrap();
    }
}
