//! Lord David von Lindschied (re/LORD_LINDSCHIED.md, re/lindschied/): his CustomLords folder loads, and the AI plays
//! his config and castles in a Crater Lake skirmish against Frederick. Headless, through the lobby path
//! (custom_lords::rescan → skirmish::start), as `custom_lord_skirmish` does.
//!   cargo test --release lindschied -- --ignored --nocapture        (needs the game install for the map)
//!   LINDSCHIED_TICKS=30000 LINDSCHIED_CASTLES=1,2 ...                 (default: castle 1 30 000 ticks, 2-8 10 000)
use crate::custom_lords::{self, BASE};
use shc_sim::{ai, buildings as b, mem::Mem};
use std::path::{Path, PathBuf};

use crate::lindschied::NAME;
const SRC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../re/lindschied");

/// Reproducible retake drill: establish a player's garrison, then let the AI fight
/// with its own starting troops, economy and recruitment until someone wins.
#[test]
#[ignore = "full match, requires installed maps; PROBE_LORD=1000 selects David"]
fn hill_campaign() {
    use crate::koth::{self, tests::{guards, second, spawn}, Hill};
    use shc_sim::units;
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    let name = std::env::var("PROBE_MAP").unwrap_or("Crater Lake.map".into());
    let map = crate::skirmish::maps_dir().join(&name);
    let dir = folder("hill", &[1,2,3,4,5,6,7,8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let id = arg("PROBE_LORD", 1000) as usize;
    let lord = if id == 1000 { BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap() } else { id };
    let lobby = crate::skirmish::Lobby { ais: vec![(lord, 0)], seed: arg("PROBE_SEED",1234), hill: arg("PROBE_TARGET",180), ..crate::skirmish::Lobby::new(map) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap()).with_hill(lobby.hill);
    headless(&mut l);
    l.records();
    let h = l.hill.clone().unwrap();
    let side = koth::sides(l.mem_ref())[2];
    let mine = spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, arg("PROBE_DEF",22), arg("PROBE_N",8) as usize);
    let reinforce = arg("PROBE_SUPPORT", 0);
    second(&mut l);
    for g in guards(l.mem_ref(), &h) { units::helpers::apply_hit(l.mem(), mine[0], g, 10_000_000); }
    let (mut contested, mut retake, mut taken) = (None, None, false);
    for sec in 2..=lobby.hill*2+90 {
        if sec == 90 && reinforce > 0 {
            spawn(l.mem(), &Hill { x: h.x - 5, ..h.clone() }, 1, 25, reinforce as usize);
        }
        second(&mut l);
        let hill = l.hill.as_ref().unwrap();
        taken |= hill.owner == 1;
        if hill.holder == -1 && taken { contested.get_or_insert(sec); }
        if hill.owner == 2 && taken { retake.get_or_insert(sec); }
        if sec % 15 == 0 {
            let m = l.mem_ref();
            let mut troops = std::collections::BTreeMap::new();
            for i in 1..m.i32(units::OBJ) {
                let r = units::u(i);
                let ty = m.i16(r + 0x8e);
                if m.i16(r + 0x8c) != 2 || m.i16(r + 0x2a0) != 0 || !shc_sim::scenario::military(ty as i32) { continue; }
                let (x,y) = (m.i16(r+0xc4) as i32, m.i16(r+0xc6) as i32);
                let zone = if h.in_fort(x,y) { "roof" } else if h.on(x,y) { "ring" }
                    else if (x-h.x).abs().max((y-h.y).abs()) < 32 { "near" } else { "far" };
                *troops.entry((m.i16(r+0x96),ty,m.i16(r+0x42a),zone)).or_insert(0) += 1;
            }
            let r = shc_sim::game::player(2);
            println!("{sec} owner={} holder={} gold={} barracks={} merc={} troops={troops:?}", hill.owner,hill.holder,m.i32(r+0x50c),m.i32(r+0x15c),m.i32(r+0x24c));
        }
        if hill.winner != 0 { break; }
    }
    let hill = l.hill.unwrap();
    println!("HILL {name} lord={id} taken={taken} contested={contested:?} retake={retake:?} win={} winner={} points={:?}", hill.winner == side, hill.winner, hill.score);
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(taken, "fixture did not establish a player tower");
}

/// The probes read game state only: the draw pass gets no row of the map to draw (it dominated their time).
/// PROBE_FULL_VIEW=1 keeps the whole map (to check a result does not depend on it).
fn headless(l: &mut crate::live::Live) {
    if std::env::var_os("PROBE_FULL_VIEW").is_none() { l.view = Some([0, 0, 0, -1]); }
    l.unrecorded();
}

/// PROBE_DUMP=5000,15000:FOLDER/NAME: the whole state of any of these matches at those ticks, as FOLDER/NAME-5000.mem for the
/// speed and exactness test (sim/src/bin/bench.rs).
pub(crate) fn dump(m: &Mem) {
    static AT: std::sync::OnceLock<Option<(Vec<i32>, String)>> = std::sync::OnceLock::new();
    let Some((ticks, to)) = AT.get_or_init(|| {
        let v = std::env::var("PROBE_DUMP").ok()?;
        let (ticks, to) = v.split_once(':').expect("PROBE_DUMP=TICKS:FOLDER/NAME");
        Some((ticks.split(',').map(|t| t.parse().unwrap()).collect(), to.to_owned()))
    }) else { return };
    let t = m.i32(shc_sim::core::TICK_COUNTER);
    if ticks.contains(&t) { std::fs::write(format!("{to}-{t}.mem"), m.dump()).unwrap(); }
}

/// Player p's David 2.3 becomes 2.2 (Fund) again, for the tests of what only the older one does.
fn old_david(m: &mut Mem, p: i32) {
    for (field, v) in [(153, 3), (305, 3)] { m.set_i32(ai::F + (p + 29) as u64 * ai::CFG_STRIDE as u64 + field * 4, v); }
}

/// A player folder with CustomLords/<NAME>: the lordjson, the avatar and the castles `ks` (1..8).
pub(crate) fn folder(tag: &str, ks: &[usize]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("shc-lindschied-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let lord = dir.join("CustomLords").join(NAME);
    std::fs::create_dir_all(&lord).unwrap();
    let src = Path::new(SRC);
    // LINDSCHIED_LORDJSON: try another config (a tuning variant) instead of the committed one
    let cfg = std::env::var_os("LINDSCHIED_LORDJSON").map(PathBuf::from).unwrap_or_else(|| src.join(format!("{NAME}.lordjson")));
    std::fs::copy(cfg, lord.join(format!("{NAME}.lordjson"))).unwrap();
    std::fs::copy(src.join("avatar.png"), lord.join("avatar.png")).unwrap();
    std::fs::copy(src.join("face.png"), lord.join("face.png")).unwrap();
    for k in ks {
        let f = format!("lindschied_{k}.aivjson");
        let dir = std::env::var_os("LINDSCHIED_CASTLES_DIR").map(PathBuf::from).unwrap_or_else(|| src.join("castles"));
        std::fs::copy(dir.join(&f), lord.join(&f)).unwrap();
    }
    dir
}

/// The shipped and the generated castles: parse, KEEP2 at step 0, no two steps on one tile (with the keep / barracks /
/// guild yards), only kinds and troop slots the 344 shipped castles use.
#[test]
fn lindschied_castles_valid() {
    use shc_formats::aiv;
    let cs = shc_sim::data::aivs();
    let sets: std::collections::BTreeSet<&str> = cs.lines().filter_map(|l| l.split('\t').next()).collect();
    let shipped: Vec<aiv::Aiv> = sets.iter().flat_map(|n| shc_sim::trail::aiv_layouts(cs, n)).map(|d| aiv::parse(&d).unwrap()).collect();
    assert!(shipped.len() >= 344, "{} shipped castles", shipped.len());
    let kinds: std::collections::BTreeSet<i16> = shipped.iter().flat_map(|a| a.steps.iter().map(|s| s.kind)).collect();
    for k in 1..=8 {
        let f = Path::new(SRC).join(format!("castles/lindschied_{k}.aivjson"));
        let d = custom_lords::aivjson(&std::fs::read_to_string(&f).unwrap()).unwrap_or_else(|| panic!("{}", f.display()));
        let a = aiv::parse(&d).unwrap();
        assert_eq!(a.steps[0].kind, 61, "castle {k}: KEEP2 first");
        let odd: Vec<i16> = a.steps.iter().map(|s| s.kind).filter(|k| !kinds.contains(k)).collect();
        assert!(odd.is_empty(), "castle {k}: kinds no shipped castle has: {odd:?}");
        assert!(a.troops.iter().all(|t| [2, 3, 6, 7, 11].contains(&t.slot)), "castle {k}: troop slots"); // 6: the economy towers' archers
        let mut owner = vec![[usize::MAX; aiv::GRID]; aiv::GRID];
        for (i, s) in a.steps.iter().enumerate() {
            let one = aiv::Aiv { steps: vec![s.clone()], ..a.clone() };
            for (y, row) in one.grid().iter().enumerate() {
                for (x, &v) in row.iter().enumerate() {
                    if v == 0 { continue; }
                    assert_eq!(owner[y][x], usize::MAX, "castle {k}: step {i} ({}) on ({x},{y}) of step {}", aiv::kind_name(s.kind), owner[y][x]);
                    owner[y][x] = i;
                }
            }
        }
    }
}

/// The folder as the lobby scans it: one lord, all 8 castles, the avatar, Frederick as the parent. Also the installed
/// one (~/Library/Application Support/Strong Hold/CustomLords/<NAME>) when it is there.
#[test]
fn lindschied_folder_loads() {
    let dir = folder("scan", &[1, 2, 3, 4, 5, 6, 7, 8]);
    for (profile, installed) in [(dir.clone(), false), (crate::paths::app_data(), true)] {
        if installed && !profile.join("CustomLords").join(NAME).is_dir() { continue; }
        crate::skirmish::set_test_profile(profile.clone());
        custom_lords::rescan();
        let k = custom_lords::names().iter().position(|n| n == NAME).expect("found");
        let c = custom_lords::get(k).unwrap();
        assert_eq!((c.aivs.len(), c.avatar.as_ref().map(|a| a.len()), custom_lords::parent(&c)), (8, Some(130 * 130 * 4), 8), "{}", profile.display());
        assert_eq!((c.config[0], c.config[52], c.config[88], c.config[275]), (9, 18, 0, 200), "Frederick's type, crossbows, no moat, hps");
        println!("{}: {} castles, avatar, parent Frederick", profile.display(), c.aivs.len());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn older_save_keeps_davids_media_and_strategy() {
    let dir = folder("previous", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let mut previous = custom_lords::find(NAME).unwrap();
    (previous.config[305], previous.config[153]) = (0, 3);
    for (revision, name) in [(0, "2.1"), (1, "2.2-rank"), (2, "2.2-memory"), (3, "2.2-fund"), (3, "2.2-screen-13"), (4, "2.7")] {
        let mut m = Mem::default();
        let mut config = previous.config.clone();
        config[305] = revision;
        if name == "2.7" {
            // not the installed one, but a save of it once a later version is
            let mut later = custom_lords::find(NAME).unwrap();
            assert_eq!((later.version.as_str(), later.config[305]), ("2.7", 4));
            config[153] = 2;
            later.config[305] = 0;
            assert_eq!(crate::lord_share::checksum(&later), crate::lindschied::V23_CHECKSUM);
        }
        if name == "2.2-screen-13" {
            for (field, value) in [(12, 30), (22, 16), (25, 4), (26, 12), (42, 40), (44, 4), (46, 4)] {
                config[field] = value;
            }
        }
        m.set_i32(0x188571c34 + 8, 30);
        ai::set_extended_lord_config(&mut m, 2, &config);
        if revision >= 2 { m.set_i32(ai::strategy::address(2), 123); }
        custom_lords::set_in_game(2, None);
        custom_lords::restore(&m);
        let restored = custom_lords::in_game(2).unwrap();
        assert_eq!((restored.version.as_str(), restored.config), (name, config));
        if revision >= 2 { assert_eq!(m.i32(ai::strategy::address(2)), 123); }
    }
    for (field, old) in [(29, 2), (30, 30), (43, 100), (304, 3)] {
        previous.config[field] = old;
    }
    for (version, sum) in [("2.0", crate::lindschied::V20_CHECKSUM), ("1.7", crate::lindschied::V17_CHECKSUM),
        ("1.6", crate::lindschied::V16_CHECKSUM), ("1.5", crate::lindschied::V15_CHECKSUM)] {
        if version == "1.7" {
            for (field, old) in [(20, 7), (24, 4), (25, 4), (26, 12), (28, 16), (29, 3), (31, 200), (38, 2),
                (41, 40), (93, 24), (97, 20), (126, 30), (143, 4), (152, 16), (153, 1), (155, 10), (160, 4), (304, 2)] {
                previous.config[field] = old;
            }
        }
        if version == "1.6" {
            for (field, old) in [(21, 8), (29, 4), (43, 40), (86, 6), (97, 22), (106, 6), (107, 2), (108, 28), (109, 27),
                (124, 3), (126, 20), (143, 12), (145, 10), (152, 20), (155, 30), (160, 10), (186, 200), (304, 1)] {
                previous.config[field] = old;
            }
        }
        if version == "1.5" {
            for (field, old) in [(43, 60), (44, 15), (46, 20), (93, 30), (97, 28), (143, 20), (151, 23), (304, 0)] {
                previous.config[field] = old;
            }
        }
        assert_eq!(crate::lord_share::checksum(&previous), sum);
        let mut m = Mem::default();
        m.set_i32(0x188571c34 + 8, 30);
        ai::set_extended_lord_config(&mut m, 2, &previous.config);
        custom_lords::set_in_game(2, None);
        custom_lords::restore(&m);
        let restored = custom_lords::in_game(2).unwrap();
        assert_eq!(restored.name, NAME);
        assert_eq!(restored.version, version);
        assert_eq!(restored.config, previous.config);
        assert_eq!(m.i32(ai::F + 31 * ai::CFG_STRIDE as u64 + 304 * 4), previous.config[304]);
    }
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// One lord's castle progress and army: (wall ring, wall towers, battlements and economy towers placed / total,
/// archers on the economy towers, AIV fit, step reached, entries placed / total, failed entries' kinds, buildings,
/// crossbowmen, swordsmen, other troops, engines, gold).
#[derive(Debug)]
struct Stats { ring: (usize, usize), towers: (usize, usize), crenels: (usize, usize), eco: (usize, usize), on_eco: usize, fit: i32, reached: i32, placed: usize, total: usize, failed: Vec<i16>, buildings: usize, xbow: usize, sword: usize, other: usize, engines: usize, gold: i32 }

fn stats(m: &Mem, p: i32) -> Stats {
    let r = (1..=8u64).map(|k| ai::D + k * 0x6d98).find(|&r| m.i32(r + 4) == p).expect("AI record");
    let n = m.i32(r + 0x24).max(0) as u64;
    // a stairs entry the AI re-checks fails (state 5) once its tile holds the stairs (ai::build::wall_ok refuses a
    // raised tile): stairs on the tile (flag 0x800) count as placed
    let stair_on = |e: u64| m.u32(shc_sim::terrain::W + 0x898400 + m.i32(e + 8) as u64 * 4) & 0x800 != 0;
    let entries: Vec<(u8, i16)> = (1..=n).map(|e| { let e = r + 0x38 + e * 0xc; (m.u8(e), m.i16(e + 2), e) })
        .filter(|&(_, k, _)| k != 0).map(|(s, k, e)| (if s == 5 && (181..=186).contains(&k) && stair_on(e) { 3 } else { s }, k)).collect();
    let (mut xbow, mut sword, mut other, mut engines, mut on_eco) = (0, 0, 0, 0, 0);
    // the economy towers (TOWER1 entries placed) by building id, for the archers standing on them
    const BLD_AT: u64 = 0x184b689e0;
    let eco: Vec<i16> = (1..=n).map(|e| r + 0x38 + e * 0xc).filter(|&e| m.i16(e + 2) == 110 && m.u8(e) == 3)
        .map(|e| m.i16(BLD_AT + m.i32(e + 8) as u64 * 2)).filter(|&b| b > 0).collect();
    const U: u64 = 0x1867e5a48;
    for i in 1..m.i32(0x1867e53f0).max(1) as u64 {
        let u = U + i * 0x490;
        if m.i16(u + 0x8c) != 2 || m.i16(u + 0x96) as i32 != p { continue; }
        match m.i16(u + 0x8e) {
            23 => xbow += 1,
            27 => sword += 1,
            22 if eco.contains(&m.i16(BLD_AT + m.i32(u + 0xd4) as u64 * 2)) => { on_eco += 1; other += 1 }
            22..=28 => other += 1,
            39..=41 | 50..=60 => engines += 1,
            _ => {}
        }
    }
    Stats {
        ring: (entries.iter().filter(|e| e.0 == 3 && [25, 26, 113, 144, 145].contains(&e.1)).count(), entries.iter().filter(|e| [25, 26, 113, 144, 145].contains(&e.1)).count()),
        towers: (entries.iter().filter(|e| e.0 == 3 && (111..=114).contains(&e.1)).count(), entries.iter().filter(|e| (111..=114).contains(&e.1)).count()),
        eco: (entries.iter().filter(|e| e.0 == 3 && e.1 == 110).count(), entries.iter().filter(|e| e.1 == 110).count()), on_eco,
        crenels: (entries.iter().filter(|e| e.0 == 3 && e.1 == 26).count(), entries.iter().filter(|e| e.1 == 26).count()),
        fit: m.i32(r + 0x14), reached: m.i32(r + 0x18), placed: entries.iter().filter(|e| e.0 == 3).count(), total: entries.len(),
        failed: entries.iter().filter(|e| e.0 == 5).map(|e| e.1).collect(),
        buildings: (1..b::SLOTS).filter(|&i| b::state(m, i) == 2 && b::owner(m, i) == p).count(),
        xbow, sword, other, engines, gold: m.i32(0x183798d60 + p as u64 * 0x583c + 0x50c),
    }
}

// Role tags can survive a unit changing occupation. Check actual members
// of the current squad, including the serial when a group slot is reused.
fn raid_group(m: &Mem, player: u64, k: u64) -> i32 {
    let s = m.i16(player + 0x4a08 + k * 2) as i32;
    if s > 0 && m.i32(GROUPS + s as u64 * 0x688 + 0x34) == m.i32(player + 0x4dc8 + k * 4) { s } else { 0 }
}
const GROUPS: u64 = 0x187cc3710;

fn check_raiders(m: &Mem, s: i32, men: i32) {
    use shc_sim::units;
    assert!((1..=2).contains(&men), "oversized raiding party: {men}");
    for member in 0..men {
        let u = units::helpers::group_member(m, GROUPS, s, member);
        let r = units::u(u);
        assert_eq!(m.i16(r + 0x8e), 24, "only spearmen may raid: group={s} size={men} unit={u} state={} queued={} role={} owner={} group id={} target={} tick={}",
            m.i16(r + 0x8c), m.i16(r + 0x2ca), m.i16(r + 0x42a), m.i16(r + 0x96), m.i16(r + 0x2d8),
            m.i16(GROUPS + s as u64 * 0x688 + 0x64c), m.i32(0x183663ee8));
    }
}

/// A plan step can be marked placed after only part of its wall was built.
/// Read each planned tile from the world as well as recording build progress.
fn report_castle(m: &Mem, p: i32, t: i32, forced: i32) {
    let brain = m.i32(shc_sim::game::player(p as u32) + 0x22fc);
    if !(1..=8).contains(&brain) { return; }
    let r = ai::D + brain as u64 * shc_sim::setup::AI_STRIDE;
    let layout = if forced > 0 { forced } else { m.i32(r + 0x10) + 1 };
    let st = stats(m, p);
    let (mut walls, mut tiles, mut planned_gates) = (0, 0, 0);
    for i in 1..=m.i32(r + 0x24) {
        let e = r + 0x38 + i as u64 * 12;
        match m.i16(e + 2) {
            25 | 26 => {
                for j in 0..m.i16(e + 4) as i32 {
                    let tile = m.i32(r + 0x2f18 + (m.i32(e + 8) + j) as u64 * 4);
                    let owner = (m.u8(shc_sim::terrain::W + 0xe1afe0 + tile as u64) & 7) as i32 + 1;
                    tiles += 1;
                    if owner == p && shc_sim::units::flags(m, tile) & 0x100 != 0 { walls += 1; }
                }
            }
            144 | 145 => planned_gates += 1,
            _ => {}
        }
    }
    let (mut live_towers, mut gates, mut damaged) = (0, 0, 0);
    for i in 1..b::SLOTS {
        if b::owner(m, i) != p || b::state(m, i) != 2 { continue; }
        match b::kind(m, i) {
            75..=78 => live_towers += 1,
            45 | 46 => gates += 1,
            _ => continue,
        }
        if m.i16(b::rec(i) + 0x10c) < m.i16(b::rec(i) + 0x10e) { damaged += 1; }
    }
    let mut crossbows = 0;
    let mut artillery = 0;
    for i in 1..m.i32(shc_sim::units::OBJ) {
        let u = shc_sim::units::u(i);
        if m.i16(u + 0x8c) != 2 || m.i16(u + 0x96) as i32 != p || m.i16(u + 0x2a0) != 0 { continue; }
        match m.i16(u + 0x8e) {
            23 if m.i16(u + 0x42a) == 17 => {
                let id = shc_sim::units::bld(m, m.i32(u + 0xd4)) as i32;
                if id > 0 && b::owner(m, id) == p && matches!(b::kind(m, id), 75..=78) { crossbows += 1; }
            }
            39 | 40 => artillery += 1,
            _ => {}
        }
    }
    eprintln!("TACTICS {t} damaged={damaged} cover_on_towers={crossbows} artillery={artillery}");
    eprintln!("CASTLE {t} layout={layout} fit={} plan={}/{} ring={}/{} walls={walls}/{tiles} towers={live_towers}/{} gates={gates}/{planned_gates} lookouts={}/{} enclosed={} buildings={} failed={:?}",
        st.fit, st.placed, st.total, st.ring.0, st.ring.1, st.towers.1, st.eco.0, st.eco.1,
        shc_sim::hudstate::keep_enclosed(m, p), st.buildings, st.failed);
}

/// Trial values for a tuning run: PROBE_CFG="field=value,..." writes AIC fields of David's slot.
fn override_config(m: &mut Mem, p: i32) {
    let Ok(text) = std::env::var("PROBE_CFG") else { return };
    for pair in text.split(',').filter(|s| !s.is_empty()) {
        let (field, value) = pair.split_once('=').expect("PROBE_CFG field=value");
        let at = ai::F + (p + 29) as u64 * ai::CFG_STRIDE as u64 + field.parse::<u64>().unwrap() * 4;
        m.set_i32(at, value.parse().unwrap());
    }
    eprintln!("CONFIG {text}");
}

/// Who dies of what in both armies: (owner, troop, death action, killer's troop; 0 = pit, fire or fall), since the last call.
#[derive(Default)]
struct Deaths { doing: std::collections::BTreeMap<i32, String>, last: std::collections::BTreeMap<i32, i32>, alive: std::collections::BTreeMap<i32, (i32, i16, i16)>, count: std::collections::BTreeMap<(i32, i16, i16, i16), i32> }
impl Deaths {
    fn tick(&mut self, m: &Mem, t: i32) {
        let u = |i: i32| shc_sim::units::u(i);
        let mut now = std::collections::BTreeMap::new();
        for i in 1..m.i32(shc_sim::units::OBJ) {
            let (ty, owner) = (m.i16(u(i) + 0x8e), m.i16(u(i) + 0x96));
            if m.i16(u(i) + 0x8c) == 2 && m.i16(u(i) + 0x2a0) == 0 && matches!(owner, 1 | 2) && (shc_sim::scenario::military(ty as i32) || ty == 55) {
                now.insert(i, (m.i32(u(i) + 0x98), owner, ty));
            }
        }
        for (&i, &(serial, owner, ty)) in &self.alive {
            if now.get(&i).is_some_and(|n| n.0 == serial) { continue; }
            let same = m.i32(u(i) + 0x98) == serial;
            if !same && ty == 27 { eprintln!("VANISHED {t} unit={i} serial={serial} now serial={} state={} type={} units={} before: {}", m.i32(u(i) + 0x98), m.i16(u(i) + 0x8c), m.i16(u(i) + 0x8e), m.i32(shc_sim::units::OBJ), self.doing.get(&i).map_or("", |d| d)); }
            let by = m.i16(u(i) + 0x436) as i32;
            let killer = if same && by > 0 { m.i16(u(by) + 0x8e) } else { 0 };
            if t > 20000 && same && ty == 27 && m.i16(u(i) + 0x2c0) == 0x65 && self.count.len() < 40 {
                let bid = shc_sim::units::bld(m, m.i32(u(i) + 0xd4)) as i32;
                eprintln!("GONE {t} unit={i} owner={owner} at {},{} state={} dead={} hp={} last={} attacker={} building={bid} kind={} flags={:x}", m.i16(u(i) + 0xc4), m.i16(u(i) + 0xc6), m.i16(u(i) + 0x8c),
                    m.i16(u(i) + 0x2a0), m.i32(u(i) + 0x3c8), self.last.get(&i).copied().unwrap_or(-1), by, if bid > 0 { b::kind(m, bid) } else { 0 }, shc_sim::units::flags(m, m.i32(u(i) + 0xd4)));
            }
            *self.count.entry((owner as i32, ty, if same { m.i16(u(i) + 0x2c0) } else { -1 }, killer)).or_default() += 1;
        }
        self.last = now.keys().map(|&i| (i, m.i32(u(i) + 0x3c8))).collect();
        self.doing = now.iter().filter(|n| n.1.2 == 27).map(|(&i, _)| (i, format!("at {},{} state {} action {:x} order {} target {} group {} role {} dead {} hp {} attacker {} 0x2a4 {} tile building {}", m.i16(u(i) + 0xc4), m.i16(u(i) + 0xc6), m.i16(u(i) + 0x8c),
            m.i16(u(i) + 0x2c0), m.i16(u(i) + 0x39c), m.i16(u(i) + 0x39e), m.i16(u(i) + 0x2d8), m.i16(u(i) + 0x42a), m.i16(u(i) + 0x2a0), m.i32(u(i) + 0x3c8), m.i16(u(i) + 0x436), m.i16(u(i) + 0x2a4), shc_sim::units::bld(m, m.i32(u(i) + 0xd4))))).collect();
        self.alive = now;
        if t % 1000 == 0 && !self.count.is_empty() {
            eprintln!("DEATHS {t} (owner, troop, how, by):n {:?}", self.count);
            self.count.clear();
        }
    }
}

/// What sabotage costs and brings: every raider he loses, and every building of the rival that falls while a raider of
/// his stands next to it.
#[derive(Default)]
struct Sabotage { men: std::collections::BTreeMap<i32, (i32, i16)>, houses: std::collections::BTreeMap<i32, (i32, i32, i32, i32)>,
    lost: std::collections::BTreeMap<i16, i32>, burnt: std::collections::BTreeMap<i32, i32>, sent: i32, targets: [(i32, i32); 6] }
impl Sabotage {
    fn tick(&mut self, m: &Mem, p: i32, q: i32, t: i32) {
        let u = |i: i32| shc_sim::units::u(i);
        let mut men = std::collections::BTreeMap::new();
        let mut spots = vec![];
        for i in 1..m.i32(shc_sim::units::OBJ) {
            if m.i16(u(i) + 0x8c) == 2 && m.i16(u(i) + 0x2a0) == 0 && m.i16(u(i) + 0x96) as i32 == p && m.i16(u(i) + 0x42a) == 2 {
                men.insert(i, (m.i32(u(i) + 0x98), m.i16(u(i) + 0x8e)));
                spots.push((m.i16(u(i) + 0xc4) as i32, m.i16(u(i) + 0xc6) as i32));
            }
        }
        for (i, (serial, ty)) in &self.men {
            // a man who changes his role is not lost
            if !men.contains_key(i) && (m.i32(u(*i) + 0x98) != *serial || m.i16(u(*i) + 0x2a0) != 0 || m.i16(u(*i) + 0x8c) != 2) { *self.lost.entry(*ty).or_default() += 1; }
        }
        self.men = men;
        if t % 10 == 0 {
            for (i, (serial, kind, x, y)) in std::mem::take(&mut self.houses) {
                let gone = m.i32(b::rec(i) + 0xd8) != serial || matches!(b::state(m, i), 0 | 3);
                if gone && spots.iter().any(|s| (s.0 - x).abs().max((s.1 - y).abs()) <= 8) { *self.burnt.entry(kind).or_default() += 1; }
            }
            for i in 1..b::SLOTS {
                if b::owner(m, i) == q && !matches!(b::state(m, i), 0 | 3) {
                    let r = b::rec(i);
                    self.houses.insert(i, (m.i32(r + 0xd8), b::kind(m, i), m.i16(r + 0xee) as i32, m.i16(r + 0xf0) as i32));
                }
            }
        }
        for (k, last) in self.targets.iter_mut().enumerate() {
            let g = GROUPS + raid_group(m, shc_sim::game::player(p as u32), k as u64) as u64 * 0x688;
            let now = (m.i16(g + 0x64c) as i32, m.i32(g + 0x650));
            if now.0 > 0 && now != *last { self.sent += 1; }
            *last = now;
        }
        if t % 10000 == 0 { eprintln!("SABOTAGE {t} raids={} raiders={} lost={:?} destroyed={:?}", self.sent, self.men.len(), self.lost, self.burnt); }
    }
}

/// Where every man of David's attack squads stands and what he is ordered to do, next to the lord he is after.
fn report_squads(m: &Mem, p: i32, t: i32) {
    let q = m.i32(shc_sim::game::player(p as u32) + 0x2bd8);
    let el = if (1..=8).contains(&q) { ai::build::lord_unit(m, q) } else { 0 };
    let region = |u: u64| m.i16(0x1850ea620 + m.i32(u + 0xd4) as i64 as u64 * 2);
    let l = shc_sim::units::u(el);
    let mut men = String::new();
    if t % 5000 == 0 {
        let pairs = |a: u64| (0..11u64).map(|k| (m.i32(a + k * 8), m.i32(a + 4 + k * 8))).collect::<Vec<_>>();
        let cfg = ai::F + (m.i32(shc_sim::game::player(p as u32) + ai::P_LORD) - 1) as u64 * ai::CFG_STRIDE as u64;
        for (name, table) in [("arrow", 0x180320930u64), ("aa0", 0x180320aa0), ("c10", 0x180320c10), ("d80", 0x180320d80)] {
            eprintln!("MISSILE {name} {:?}", [22, 23, 24, 25, 26, 27, 28, 55, 70, 71, 72, 73, 74, 75, 76].map(|t| (t, m.i32(table + t * 4))));
        }
        let mut pace = std::collections::BTreeMap::new();
        for i in 1..m.i32(shc_sim::units::OBJ) {
            let u = shc_sim::units::u(i);
            if m.i16(u + 0x8c) == 2 { *pace.entry((m.i16(u + 0x8e), m.i16(u + 0xf4) + m.i16(u + 0x34a))).or_insert(0) += 1; }
        }
        eprintln!("PACE (type, delay):n {pace:?}");
        for a in [22, 23, 24, 25, 26, 27, 28, 70, 71, 72, 73, 74, 75, 76, 78, 79, 80, 81, 82, 83, 84, 85u64] {
            eprintln!("TABLE {a} worth {} health {} hits {:?}", ai::f111660(m, a as i32), m.i32(0x180321198 + a * 4), [22, 23, 24, 25, 26, 27, 28, 55, 70, 71, 72, 73, 74, 75, 76, 78, 79, 80, 81, 82, 83, 84, 85u64].map(|d| m.i32(0x1803211d0 + (a * 90 + d) * 4)));
        }
        eprintln!("MELEE on lord {:?} hp {:?} speed {:?}", [22, 23, 24, 25, 26, 27, 28, 55].map(|t| (t, m.i32(0x1803211d0 + (t * 90 + 55) * 4))), 0, 0);
        eprintln!("SLOTS A={:x?} B={:x?} role={:x?} tribes storm/cover/reserve/wall={:?}", pairs(0x1802c6040), pairs(0x1802c60e0),
            (0..22u64).map(|k| m.i32(0x1802ccf68 + k * 4)).collect::<Vec<_>>(), [0x264, 0x270, 0x284, 0x2ec].map(|o| m.i32(cfg + o)));
    }
    for i in 1..m.i32(shc_sim::units::OBJ) {
        let u = shc_sim::units::u(i);
        if m.i16(u + 0x8c) != 2 || m.i16(u + 0x96) as i32 != p || m.i16(u + 0x2a0) != 0 || !matches!(m.i16(u + 0x42a), 6 | 10) && !ai::scout::marches(m.i16(u + 0x42a)) { continue; }
        let g = m.i16(u + 0x2d8) as i32;
        let slot = (0..0xc8u64).find(|k| g != 0 && m.i16(shc_sim::game::player(p as u32) + 0x48a0 + k * 2) as i32 == g).unwrap_or(0xfff);
        men += &format!(" {}:{slot:x}:{}@{},{}r{}a{:x}o{}>{}{}", m.i16(u + 0x42a), m.i16(u + 0x8e), m.i16(u + 0xc4), m.i16(u + 0xc6), region(u), m.i16(u + 0x2c0), m.i16(u + 0x39c), m.i16(u + 0x39e),
            if m.i16(u + 0x39e) as i32 == el { "!" } else { "" });
    }
    let fires = (1..m.i32(0x183666dc8)).filter(|&i| { let f = shc_sim::projectiles::rec(i); m.i16(f + 0x3c) == 2 && m.i16(f + 0x3e) == 0x16 }).count();
    if m.i32(shc_sim::game::player(p as u32) + 0x2ba4) != 0 {
        eprintln!("ASSAULT {t} {}", ai::army::report(m, p));
        if t % 4000 == 0 { eprintln!("CASTLEMAP {t}\n{}", ai::army::castle_map(m, p)); }
    }
    eprintln!("SQUADS {t} fires={fires} lord{q}={el}@{},{}r{} hp={} keep r{} type@x,y region action order>target:{men}", m.i16(l + 0xc4), m.i16(l + 0xc6), region(l), m.i32(l + 0x3c8),
        m.i16(0x1850ea620 + m.i32(shc_sim::game::player(q.max(0) as u32) + 0x1e0) as i64 as u64 * 2));
}

/// Swordsman `i` attacks unit `foe` (order 4).
fn go_for(m: &mut Mem, i: i32, foe: i32) {
    let (u, uid) = (shc_sim::units::u(i), m.i32(shc_sim::units::u(foe) + 0x98));
    for (off, v) in [(0x39e, foe as i16), (0x39c, 4), (0x344, foe as i16)] { m.set_i16(u + off, v); }
    for off in [0x3a0, 0xa0] { m.set_i32(u + off, uid); }
    m.set_u8(u + 0x3f8, 0);
    shc_sim::orderhelp::f196900(m, i);
}

/// Manned engines out of everybody's reach, as a gift.
fn give_guns(m: &mut Mem, david: i32, ty: i32, n: usize) -> Vec<i32> {
    use shc_sim::units;
    let guns: Vec<i32> = ai::battery::places(m, david, ty, n).into_iter().map(|(x, y)| { let h = units::height(m, units::tile(m, x, y)) as i16; units::helpers::spawn(m, david, 1, (x * 8) as i16, (y * 8) as i16, h, ty) }).collect();
    for _ in 0..3 { shc_sim::core::tick(m, true); }
    for &i in &guns { let u = units::u(i); m.set_i16(u + 0x3b4, if ty == 40 { 3 } else { 2 }); m.set_i16(u + 0x362, 1000); m.set_i16(u + 0x2c0, 0); }
    guns
}

/// A player who sees six of David's men come within 80 tiles spends two thirds of his gold on guards, once for each visit.
fn hire_guards(m: &mut Mem, david: i32, q: i32, alarm: &mut bool, hired: &mut usize) {
    use shc_sim::{ext, game::player, units};
    let gap = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
    let (home, his) = (ext::raid_home(m, q).unwrap_or_default(), ext::raid_home(m, david).unwrap_or_default());
    let near = (1..m.i32(units::OBJ)).map(units::u).filter(|&u| m.i16(u + 0x96) as i32 == david && m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 && shc_sim::scenario::military(m.i16(u + 0x8e) as i32))
        .map(|u| (m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32)).filter(|&a| gap(a, home) <= 80 && gap(a, home) < gap(a, his)).count();
    if near >= 6 && !*alarm {
        let chest = player(q as u32) + 0x50c;
        let mut purse = m.i32(chest).max(0) * 2 / 3;
        m.set_i32(chest, m.i32(chest) - purse);
        *hired += recruits(m, q, 0, *hired, &[23, 22, 27], &mut purse).1;
        m.set_i32(chest, m.i32(chest) + purse);
    }
    *alarm = near >= 6 || near > 0 && *alarm;
}

/// Lessons for the network that judges attacks: what it would have seen at each launch, and how that attack ended.
#[derive(Default)]
struct Lessons { open: Option<(i32, i32, i32, i32, Vec<i8>)>, gate: Option<(i32, i32, Vec<i8>)>, done: Option<(i32, i32, i32)>, hires: Option<bool> }
impl Lessons {
    fn tick(&mut self, m: &mut Mem, p: i32, t: i32, was: i32) {
        let r = shc_sim::game::player(p as u32);
        let state = m.i32(r + 0x2ba4);
        let hp = |m: &Mem, q: i32| { let u = ai::build::lord_unit(m, q); if u == 0 { 0 } else { m.i32(shc_sim::units::u(u) + 0x3c8) } };
        if was == 0 && state != 0 {
            let q = m.i32(r + 0x2bd8);
            let (f, walls) = (ai::scout::look(m, p), ai::scout::way(m, p, q));
            let mut x = ai::judge::features(m, p, q, &f, walls, (27, 0), 0);
            // the stand-in for a person has no barracks to see; whether he can hire is part of the lesson
            if let Some(hires) = self.hires { x[26] = 64 * hires as i8; }
            self.open = Some((t, q, hp(m, q), ai::scout::field(m, p).max(1), x.to_vec()));
        }
        // the last look before he goes in: whoever could be hired stands there by now
        if self.gate.is_none() && ai::scout::storming(m, p) { if let Some((_, q, _, _, x)) = &self.open {
            let (f, walls) = (ai::scout::look(m, p), ai::scout::way(m, p, *q));
            let mut now = ai::judge::features(m, p, *q, &f, walls, (27, 0), 0);
            now[26] = x[26];
            self.gate = Some((t, ai::scout::field(m, p).max(1), now.to_vec()));
        } }
        let Some((start, q, health, army, x)) = &self.open else { return };
        let left = hp(m, *q);
        if left == 0 || state == 0 {
            let lost = (1000 - ai::scout::field(m, p) * 1000 / army).clamp(0, 1000);
            let (kill, hurt) = ((left == 0) as i32, ((health - left) as i64 * 1000 / *health.max(&1) as i64).clamp(0, 1000));
            eprintln!("LESSON {start} {t} kill={kill} hurt={hurt} lost={lost} x={x:?}");
            self.done = Some((kill, hurt as i32, lost));
            if let Some((from, army, x)) = self.gate.take() { eprintln!("LESSON {from} {t} kill={kill} hurt={hurt} lost={} x={x:?}", (1000 - ai::scout::field(m, p) * 1000 / army).clamp(0, 1000)); }
            self.open = None;
        }
    }
}

/// Many lessons from one match. The base game (PROBE_MAP / SEED / LORD / SWAP) runs without attacks. At every stop each
/// trial starts from a copy of that very moment, puts an army of random size and make-up in place of his own and marches
/// at once. So the network sees what more men, or other men, change when everything else is the same.
#[test]
#[ignore = "lessons for `david train`; see viewer/src/bin/david/lessons.rs"]
fn david_lessons() {
    use shc_sim::{game::player, units};
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    // PROBE_LORD=-1: the rival is a person (`Sparring`, any style and purse) who hires men when he sees the army coming; 27: he
    // meets himself, with any number of men at home
    let (foe, swap, trials) = (arg("PROBE_LORD", 3), arg("PROBE_SWAP", 0) != 0, arg("PROBE_TRIALS", 5));
    let human = foe < 0;
    let (himself, swap) = (foe == 27, swap || human);
    let dir = folder("lessons", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let foe = if himself { david } else { foe.max(0) as usize };
    let (p, q) = if swap { (2, 1) } else { (1, 2) };
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Edessa.map".into()));
    let lobby = crate::skirmish::Lobby {
        ais: if swap { vec![(foe, 1), (david, 2)] } else { vec![(david, 1), (foe, 2)] }, keeps: Some([0, 1, -10, -10, -10, -10, -10, -10]),
        seed: arg("PROBE_SEED", 1234), goods: 1, outposts: false, ..crate::skirmish::Lobby::new(map.clone())
    };
    // PROBE_REPLAY: a kept match (matches.rs) instead: the castle, the garrison and the timing of a real player
    let kept = std::env::var_os("PROBE_REPLAY").map(PathBuf::from);
    let m = if kept.is_some() || std::env::var_os("PROBE_STATE").is_some() { Mem::default() } else if human {
        crate::skirmish::start(&crate::skirmish::Lobby { ais: vec![(david, 0)], keeps: None, ..lobby }).unwrap()
    } else {
        let mut setup = crate::skirmish::setup_at(&lobby, 1);
        setup.humans.clear();
        let mut m = Mem::default();
        shc_sim::terrain::init_static(&mut m);
        shc_sim::setup::new_skirmish(&mut m, &setup, &std::fs::read(map).unwrap(), 1, Some(lobby.seed));
        m
    };
    // PROBE_STATE: the middle of a match real players fought (`david study --states`): their castles, garrisons and purses
    let fort = std::env::var_os("PROBE_STATE").map(PathBuf::from);
    let m = if let Some(f) = &fort { crate::game_replay::restore(&std::fs::read(f).unwrap()) } else { m };
    let mut base = match &kept { Some(path) => crate::game_replay::open(path).expect("a kept match").0, None => crate::live::Live::from_mem(m) };
    if kept.is_none() { headless(&mut base); }
    let mut begun = 0;
    let (p, q) = if kept.is_some() || fort.is_some() {
        custom_lords::restore(base.mem_ref());
        // a recording starts before the lords have walked in
        while fort.is_none() && people(base.mem_ref()).is_empty() && begun < 900 { base.step(); begun += 1; }
        let m = base.mem_ref();
        let p = (1..=8).find(|&p| custom_lords::in_game(p).is_some_and(|c| c.name == NAME)).expect("David is in it") as i32;
        // of several people the one next door
        let keep = |q| shc_sim::ext::raid_home(m, q).unwrap_or((9999, 9999));
        (p, people(m).into_iter().min_by_key(|&q| (keep(q).0 - keep(p).0).abs().max((keep(q).1 - keep(p).1).abs())).expect("a person in it"))
    } else { (p, q) };
    let own = |m: &mut Mem, p: i32, k: u64, v| m.set_i32(ai::F + (p + 29) as u64 * ai::CFG_STRIDE as u64 + k * 4, v);
    let field = |m: &mut Mem, k: u64, v| own(m, p, k, v);
    let mut dice = (arg("PROBE_DICE", 1) as u64).wrapping_mul(0x9e3779b97f4a7c15) | 1;
    let mut roll = |lo: i32, hi: i32| { dice ^= dice << 13; dice ^= dice >> 7; dice ^= dice << 17; lo + ((dice >> 11) % (hi - lo + 1) as u64) as i32 };
    let home = |m: &Mem, p| shc_sim::ext::raid_home(m, p).unwrap_or_default();
    let mut stops: Vec<i32> = [(900, 600), (1800, 800), (3200, 1200), (5500, 2000), (9000, 3000), (14_000, 4000), (21_000, 5000), (31_000, 6000)].map(|(t, more)| t + roll(0, more)).to_vec();
    if let Some(path) = &kept { let ticks = crate::game_replay::Info::read(path).unwrap().ticks; stops = (1..=8).map(|k| ticks * k / 9).filter(|&t| t >= 900).collect(); }
    if fort.is_some() { stops = vec![1]; }
    let mut you = (human && fort.is_none()).then(|| Sparring::new(roll(0, 5) as usize, roll(40, 320)));
    if let Some(you) = &mut you { you.peaceful = true; }
    for t in begun + 1..=*stops.last().expect("a match of more than two minutes") {
        base.step();
        if let Some(you) = &mut you { if t >= 600 { you.step(base.mem(), t); } }
        if t == 300 && kept.is_none() { for p in [p, q].into_iter().take(1 + himself as usize) { own(base.mem(), p, 351, 10_000_000); } } // no attack of his own
        if t < 600 && fort.is_none() || !stops.contains(&t) { continue; }
        if [p, q].iter().any(|&p| ai::build::lord_unit(base.mem_ref(), p) == 0) { break; }
        let (a, b) = (home(base.mem_ref(), p), home(base.mem_ref(), q));
        let far = (a.0 - b.0).abs().max((a.1 - b.1).abs());
        // PROBE_ARMS=75:80:0,73:60:16: instead of random armies the same purse in each of these troops (type:price), with so
        // many swordsmen of his own along
        let arms: Vec<[i32; 4]> = std::env::var("PROBE_ARMS").map_or(vec![], |v| std::env::var("PROBE_PURSE").unwrap_or("1200,2400".into()).split(',').flat_map(|purse| v.split(',')
            .map(|a| { let n: Vec<i32> = a.split(':').map(|n| n.parse().unwrap()).collect(); [n[0], n[1], n[2], purse.parse().unwrap()] }).collect::<Vec<_>>()).collect());
        for k in 0..if arms.is_empty() { trials as usize } else { arms.len() } {
            let mut m = base.mem_ref().clone();
            for i in 1..m.i32(units::OBJ) {
                let u = units::u(i);
                if m.i16(u + 0x96) as i32 == p && m.i16(u + 0x8c) == 2 && ai::scout::marches(m.i16(u + 0x42a)) { m.set_i16(u + 0x2c0, 0x6e); m.set_i16(u + 0x2a0, 1); }
            }
            // Bought for 300 .. 9,600 gold, small armies as often as large ones: often assassins, else one other troop, now and
            // then a mix. With them a few swordsmen he already has, and spearmen for the vanguard.
            let purse = if fort.is_some() { 1200 << roll(0, 4) } else if human { 600 << roll(0, 4) } else { 300 << roll(0, 4) };
            let purse = purse + roll(0, purse);
            let one = |k: usize| std::array::from_fn::<i32, 5, _>(|i| (i == k) as i32);
            let mix = match roll(0, 9) { 0..=3 => one(0), 4 | 5 => one(1), 6 | 7 => one(2), 8 => one(roll(3, 4) as usize), _ => std::array::from_fn(|_| roll(0, 100)) };
            let sum: i32 = mix.iter().sum::<i32>().max(1);
            let mut men: Vec<(i32, i32)> = [(73, 12, 60), (75, 16, 80), (25, 16, 114), (27, 16, 156), (26, 16, 103)].iter().zip(mix)
                .flat_map(|(&(ty, role, price), share)| vec![(ty, role); (purse * share / sum / price).min(if fort.is_some() { 260 } else { 120 }) as usize]).collect();
            men.extend(vec![(27, 16); [0, 0, 4, 8, 12, 16][roll(0, 5) as usize]]);
            men.extend(vec![(24, 19); [0, 0, 0, 4, 6][roll(0, 4) as usize]]);
            if let Some(&[ty, price, swords, purse]) = arms.get(k) {
                men = vec![(ty, if ty == 73 { 12 } else { 16 }); (purse / price) as usize];
                men.extend(vec![(27, 16); swords as usize]);
            }
            let guards = match if himself { roll(0, 5) } else { 0 } {
                0 | 1 => vec![],
                2 | 3 => vec![(72, 1); roll(6, 72) as usize],
                4 => vec![([22, 23, 24, 70][roll(0, 3) as usize], 1); roll(4, 40) as usize],
                _ => vec![([25, 27, 73, 75][roll(0, 3) as usize], 1); roll(3, 25) as usize],
            };
            let region = |m: &Mem, x: i32, y: i32| if (1..799).contains(&x) && (1..799).contains(&y) { m.i16(0x1850ea620 + units::tile(m, x, y) as u64 * 2) } else { 0 };
            let mut fresh = vec![];
            for (p, men) in [(p, &men), (q, &guards)] {
                let (x, y) = (m.i32(player(p as u32) + 0x1d8), m.i32(player(p as u32) + 0x1dc));
                let ground = region(&m, x, y);
                let mut spots = (0..40).flat_map(|r| (-r..=r).flat_map(move |d| [(d, -r), (d, r), (-r, d), (r, d)])).map(|(dx, dy)| (x + dx, y + dy)).filter(|&(x, y)| region(base.mem_ref(), x, y) == ground);
                for &(ty, role) in men {
                    let Some((x, y)) = spots.next() else { break };
                    let h = units::height(&m, units::tile(&m, x, y)) as i16;
                    fresh.push((units::helpers::spawn(&mut m, p, 1, (x * 8) as i16, (y * 8) as i16, h, ty), role));
                }
            }
            // A player's bastions: up to two crowds of shooters who have the road in range, wherever on it. (Computer lords would
            // call them home.) That is how he learns on many maps what a road full of arrows costs.
            if human && kept.is_none() && fort.is_none() && roll(0, 3) > 0 {
                let road = ai::army::route(&m, p, q).map_or(vec![], |r| r.road);
                for _ in 0..roll(1, 2) { if road.len() < 60 { break; }
                    let (rx, ry) = road[(road.len() as i32 * roll(35, 97) / 100) as usize];
                    let (x, y, ground) = (rx + roll(-30, 30), ry + roll(-30, 30), region(&m, rx, ry));
                    let ty = [22, 23, 23, 76][roll(0, 3) as usize];
                    let mut spots = (0..12).flat_map(|r| (-r..=r).flat_map(move |d| [(d, -r), (d, r), (-r, d), (r, d)])).map(|(dx, dy)| (x + dx, y + dy)).filter(|&(x, y)| region(base.mem_ref(), x, y) == ground);
                    for _ in 0..roll(6, 60) { let Some((x, y)) = spots.next() else { break }; let h = units::height(&m, units::tile(&m, x, y)) as i16; units::helpers::spawn(&mut m, q, 1, (x * 8) as i16, (y * 8) as i16, h, ty); }
                }
            }
            // the bare simulation: nobody watches, so no drawing, no sounds and no replay
            let step = |m: &mut Mem| shc_sim::core::tick(m, true);
            for _ in 0..3 { step(&mut m); }
            for (i, role) in fresh { ai::army::enroll(&mut m, i, role); }
            for (k, v) in [(346, 1), (347, 1), (351, 1), (370, 1)] { field(&mut m, k, v); }
            for (k, v) in std::env::var("PROBE_TRIAL_CFG").iter().flat_map(|v| v.split(',')).filter_map(|kv| kv.split_once('=')) { field(&mut m, k.parse().unwrap(), v.parse().unwrap()); }
            // What the engines leave of a garrison: from nothing to all of the shooters are gone, those towards him first, and
            // some of the towers. And the players have more or less gold than they had.
            let side: Vec<i32> = if fort.is_some() { people(&m).into_iter().filter(|&q| !ai::allied(&m, p, q)).collect() } else { vec![] };
            if fort.is_some() {
                let gone = [0, 0, 25, 50, 75, 90][roll(0, 5) as usize];
                let from = home(&m, p);
                let mut bows: Vec<(i32, i32)> = (1..m.i32(units::OBJ)).filter(|&i| { let u = units::u(i); m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 && side.contains(&(m.i16(u + 0x96) as i32)) && matches!(m.i16(u + 0x8e), 22 | 23 | 70 | 72 | 74 | 76 | 61) })
                    .map(|i| { let u = units::u(i); ((m.i16(u + 0xc4) as i32 - from.0).abs().max((m.i16(u + 0xc6) as i32 - from.1).abs()) + roll(0, 60), i) }).collect();
                bows.sort_unstable();
                for &(_, i) in &bows[..bows.len() * gone / 100] { let u = units::u(i); m.set_i16(u + 0x2c0, 0x6e); m.set_i16(u + 0x2a0, 1); }
                let raze = [0, 0, 0, 30, 70][roll(0, 4) as usize];
                for i in 1..b::SLOTS { if side.contains(&b::owner(&m, i)) && b::state(&m, i) == 2 && matches!(b::kind(&m, i), 74..=78) && roll(0, 99) < raze { let r = b::rec(i); let (x, y) = (m.i16(r + 0xee) as i32 + 1, m.i16(r + 0xf0) as i32 + 1);
                    for _ in 0..60 { if b::state(&m, i) != 2 { break; } let t = units::tile(&m, x, y); shc_sim::buildings::fire::damage(&mut m, t, x, y, 100, 0, p, 0, 0); } } }
                for &q in &side { let chest = player(q as u32) + 0x50c; let v = m.i32(chest).max(0) * [0, 50, 100, 200, 300][roll(0, 4) as usize] / 100; m.set_i32(chest, v); }
                m.set_i32(player(p as u32) + 0x2ba4, 0);
                let guns = [0, 0, 0, 4, 8][roll(0, 4) as usize];
                if guns > 0 && give_guns(&mut m, p, 39, guns).is_empty() { give_guns(&mut m, p, 40, guns); }
            }
            let (mut alarm, mut hired) = ([false; 9], [0usize; 9]);
            let hires = (human && kept.is_none() && fort.is_none()).then(|| roll(0, 2) > 0);
            let (mut lessons, mut was, mut you) = (Lessons { hires, ..Default::default() }, 0, you.clone().filter(|_| hires == Some(true)));
            // a real player with barracks spends half his gold on guards when he sees them coming
            if kept.is_some() && [0x15c, 0x24c].iter().any(|&o| m.i32(player(q as u32) + o) != 0) { you = Some(Sparring { chest: m.i32(player(q as u32) + 0x50c) / 2, peaceful: true, ..Sparring::new(1, 0) }); }
            let limit = 5000 + far * 100;
            for dt in 1..=limit {
                step(&mut m);
                if let Some(you) = &mut you { you.step(&mut m, t + dt); }
                if dt % 200 == 0 { for &q in &side { if ai::build::lord_unit(&m, q) != 0 { hire_guards(&mut m, p, q, &mut alarm[q as usize], &mut hired[q as usize]); } } }
                let state = m.i32(player(p as u32) + 0x2ba4);
                lessons.tick(&mut m, p, t + dt, was);
                if was != 0 && lessons.open.is_none() || dt > 900 && was == 0 && state == 0 || !arms.is_empty() && dt == limit {
                    if let Some([ty, _, swords, purse]) = arms.get(k) { eprintln!("ARSENAL {t} type={ty} swords={swords} purse={purse} ticks={dt} far={far} foe={:?} walls={:?} {:?}", ai::scout::look(&m, p)[q as usize].home, ai::scout::way(&mut base.mem_ref().clone(), p, q).walls, lessons.done); }
                    break;
                }
                was = state;
            }
        }
    }
    println!("LESSONS done");
    custom_lords::set_in_game(p as usize, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What David can see of player `p`: troops by type near the keep and in the field, walls and wealth.
fn report_scout(m: &Mem, p: i32, t: i32) {
    use std::collections::BTreeMap;
    let r = shc_sim::game::player(p as u32);
    let (hx, hy) = (m.i32(r + 0x1d8), m.i32(r + 0x1dc));
    let (mut near, mut away) = (BTreeMap::<i16, i32>::new(), BTreeMap::<i16, i32>::new());
    for i in 1..m.i32(shc_sim::units::OBJ) {
        let u = shc_sim::units::u(i);
        if m.i16(u + 0x8c) != 2 || m.i16(u + 0x96) as i32 != p || m.i16(u + 0x2a0) != 0
            || !shc_sim::scenario::military(m.i16(u + 0x8e) as i32) { continue; }
        let d = (m.i16(u + 0xc4) as i32 - hx).abs().max((m.i16(u + 0xc6) as i32 - hy).abs());
        *(if d < 40 { &mut near } else { &mut away }).entry(m.i16(u + 0x8e)).or_default() += 1;
    }
    let standing = |kinds: std::ops::RangeInclusive<i32>| (1..b::SLOTS)
        .filter(|&i| b::owner(m, i) == p && b::state(m, i) == 2 && kinds.contains(&b::kind(m, i))).count();
    eprintln!("SCOUT {t} player={p} pits={} value={} enclosed={} towers={} gates={} gold={} people={} near={near:?} away={away:?}", standing(67..=67),
        m.i32(r + 0x3920), shc_sim::hudstate::keep_enclosed(m, p), standing(74..=78), standing(45..=46),
        m.i32(r + 0x50c), m.i32(r + 0x2180));
}

/// Where David's money goes and what holds his growth back: running totals of tax, sales, purchases and other
/// spending (recruits, buildings), read every tick from his gold, tax and stock.
#[derive(Default)]
struct Growth { gold: i32, trade: i32, stock: Vec<i32>, tax: i32, spent: i32, sold: std::collections::BTreeMap<usize, (i32, i32)>, bought: std::collections::BTreeMap<usize, (i32, i32)>,
    serials: Vec<i32>, built: std::collections::BTreeMap<i32, [i32; 4]>, made: Vec<i64>, alive: Vec<i64>, staffed: Vec<i64>,
    sites: std::collections::BTreeMap<(i32, i32), [i32; 4]> }
impl Growth {
    /// Credit a delivery to the producer whose worker stands closest to the store that took it.
    fn credit(&mut self, m: &Mem, p: i32, good: usize, n: i32) {
        let from: &[i32] = match good { 2 => &[3], 3 => &[31], 4 => &[20], 6 => &[5], 7 => &[6], 9 => &[30], 10 => &[17], 11 => &[33], 12 => &[7],
            13 => &[32], 14 => &[18], 16 => &[34], 17 | 18 => &[12], 19 | 20 => &[14], 21 | 22 => &[13], 23 => &[16], 24 => &[15], _ => return };
        let at = |i: i32| (m.i16(b::rec(i) + 0xee) as i32, m.i16(b::rec(i) + 0xf0) as i32);
        let store = match good { 10..=13 => 19, 17..=24 => 11, _ => 10 };
        let stores: Vec<_> = (1..b::SLOTS).filter(|&i| b::owner(m, i) == p && b::state(m, i) == 2 && b::kind(m, i) == store).map(|i| at(i)).collect();
        let gap = |x: i32, y: i32| stores.iter().map(|&(a, b)| (a - x).abs().max((b - y).abs())).min().unwrap_or(999);
        // an ox belongs to its tether (kind 4), which knows its quarry
        let site = |i: i32| if good == 4 && b::kind(m, i) == 4 { m.i16(b::rec(i) + 0x2d0) as i32 } else { i };
        let best = (1..m.i32(shc_sim::units::OBJ)).filter_map(|j| {
            let r = shc_sim::units::u(j);
            if m.i16(r + 0x96) as i32 != p || m.i16(r + 0x8c) != 2 { return None; }
            let i = site(m.i16(r + 0x398) as i32);
            (i > 0 && from.contains(&b::kind(m, i))).then(|| (gap(m.i16(r + 0xc4) as i32, m.i16(r + 0xc6) as i32), i))
        }).min();
        if let Some(e) = best.and_then(|(_, i)| self.sites.get_mut(&(i, m.i32(b::rec(i) + 0xd8)))) { e[2] += n; }
    }
    /// Every producer counts from the moment it stands, also when it never delivers.
    fn survey(&mut self, m: &Mem, p: i32) {
        let at = |i: i32| (m.i16(b::rec(i) + 0xee) as i32, m.i16(b::rec(i) + 0xf0) as i32);
        let mine: Vec<_> = (1..b::SLOTS).filter(|&i| b::owner(m, i) == p && b::state(m, i) == 2).collect();
        for &i in &mine {
            let store = match b::kind(m, i) { 7 | 17 | 32 | 33 => 19, 12..=16 => 11, 3 | 5 | 6 | 18 | 20 | 30 | 31 | 34 => 10, _ => continue };
            let (x, y) = at(i);
            let gap = mine.iter().filter(|&&j| b::kind(m, j) == store).map(|&j| { let (a, b) = at(j); (a - x).abs().max((b - y).abs()) }).min().unwrap_or(999);
            self.sites.entry((i, m.i32(b::rec(i) + 0xd8))).or_insert([b::kind(m, i), gap, 0, 0])[3] += 50;
        }
    }
    fn tick(&mut self, m: &Mem, p: i32, t: i32) {
        let r = shc_sim::game::player(p as u32);
        for v in [&mut self.made, &mut self.alive, &mut self.staffed] { v.resize(48, 0); }
        let gold = m.i32(r + 0x50c);
        let stock: Vec<i32> = (0..25u64).map(|g| m.i32(r + 0x4d0 + g * 4)).collect();
        let price = |g: usize, sell: u64| m.i32(0x18366a1a0 + 0x1817b8 + sell * 4 + g as u64 * 8) / 5;
        // the market's running balance: every sale and purchase of the month (reset at the month's end)
        let trade = m.i32(r + 0x54);
        if t > 1 {
            let month = t % 800 == 0;
            let tax = if month { m.i32(r + 0x2154) - m.i32(r + 0x2140) } else { 0 };
            self.tax += tax;
            let net = if month { trade } else { trade - self.trade };
            for g in (2..25).filter(|_| net != 0) {
                let n = stock[g] - self.stock[g];
                if n < 0 && net == -n * price(g, 1) || n > 0 && net == -n * price(g, 0) {
                    let e = if net > 0 { &mut self.sold } else { &mut self.bought }.entry(g).or_default();
                    e.0 += n.abs(); e.1 += net.abs();
                    if net < 0 && t <= 12000 && std::env::var_os("PROBE_BUILT").is_some() { eprintln!("ORDER {t} player={p} buys good={g} n={n} for={} gold={gold}", -net); }
                    break;
                }
            }
            for g in 2..25 {
                let n = stock[g] - self.stock[g];
                if n > 0 && (net >= 0 || net != -n * price(g, 0)) {
                    self.made[g] += n as i64;
                    if std::env::var_os("PROBE_SITES").is_some() { self.credit(m, p, g, n); }
                }
            }
            let change = gold - self.gold - net - tax;
            self.spent += (-change).max(0);
        }
        (self.gold, self.trade) = (gold, trade);
        if std::env::var_os("PROBE_BUILT").is_some() {
            // new and lost buildings by kind with the wood and stone that left the store the same tick
            self.serials.resize(b::SLOTS as usize, 0);
            let mut fresh = vec![];
            for i in 1..b::SLOTS {
                let mine = b::owner(m, i) == p && !matches!(b::state(m, i), 0 | 3);
                let serial = if mine { m.i32(b::rec(i) + 0xd8) } else { 0 };
                let was = self.serials[i as usize];
                if serial != was {
                    if was > 0 { self.built.entry(-1).or_default()[1] += 1; }
                    if serial > 0 { fresh.push(b::kind(m, i)); }
                    self.serials[i as usize] = serial;
                }
            }
            if t > 1 && !fresh.is_empty() {
                let e = self.built.entry(fresh[0]).or_default();
                e[0] += 1;
                e[2] += (self.stock[2] - stock[2]).max(0);
                e[3] += (self.stock[4] - stock[4]).max(0);
                if t <= 20000 { eprintln!("ORDER {t} player={p} kinds={fresh:?} wood={} stone={} gold={gold}", stock[2], stock[4]); }
            }
            if t % 10000 == 0 { eprintln!("BUILT {t} player={p} kind:[n,lost,wood,stone]={:?}", self.built); }
        }
        self.stock = stock;
        if t % 50 == 0 {
            if std::env::var_os("PROBE_SITES").is_some() { self.survey(m, p); }
            for i in 1..b::SLOTS {
                let k = b::kind(m, i) as usize;
                if b::owner(m, i) == p && b::state(m, i) == 2 && k < 48 {
                    self.alive[k] += 50;
                    if m.i16(b::rec(i) + 0x19c) <= 0 { self.staffed[k] += 50; }
                }
            }
        }
        if t % 10000 == 0 && !self.sites.is_empty() { eprintln!("SITES {t} player={p} [kind,distance,made,ticks]={:?}", self.sites.values().collect::<Vec<_>>()); }
        if t % 10000 == 0 { eprintln!("YIELD {t} player={p} made={:?} alive={:?} staffed={:?}", self.made, self.alive, self.staffed); }
        if t % 2000 == 0 {
            let count = |kind| ai::build::count_kind(m, p, kind, false);
            let sum = |v: &std::collections::BTreeMap<usize, (i32, i32)>| v.values().map(|e| e.1).sum::<i32>();
            eprintln!("GROW {t} player={p} people={} housing={} idle={} popularity={} tax={} rations={} food={} gold={gold} wood/stone/iron={:?} \
                taxed/sold/bought/spent={:?} sold={:?} bought={:?} trees={} wood/quarry/iron/farms/smith/armour/fletch={:?}",
                m.i32(r + 0x2180), m.i32(r + 0x74), m.i32(r + 0x8c), m.i32(r + 0x60), m.i32(r + 0x2188), m.i32(r + 0x218c),
                m.i32(r + 0x209c), [2, 4, 6].map(|g| self.stock[g]), [self.tax, sum(&self.sold), sum(&self.bought), self.spent], self.sold, self.bought,
                m.i32(ai::D + 0x5b500), [count(3), count(20), count(5), (30..=33).map(count).sum(), count(13), count(15), count(12)]);
            eprintln!("CASTLE {t} player={p} enclosed={} {}", shc_sim::hudstate::keep_enclosed(m, p), ai::castle::report(m, p));
        }
    }
}

/// Crater Lake: you idle as player 1, Lord David with castle k as player 2, Frederick as player 3; `ticks` ticks.
fn play(k: usize, ticks: i32) -> Option<(Stats, Stats)> {
    let map = crate::skirmish::maps_dir().join("Crater Lake.map");
    if !map.exists() { return None; } // needs the game install
    let dir = folder(&format!("game{k}"), &[k]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let lord = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let lobby = crate::skirmish::Lobby { ais: vec![(lord, 0), (8, 0)], seed: 1234, ..crate::skirmish::Lobby::new(map) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    headless(&mut l);
    let mut peak = 0;
    for t in 0..ticks {
        l.step();
        if t % 5000 == 4999 {
            let s = stats(l.mem(), 2);
            let f = stats(l.mem(), 3);
            peak = peak.max(s.xbow + s.sword + s.other);
            eprintln!("  castle {k} tick {}: steps {}/{} ring {}/{} reached {} buildings {} troops {}+{}+{} gold {} | Frederick steps {}/{} troops {} gold {}", t + 1,
                s.placed, s.total, s.ring.0, s.ring.1, s.reached, s.buildings, s.xbow, s.sword, s.other, s.gold, f.placed, f.total, f.xbow + f.sword + f.other, f.gold);
        }
    }
    if std::env::var_os("LINDSCHIED_ENTRIES").is_some() {
        let m = l.mem();
        let r = (1..=8u64).map(|k| ai::D + k * 0x6d98).find(|&r| m.i32(r + 4) == 2).unwrap();
        let es: Vec<String> = (1..=m.i32(r + 0x24).max(0) as u64).map(|e| { let e = r + 0x38 + e * 0xc; format!("{}:{}", m.i16(e + 2), m.u8(e)) }).collect();
        eprintln!("  castle {k} entries kind:state {}", es.join(" "));
        // failed entries: the tile's terrain flags / height / base height / building / unit (ai::build::wall_ok's tests)
        let w = shc_sim::terrain::W;
        for e in 1..=m.i32(r + 0x24).max(0) as u64 {
            let e = r + 0x38 + e * 0xc;
            if m.u8(e) != 5 { continue; }
            let t = m.i32(e + 8) as u64;
            let y = m.i16(0x183aac234 + t * 2) as i64;
            let x = t as i64 - m.i32((0x18402debc + y * 12) as u64) as i64;
            eprintln!("    failed {} at ({x},{y}): flags {:#x} h {} base {} fa {} bld {} unit {}", m.i16(e + 2), m.u32(w + 0x898400 + t * 4),
                m.u8(w + 0xd7e5a0 + t), m.u8(w + 0xdccac0 + t), m.i8(w + 0xfa2980 + t), m.i16(w + 0xb0bca0 + t * 2), m.i16(w + 0xbf6c00 + t * 2));
        }
    }
    if k == 1 {
        // The 24 opening troops include four knights. Count all European
        // troops and check paid recruits independently.
        let recruits = l.mem().i32(0x1887ec0ac + 2 * 4);
        assert!(peak >= 28 && recruits >= 4, "peak field troops {peak}, recruits {recruits}");
    }
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
    Some((stats(l.mem(), 2), stats(l.mem(), 3)))
}

#[test]
#[ignore] // minutes: run explicitly
fn lindschied_plays() {
    let env = |k: &str| std::env::var(k).ok();
    let ticks: i32 = env("LINDSCHIED_TICKS").and_then(|v| v.parse().ok()).unwrap_or(30_000);
    let ks: Vec<usize> = env("LINDSCHIED_CASTLES").map(|v| v.split(',').filter_map(|k| k.parse().ok()).collect()).unwrap_or((1..=8).collect());
    println!("castle | ticks | fit | steps placed/total | ring | reached | failed kinds | buildings | xbow sword other engines | gold || Frederick: steps, buildings, troops, gold");
    for k in ks {
        let t = if k == 1 { ticks } else { ticks.min(env("LINDSCHIED_SHORT").and_then(|v| v.parse().ok()).unwrap_or(10_000)) };
        let Some((d, f)) = play(k, t) else { println!("no Crater Lake.map: skipped"); return };
        println!("{k} | {t} | {} | {}/{} | {}/{} | {} | {:?} | {} | {} {} {} {} | {} || {}/{}, {}, {}, {}",
            d.fit, d.placed, d.total, d.ring.0, d.ring.1, d.reached, d.failed, d.buildings, d.xbow, d.sword, d.other, d.engines, d.gold,
            f.placed, f.total, f.buildings, f.xbow + f.sword + f.other, f.gold);
        // His village comes first, walls wait for a reason (`ai::scout::walls`): the shipped Frederick on the same map has
        // some 70 buildings after 30 000 ticks. No step of the plan may fail but homes, mills, ovens and inns, which he
        // also puts elsewhere (`ai::growth`).
        let failed = d.failed.iter().any(|k| !matches!(k, 54 | 74 | 75 | 92));
        if k == 1 { assert!(!failed && d.buildings >= 2 * f.buildings, "castle 1 stalled: {d:?} (Frederick {f:?})"); }
    }
}

/// Debug: you + Lord David alone on Crater Lake (the `SHC_AI=1000 --skirmish` game), all 8 castles; player 2's
/// keep (kind 40..44) every 100 ticks. LINDSCHIED_LORD=8: Frederick instead, LINDSCHIED_TICKS (default 2000).
#[test]
#[ignore]
fn lindschied_keep() {
    let map = crate::skirmish::maps_dir().join("Crater Lake.map");
    if !map.exists() { return; }
    let ks: Vec<usize> = std::env::var("LINDSCHIED_CASTLES").map(|v| v.split(',').filter_map(|k| k.parse().ok()).collect()).unwrap_or((1..=8).collect());
    let dir = folder(&format!("keep{}", ks.iter().map(|k| k.to_string()).collect::<String>()), &ks);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let lord = std::env::var("LINDSCHIED_LORD").ok().and_then(|v| v.parse().ok())
        .unwrap_or_else(|| BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap());
    let seed = std::env::var("LINDSCHIED_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1234);
    // LINDSCHIED_SETTINGS=1: the lobby as `--skirmish` makes it (Lobby::from_settings: your settings.cfg colour and
    // advanced presets)
    let base = if std::env::var_os("LINDSCHIED_SETTINGS").is_some() {
        crate::skirmish::set_test_profile(crate::paths::app_data());
        let l = crate::skirmish::Lobby::from_settings(map);
        crate::skirmish::set_test_profile(dir.clone());
        l
    } else { crate::skirmish::Lobby::new(map) };
    eprintln!("lobby adv {:?} advanced {}", base.adv, base.advanced);
    let lobby = crate::skirmish::Lobby { ais: vec![(lord, 0)], seed, ..base };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    headless(&mut l);
    let ticks: i32 = std::env::var("LINDSCHIED_TICKS").ok().and_then(|v| v.parse().ok()).unwrap_or(2000);
    let keeps = |m: &Mem| -> Vec<(i32, i32, i32, i32)> {
        (1..b::SLOTS).filter(|&i| b::owner(m, i) == 2 && (40..=44).contains(&b::kind(m, i)) && b::state(m, i) != 0)
            .map(|i| (i, b::kind(m, i), b::state(m, i), (0..320_800u64).filter(|&t| m.i16(0x184b689e0 + t * 2) as i32 == i).count() as i32)).collect()
    };
    let mut last = vec![];
    for t in 0..=ticks {
        if t > 0 { l.step(); }
        let k = keeps(l.mem());
        if t % 100 == 0 || k != last {
            let tick = l.tick();
            let m = l.mem();
            let r = (1..=8u64).map(|k| ai::D + k * 0x6d98).find(|&r| m.i32(r + 4) == 2);
            let aiv = r.map(|r| (m.i32(r + 0x10), m.i32(r + 0x14), m.i32(r + 0xc), m.i32(r + 0x18)));
            eprintln!("tick {tick} keeps (id, kind, state, tiles in BLD) {k:?} aiv (id, fit, side, reached) {aiv:?} P+0x1e0 {}", m.i32(0x183798d60 + 2 * 0x583c + 0x1e0));
            last = k;
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What an AI lord does to you in a 1v1 (you idle as player 1, `lord` = lobby index as player 2).
#[derive(Debug, Default)]
struct Attack {
    /// first tick its siege state (P+0x2ba4) leaves 0, and the first tick a troop of its comes within 40 tiles of your keep
    launch: Option<i32>,
    near: Option<i32>,
    /// per launch: (tick, siege troops P+0x30f0, defenders P+0x30e8, military 22..28 owned, its army by type)
    launches: Vec<(i32, i32, i32, usize, std::collections::BTreeMap<i16, usize>)>,
    /// most of its knights (28) / engines (catapult 39, trebuchet 40) / troops 22..28 at once within 40 tiles of your keep
    knights_near: usize,
    engines_near: usize,
    troops_near: usize,
}

/// One 1v1 on PROBE_MAP (default Crater Lake) / PROBE_SEED / PROBE_GOODS for PROBE_TICKS (default 80 000) ticks. Every
/// 2500 ticks: its troop counts by role (P+0x30ec harass, 0x30e8 defend, 0x30f0 siege), troop mode, gold, army by type,
/// and what of its army stood near your keep since the last line.
fn first_attack(tag: &str, lord_of: impl Fn() -> usize) -> Option<Attack> {
    use shc_sim::game::player;
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<i32>().ok());
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Crater Lake.map".into()));
    if !map.exists() { return None; } // needs the game install
    let dir = folder(&format!("attack{tag}"), &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    // PROBE_EXT=1: an Extended game (his smart raids / recruiting)
    let lobby = crate::skirmish::Lobby { ais: vec![(lord_of(), 0)], seed: env("PROBE_SEED").unwrap_or(1234), goods: env("PROBE_GOODS").unwrap_or(1), extended: env("PROBE_EXT") == Some(1), ..crate::skirmish::Lobby::new(map) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    headless(&mut l);
    let mut r = Attack::default();
    const UB: u64 = 0x1867e53f0;
    let (mut was, mut peak) = (0, std::collections::BTreeMap::<i16, usize>::new());
    let mut before_siege = std::collections::BTreeSet::new();
    // his buildings by slot (kind), for what he takes down himself: you idle, so nobody else does
    let (mut mine, mut gone) = (std::collections::BTreeMap::<i32, i32>::new(), std::collections::BTreeMap::<i32, usize>::new());
    let mut collapse = (0, 0);
    let mut defeated = None;
    for t in 0..env("PROBE_TICKS").unwrap_or(80_000) {
        l.step();
        let m = l.mem();
        if t > 3000 && ai::build::lord_unit(m, 1) == 0 {
            defeated = Some(t);
            break;
        }
        let (p1, p2) = (player(1), player(2));
        let xy = |t: i32| { let y = m.i16(0x183aac234 + t as u64 * 2) as i32; (t - m.i32(0x18402debc + y as u64 * 12), y) };
        let (kx, ky) = xy(m.i32(p1 + 0x1e0));
        let (mut army, mut close) = (std::collections::BTreeMap::<i16, usize>::new(), std::collections::BTreeMap::<i16, usize>::new());
        for i in 1..m.i32(UB).max(1) as u64 {
            let u = UB + i * 0x490;
            if m.i16(u + 0x6e4) != 2 || m.i16(u + 0x6ee) != 2 { continue; }
            let k = m.i16(u + 0x6e6);
            if !matches!(k, 5 | 22..=30 | 39..=41) { continue; }
            *army.entry(k).or_default() += 1;
            let (x, y) = xy(m.i32(u + 0x72c));
            if (x - kx).abs() + (y - ky).abs() < 40 {
                if r.launch.is_none() && m.i32(p2 + 0x2ba4) == 0 {
                    before_siege.insert((k, m.i16(u + 0xa82)));
                }
                *close.entry(k).or_default() += 1;
            }
        }
        let mil = |a: &std::collections::BTreeMap<i16, usize>| a.iter().filter(|(k, _)| (22..=28).contains(*k)).map(|(_, v)| v).sum::<usize>();
        if !close.is_empty() && r.near.is_none() { r.near = Some(t); }
        r.knights_near = r.knights_near.max(close.get(&28).copied().unwrap_or(0));
        r.engines_near = r.engines_near.max(close.get(&39).copied().unwrap_or(0) + close.get(&40).copied().unwrap_or(0));
        r.troops_near = r.troops_near.max(mil(&close));
        for (k, v) in &close { let e = peak.entry(*k).or_default(); *e = (*e).max(*v); }
        let s = m.i32(p2 + 0x2ba4);
        if t % 10000 == 9999 || (was == 0 && s != 0) {
            report_force(m, 2, t + 1, was == 0 && s != 0);
        }
        if was == 0 && s != 0 {
            r.launch.get_or_insert(t);
            eprintln!("  {tag} t{:6}: ATTACK launch: siege {} defend {} harass {} military {} army {army:?}", t + 1, m.i32(p2 + 0x30f0), m.i32(p2 + 0x30e8), m.i32(p2 + 0x30ec), mil(&army));
            r.launches.push((t, m.i32(p2 + 0x30f0), m.i32(p2 + 0x30e8), mil(&army), army.clone()));
        }
        was = s;
        // his collapse countdowns (ai::build::stance): economy P+0x38ec sells categories in stages, military P+0x38f0
        // sells decor and workshops while gold < 501
        let (eco, milc) = (m.i32(p2 + 0x38ec), m.i32(p2 + 0x38f0));
        if (eco, milc) != collapse {
            eprintln!("  {tag} t{:6}: collapse economy {eco} military {milc} | strength {}% (P+0x3920 {} / P+0x38e0 {}) | gold {} popularity {} food {} wood {} | P+0x1ac {} P+0xe4 {} P+0x2b1c {}",
                t + 1, m.i16(p2 + 0x39c0), m.i32(p2 + 0x3920), m.i32(p2 + 0x38e0), m.i32(p2 + 0x50c), m.i32(p2 + 0x60), m.i32(p2 + 0x209c), m.i32(p2 + 0x4d8), m.i32(p2 + 0x1ac), m.i32(p2 + 0xe4), m.i32(p2 + 0x2b1c));
            collapse = (eco, milc);
        }
        if t % 250 == 249 {
            let now: std::collections::BTreeMap<i32, i32> = (1..b::SLOTS).filter(|&i| b::state(m, i) == 2 && b::owner(m, i) == 2).map(|i| (i, b::kind(m, i))).collect();
            for (i, k) in &mine { if now.get(i) != Some(k) { *gone.entry(*k).or_default() += 1; } }
            mine = now;
        }
        if t % 2500 == 2499 {
            if !gone.is_empty() { eprintln!("  {tag} t{:6}: his own demolitions so far (building kind: count) {gone:?}", t + 1); }
            // what his knights need: a stable (kind 35, horses), swords (good 22), metal armour (24)
            let stables = (1..b::SLOTS).filter(|&i| b::state(m, i) == 2 && b::owner(m, i) == 2 && b::kind(m, i) == 35).count();
            eprintln!("  {tag} t{:6}: people {} housing {} idle {} tax {} popularity {} houses {}", t + 1, m.i32(p2 + 0x2180), m.i32(p2 + 0x74), m.i32(p2 + 0x2b08), m.i32(p2 + 0x2188), m.i32(p2 + 0x60) / 100,
                (1..b::SLOTS).filter(|&i| b::state(m, i) == 2 && b::owner(m, i) == 2 && b::kind(m, i) == 1).count());
            eprintln!("  {tag} t{:6}: knights {} | stables {stables} swords {} metal armour {} crossbows {} leather {} | barracks {}", t + 1, army.get(&28).copied().unwrap_or(0),
                m.i32(p2 + 0x4d0 + 22 * 4), m.i32(p2 + 0x4d0 + 24 * 4), m.i32(p2 + 0x4d0 + 18 * 4), m.i32(p2 + 0x4d0 + 23 * 4),
                (1..b::SLOTS).filter(|&i| b::state(m, i) == 2 && b::owner(m, i) == 2 && b::kind(m, i) == 9).count());
            let brain = (1..=8u64).map(|k| ai::D + k * 0x6d98).find(|&r| m.i32(r + 4) == 2).unwrap_or(ai::D);
            let st = stats(m, 2);
            eprintln!("  {tag} t{:6}: harass {} defend {} siege {} | mode {} attack {} | gold {} | military {} army {army:?} | near your keep (most) {peak:?} | castle {} steps {}/{} ring {}/{} towers {}/{} crenels {}/{} eco {}/{} archers {} failed {:?}", t + 1, m.i32(p2 + 0x30ec), m.i32(p2 + 0x30e8), m.i32(p2 + 0x30f0), m.i32(p2 + 0x30f8), m.i32(p2 + 0x2ba4), m.i32(p2 + 0x50c), mil(&army), m.i32(brain + 0x10) + 1, st.placed, st.total, st.ring.0, st.ring.1, st.towers.0, st.towers.1, st.crenels.0, st.crenels.1, st.eco.0, st.eco.1, st.on_eco, st.failed);
            peak.clear();
        }
    }
    eprintln!("{tag}: player defeated at {defeated:?}");
    eprintln!("{tag}: contacts before first siege (unit type, role): {before_siege:?}");
    let c = l.mem_ref().i32(player(2) + ai::P_LORD);
    if c > 0 && l.mem_ref().i32(ai::F + (c - 1) as u64 * ai::CFG_STRIDE as u64 + shc_sim::ext::ADAPTIVE_CAMPAIGN as u64) >= 2 {
        assert!(before_siege.iter().all(|&(_, role)| !matches!(role, 7 | 10..=20)),
            "bodyguards or assault troops reached the enemy keep before launch: {before_siege:?}");
    }
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
    Some(r)
}
/// Timing comparison: a lord who never attacks before the cutoff is unfinished.
#[test]
#[ignore = "full idle match on an installed skirmish map"]
fn lindschied_idle_match() {
    let opponent = std::env::var("PROBE_LORD").ok().map(|n| n.parse::<usize>().unwrap());
    first_attack("idle", || opponent.unwrap_or_else(|| {
        BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap()
    })).expect("missing map");
}

fn report_force(m: &Mem, p: i32, t: i32, launching: bool) {
    let r = shc_sim::game::player(p as u32);
    let c = m.i32(r + ai::P_LORD);
    if c < 1 { return; }
    let cfg = ai::F + (c - 1) as u64 * ai::CFG_STRIDE as u64;
    if m.i32(cfg + shc_sim::ext::ADAPTIVE_CAMPAIGN as u64) < 2 { return; }
    let own_goals = ai::strategy::revision(m, p) == 4;
    let buildings = [1, 3, 5, 20, 30, 31, 32, 33, 34, 17, 12, 13, 15, 16].map(|k| ai::build::count_kind(m, p, k, false));
    let goods = [2, 4, 6, 9, 16, 10, 17, 18, 22, 23, 24].map(|k| m.i32(r + 0x4d0 + 4 * k));
    let tax = [0x74, 0x60, 0x2188, 0x218c, 0x2b08, 0x2b0c].map(|o| m.i32(r + o));
    eprintln!("ECON {t} buildings={buildings:?} goods={goods:?} housing/popularity/tax/rations/idle={tax:?}");
    eprintln!("RECRUIT {t} peasants={} allowed={} spend={} mode={} collapse={}", m.i32(r + 0x8c),
        m.i32(r + 0x2b6c), m.i32(r + 0x3974), m.i32(r + 0x30f8), m.i32(r + 0x38f0));
    let st = stats(m, p);
    let force = [0x30e8, 0x3944, 0x2bc0, 0x2bc4, 0x2bcc, 0x2ba8].map(|o| m.i32(r + o));
    eprintln!("FORCE {t} launch={launching} defenders/guards/storm/cover/reserve/engineers={force:?} ring={:?} towers={:?}", st.ring, st.towers);
    if launching && !own_goals {
        let wanted = [0x184, 0x158, 0x260, 0x26c, 0x280, 0x23c].map(|o| m.i32(cfg + o));
        assert!(force.iter().zip(wanted).all(|(&n, goal)| n >= goal), "incomplete force: {force:?} need {wanted:?}");
        let mut roster = std::collections::BTreeMap::new();
        for i in 1..m.i32(shc_sim::units::OBJ) {
            let u = shc_sim::units::u(i);
            if m.i16(u + 0x8c) == 2 && m.i16(u + 0x96) as i32 == p && m.i16(u + 0x2a0) == 0
                && shc_sim::scenario::military(m.i16(u + 0x8e) as i32) {
                let role = m.i16(u + 0x42a);
                if role != 0 { *roster.entry((role, m.i16(u + 0x8e))).or_insert(0) += 1; }
            }
        }
        eprintln!("ROSTER {t} (role, troop): {roster:?}");
        if m.i32(cfg + shc_sim::ext::ADAPTIVE_CAMPAIGN as u64) == 4 && m.i32(shc_sim::ext::HILL_TILE) == 0 {
            // Check live soldiers independently of the AI's bookkeeping.
            let defenders: i32 = roster.iter().filter(|&(&(role, troop), _)|
                matches!(role, 1 | 4) && (22..=28).contains(&troop)).map(|(_, &n)| n).sum();
            assert!(defenders >= wanted[0], "only {defenders} defenders at step {t}");
            for (key, n) in [(7, 27), (16, 27), (17, 23), (19, 27), (10, 30)].into_iter().zip(&wanted[1..]) {
                assert!(roster.get(&key).copied().unwrap_or(0) >= *n, "missing {key:?} at {t}: {roster:?}");
            }
            let gold = m.i32(r + 0x50c);
            let enclosed = shc_sim::hudstate::keep_enclosed(m, p);
            assert!(gold >= 1500 && enclosed, "unsafe launch at {t}: gold={gold} enclosed={enclosed}");
        }
    }
}

/// 1v1 against an idle player on PROBE_MAP / PROBE_SEED for PROBE_TICKS (default 80 000).
/// Check the army and home garrison at the first launch. Print Frederick on the same
/// map and seed for comparison (PROBE_WHO=lind skips him, PROBE_WHO=fred runs only him).
#[test]
#[ignore] // minutes: run explicitly
fn lindschied_attack_timing() {
    // PROBE_LORD=n: only the built-in lord of lobby index n (7 Richard, 8 Frederick, ...), printed as Frederick's is
    if let Some(n) = std::env::var("PROBE_LORD").ok().and_then(|v| v.parse::<usize>().ok()) {
        let Some(f) = first_attack("lord", || n) else { return };
        println!("lord {n}: first attack {:?}, first troop near your keep {:?}; launches {:?}; most near: knights {}, engines {}, troops {}", f.launch, f.near, f.launches, f.knights_near, f.engines_near, f.troops_near);
        return;
    }
    if std::env::var("PROBE_WHO").as_deref() == Ok("fred") {
        let Some(f) = first_attack("fred", || 8) else { return };
        println!("Frederick: first attack {:?}, first troop near your keep {:?}; launches {:?}; most near: knights {}, engines {}, troops {}", f.launch, f.near, f.launches, f.knights_near, f.engines_near, f.troops_near);
        return;
    }
    let Some(d) = first_attack("lind", || BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap()) else { return };
    println!("Lord David: first attack {:?}, first troop near your keep {:?} (ticks, 40 per s); at each launch (tick, siege, defend, military, army): {:?}; most near your keep at once: knights {}, engines {}, troops {}",
        d.launch, d.near, d.launches, d.knights_near, d.engines_near, d.troops_near);
    if std::env::var("PROBE_WHO").as_deref() != Ok("lind") {
        let f = first_attack("fred", || 8).unwrap();
        println!("Frederick: first attack {:?}, first troop near your keep {:?}; launches {:?}; most near: knights {}, engines {}, troops {}", f.launch, f.near, f.launches, f.knights_near, f.engines_near, f.troops_near);
    }
    let (t, siege, defend, mil, _) = d.launches.first().cloned().expect("he never attacks");
    // an idle player is attacked as soon as his starting men stand, but not by a handful and never with an empty keep behind
    assert!(siege >= 12, "first attack at t{t} with {siege} of {mil} men");
    assert!(defend >= 8, "only {defend} defenders left at home at t{t}");
}

/// His reaction when you take a castle building of his (natives::castle_lost_msg, what the sim calls when his gatehouse
/// or a tower falls to you), through the viewer's path: the greeting, then "*2*SK_ANGRY_CASTLE_DAMAGED" (his
/// CustomMedia wav), the message bar line (kind −2 → his text.txt) and his sad reaction video over the minimap.
#[cfg(feature = "live")]
#[test]
fn lindschied_reacts_to_castle_loss() {
    let map = crate::skirmish::maps_dir().join("Crater Lake.map");
    if !map.exists() { return; } // needs the game install
    let dir = folder("react", &[1]);
    let media = dir.join("CustomMedia").join(NAME);
    std::fs::create_dir_all(&media).unwrap();
    let src = Path::new(SRC);
    for f in std::fs::read_dir(src.join("voice")).unwrap().flatten() { std::fs::copy(f.path(), media.join(f.file_name())).unwrap(); }
    for mood in ["angry", "happy", "neutral", "sad"] { std::fs::copy(src.join(format!("video/{mood}.webm")), media.join(format!("{mood}.webm"))).unwrap(); }
    std::fs::copy(src.join("text.txt"), media.join("text.txt")).unwrap();
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let lord = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let lobby = crate::skirmish::Lobby { ais: vec![(lord, 0)], seed: 1234, ..crate::skirmish::Lobby::new(map) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    // full view: the video / message events it checks come out of the draw records (Live::run_tick → ev.scan)
    // the lords walk in after the start; until then every lord line is gated on a live lord unit (built-in or custom)
    for _ in 0..600 { l.step(); }
    assert_ne!(ai::build::lord_unit(l.mem(), 2), 0, "his lord unit is on the map");
    let mut replies = crate::lindschied::Banter::default();
    let now = std::time::Instant::now();
    replies.taunted(now);
    assert!(replies.message(&l.hud(), now + std::time::Duration::from_secs(3), false, false).is_some(), "David answers a skirmish insult");
    let _ = shc_sim::sound::drain();
    shc_sim::units::natives::castle_lost_msg(l.mem(), 2, 1);
    let (mut named, mut videos, mut bars) = (vec![], vec![], vec![]);
    for _ in 0..300 {
        l.step();
        named.extend(shc_sim::sound::drain().into_iter().filter_map(|s| if let shc_sim::sound::Sound::Named(n) = s { Some(n) } else { None }));
        let ev = l.hud().ev;
        if let Some(v) = ev.video.now { if !videos.contains(&v.0) { videos.push(v.0) } }
        if let Some(m) = ev.message { if !bars.contains(&(m.0, m.1)) { bars.push((m.0, m.1)) } }
    }
    println!("named {named:?}, videos {videos:?}, bars {bars:?}");
    let line = named.iter().find_map(|n| custom_lords::split(n)).expect("his line");
    assert!(named.iter().any(|n| n.contains("general_message1")), "the greeting: {named:?}");
    assert_eq!(line, (2, "ANGRY_CASTLE_DAMAGED".into()));
    assert!(custom_lords::wav(2, &line.1).is_some_and(|p| p.ends_with("ANGRY_CASTLE_DAMAGED.wav")), "his wav");
    assert!(bars.contains(&(-2, 6)), "message bar kind -2, line 6: {bars:?}");
    assert_eq!(custom_lords::text(2, &line.1).as_deref(), Some("Stone can be mended. The insult cannot. Wir sehen uns."));
    // his sad clip once exported (set_in_game starts the export; until it is there the generic custom-lord clip)
    let want = custom_lords::video_stem(2, &line.1).unwrap_or_else(|| "bad_soldier_taunt".into());
    assert!(videos.contains(&want), "video {videos:?}, want {want}");
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}


/// REVIEW PROBE (re/LORD_LINDSCHIED_REVIEW.md sections 6..8): REVIEW_SUBJECT (lobby index, 1000 = Lord David) as
/// player 2, REVIEW_OPP as player 3, you idle as player 1, Crater Lake seed 1234, REVIEW_TICKS (default 60 000).
/// Every 2500 ticks: troops by type, engines, gold, food, weapons, iron, popularity, population, castle steps, troop
/// roles / mode / stance, tax, gold in / out, the recruit gate P+0x2b6c and the spend flag P+0x3974; then the economy:
/// buildings by kind as built / unmanned, food stocks, housing, and gold spent since the start by what took it (a
/// drop with a new recruit, a stock that grew = market buy, a new building of his). Each attack launch (P+0x2ba4
/// leaving 0): army at launch and the most of his troops later within 40 tiles of each keep.
#[test]
#[ignore]
fn review_probe() {
    use shc_sim::game::player;
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok());
    let map = crate::skirmish::maps_dir().join("Crater Lake.map");
    let dir = folder(&format!("rev{}", env("REVIEW_SUBJECT").unwrap_or(1000)), &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let lind = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let pick = |v: usize| if v == 1000 { lind } else { v };
    let (subj, opp) = (pick(env("REVIEW_SUBJECT").unwrap_or(1000)), pick(env("REVIEW_OPP").unwrap_or(8)));
    let lobby = crate::skirmish::Lobby { ais: vec![(subj, 0), (opp, 0)], seed: 1234, ..crate::skirmish::Lobby::new(map) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    headless(&mut l);
    let ticks = env("REVIEW_TICKS").unwrap_or(60_000) as i32;
    const UB: u64 = 0x1867e53f0;
    let army = |m: &Mem, p: i16| -> std::collections::BTreeMap<i16, usize> {
        let mut c = std::collections::BTreeMap::new();
        for i in 1..m.i32(UB).max(1) as u64 {
            let u = UB + i * 0x490;
            if m.i16(u + 0x6e4) == 2 && m.i16(u + 0x6ee) == p { *c.entry(m.i16(u + 0x6e6)).or_insert(0) += 1; }
        }
        c
    };
    let xy = |m: &Mem, t: i32| { let y = m.i16(0x183aac234 + t as u64 * 2) as i32; (t - m.i32(0x18402debc + y as u64 * 12), y) };
    let near = |m: &Mem, p: i16, k: u32| -> usize {
        let (kx, ky) = xy(m, m.i32(player(k) + 0x1e0));
        (1..m.i32(UB).max(1) as u64).filter(|&i| {
            let u = UB + i * 0x490;
            let (x, y) = xy(m, m.i32(u + 0x72c));
            m.i16(u + 0x6e4) == 2 && m.i16(u + 0x6ee) == p && matches!(m.i16(u + 0x6e6), 22..=30 | 39..=41) && (x - kx).abs() + (y - ky).abs() < 40
        }).count()
    };
    let g = |m: &Mem, p: u32, k: u64| m.i32(player(p) + 0x4d0 + k * 4);
    let mut was = [0i32; 4];
    let mut peak = [[0usize; 4]; 4]; // [p][keep k] since last sample
    let mut starve = [0; 4];
    let (mut gold_was, mut gold_in, mut gold_out) = ([0i32; 4], [0i32; 4], [0i32; 4]); // gold up / down per window
    let (mut stock_was, mut recruits_was) = (vec![vec![]; 4], [0i32; 4]);
    let mut bld_was = vec![std::collections::BTreeSet::<i32>::new(); 4];
    let mut spent = vec![std::collections::BTreeMap::<String, i32>::new(); 4]; // gold spent since the start by category
    for t in 0..ticks {
        l.step();
        let m = l.mem();
        for p in 2..=3u32 {
            let s = m.i32(player(p) + 0x2ba4);
            if was[p as usize] == 0 && s != 0 {
                let a = army(m, p as i16);
                eprintln!("  t{} p{p} ATTACK launch state {s} siege {} harass {} army {:?}", t + 1, m.i32(player(p) + 0x30f0), m.i32(player(p) + 0x30ec), a);
            }
            was[p as usize] = s;
            for k in 1..=3u32 { if k != p { let n = near(m, p as i16, k); peak[p as usize][k as usize] = peak[p as usize][k as usize].max(n); } }
            if t % 250 == 0 && (10..=13).map(|k| g(m, p, k)).sum::<i32>() == 0 { starve[p as usize] += 1; }
            let (gn, pu) = (m.i32(player(p) + 0x50c), p as usize);
            if gn > gold_was[pu] { gold_in[pu] += gn - gold_was[pu] } else { gold_out[pu] += gold_was[pu] - gn }
            // where gold goes: a drop with a new recruit, a stock that grew (market buy) or a new building of p
            let stock: Vec<i32> = (1..25).map(|k| g(m, p, k)).collect();
            let rec_n = m.i32(0x1887ec0ac + p as u64 * 4);
            if gn < gold_was[pu] && t > 0 {
                let d = gold_was[pu] - gn;
                let mine: std::collections::BTreeSet<i32> = (1..b::SLOTS).filter(|&i| b::state(m, i) != 0 && b::owner(m, i) == p as i32).collect();
                let cat = if rec_n > recruits_was[pu] { "recruit".to_string() }
                    else if let Some(k) = (0..24).find(|&k| stock[k] > stock_was[pu].get(k).copied().unwrap_or(i32::MAX)) { format!("buy{}", k + 1) }
                    else if let Some(&i) = mine.difference(&bld_was[pu]).next() { format!("bld{}", b::kind(m, i)) }
                    else { "other".to_string() };
                *spent[pu].entry(cat).or_default() += d;
                bld_was[pu] = mine;
            }
            (stock_was[pu], recruits_was[pu]) = (stock, rec_n);
            gold_was[pu] = gn;
        }
        if t % 2500 == 2499 {
            for p in 2..=3u32 {
                let a = army(m, p as i16);
                let troops: usize = a.iter().filter(|(k, _)| (22..=30).contains(*k) || (60..=80).contains(*k)).map(|(_, v)| v).sum();
                let eng: usize = a.iter().filter(|(k, _)| (39..=41).contains(*k)).map(|(_, v)| v).sum();
                let s = stats(m, p as i32);
                eprintln!("  t{} p{p} troops {troops} eng {eng} {:?} | gold {} food {} wpn {} (xb {} sw {}) iron {} stone {} wood {} | pop {} people {} | steps {}/{} ring {}/{} failed {} bld {} | near p1 {} p2/3 {} | nofood {} | roles d{} h{} s{} mode {} stance {} leather {} metal {} swords {} | tax {} gold +{} -{} market net {} sold {} recruits {} | may recruit (P+0x2b6c) {} spend {}",
                    t + 1, a.iter().filter(|(k, _)| (22..=41).contains(*k)).collect::<Vec<_>>(), m.i32(player(p) + 0x50c), (10..=13).map(|k| g(m, p, k)).sum::<i32>(),
                    (17..=24).map(|k| g(m, p, k)).sum::<i32>(), g(m, p, 18), g(m, p, 22), g(m, p, 6), g(m, p, 4), g(m, p, 2),
                    m.i32(player(p) + 0x60) / 100, m.i32(player(p) + 0x2180), s.placed, s.total, s.ring.0, s.ring.1, s.failed.len(), s.buildings,
                    peak[p as usize][1], peak[p as usize][if p == 2 { 3 } else { 2 }], starve[p as usize], m.i32(player(p) + 0x30e8), m.i32(player(p) + 0x30ec), m.i32(player(p) + 0x30f0), m.i32(player(p) + 0x30f8), m.i32(player(p) + 0x30f4), g(m, p, 23), g(m, p, 24), g(m, p, 22),
                    m.i32(player(p) + 0x2188), gold_in[p as usize], gold_out[p as usize], m.i32(player(p) + 0x54), m.i32(0x1887ebd88 + p as u64 * 4), m.i32(0x1887ec0ac + p as u64 * 4), m.i32(player(p) + 0x2b6c), m.i32(player(p) + 0x3974));
                // the economy: finished buildings by kind (eStructs) as built / unmanned (worker slots +0x198, vacant +0x19c)
                let mut eco: std::collections::BTreeMap<i32, (usize, usize)> = Default::default();
                for i in 1..b::SLOTS {
                    if b::state(m, i) != 2 || b::owner(m, i) != p as i32 { continue; }
                    let e = eco.entry(b::kind(m, i)).or_default();
                    e.0 += 1;
                    if m.i16(b::rec(i) + 0x198) > 0 && m.i16(b::rec(i) + 0x19c) > 0 { e.1 += 1; }
                }
                let show = [1, 3, 5, 12, 13, 15, 16, 17, 18, 20, 22, 30, 31, 32, 33, 34, 35];
                eprintln!("  t{} p{p} eco (kind: built/unmanned) {} | wheat {} flour {} bread {} cheese {} apples {} ale {} hops {} | housing {} P+0x2b08 {} | spent {:?}", t + 1,
                    show.iter().filter_map(|k| eco.get(k).map(|(n, v)| format!("{k}:{n}/{v}"))).collect::<Vec<_>>().join(" "),
                    g(m, p, 9), g(m, p, 16), g(m, p, 10), g(m, p, 11), g(m, p, 13), g(m, p, 14), g(m, p, 3), m.i32(player(p) + 0x74), m.i32(player(p) + 0x2b08), spent[p as usize]);
                peak[p as usize] = [0; 4];
                (gold_in[p as usize], gold_out[p as usize]) = (0, 0);
            }
        }
    }
    let m = l.mem();
    let r = (1..=8u64).map(|k| ai::D + k * 0x6d98).find(|&r| m.i32(r + 4) == 2).unwrap();
    let mut by: std::collections::BTreeMap<&str, (usize, usize)> = Default::default();
    for e in 1..=m.i32(r + 0x24).max(0) as u64 {
        let e = r + 0x38 + e * 0xc;
        let k = m.i16(e + 2);
        if k == 0 { continue; }
        let x = by.entry(shc_formats::aiv::kind_name(k)).or_default();
        x.1 += 1;
        if m.u8(e) == 3 { x.0 += 1; }
    }
    eprintln!("  END p2 castle (placed/total by kind) {by:?} fit {} reached {}", m.i32(r + 0x14), m.i32(r + 0x18));
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// REVIEW (section 7..8): which of player 2's own finished buildings vanish in the first REVIEW_TICKS (default 15000)
/// ticks, with the tick and the building kind (eStructs). REVIEW_SUBJECT as in review_probe.
#[test]
#[ignore]
fn review_demolish() {
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok());
    let map = crate::skirmish::maps_dir().join("Crater Lake.map");
    let dir = folder(&format!("dem{}", env("REVIEW_SUBJECT").unwrap_or(1000)), &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let lind = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let pick = |v: usize| if v == 1000 { lind } else { v };
    let lobby = crate::skirmish::Lobby { ais: vec![(pick(env("REVIEW_SUBJECT").unwrap_or(1000)), 0), (pick(env("REVIEW_OPP").unwrap_or(8)), 0)], seed: 1234, ..crate::skirmish::Lobby::new(map) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    headless(&mut l);
    let mut had: Vec<(i32, i32)> = vec![(0, 0); b::SLOTS as usize]; // (owner 2 and finished: kind, 0)
    let mut gone: std::collections::BTreeMap<i32, usize> = Default::default();
    for t in 0..env("REVIEW_TICKS").unwrap_or(15_000) as i32 {
        l.step();
        let m = l.mem();
        for i in 1..b::SLOTS {
            let now = if b::state(m, i) == 2 && b::owner(m, i) == 2 { b::kind(m, i) } else { 0 };
            let was = had[i as usize].0;
            if was != 0 && now != was {
                eprintln!("  t{} p2 lost building kind {was} (slot {i}, state now {}, owner now {})", t + 1, b::state(m, i), b::owner(m, i));
                *gone.entry(was).or_insert(0) += 1;
            }
            had[i as usize].0 = now;
        }
    }
    eprintln!("  LOST by kind {gone:?}");
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Smart raids (a custom lord's rule, `shc_sim::ext::SMART_RAIDS`; this test runs an Extended game): 1v1, you idle as player 1 with wheat farms on every
/// spot round your keep (6..60 tiles) where the validator lets one stand, four archers beside every third far one.
/// Over PROBE_TICKS (default 60 000; LINDSCHIED_LORDJSON for a variant, PROBE_MAP / PROBE_SEED): every farm his raid
/// squads set out for is unguarded at that moment (no guard at it or on the straight way), raids cost at most a tenth
/// of the men sent, and a squad whose farm is gone rides home.
#[test]
#[ignore] // minutes: run explicitly
fn lindschied_smart_raids() {
    use shc_sim::{ai::build, ext, game::player, units};
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<i32>().ok());
    // Armenia: farmland round your keep (Crater Lake has room for one farm there)
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Armenia.map".into()));
    if !map.exists() { return; } // needs the game install
    let dir = folder("raids", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let lind = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let lobby = crate::skirmish::Lobby { ais: vec![(lind, 0)], seed: env("PROBE_SEED").unwrap_or(1234), extended: true, ..crate::skirmish::Lobby::new(map) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    headless(&mut l);
    old_david(l.mem(), 2); // his raid squads; 2.3 raids with the waiting army (`ai::army::raze`)
    for _ in 0..100 { l.step(); } // the keeps settle
    let m = l.mem();
    assert!(ext::on(m), "an Extended game");
    let at = ai::F + (2 + 0x1d) * ai::CFG_STRIDE as u64 + ext::SMART_RAIDS as u64;
    assert_ne!(m.i32(at), 0, "his lordjson asks for smart raids");
    let xy = |m: &Mem, t: i32| { let y = m.i16(0x183aac234 + t as u64 * 2) as i32; (t - m.i32(0x18402debc + y as u64 * 12), y) };
    let farms = |m: &Mem| (1..b::SLOTS).filter(|&i| b::owner(m, i) == 1 && b::kind(m, i) == 0x1e && !matches!(b::state(m, i), 0 | 3)).collect::<Vec<_>>();
    let size = shc_sim::mapaction::footprint(0x46);
    let (kx, ky) = l.keep_of(1).map(|(x, y)| (x as i32, y as i32)).expect("your keep");
    let m = l.mem();
    let mut placed: Vec<i32> = vec![];
    for r in (6..=60).step_by(4) {
        for k in 0..(r * 2).max(12) {
            let a = k as f32 * std::f32::consts::TAU / (r * 2).max(12) as f32;
            let (x, y) = (kx + (a.cos() * r as f32) as i32, ky + (a.sin() * r as f32) as i32);
            if placed.iter().any(|&f| { let (fx, fy) = ext::building_xy(m, f); (fx - x).abs().max((fy - y).abs()) < 6 }) { continue; }
            let before = farms(m);
            build::place(m, 1, x, y, 0x46, size, 0xf, true);
            if let Some(&f) = farms(m).iter().find(|f| !before.contains(f)) { placed.push(f); }
            if placed.len() >= 14 { break; }
        }
    }
    let far: Vec<i32> = placed.iter().copied().filter(|&f| { let (x, y) = ext::building_xy(m, f); (x - kx).abs().max((y - ky).abs()) > ext::RAID_TOWER + 4 }).collect();
    for &f in far.iter().step_by(3) {
        let (x, y) = ext::building_xy(m, f);
        for d in 0..4 {
            let t = units::tile(m, x + d % 2, y + 3 + d / 2);
            units::helpers::spawn(m, 1, 1, ((x + d % 2) * 8) as i16, ((y + 3 + d / 2) * 8) as i16, units::height(m, t) as i16, 22);
        }
    }
    l.step();
    let m = l.mem();
    let open: Vec<i32> = placed.iter().copied().filter(|&f| !ext::guarded(m, 1, f)).collect();
    println!("your keep {:?}: {} farms, {} far, unguarded {open:?}", (kx, ky), placed.len(), far.len());
    assert!(placed.len() > open.len() && !open.is_empty(), "need guarded and unguarded farms: {} placed, {} open", placed.len(), open.len());
    let r2 = player(2);
    let party = |m: &Mem, k: u64| raid_group(m, r2, k);
    let mut target = [0i32; 6];
    let mut out = [0i32; 6]; // men the squad set out with
    let (mut sent, mut back) = (0, 0);
    let (mut raids, mut bad, mut homes, mut away) = (vec![], vec![], 0, 0);
    let mut home_due: Vec<(usize, i32)> = vec![]; // (squad slot, tick its farm was done): on its way home
    let mut was_guarded: Vec<(i32, bool)> = placed.iter().map(|&f| (f, true)).collect();
    let mut burned: Vec<(i32, i32, bool)> = vec![]; // (tick, farm, guarded the tick before)
    let mut first_squad = None; // the tick his first raid squad stood
    for t in 0..env("PROBE_TICKS").unwrap_or(60_000) {
        l.step();
        let m = l.mem();
        if first_squad.is_none() && (0..6u64).any(|k| party(m, k) != 0) { first_squad = Some(t); }
        for k in 0..6usize {
            let s = party(m, k as u64);
            let now = if s == 0 { 0 } else { m.i16(GROUPS + s as u64 * 0x688 + 0x64c) as i32 };
            if now != target[k] {
                let men = if s == 0 { 0 } else { m.i16(GROUPS + s as u64 * 0x688 + 0x5c) as i32 };
                if target[k] != 0 { sent += out[k]; back += men.min(out[k]); }
                out[k] = men;
                if now != 0 && home_due.iter().any(|h| h.0 == k) {
                    homes += 1; // set out again: smart raids only leave from home
                    home_due.retain(|h| h.0 != k);
                }
                if now != 0 {
                    if m.i32(at + (ext::ADAPTIVE_CAMPAIGN - ext::SMART_RAIDS) as u64) >= 2 {
                        check_raiders(m, s, men);
                    }
                    let g = ext::guarded(m, b::owner(m, now), now);
                    raids.push((t, k, now, b::kind(m, now), g));
                    if g || !matches!(b::kind(m, now), 3..=7 | 20 | 30..=33) { bad.push((t, k, now)); }
                } else {
                    home_due.push((k, t));
                }
                target[k] = now;
            }
        }
        for (f, g) in was_guarded.iter_mut() {
            if *f == 0 { continue; }
            if matches!(b::state(m, *f), 0 | 3) || b::kind(m, *f) != 0x1e { burned.push((t, *f, *g)); *f = 0; continue; }
            if t % 25 == 0 { *g = ext::guarded(m, 1, *f); }
        }
        if t % 10_000 == 9_999 {
            let sq: Vec<(i32, i32)> = (0..6u64).filter_map(|k| {
                let s = party(m, k);
                (s != 0).then(|| (m.i16(GROUPS + s as u64 * 0x688 + 0x5c) as i32, m.i16(GROUPS + s as u64 * 0x688 + 0x64c) as i32))
            }).collect();
            let from = ext::raid_home(m, 2).unwrap_or((0, 0));
            println!("  t{}: his raid squads (men, target) {sq:?}, harass role {}, your farms with a clear way from his home {:?}", t + 1, m.i32(r2 + 0x30ec), ext::unguarded_farms(m, 1, from));
        }
        if std::env::var_os("RAID_TRACE").is_some() && t % 250 == 0 {
            for &(k, _) in &home_due {
                let s = party(m, k as u64);
                let lead = if s == 0 { 0 } else { m.i16(GROUPS + s as u64 * 0x688 + 0x5a) as i32 };
                if lead == 0 { continue; }
                let ur = units::u(lead);
                println!("    t{t} squad {k}: leader {:?} order/state {} {} target unit {} building {}", xy(m, m.i32(ur + 0xd4)),
                    m.i16(ur + 0x2c0), m.i16(ur + 0x2a4), m.i16(ur + 0x346), m.i16(ur + 0x344));
            }
        }
        home_due.retain(|&(k, done)| {
            if t % 250 != 0 { return true; }
            let s = party(m, k as u64);
            let lead = if s == 0 { 0 } else { m.i16(GROUPS + s as u64 * 0x688 + 0x5a) as i32 };
            if lead == 0 { return false; } // the squad is gone
            let (x, y) = xy(m, m.i32(units::u(lead) + 0xd4));
            let (hx, hy) = ext::raid_home(m, 2).unwrap_or((x, y));
            if (x - hx).abs().max((y - hy).abs()) <= ext::RAID_HOME + 6 {
                println!("  t{}: squad {k} home, {} ticks after its farm", t + 1, t - done);
                homes += 1;
                return false;
            }
            if t - done > 10_000 { // swordsmen walk ~6 tiles per 250 ticks
                println!("  t{}: squad {k} still out at {:?}, home {:?}", t + 1, (x, y), (hx, hy));
                away += 1;
                return false;
            }
            true
        });
    }
    println!("raids (tick, squad, building, kind, guarded): {raids:?}");
    println!("your farms burned (tick, farm, guarded just before): {burned:?}; squads home after a raid: {homes}, still away: {away}; raiders out {sent}, back {back}");
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(bad.is_empty(), "raids on guarded or ineligible buildings: {bad:?}");
    // he must raid unless none of your farms was left by the time his first raid squad stood (his siege burned them)
    let left = |t: i32| placed.len() > burned.iter().filter(|b| b.0 < t).count();
    assert!(!raids.is_empty() || first_squad.is_some_and(|t| !left(t)), "he never raided (first raid squad at {first_squad:?})");
    // (farms that burn under his siege are no raid's: only the raid targets are checked, in `bad`)
    assert!(homes >= away, "squads stay out after their raid: home {homes}, away {away}");
    assert!(sent - back <= (sent / 10).max(1), "raids cost {} of {sent} men", sent - back);
}

/// A scripted player raids his fields: from PROBE_FROM (8 000) on, every 5 000 ticks PROBE_N (6) men of type PROBE_TROOP
/// (26, macemen) appear at his farthest farm, mine or quarry and tear down one building after the other for as long as
/// they live, at most 4 000 ticks. RAIDED lines: how long they lasted, what they destroyed, what it cost him. The player
/// himself cannot be beaten here, or the game would end.
#[test]
#[ignore = "minutes: requires the installed map"]
fn lindschied_defends_his_fields() {
    use shc_sim::{ai::groups, ext, game::player, orders, units};
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Edessa.map".into()));
    let dir = folder("fields", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let lobby = crate::skirmish::Lobby { ais: vec![(david, 0)], seed: arg("PROBE_SEED", 1234), goods: 1, ..crate::skirmish::Lobby::new(map) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    #[cfg(feature = "rival")] // PROBE_SOLO=old: as in `lindschied_duel`
    if std::env::var("PROBE_SOLO").as_deref() == Ok("old") { shc_sim::RIVALS.store(1 << 2, std::sync::atomic::Ordering::Relaxed); }
    headless(&mut l);
    let gap = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
    let at = |m: &Mem, i: i32| { let u = units::u(i); (m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32) };
    let alive = |m: &Mem, i: i32, serial: i32| { let u = units::u(i); m.i32(u + 0x98) == serial && m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 };
    let sites = |m: &Mem| (1..b::SLOTS).filter(|&i| b::owner(m, i) == 2 && b::state(m, i) == 2 && matches!(b::kind(m, i), 1 | 3..=7 | 12..=18 | 20 | 30..=34))
        .map(|i| (i, m.i32(b::rec(i) + 0xd8), ext::building_xy(m, i))).collect::<Vec<_>>();
    let army = |m: &Mem| (1..m.i32(units::OBJ)).filter(|&i| m.i16(units::u(i) + 0x96) == 2 && m.i16(units::u(i) + 0x8c) == 2 && m.i16(units::u(i) + 0x2a0) == 0
        && shc_sim::scenario::military(m.i16(units::u(i) + 0x8e) as i32)).map(|i| (i, m.i32(units::u(i) + 0x98))).collect::<Vec<_>>();
    let (from, n, troop, limit) = (arg("PROBE_FROM", 8000), arg("PROBE_N", 6), arg("PROBE_TROOP", 26), arg("PROBE_TICKS", 40_000));
    let (mut party, mut group, mut start, mut before, mut his): (Vec<(i32, i32)>, i32, i32, Vec<(i32, i32, (i32, i32))>, Vec<(i32, i32)>) = Default::default();
    let mut total = [0; 4];
    let mut deaths = Deaths::default();
    for t in 1..=limit {
        l.step();
        deaths.tick(l.mem_ref(), t);
        if t == 100 { override_config(l.mem(), 2); } // his row is read in with the first tick
        if t < 600 { continue; }
        let m = l.mem();
        let el = ai::build::lord_unit(m, 1);
        assert!(el > 0 && ai::build::lord_unit(m, 2) > 0, "a lord fell at {t}");
        m.set_i32(units::u(el) + 0x3c8, 1_000_000);
        if t % 500 == 0 && ai::strategy::revision(m, 2) == 4 { eprintln!("  {t} raiders={} {}", party.len(), ai::scout::report(m, 2)); report_squads(m, 2, t); }
        if party.is_empty() && t >= from && (t - from) % 5000 == 0 {
            let r = player(2);
            let home = (m.i32(r + 0x1d8), m.i32(r + 0x1dc));
            before = sites(m);
            his = army(m);
            let Some(&(_, _, (x, y))) = before.iter().filter(|s| gap(s.2, home) <= 70).max_by_key(|s| gap(s.2, home)) else { continue };
            group = groups::new_group_top(m, 1);
            for k in 0..n {
                let (ux, uy) = (x - 3 + k % 3, y - 3 - k / 3);
                let i = units::helpers::spawn(m, 1, 1, (ux * 8) as i16, (uy * 8) as i16, units::height(m, units::tile(m, ux, uy)) as i16, troop);
                groups::join(m, i, group);
                party.push((i, m.i32(units::u(i) + 0x98)));
            }
            start = t;
            eprintln!("RAID {t} {n}x{troop} at {x},{y}, {} tiles from his keep; he has {} soldiers", gap((x, y), home), his.len());
        }
        if party.is_empty() { continue; }
        if t < start + 10 { continue; } // a new man joins the world a tick later
        party.retain(|&(i, serial)| alive(m, i, serial));
        if !party.is_empty() && t - start < 4000 {
            // slaves carry torches: each lights the nearest house that does not burn yet
            if troop == 71 && (t - start) % 50 == 1 {
                let mut taken = vec![];
                for &(i, _) in &party {
                    let (here, u) = (at(m, i), units::u(i));
                    let burns = |m: &Mem, k: i32| m.i16(b::rec(k) + 0x2be) != 0;
                    let site = |m: &Mem| units::bld(m, m.i32(u + 0x3a8).max(0)) as i32;
                    if matches!(m.i16(u + 0x2c0), 0x65 | 0x6b) && site(m) > 0 && b::owner(m, site(m)) == 2 && !burns(m, site(m)) { taken.push(site(m)); continue; }
                    let house = (1..b::SLOTS).filter(|&k| b::owner(m, k) == 2 && b::state(m, k) == 2 && !burns(m, k) && !taken.contains(&k) && shc_sim::projectiles::bclass(m, k as i16) == 1).min_by_key(|&k| gap(ext::building_xy(m, k), here));
                    let Some(k) = house else { continue };
                    taken.push(k);
                    let ((x, y), door) = (ext::building_xy(m, k), (m.i16(b::rec(k) + 0x15a) as i32, m.i16(b::rec(k) + 0x15c) as i32));
                    orders::hit_tile(m, i, shc_sim::terrain::row_off(m, door.1) + door.0, shc_sim::terrain::row_off(m, y) + x);
                }
            }
            if troop != 71 && (t - start) % 100 == 1 {
                let here = at(m, party[0].0);
                if let Some(&(site, serial, _)) = sites(m).iter().min_by_key(|s| gap(s.2, here)) { orders::f11da80(m, group, 9, site, serial, 0); }
            }
            continue;
        }
        for (i, _) in party.drain(..) { m.set_i32(units::u(i) + 0x3c8, 1); m.set_i16(units::u(i) + 0x2a0, 1); }
        let left = sites(m);
        let lost = before.iter().filter(|b| !left.iter().any(|l| (l.0, l.1) == (b.0, b.1))).count() as i32;
        let now = army(m);
        let men = his.iter().filter(|h| !now.contains(h)).count() as i32;
        eprintln!("RAIDED {start} lasted={} destroyed={lost} his_losses={men} buildings={}", t - start, left.len());
        for (sum, v) in total.iter_mut().zip([1, t - start, lost, men]) { *sum += v; }
    }
    println!("FIELDS raids={} average_ticks={} destroyed={} his_losses={} people={}", total[0], total[1] / total[0].max(1), total[2], total[3], l.mem_ref().i32(player(2) + 0x2180));
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A scripted player rushes him: at PROBE_FROM (5 000) and every 6 000 ticks after, PROBE_N (20) men, half archers half
/// macemen and half as many again each time, appear 45 tiles from his keep and go for his lord. RUSHED lines: when his
/// first man moved against them, how long they lasted and what they did.
#[test]
#[ignore = "minutes: requires the installed map"]
fn lindschied_survives_a_rush() {
    use shc_sim::{ai::groups, game::player, orders, units};
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Edessa.map".into()));
    let dir = folder("rush", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let lobby = crate::skirmish::Lobby { ais: vec![(david, 0)], seed: arg("PROBE_SEED", 1234), goods: 1, ..crate::skirmish::Lobby::new(map) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    headless(&mut l);
    let gap = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
    let at = |m: &Mem, i: i32| { let u = units::u(i); (m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32) };
    let alive = |m: &Mem, i: i32, serial: i32| { let u = units::u(i); m.i32(u + 0x98) == serial && m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 };
    let health = |m: &Mem| { let u = ai::build::lord_unit(m, 2); if u == 0 { 0 } else { m.i32(units::u(u) + 0x3c8) / 3000 } };
    let army = |m: &Mem| (1..m.i32(units::OBJ)).filter(|&i| m.i16(units::u(i) + 0x96) == 2 && m.i16(units::u(i) + 0x8c) == 2 && m.i16(units::u(i) + 0x2a0) == 0
        && shc_sim::scenario::military(m.i16(units::u(i) + 0x8e) as i32)).collect::<Vec<_>>();
    let (from, limit) = (arg("PROBE_FROM", 5000), arg("PROBE_TICKS", 30_000));
    let mut n = arg("PROBE_N", 20);
    let (mut party, mut groups_, mut start, mut reacted, mut men): (Vec<(i32, i32)>, [i32; 2], i32, Option<i32>, usize) = Default::default();
    let mut fell = None;
    for t in 1..=limit {
        l.step();
        // your lord cannot be beaten here, so David stays at home instead of losing his army on him
        if t == 100 { l.mem().set_i32(ai::F + 31 * ai::CFG_STRIDE as u64 + 351 * 4, 1_000_000); }
        if t < 600 { continue; }
        let m = l.mem();
        let el = ai::build::lord_unit(m, 1);
        if health(m) == 0 { fell = Some(t); break; }
        assert!(el > 0);
        m.set_i32(units::u(el) + 0x3c8, 1_000_000); // the player cannot be beaten here
        let r = player(2);
        let home = (m.i32(r + 0x1d8), m.i32(r + 0x1dc));
        if party.is_empty() && t >= from && (t - from) % 6000 == 0 {
            // the open ground 45 tiles from his keep on the player's side
            let you = (m.i32(player(1) + 0x1d8), m.i32(player(1) + 0x1dc));
            let far = gap(home, you).max(1);
            let base = (home.0 + (you.0 - home.0) * 45 / far, home.1 + (you.1 - home.1) * 45 / far);
            let region = |m: &Mem, x: i32, y: i32| m.i16(0x1850ea620 + units::tile(m, x, y) as u64 * 2);
            let around = region(m, home.0, home.1);
            let spot = (0..15).flat_map(|d| [(d, 0), (-d, 0), (0, d), (0, -d), (d, d), (-d, -d), (d, -d), (-d, d)]).map(|(dx, dy)| (base.0 + dx, base.1 + dy))
                .find(|&(x, y)| (0..36).all(|k| region(m, x + k % 6, y + k / 6) == around)).unwrap_or(base);
            groups_ = [groups::new_group_top(m, 1), 0];
            groups_[1] = groups::new_group_top(m, 1);
            for k in 0..n {
                let (x, y) = (spot.0 + k % 6, spot.1 + k / 6 % 6);
                let i = units::helpers::spawn(m, 1, 1, (x * 8) as i16, (y * 8) as i16, units::height(m, units::tile(m, x, y)) as i16, if k % 2 == 0 { 26 } else { 22 });
                groups::join(m, i, groups_[k as usize % 2]);
                party.push((i, m.i32(units::u(i) + 0x98)));
            }
            (start, reacted, men) = (t, None, army(m).len());
            eprintln!("RUSH {t} {n} men at {spot:?}, his keep at {home:?}; he has {men} soldiers, {} gold", m.i32(r + 0x50c));
            n += n / 2;
        }
        if party.is_empty() || t < start + 10 { continue; }
        party.retain(|&(i, serial)| alive(m, i, serial));
        if (t - start) % 200 == 11 {
            let lord = ai::build::lord_unit(m, 2);
            for g in groups_ { orders::f11da80(m, g, 4, lord, m.i32(units::u(lord) + 0x98), 0); }
        }
        if reacted.is_none() {
            let raiders: Vec<i32> = party.iter().map(|p| p.0).collect();
            if army(m).iter().any(|&i| { let u = units::u(i); m.i16(u + 0x39c) == 4 && raiders.contains(&(m.i16(u + 0x39e) as i32)) || m.i16(u + 0x2c0) == 0x6a }) { reacted = Some(t - start); }
        }
        if party.is_empty() || t - start >= 5900 {
            let now = army(m).len();
            eprintln!("RUSHED {start} reaction={reacted:?} lasted={} left={} his_men={men}->{now} his_lord={}% nearest={}", t - start, party.len(), health(m),
                party.iter().map(|p| gap(at(m, p.0), home)).min().unwrap_or(0));
            for (i, _) in party.drain(..) { m.set_i32(units::u(i) + 0x3c8, 1); m.set_i16(units::u(i) + 0x2a0, 1); }
        }
    }
    println!("RUSHES {}", fell.map_or("he stands".to_owned(), |t| format!("he fell at {t}")));
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Read along with two whole matches: everything David says to a scripted player who raids his farms at minutes 3 and 8,
/// marches on his keep at minute 5 and otherwise sits idle behind a garrison of PROBE_GUARD (20) men. PROBE_LATE: he hires
/// that many more when he sees David's army on the road. SAYS lines carry the time of the match; HEARD counts them. The
/// clock runs at the game's normal 40 steps a second. In the second match he knows the player: he says so, and he
/// remembers what his army was like.
#[test]
#[ignore = "minutes: requires the installed map"]
fn lindschied_talks_through_a_match() {
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    let dir = folder("talk", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    crate::menu::set_opt(crate::lindschied::LEARN, true).unwrap();
    let limit = arg("PROBE_TICKS", 30_000);
    let (first, habits) = talk(&dir, limit);
    assert!(first.iter().any(|l| l.contains("Good morning") || l.contains("Lindschied greets") || l.contains("neighbours") || l.contains("So close")), "no greeting: {first:?}");
    assert_eq!(habits, Default::default(), "a stranger");
    let (second, habits) = talk(&dir, 1500);
    assert!(second.iter().any(|l| ["You again", "met before", "won the last time", "Back for more"].iter().any(|w| l.contains(w))), "he forgot you: {second:?}");
    // half his guards wear armour; whether the raids and the attack came through depends on how long he let him live
    assert!(habits.armour > 300, "{habits:?}");
    println!("HEARD {} lines, then {}; he remembers {habits:?}", first.len(), second.len());
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// One such match: what he said, and what he knew of the player when it began.
fn talk(dir: &std::path::Path, limit: i32) -> (Vec<String>, ai::scout::Habits) {
    use shc_sim::{ai::groups, ext, game::player, orders, units};
    use std::time::{Duration, Instant};
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Edessa.map".into()));
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let lobby = crate::skirmish::Lobby { ais: vec![(david, 0)], seed: arg("PROBE_SEED", 1234), goods: 1, ..crate::skirmish::Lobby::new(map) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    headless(&mut l);
    custom_lords::restore(l.mem_ref());
    l.learning = Some(crate::opponent::Session::start(l.mem(), None, true).expect("he is in the game"));
    let habits = ai::scout::habits(l.mem_ref(), 2);
    let gap = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
    let home = |m: &Mem, p: i32| ext::raid_home(m, p).unwrap_or_default();
    let mut party = |m: &mut Mem, at: (i32, i32), men: &[(i32, i32)]| {
        let g = groups::new_group_top(m, 1);
        let ground = |m: &Mem, x: i32, y: i32| m.i16(0x1850ea620 + units::tile(m, x, y) as u64 * 2);
        let here = home(m, 2);
        let open = ground(m, here.0, here.1);
        let mut spots = (0..30).flat_map(|r| (-r..=r).flat_map(move |d| [(d, -r), (d, r), (-r, d), (r, d)])).map(|(dx, dy)| (at.0 + dx, at.1 + dy));
        for &(ty, n) in men {
            for _ in 0..n {
                let Some((x, y)) = spots.find(|&(x, y)| ground(m, x, y) == open) else { break };
                let h = units::height(m, units::tile(m, x, y)) as i16;
                let i = units::helpers::spawn(m, 1, 1, (x * 8) as i16, (y * 8) as i16, h, ty);
                groups::join(m, i, g);
            }
        }
        g
    };
    let (mut banter, start, mut heard) = (crate::lindschied::Banter::default(), Instant::now(), vec![]);
    let (mut raiders, mut army) = (0, 0);
    let (mut late, mut seen) = (arg("PROBE_LATE", 0), 0);
    let (probe, mut deaths) = (std::env::var("PROBE_REPORT").is_ok(), Deaths::default());
    for t in 1..=limit {
        l.step();
        if probe { deaths.tick(l.mem_ref(), t); }
        if t % 5 != 0 { continue; }
        let hud = l.hud();
        if let Some(line) = banter.message(&hud, start + Duration::from_millis(t as u64 * 25), false, false) {
            eprintln!("SAYS {:2}:{:02} {line}   {:?}", t / 2400, t / 40 % 60, hud.david.map(|v| (v.army, v.at_his_gate, v.at_your_gate, v.you_burnt, v.he_burnt, v.his_health, v.your_health)));
            heard.push(line);
        }
        if hud.end.is_some() { eprintln!("SAYS {:2}:{:02} the match is over: {:?}", t / 2400, t / 40 % 60, hud.end.map(|e| e.result)); break; }
        let m = l.mem();
        let (his, yours) = (home(m, 2), home(m, 1));
        if t == 1000 { party(m, yours, &[(22, arg("PROBE_GUARD", 20) / 2), (27, arg("PROBE_GUARD", 20) / 2)]); }
        if late > 0 && m.i32(player(2) + 0x2ba4) == 6 {
            seen += 5;
            if seen == 1500 { party(m, yours, &[(22, late / 2), (27, late - late / 2)]); late = 0; }
        }
        let sites = |m: &Mem| (1..b::SLOTS).filter(|&i| b::owner(m, i) == 2 && b::state(m, i) == 2 && matches!(b::kind(m, i), 3 | 5 | 20 | 30..=33)).map(|i| (i, ext::building_xy(m, i))).collect::<Vec<_>>();
        if t == 7500 || t == 19_500 {
            if let Some(&(_, at)) = sites(m).iter().filter(|s| gap(s.1, his) <= 70).max_by_key(|s| gap(s.1, his)) { raiders = party(m, (at.0 - 3, at.1 - 3), &[(26, 8)]); }
        }
        if t == 13_500 { army = party(m, (his.0 + (yours.0 - his.0) * 5 / 10, his.1 + (yours.1 - his.1) * 5 / 10), &[(26, 12), (22, 14)]); }
        if t % 200 == 0 && probe {
            report_squads(m, 2, t);
            let foes: Vec<_> = (1..m.i32(units::OBJ)).map(units::u).filter(|&u| m.i16(u + 0x8c) == 2 && m.i16(u + 0x96) == 1 && matches!(m.i16(u + 0x8e), 22..=28))
                .map(|u| (m.i16(u + 0x8e), m.i16(u + 0xc4), m.i16(u + 0xc6), m.i16(u + 0x2c0), m.i32(u + 0x3c8))).collect();
            eprintln!("YOURS {t} (type, x, y, action, health) {foes:?}");
            let near: Vec<_> = (1..m.i32(units::OBJ)).map(units::u).filter(|&u| m.i16(u + 0x8c) == 2 && m.i16(u + 0x96) == 2 && matches!(m.i16(u + 0x8e), 22..=28))
                .map(|u| (m.i16(u + 0x8e), m.i16(u + 0x42a), gap((m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32), his), m.i16(u + 0x39c))).collect();
            let foes: Vec<_> = (1..m.i32(units::OBJ)).map(units::u).filter(|&u| m.i16(u + 0x8c) == 2 && m.i16(u + 0x96) == 1 && m.i16(u + 0x8e) == 26)
                .map(|u| gap((m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32), his)).collect();
            eprintln!("REPORT {t} gold {} burnt {} {} raiders at {foes:?} his (type, role, distance, order) {near:?}", m.i32(player(2) + 0x50c), hud.david.map_or(0, |v| v.you_burnt), ai::scout::report(m, 2));
        }
        if t % 200 == 0 {
            let lead = |m: &Mem, g: i32| m.i16(GROUPS + g as u64 * 0x688 + 0x5a) as i32;
            if raiders > 0 && lead(m, raiders) > 0 {
                let u = units::u(lead(m, raiders));
                let here = (m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32);
                if let Some(&(site, _)) = sites(m).iter().min_by_key(|s| gap(s.1, here)) { orders::f11da80(m, raiders, 9, site, m.i32(b::rec(site) + 0xd8), 0); }
            }
            let lord = ai::build::lord_unit(m, 2);
            if army > 0 && lead(m, army) > 0 && lord > 0 { orders::f11da80(m, army, 4, lord, m.i32(units::u(lord) + 0x98), 0); }
        }
    }
    // the time is up: he takes his notes home as after any other match
    if let Some(mut session) = l.learning.take() {
        l.mem().set_i32(player(1) + 0x2244, 2);
        session.step(l.mem());
    }
    assert!(dir.join("DavidMemory-v1.txt").exists());
    (heard, habits)
}

/// Men for player `p` at his keep, one of `troops` after the other from the `nth` on, for all the gold in the purse. They join
/// the squad `g` (0: a new one). The squad and how many came.
fn recruits(m: &mut Mem, p: i32, g: i32, nth: usize, troops: &[i32], purse: &mut i32) -> (i32, usize) {
    use shc_sim::{ai::groups, ext, units};
    let home = ext::raid_home(m, p).unwrap_or_default();
    let ground = |m: &Mem, x: i32, y: i32| m.i16(0x1850ea620 + units::tile(m, x, y) as u64 * 2);
    let open = ground(m, home.0, home.1);
    let g = if g > 0 { g } else { groups::new_group_top(m, p) };
    let mut spots = (2..30).flat_map(|r| (-r..=r).flat_map(move |d| [(d, -r), (d, r), (-r, d), (r, d)])).map(|(dx, dy)| (home.0 + dx, home.1 + dy)).step_by(3).skip(nth % 97);
    let mut n = 0;
    loop {
        let ty = troops[(nth + n) % troops.len()];
        if *purse < Sparring::price(ty) { return (g, n); }
        let Some((x, y)) = spots.find(|&(x, y)| (1..799).contains(&x) && (1..799).contains(&y) && ground(m, x, y) == open) else { return (g, n) };
        *purse -= Sparring::price(ty);
        n += 1;
        let h = units::height(m, units::tile(m, x, y)) as i16;
        let i = units::helpers::spawn(m, p, p as i16, (x * 8) as i16, (y * 8) as i16, h, ty);
        groups::join(m, i, g);
    }
}

/// A livelier stand-in for a person than the script of `talk`: he earns about what a decent player does and spends it in his
/// own style, hires what he can when he sees David's army, and keeps coming. PROBE_STYLE: 0 turtle, 1 all-round, 2 rusher,
/// 3 raider, 4 late bloomer, 5 sleeper (no soldiers before minute five). PROBE_SKILL (100): his income in percent.
#[derive(Clone)]
struct Sparring { style: usize, skill: i32, purse: [i32; 3], spent: i32, next: [i32; 2], garrison: i32, army: i32, waiting: i32, out: Vec<i32>, raiders: i32, hired: usize, alarm: bool, peaceful: bool, chest: i32 }
impl Sparring {
    /// Shares of his gold for guards, armies and raids, his first attack and raid and how often they come (0: never), and
    /// whom he hires.
    const STYLES: [(&'static str, [i32; 3], [i32; 2], [i32; 2], &'static [i32]); 6] = [
        ("turtle", [90, 10, 0], [24_000, 0], [16_000, 0], &[23, 22, 23, 25, 27]),
        ("all-round", [55, 40, 5], [14_000, 6000], [12_000, 0], &[22, 26, 23, 27, 22, 25]),
        ("rusher", [20, 80, 0], [7000, 0], [8000, 0], &[26, 22, 24, 26]),
        ("raider", [50, 20, 30], [20_000, 5000], [12_000, 3000], &[22, 26, 23]),
        ("late bloomer", [75, 25, 0], [26_000, 0], [9000, 0], &[27, 23, 25, 27]),
        ("sleeper", [60, 40, 0], [22_000, 0], [9000, 0], &[22, 27, 23, 26]),
    ];
    /// Gold for soldiers earned by tick `t`: a little less than David's own village leaves him.
    fn earned(&self, t: i32) -> i32 {
        let steady = |t: i32| 500 + t.min(10_000) * 6 / 100 + (t - 10_000).clamp(0, 10_000) * 25 / 100 + (t - 20_000).max(0) * 40 / 100;
        let t = match self.style { 4 => t * 7 / 10 + (t - 14_000).max(0) * 6 / 10, 5 if t < 12_000 => return 0, _ => t };
        steady(t) * self.skill / 100
    }
    fn price(ty: i32) -> i32 { match ty { 22 => 43, 24 => 28, 25 => 114, 27 => 156, _ => 103 } }

    fn new(style: usize, skill: i32) -> Self {
        Sparring { style, skill, purse: [0; 3], spent: 0, next: [0, 0], garrison: 0, army: 0, waiting: 0, out: vec![], raiders: 0, hired: 0, alarm: false, peaceful: false, chest: 0 }
    }

    /// More men of the squad `g` (0: a new one) at his keep, for all the gold of that share.
    fn hire(&mut self, m: &mut Mem, g: i32, share: usize) -> i32 {
        let (g, n) = recruits(m, 1, g, self.hired, Self::STYLES[self.style].4, &mut self.purse[share]);
        self.hired += n;
        if share == 1 { self.waiting += n as i32; }
        g
    }

    fn step(&mut self, m: &mut Mem, t: i32) {
        use shc_sim::{ext, orders, units};
        let (_, shares, armies, raids, _) = Self::STYLES[self.style];
        if t < 1000 || t % 100 != 0 { return; }
        let earned = self.earned(t);
        for (purse, share) in self.purse.iter_mut().zip(shares) { *purse += (earned - self.spent) * share / 100; }
        self.spent = earned;
        if t == 1000 { self.next = [armies[0], raids[0]]; }
        let gap = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
        let (his, yours) = (ext::raid_home(m, 2).unwrap_or_default(), ext::raid_home(m, 1).unwrap_or_default());
        let lead = |m: &Mem, g: i32| if g > 0 { m.i16(GROUPS + g as u64 * 0x688 + 0x5a) as i32 } else { 0 };
        let at = |m: &Mem, i: i32| { let u = units::u(i); (m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32) };
        // David's men in sight of his castle: everything he has goes into guards, and a little he had put aside
        let near = (1..m.i32(units::OBJ)).filter(|&i| { let u = units::u(i); m.i16(u + 0x96) == 2 && m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0
            && shc_sim::scenario::military(m.i16(u + 0x8e) as i32) && gap(at(m, i), yours) <= 80 && gap(at(m, i), yours) < gap(at(m, i), his) }).count();
        if near >= 6 && !self.alarm {
            self.alarm = true;
            if self.style != 5 || t > 12_000 { self.purse[0] += self.purse[1] + self.purse[2] + 400 * self.skill / 100 + std::mem::take(&mut self.chest); self.purse[1] = 0; self.purse[2] = 0; self.garrison = self.hire(m, self.garrison, 0); }
        } else if near == 0 { self.alarm = false; }
        if t % 600 == 0 {
            self.garrison = self.hire(m, self.garrison, 0);
            self.army = self.hire(m, self.army, 1);
        }
        if self.next[0] > 0 && t >= self.next[0] {
            self.next[0] = if armies[1] > 0 { t + armies[1] } else { t + 9000 };
            if self.waiting >= 5 && near < 6 && !self.peaceful { self.out.push(self.army); (self.army, self.waiting) = (0, 0); }
        }
        if self.next[1] > 0 && t >= self.next[1] && shares[2] > 0 {
            self.next[1] = if raids[1] > 0 { t + raids[1] } else { 0 };
            if lead(m, self.raiders) == 0 && !self.peaceful { self.raiders = self.hire(m, 0, 2); }
        }
        if t % 200 != 0 { return; }
        let lord = ai::build::lord_unit(m, 2);
        self.out.retain(|&g| lead(m, g) > 0);
        if lord > 0 { for &g in &self.out { orders::f11da80(m, g, 4, lord, m.i32(units::u(lord) + 0x98), 0); } }
        if lead(m, self.raiders) > 0 {
            let here = at(m, lead(m, self.raiders));
            let site = (1..b::SLOTS).filter(|&i| b::owner(m, i) == 2 && b::state(m, i) == 2 && matches!(b::kind(m, i), 3 | 5 | 17 | 20 | 30..=33)).min_by_key(|&i| gap(ext::building_xy(m, i), here) - gap(ext::building_xy(m, i), his) / 2);
            if let Some(site) = site { orders::f11da80(m, self.raiders, 9, site, m.i32(b::rec(site) + 0xd8), 0); }
        }
    }
}

/// One match against it. SPAR line: style, who won, when, his buildings and people at the end.
#[test]
#[ignore = "minutes: requires the installed map"]
fn lindschied_spars() {
    use shc_sim::{game::player, units};
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    let dir = folder("spar", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Edessa.map".into()));
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let lobby = crate::skirmish::Lobby { ais: vec![(david, 0)], seed: arg("PROBE_SEED", 1), goods: 1, ..crate::skirmish::Lobby::new(map) };
    // PROBE_SOLO=old: the David of the older commit plays, as in `lindschied_duel`
    #[cfg(feature = "rival")]
    if std::env::var("PROBE_SOLO").as_deref() == Ok("old") { shc_sim::RIVALS.store(1 << 2, std::sync::atomic::Ordering::Relaxed); }
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    // PROBE_KEEP: write the match as a kept one (matches.rs), to try `david study` and `david lessons --matches`, or as a
    // saved game (.sav), to look at his village in the app (`shc-viewer --live`)
    let keep = std::env::var_os("PROBE_KEEP").map(PathBuf::from);
    if keep.is_none() { headless(&mut l); } else { l.view = Some([0, 2, 0, 2]); }
    let mut you = Sparring::new(arg("PROBE_STYLE", 1) as usize % 6, arg("PROBE_SKILL", 100));
    let (limit, probe) = (arg("PROBE_TICKS", 48_000), std::env::var("PROBE_REPORT").is_ok());
    let (mut result, mut marches, mut state) = ("open", vec![], 0);
    for t in 1..=limit {
        l.step();
        if t == 100 { override_config(l.mem(), 2); }
        if t < 600 { continue; }
        let m = l.mem();
        you.step(m, t);
        let now = m.i32(player(2) + 0x2ba4);
        if now == 6 && state != 6 { marches.push(t / 40); }
        state = now;
        if probe && t % 800 == 0 { eprintln!("REPORT {t} people {} tax {} gold {} burnt 0 {}", m.i32(player(2) + 0x2180), m.i32(player(2) + shc_sim::game::P_TAX_LAST), m.i32(player(2) + 0x50c), ai::scout::report(m, 2)); }
        if [1, 2].iter().any(|&p| ai::build::lord_unit(m, p) == 0) { result = if ai::build::lord_unit(m, 2) == 0 { "lost" } else { "won" }; break; }
    }
    if let Some(path) = keep.as_ref().filter(|p| p.extension().is_some_and(|e| e == "sav")) { std::fs::write(path, shc_sim::save::save_game(&mut l.mem_ref().clone(), 0)).unwrap(); }
    else if let (Some(path), Some(mut tap)) = (keep, l.tap.take()) {
        let crate::game_replay::Tap::Rec(r) = &mut tap else { panic!() };
        let mut rep = r.replay(l.mem_ref()).unwrap();
        rep.about = format!("app={}\nlord={NAME}\nresult={}\n", env!("CARGO_PKG_VERSION"), match result { "won" => "lost", "lost" => "won", _ => "left" });
        rep.write_as(&path, true).unwrap();
    }
    let m = l.mem_ref();
    let men = |p| (1..m.i32(units::OBJ)).filter(|&i| m.i16(units::u(i) + 0x96) == p && m.i16(units::u(i) + 0x8c) == 2 && shc_sim::scenario::military(m.i16(units::u(i) + 0x8e) as i32)).count();
    println!("SPAR {} {result} tick={} people={} his_men={} your_men={} marches={marches:?} nonsense={:?}", Sparring::STYLES[you.style].0.replace(' ', "-"), l.tick(), m.i32(player(2) + 0x2180), men(2), men(1), ai::growth::nonsense(m, 2));
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Peace bought in the chat is kept: his army turns round, his torchmen too, nobody touches anything of yours, and when it
/// is over he comes back.
#[test]
fn he_keeps_the_peace() {
    use shc_sim::{ext::WORD, game::player};
    let map = crate::skirmish::maps_dir().join("Edessa.map");
    if !map.exists() { return; } // needs the game install
    let dir = folder("peace", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&crate::skirmish::Lobby { ais: vec![(david, 0)], seed: 1, goods: 1, ..crate::skirmish::Lobby::new(map) }).unwrap());
    headless(&mut l);
    let view = |l: &crate::live::Live| crate::lindschied::view(l.mem_ref(), 2, 1);
    let marches = |l: &mut crate::live::Live, limit: i32| { while l.tick() < limit { l.step(); if l.tick() % 25 == 0 && view(l).on_the_road >= 5 { return true; } } false };
    assert!(marches(&mut l, 12_000), "nobody defends this castle, and he does not come");
    l.mem().set_i32(player(1) + 0x50c, 3000);
    let (price, gold) = (view(&l).price, l.mem_ref().i32(player(2) + 0x50c));
    assert_eq!((price, view(&l).target), (1800, 1), "three fifths of the chest");
    l.game_action4(WORD, 2, 0, price);
    for _ in 0..50 { l.step(); }
    let v = view(&l);
    assert!(v.truce > 11_800 && v.gold < 1400 && l.mem_ref().i32(player(2) + 0x50c) > gold + 1000, "{v:?}");
    for _ in 0..4000 { l.step(); }
    let burnt = view(&l).he_burnt;
    while view(&l).truce > 0 {
        for _ in 0..25 { l.step(); }
        let v = view(&l);
        assert!(v.target == 0 && v.at_your_gate == 0 && v.he_burnt == burnt && v.your_health > 0, "he broke his word: {v:?}");
    }
    let now = l.tick();
    assert!(marches(&mut l, now + 14_000), "the peace is over, and he forgot you");
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two dozen macemen before an ally's keep: his army sets out without being asked, and turns round when they are gone.
#[test]
fn he_helps_his_ally() {
    use shc_sim::{game::player, units};
    let map = crate::skirmish::maps_dir().join("Crossroads.map");
    if !map.exists() { return; } // needs the game install
    let dir = folder("ally", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&crate::skirmish::Lobby { ais: vec![(david, 1), (0, 2)], team: 1, seed: 1, goods: 1, ..crate::skirmish::Lobby::new(map) }).unwrap());
    headless(&mut l);
    let view = |l: &crate::live::Live| crate::lindschied::view(l.mem_ref(), 2, 1);
    let run = |l: &mut crate::live::Live, n: i32| for _ in 0..n { l.step(); };
    run(&mut l, 100);
    l.mem().set_i32(ai::F + 31 * ai::CFG_STRIDE as u64 + 351 * 4, 1_000_000); // no attack of his own
    run(&mut l, 5000);
    assert_eq!((view(&l).helps, view(&l).visitors), (0, 0));
    let m = l.mem();
    let keep = (m.i32(player(1) + 0x1d8), m.i32(player(1) + 0x1dc));
    // a player who can hold out by himself needs no help: this one has lost his garrison
    for u in (1..m.i32(units::OBJ)).map(units::u) { if m.i16(u + 0x96) == 1 && shc_sim::scenario::military(m.i16(u + 0x8e) as i32) { m.set_i16(u + 0x2a0, 1); } }
    let men: Vec<i32> = (0..24).map(|k| {
        let (x, y) = (keep.0 + 12 + k % 6, keep.1 + 12 + k / 6);
        units::helpers::spawn(m, 3, 3, (x * 8) as i16, (y * 8) as i16, units::height(m, units::tile(m, x, y)) as i16, 26)
    }).collect();
    let near = |l: &crate::live::Live| {
        let m = l.mem_ref();
        (1..m.i32(units::OBJ)).map(units::u).filter(|&u| m.i16(u + 0x96) == 2 && m.i16(u + 0x8c) == 2 && ai::scout::marches(m.i16(u + 0x42a)))
            .map(|u| (m.i16(u + 0xc4) as i32 - keep.0).abs().max((m.i16(u + 0xc6) as i32 - keep.1).abs())).min().unwrap_or(999)
    };
    let far = near(&l);
    run(&mut l, 400);
    assert_eq!(view(&l).helps, 1, "{:?}", view(&l));
    run(&mut l, 800);
    assert!(near(&l) + 15 < far, "his men are {} tiles away and were {far}", near(&l));
    for i in men { l.mem().set_i16(units::u(i) + 0x2a0, 1); }
    run(&mut l, 400);
    assert_eq!(view(&l).helps, 0, "nobody left to help against");
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Archers in a yard without a gate, within reach of the place where his men camp among the farms: they move their camp.
/// (Two people shot his knights like that once, from an island with walls across the way in.)
#[test]
fn he_leaves_the_line_of_fire() {
    use shc_sim::{game::player, units};
    let map = crate::skirmish::maps_dir().join("Edessa.map");
    if !map.exists() { return; } // needs the game install
    let dir = folder("fire", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&crate::skirmish::Lobby { ais: vec![(david, 0)], seed: 1, goods: 1, ..crate::skirmish::Lobby::new(map) }).unwrap());
    headless(&mut l);
    for _ in 0..100 { l.step(); }
    l.mem().set_i32(ai::F + 31 * ai::CFG_STRIDE as u64 + 351 * 4, 1_000_000); // no attack of his own
    let gap = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
    let far = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0) * (a.0 - b.0) + (a.1 - b.1) * (a.1 - b.1);
    let at = |m: &Mem, i: i32| (m.i16(units::u(i) + 0xc4) as i32, m.i16(units::u(i) + 0xc6) as i32);
    let home = (l.mem_ref().i32(player(2) + 0x1d8), l.mem_ref().i32(player(2) + 0x1dc));
    // his men on foot or horseback who wait outside his castle
    let camp = |m: &Mem| (1..m.i32(units::OBJ)).filter(|&i| { let u = units::u(i); m.i16(u + 0x96) == 2 && m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0
        && matches!(m.i16(u + 0x8e), 24..=28 | 75) && gap(at(m, i), home) > 24 }).collect::<Vec<_>>();
    while camp(l.mem_ref()).len() < 6 { l.step(); assert!(l.tick() < 20_000, "nobody waits among the farms"); }
    for _ in 0..800 { l.step(); }
    let m = l.mem();
    let men = camp(m);
    let spot = at(m, men[men.len() / 2]);
    // eleven by eleven tiles with a wall around them, 30 to 46 tiles away
    let free = |m: &Mem, (x, y): (i32, i32)| (-6..=6).all(|dx| (-6..=6).all(|dy| units::valid_xy(m, x + dx, y + dy) && { let t = units::tile(m, x + dx, y + dy); units::flags(m, t) & 0x7f30_15b5 == 0 && units::bld(m, t) == 0 }));
    let place = (30..46).flat_map(|d| (-d..=d).flat_map(move |k| [(d, k), (-d, k), (k, d), (k, -d)])).map(|(dx, dy)| (spot.0 + dx, spot.1 + dy))
        .find(|&at| far(at, spot) < 46 * 46 && gap(at, home) > 30 && free(m, at)).expect("room for a yard");
    for (dx, dy) in (-5..=5).flat_map(|dx| (-5..=5).map(move |dy| (dx, dy))).filter(|d: &(i32, i32)| d.0.abs().max(d.1.abs()) == 5) {
        ai::build::place_wall(m, 1, place.0 + dx, place.1 + dy, 25);
    }
    for k in 0..12 {
        let (x, y) = (place.0 + k % 3 - 1, place.1 + k / 3 % 3 - 1);
        units::helpers::spawn(m, 1, 1, (x * 8) as i16, (y * 8) as i16, units::height(m, units::tile(m, x, y)) as i16, 22);
    }
    let serials: Vec<i32> = men.iter().map(|&i| m.i32(units::u(i) + 0x98)).collect();
    for _ in 0..3600 { l.step(); }
    let m = l.mem_ref();
    let alive: Vec<_> = men.iter().zip(&serials).filter(|&(&i, &s)| { let u = units::u(i); m.i32(u + 0x98) == s && m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 }).map(|e| at(m, *e.0)).collect();
    println!("FIRE {} men at {spot:?}, archers at {place:?}: now at {alive:?}", men.len());
    assert!(alive.len() * 4 >= men.len() * 3, "{} of {} left", alive.len(), men.len());
    assert!(alive.iter().all(|&a| far(a, place) > 54 * 54), "out of range");
    custom_lords::set_in_game(2, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The people in a match: whoever has a lord and is no computer lord.
pub(crate) fn people(m: &Mem) -> Vec<i32> { (1..=8).filter(|&q| ai::build::lord_unit(m, q) != 0 && m.i32(shc_sim::game::player(q as u32) + ai::P_LORD) == 0).collect() }

/// Read a kept match (PROBE_REPLAY, matches.rs) the way a trainer would. A STUDY line for each of the people in it: what he
/// had when, his first soldiers and his first visit, what he tore down and lost, how David marched and how it ended.
/// `david study` collects them.
#[test]
#[ignore = "a kept match; see viewer/src/bin/david/lessons.rs"]
fn david_study() {
    use shc_sim::{game::player, units};
    #[derive(Default)]
    struct Person { first: i32, barracks: i32, visit: i32, force: i32, fell: i32, minutes: Vec<String> }
    let path = PathBuf::from(std::env::var_os("PROBE_REPLAY").expect("PROBE_REPLAY=file.shcreplay"));
    crate::skirmish::set_test_profile(folder("study", &[1]));
    let info = crate::game_replay::Info::read(&path).expect("a kept match");
    if info.app != env!("CARGO_PKG_VERSION") { eprintln!("recorded with {}: play it with that version, the game has changed since", info.app); }
    let mut l = crate::game_replay::open(&path).expect("a kept match").0;
    custom_lords::restore(l.mem_ref());
    let david = (1..=8).find(|&p| custom_lords::in_game(p).is_some_and(|c| c.name == NAME)).expect("David is in it") as i32;
    let kinds = |m: &Mem, q: i32, k: &[i32]| (1..b::SLOTS).filter(|&i| b::owner(m, i) == q && b::state(m, i) == 2 && k.contains(&b::kind(m, i))).count();
    let (mut march, mut state, mut last) = (vec![], 0, -1);
    let mut all: Vec<(i32, Person)> = vec![];
    let states = std::env::var_os("PROBE_STATES").map(PathBuf::from);
    while matches!(&l.tap, Some(crate::game_replay::Tap::Play(p)) if !p.done()) {
        l.step();
        let t = l.tick();
        if t % 50 != 0 || t == last { continue; } // `last`: the game was paused
        last = t;
        let m = l.mem_ref();
        // PROBE_STATES=FOLDER: the match at every minute, for `david sieges`. A recording is lost with the next David, these are not.
        if let Some(to) = states.as_ref().filter(|_| t % 2400 == 0) { std::fs::write(to.join(format!("{}-{t:06}.state", path.file_stem().unwrap().to_string_lossy())), crate::game_replay::snapshot(m)).unwrap(); }
        if all.is_empty() { all = people(m).into_iter().map(|q| (q, Person::default())).collect(); }
        let f = ai::scout::look(m, david);
        let now = m.i32(player(david as u32) + 0x2ba4);
        if now == 6 && state != 6 { march.push(t / 40); }
        state = now;
        for (q, h) in &mut all {
            let (q, s) = (*q, f[*q as usize]);
            if h.fell > 0 { continue; }
            if ai::build::lord_unit(m, q) == 0 { h.fell = t; continue; }
            if h.first == 0 && s.all >= 200 { h.first = t; }
            if h.barracks == 0 && kinds(m, q, &[8, 9]) > 0 { h.barracks = t; }
            if s.near >= 60 { if h.visit == 0 { h.visit = t; } if t < h.visit + 2400 { h.force = h.force.max(s.near); } }
            if t % 4800 == 0 {
                let mut men = std::collections::BTreeMap::new();
                for i in 1..m.i32(units::OBJ) { let u = units::u(i); if m.i16(u + 0x96) as i32 == q && m.i16(u + 0x8c) == 2 && shc_sim::scenario::military(m.i16(u + 0x8e) as i32) { *men.entry(m.i16(u + 0x8e)).or_insert(0) += 1; } }
                h.minutes.push(format!("{}min player={q} people={} gold={} towers={} farms={} wells={} army={} men={men:?} david={} with {} people", t / 2400, m.i32(player(q as u32) + 0x2180), m.i32(player(q as u32) + 0x50c),
                    kinds(m, q, &[45, 46, 74, 75, 76, 77, 78]), kinds(m, q, &[30, 31, 32, 33]), kinds(m, q, &[27]), s.all, f[david as usize].all, m.i32(player(david as u32) + 0x2180)));
            }
        }
    }
    for (q, h) in &all {
        for line in &h.minutes { eprintln!("  {line}"); }
        let v = crate::lindschied::view(l.mem_ref(), david, *q);
        println!("STUDY map={} app={} player={q} of={} result={} seconds={} barracks={} soldiers={} visit={} force={} fell={} burnt={} lost={} marches={march:?}", info.map.replace(' ', "_"), info.app, all.len(),
            info.result, l.tick() / 40, h.barracks / 40, h.first / 40, h.visit / 40, h.force, h.fell / 40, v.you_burnt, v.he_burnt);
    }
}

/// Interrupt real production with the game's stop-work command. Keep
/// both continuations out of the tournament: only this fixture may
/// intervene in the economy. No stock or delivery counters are injected.
#[test]
#[ignore = "requires installed Armenia map, save and replay snapshots"]
fn lindschied_iron_interruption() {
    use shc_sim::{ai::strategy, commands, game::player};
    use crate::{game_replay, live::Live};
    let dir = folder("iron", &[1,2,3,4,5,6,7,8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let map = crate::skirmish::maps_dir().join("Armenia.map");
    let lobby = crate::skirmish::Lobby {
        ais: vec![(david, 1), (3, 2)], keeps: Some([0, 1, -10, -10, -10, -10, -10, -10]),
        seed: 1234, goods: 1, outposts: false, ..crate::skirmish::Lobby::new(map.clone())
    };
    let mut setup = crate::skirmish::setup_at(&lobby, 1);
    setup.humans.clear();
    let mut m = Mem::default();
    shc_sim::terrain::init_static(&mut m);
    shc_sim::setup::new_skirmish(&mut m, &setup, &std::fs::read(map).unwrap(), 1, Some(lobby.seed));
    old_david(&mut m, 1);
    let mut l = Live::from_mem(m);
    headless(&mut l);
    let metrics = |l: &Live| strategy::metrics(l.mem_ref(), 1);
    for _ in 0..60000 {
        l.step();
        if l.tick() >= 32000 && metrics(&l)[3] >= 2 { break; }
    }
    assert_eq!(strategy::revision(l.mem_ref(), 1), 3);
    eprintln!("Iron before interruption: {} {:?}", l.tick(), metrics(&l));
    assert!(metrics(&l)[3] >= 2 && metrics(&l)[4] == 0);
    // The AI itself reopens workplaces. Maintain the interruption until
    // the branch point and only keep imposing it on the closed branch.
    let mines = |l: &mut Live, stopped: bool| {
        if (l.mem_ref().u8(player(1) + 0x2194 + 5) != 0) != stopped {
            commands::execute(l.mem(), 1, 0x2b, &5i16.to_le_bytes());
        }
    };
    for _ in 0..10000 {
        mines(&mut l, true);
        l.step();
        if metrics(&l)[4] == 1 { break; }
    }
    let paused = metrics(&l);
    eprintln!("Iron interrupted: {} {paused:?}", l.tick());
    assert!(paused[2] >= 6 && paused[4] == 1);
    let bytes = |m: &Mem| m.slice(strategy::address(1), strategy::MEMORY.len() * 4).to_vec();
    let before = bytes(l.mem_ref());
    let save = shc_sim::save::save_game(&mut l.mem_ref().clone(), 0);
    let mut loaded = Mem::default();
    shc_sim::world::load_save(&mut loaded, &save).unwrap();
    assert_eq!(bytes(&loaded), before);
    custom_lords::set_in_game(1, None);
    custom_lords::restore(&loaded);
    assert_eq!(custom_lords::in_game(1).unwrap().version, "2.2-fund", "a save knows its David");
    let snap = game_replay::snapshot(&loaded);
    let hash = game_replay::state_hash(&loaded);
    let sync = |m: &mut Mem| shc_sim::mp::sync_check(m).unwrap()[12];
    let sum = sync(&mut loaded);
    loaded.set_i32(strategy::address(1), paused[1] + 1);
    assert_ne!(sync(&mut loaded), sum);
    assert_ne!(game_replay::state_hash(&loaded), hash);
    let branch = |restart: bool| {
        let m = game_replay::restore(&snap);
        assert_eq!(game_replay::state_hash(&m), hash);
        let mut l = Live::from_mem(m);
        headless(&mut l);
        mines(&mut l, !restart);
        let mut first = None;
        let mut restored = None;
        for dt in 1..=24000 {
            if !restart { mines(&mut l, true); }
            l.step();
            let s = metrics(&l);
            if first.is_none() && s[1] > paused[1] {
                assert_eq!(s[4], 1, "one delivery should not end trade");
                first = Some(dt);
            }
            if restored.is_none() && s[4] == 0 {
                assert!(s[3] >= 2);
                restored = Some(dt);
            }
        }
        eprintln!("Mine restart={restart} first={first:?} restored={restored:?} final={:?}", metrics(&l));
        assert_eq!(first.is_some(), restart);
        assert_eq!(restored.is_some(), restart);
        (metrics(&l), game_replay::state_hash(l.mem_ref()))
    };
    let closed = branch(false);
    let open = branch(true);
    assert_ne!(closed, open);
    assert_eq!(open, branch(true), "repeat the same replay branch");
    custom_lords::set_in_game(1, None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "local skirmish learning, native save and replay"]
fn david_learning_session() {
    use crate::{game_replay::{self, Player, Tap}, live::Live, opponent::Session};
    let dir=folder("learning",&[1,2,3,4,5,6,7,8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let id=BASE+custom_lords::names().iter().position(|n| n==NAME).unwrap();
    let map=crate::skirmish::maps_dir().join("Edessa.map");
    let lobby=crate::skirmish::Lobby{ais:vec![(id,0)],seed:1146,..crate::skirmish::Lobby::new(map)};
    let start=|| Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    let mut live=start();
    headless(&mut live);
    assert!(Session::start(live.mem(),None,true).is_some());
    crate::menu::set_opt(crate::lindschied::LEARN,false).unwrap();
    assert!(Session::start(live.mem(),None,true).is_none());
    live.tap=Some(Tap::record());
    crate::menu::set_opt(crate::lindschied::LEARN,true).unwrap();
    live.learning=Some(Session::start(live.mem(),None,true).expect("David enemy"));
    for _ in 0..4200 {live.step();}
    let snapshot=live.learning.as_ref().unwrap().snapshot();
    let path=dir.join("learn.sav");
    live.save(&path).unwrap();
    crate::saves::wait(&path);
    let (mut saved,meta)=crate::saves::load(&path).unwrap();
    custom_lords::restore(&saved);
    let restored=Session::start(&mut saved,meta.learning.as_deref(),false).unwrap();
    assert_eq!(restored.snapshot(),snapshot);
    // A changed lookout byte must replay even with the local option off.
    live.mem().set_u8(shc_sim::ext::WATCH+2,1);
    live.step();
    let m=live.mem_ref().clone();
    let Some(Tap::Rec(rec))=&mut live.tap else {panic!()};
    let replay=rec.replay(&m).unwrap();
    let mut playback=Live::from_mem(game_replay::restore(&replay.start));
    playback.tap=Some(Tap::Play(Player::new(replay)));
    crate::menu::set_opt(crate::lindschied::LEARN,false).unwrap();
    while matches!(&playback.tap,Some(Tap::Play(p)) if !p.done()) {playback.step();}
    assert_eq!(playback.mem_ref().u8(shc_sim::ext::WATCH+2),1);
    assert_eq!(game_replay::state_hash(playback.mem_ref()),game_replay::state_hash(&m));
    crate::menu::set_opt(crate::lindschied::LEARN,true).unwrap();
    // Terminal flag only in this lifecycle test. No gameplay score.
    live.mem().set_i32(shc_sim::game::player(1)+0x2244,2);
    let mut session=live.learning.take().unwrap();
    assert!(!session.step(live.mem()));
    assert!(dir.join("DavidLearning-v1.txt").exists());
    let (games, reviews) = crate::opponent::progress();
    assert_eq!(games, 1);
    assert!(reviews > 0);
    let mut again=start();
    let next = Session::start(again.mem(),None,true).unwrap();
    assert_eq!(next.profile_counts(), (games, reviews));
    custom_lords::set_in_game(2,None);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Generate causal, per-rival observations. Do not turn the last incomplete
/// prediction window (death or time limit) into a negative label.
#[test]
#[ignore = "AI-only opponent training; installed maps"]
fn opponent_arena() {
    use crate::opponent::{Learner, PERIOD};
    let arg = |key| std::env::var(key).unwrap();
    let dir = folder("arena", &[1,2,3,4,5,6,7,8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let map = crate::skirmish::maps_dir().join(arg("ARENA_MAP")+".map");
    let roster: Vec<usize> = arg("ARENA_LORDS").split(',').map(|s|s.parse().unwrap()).collect();
    let n=roster.len()+1;
    assert!((2..=7).contains(&n) && crate::skirmish::start_positions(&map).unwrap()>=n as i32);
    let index: usize = arg("ARENA_SLOT").parse().unwrap();
    let mut ais: Vec<_> = roster.iter().map(|&id| (id,0)).collect();
    ais.insert(index,(david,0));
    let p=index as i32+1;
    let lobby=crate::skirmish::Lobby {ais, keeps:Some(std::array::from_fn(|i| if i<n { i as i32 } else { -10 })),
        seed:arg("ARENA_SEED").parse().unwrap(), goods:1, outposts:false, ..crate::skirmish::Lobby::new(map.clone())};
    let mut setup=crate::skirmish::setup_at(&lobby,1);
    setup.humans.clear();
    assert_eq!(setup.ais.len(),n);
    let mut m=Mem::default();
    shc_sim::terrain::init_static(&mut m);
    shc_sim::setup::new_skirmish(&mut m,&setup,&std::fs::read(map).unwrap(),1,Some(lobby.seed));
    let mut live=crate::live::Live::from_mem(m);
    headless(&mut live);
    live.tap=None;
    let mode=arg("ARENA_MODE");
    let mut histories=[Learner::default(); 9];
    let mut state=0;
    let limit:i32=arg("ARENA_TICKS").parse().unwrap();
    for t in 1..=limit {
        live.step();
        if t<600 {continue;}
        let m=live.mem_ref();
        let alive=|q| ai::build::lord_unit(m,q)!=0;
        let others=(1..=n as i32).filter(|&q| q!=p && alive(q)).count();
        if t==600 {
            assert!(alive(p) && others==n-1);
            for q in 1..=n as u64 { assert_eq!(m.i32(0x188571bbc+4*q),-1); }
            eprintln!("SETUP fit={} slot={p} foes={roster:?} revision={}",stats(m,p).fit,ai::strategy::revision(m,p));
        }
        let current=m.i32(shc_sim::game::player(p as u32)+0x2ba4);
        if state==0 && current!=0 && alive(p) { report_force(m,p,t,true); report_castle(m,p,t,0); }
        state=current;
        let mut warning=(0,0);
        if t%PERIOD==0 && alive(p) {
            for q in 1..=n as i32 {
                if q==p || !alive(q) { continue; }
                let (x,contact,prob)=histories[q as usize].observe(m,p,q,t,mode=="learn").unwrap();
                eprintln!("OBS {t} {q} {} {x:?}",contact as u8);
                if mode!="observe" {
                    eprintln!("FORECAST {t} {q} {prob}");
                    if !contact && prob>=crate::opponent::ALERT { warning=warning.max((prob,q)); }
                }
            }
        }
        let done= !alive(p) || others==0 || t==limit;
        if t%10000==0 || done { report_castle(m,p,t,0); }
        if done {
            eprintln!("ADVANCE orders={}",m.u32(shc_sim::ext::WATCH_ORDERS+4*p as u64));
            let result=match (alive(p),others) { (false,0)=>"draw",(false,_)=>"loss",(true,0)=>"win",_=>"timeout" };
            eprintln!("ARENA {result} tick={t} remaining={others}");
            break;
        }
        if t%PERIOD==0 {live.mem().set_u8(shc_sim::ext::WATCH+p as u64, warning.1 as u8);}
    }
    custom_lords::set_in_game(p as usize,None);
    let _=std::fs::remove_dir_all(&dir);
}

/// Rotate the three keeps to exercise target selection separately from
/// the duel results. A lord eliminated by the third side isn't a duel win.
#[test]
#[ignore = "three-way conquest on an installed skirmish map"]
fn lindschied_three_way() {
    use shc_sim::game::player;
    let dir = folder("three-way", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let mut ais = vec![(david, 1), (3, 2), (4, 3)]; // Wolf, Saladin
    let rotate = std::env::var("PROBE_ROTATE").map_or(0, |v| v.parse::<usize>().unwrap());
    assert!(rotate < 3);
    ais.rotate_right(rotate);
    let pd = rotate as i32 + 1;
    let map = crate::skirmish::maps_dir().join("Crater Lake.map");
    let lobby = crate::skirmish::Lobby {
        ais, keeps: Some([0, 1, 2, -10, -10, -10, -10, -10]), seed: 1234, goods: 1, outposts: false,
        ..crate::skirmish::Lobby::new(map.clone())
    };
    let mut setup = crate::skirmish::setup_at(&lobby, 1);
    setup.humans.clear();
    let mut m = Mem::default();
    shc_sim::terrain::init_static(&mut m);
    shc_sim::setup::new_skirmish(&mut m, &setup, &std::fs::read(map).unwrap(), 1, Some(lobby.seed));
    let mut l = crate::live::Live::from_mem(m);
    headless(&mut l);
    let r = player(pd as u32);
    let mut last = (0, 0, 0);
    let mut alive = [true; 3];
    for t in 1..=160000 {
        l.step();
        if t < 600 { continue; }
        let m = l.mem_ref();
        let now = [1, 2, 3].map(|p| ai::build::lord_unit(m, p) != 0);
        if t == 600 {
            assert_eq!(now, [true; 3]);
            for p in 1..=3 { assert_eq!(m.i32(0x188571bbc + p * 4), -1); }
        }
        let current = (m.i32(r + 0x2bd4), m.i32(r + 0x2bd8), m.i32(r + 0x2ba4));
        if current != last || now != alive || t % 10000 == 0 {
            let (nearest, target, state) = current;
            eprintln!("CHOICE {t} slot={pd} nearest={nearest} target={target} state={state} alive={now:?}");
            assert_ne!(target, pd);
            if state != 0 && last.2 == 0 {
                assert!(now[(target - 1) as usize]);
                report_force(m, pd, t, true);
            }
            if t % 10000 == 0 { report_force(m, pd, t, false); }
            last = current;
            alive = now;
        }
        let over = !now[rotate] || now.iter().filter(|&&a| a).count() == 1;
        if over || t % 1000 == 0 { report_castle(m, pd, t, 0); }
        if over { break; }
    }
    custom_lords::set_in_game(pd as usize, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What he costs: the longest tick and the average with PROBE_PLAYERS (8) Davids on one map, against as many Fredericks.
#[test]
#[ignore = "timing; run alone on a quiet machine"]
fn lindschied_thinks_fast_enough() {
    let n = std::env::var("PROBE_PLAYERS").ok().map_or(8, |v| v.parse::<i32>().unwrap());
    let dir = folder("timing", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Green Haven.map".into()));
    for (name, lord) in [("Frederick", 8), ("David", david)] {
        let lobby = crate::skirmish::Lobby { ais: (0..n).map(|k| (lord, k + 1)).collect(), keeps: Some(std::array::from_fn(|k| if (k as i32) < n { k as i32 } else { -10 })), seed: 7, goods: 1, outposts: false, ..crate::skirmish::Lobby::new(map.clone()) };
        let mut setup = crate::skirmish::setup_at(&lobby, 1);
        setup.humans.clear();
        let mut m = Mem::default();
        shc_sim::terrain::init_static(&mut m);
        shc_sim::setup::new_skirmish(&mut m, &setup, &std::fs::read(&map).unwrap(), 1, Some(7));
        let mut l = crate::live::Live::from_mem(m);
        headless(&mut l);
        let mut times = vec![];
        for _ in 0..12_000 {
            let clock = std::time::Instant::now();
            l.step();
            times.push(clock.elapsed().as_micros() as u32);
        }
        times.sort_unstable();
        println!("TIMING {n} x {name}: average {} us, 99 of 100 ticks under {} us, longest {} us", times.iter().map(|&t| t as u64).sum::<u64>() / times.len() as u64, times[times.len() * 99 / 100], times[times.len() - 1]);
        for p in 1..=8 { custom_lords::set_in_game(p, None); }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Everybody against everybody, or PROBE_TEAMS alliances: David and PROBE_PLAYERS - 1 (3) other lords, picked by PROBE_SEED,
/// on PROBE_MAP. The FELL lines say who fell when, MELEE how it ended for him.
#[test]
#[ignore = "minutes: requires the installed map"]
fn lindschied_free_for_all() {
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    let dir = folder("melee", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Crossroads.map".into()));
    let n = arg("PROBE_PLAYERS", 4).min(crate::skirmish::start_positions(&map).expect("not a skirmish map"));
    let mut dice = (arg("PROBE_SEED", 1) as u64).wrapping_mul(0x9e3779b97f4a7c15) | 1;
    let mut roll = |n: u64| { dice ^= dice << 13; dice ^= dice >> 7; dice ^= dice << 17; (dice >> 11) % n };
    let mut lords: Vec<usize> = vec![];
    while (lords.len() as i32) < n - 1 { let l = roll(27) as usize; if !lords.contains(&l) { lords.push(l); } }
    let me = roll(n as u64) as usize;
    lords.insert(me, david);
    let teams = arg("PROBE_TEAMS", n);
    let lobby = crate::skirmish::Lobby {
        ais: lords.iter().enumerate().map(|(k, &l)| (l, k as i32 % teams + 1)).collect(), keeps: Some(std::array::from_fn(|k| if (k as i32) < n { k as i32 } else { -10 })),
        seed: arg("PROBE_SEED", 1), goods: 1, outposts: false, ..crate::skirmish::Lobby::new(map.clone())
    };
    let mut setup = crate::skirmish::setup_at(&lobby, 1);
    setup.humans.clear();
    let mut m = Mem::default();
    shc_sim::terrain::init_static(&mut m);
    shc_sim::setup::new_skirmish(&mut m, &setup, &std::fs::read(map).unwrap(), 1, Some(lobby.seed));
    let mut l = crate::live::Live::from_mem(m);
    headless(&mut l);
    let name = |p: i32| crate::skirmish::LORDS.get(lords[p as usize - 1]).map_or(NAME, |n| n);
    let me = me as i32 + 1;
    let mut standing: Vec<i32> = (1..=n).collect();
    let (limit, clock) = (arg("PROBE_TICKS", 60_000), std::time::Instant::now());
    let mut result = "timeout";
    let mut last = 0;
    for t in 1..=limit {
        l.step();
        last = t;
        if t == 100 { override_config(l.mem(), me); }
        if t < 600 || t % 25 != 0 { continue; }
        let m = l.mem_ref();
        for p in standing.extract_if(.., |p| ai::build::lord_unit(m, *p) == 0) { eprintln!("FELL {t} {}", name(p)); }
        if t % arg("PROBE_STEP", 2500) == 0 && standing.contains(&me) {
            let r = shc_sim::game::player(me as u32);
            eprintln!("  {t} {} left; {}", standing.len(), ai::scout::report(m, me));
            eprintln!("  {t} gold={} housing={} popularity={} tax={} rations={} food={}", m.i32(r + 0x50c), m.i32(r + 0x74), m.i32(r + 0x60), m.i32(r + 0x2188), m.i32(r + 0x218c), m.i32(r + 0x209c));
            eprintln!("  {t} watch {}", ai::army::watch(m, me));
            if m.i32(r + 0x2ba4) == 6 { eprintln!("  {t} strike {}", ai::army::report(m, me)); }
            if std::env::var("PROBE_CASTLEMAP").is_ok_and(|v| v == t.to_string()) { eprintln!("{}", ai::army::castle_map(m, me)); }
            let line = ai::growth::report(l.mem(), me);
            eprintln!("  {t} {line}");
        }
        let m = l.mem_ref();
        if !standing.contains(&me) { result = "loss"; break; }
        if standing.iter().all(|p| (p - me) % teams == 0) { result = "win"; break; }
    }
    println!("MELEE {result} tick={last} beaten={} of {} {:.0} ticks/s", n - standing.len() as i32 - (result == "loss") as i32, n - 1, last as f64 / clock.elapsed().as_secs_f64());
    custom_lords::set_in_game(me as usize, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two AI keeps, no idle human to draw attacks. Run both PROBE_SWAP values:
/// maps often give one side a shorter road to farmland or iron.
#[test]
#[ignore = "full AI duel on an installed skirmish map"]
fn lindschied_duel() {
    use shc_sim::{game::player, units};
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    let castle = arg("PROBE_CASTLE", 0);
    assert!((0..=8).contains(&castle));
    let layouts = if castle == 0 { (1..=8).collect() } else { vec![castle as usize] };
    let dir = folder("duel", &layouts);
    // PROBE_RIVAL: another personality of his (say 2.2) with the same castles, instead of a built-in lord
    if let Some(cfg) = std::env::var_os("PROBE_RIVAL") {
        let (his, rival) = (dir.join("CustomLords").join(NAME), dir.join("CustomLords/Rival"));
        std::fs::create_dir_all(&rival).unwrap();
        for f in std::fs::read_dir(his).unwrap().flatten().filter(|f| f.path().extension().is_none_or(|e| e != "lordjson")) { std::fs::copy(f.path(), rival.join(f.file_name())).unwrap(); }
        std::fs::copy(cfg, rival.join("Rival.lordjson")).unwrap();
    }
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let david = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let foe = custom_lords::names().iter().position(|n| n == "Rival").map_or(arg("PROBE_LORD", 3) as usize, |k| BASE + k);
    let swap = arg("PROBE_SWAP", 0) != 0;
    let (pd, pf) = if swap { (2, 1) } else { (1, 2) };
    let name = std::env::var("PROBE_MAP").unwrap_or("Edessa.map".into());
    let map = crate::skirmish::maps_dir().join(&name);
    let lobby = crate::skirmish::Lobby {
        ais: if swap { vec![(foe, 1), (david, 2)] } else { vec![(david, 1), (foe, 2)] },
        keeps: Some([0, 1, -10, -10, -10, -10, -10, -10]),
        seed: arg("PROBE_SEED", 1234), goods: arg("PROBE_GOODS", 1), outposts: arg("PROBE_OUTPOSTS", 0) != 0, // a normal game has them
        ..crate::skirmish::Lobby::new(map.clone())
    };
    let mut setup = crate::skirmish::setup_at(&lobby, 1);
    setup.humans.clear();
    let mut m = Mem::default();
    shc_sim::terrain::init_static(&mut m);
    let bytes = std::fs::read(map).unwrap();
    eprintln!("MAP checksum={}", crate::map_share::checksum(&bytes));
    shc_sim::setup::new_skirmish(&mut m, &setup, &bytes, 1, Some(lobby.seed));
    // PROBE_SOLO=old: the David of the older commit plays (`david versus` builds such a harness)
    #[cfg(feature = "rival")]
    if std::env::var("PROBE_SOLO").as_deref() == Ok("old") { shc_sim::RIVALS.store(1 << pd, std::sync::atomic::Ordering::Relaxed); }
    let mut l = crate::live::Live::from_mem(m);
    headless(&mut l);
    let hp = |m: &Mem, p| {
        let u = ai::build::lord_unit(m, p);
        if u == 0 { 0 } else { m.i32(units::u(u) + 0x3c8) }
    };
    let mut low = [100; 2];
    let mut initial = [0; 2];
    let mut attacks = [0; 2];
    let mut state = [0; 2];
    let mut result = "timeout";
    let limit = arg("PROBE_TICKS", 80000);
    let mut peaks = [0; 5];
    let mut raids = [(0, 0, 0); 6];
    let check_raids = custom_lords::find(NAME).unwrap().config[304] >= 2;
    let mut held = [0; 13];
    let mut alone = [0; 13];
    let mut clear = 0;
    let mut last_strategy = [0; 13];
    let mut hungry = 0;
    // The setup survey is independent of later construction, trading
    // and combat. Only these observations enter the offline policy test.
    let r = player(pd as u32);
    let survey = [0x3982, 0x3984, 0x3986, 0x3988, 0x398a].map(|off| l.mem_ref().i16(r + off));
    eprintln!("SURVEY trees/farms/stone/iron/pitch={survey:?}");
    override_config(l.mem(), pd);
    let mut growth = [Growth::default(), Growth::default()];
    let mut deaths = Deaths::default();
    let mut sabotage = Sabotage::default();
    let mut lessons = Lessons::default();
    let quiet = std::env::var_os("PROBE_QUIET").is_some(); // results and lessons only, a quarter faster
    let trace = std::env::var("PROBE_SQUADS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    for t in 1..=limit {
        l.step();
        if trace > 0 { deaths.tick(l.mem_ref(), t); }
        if trace > 0 { sabotage.tick(l.mem_ref(), pd, pf, t); }
        if !quiet { for (g, p) in growth.iter_mut().zip([pd, pf]) { g.tick(l.mem_ref(), p, t); } }
        if !quiet && t % 2000 == 0 && ai::strategy::revision(l.mem_ref(), pd) == 4 {
            let line = ai::growth::report(l.mem(), pd);
            let m = l.mem_ref();
            let r = shc_sim::game::player(pd as u32);
            eprintln!("STEP {t} {line} blessed={}% church={} inns={}% ale={} fear={} kinds={:?}", m.i32(r + 0x2240), m.i32(r + 0x2114), m.i32(r + 0x22a4), m.i32(r + 0x2110), m.i32(r + 0x2118),
                (1..120).map(|k| (k, ai::build::count_kind(m, pd, k, false))).filter(|e| e.1 > 0).collect::<Vec<_>>());
        }
        if t == 600 {
            let xy = |m: &Mem, p| shc_sim::ext::raid_home(m, p).unwrap_or_default();
            let (a, b) = (xy(l.mem_ref(), pd), xy(l.mem_ref(), pf));
            let way = ai::scout::way(l.mem(), pd, pf);
            eprintln!("KEEPS distance={} way={way:?}", (a.0 - b.0).abs().max((a.1 - b.1).abs()));
        }
        let m = l.mem_ref();
        if t < 600 { continue; }
        if t % 2000 == 0 && !quiet { report_scout(m, pd, t); report_scout(m, pf, t); }
        let launching = state[0] == 0 && m.i32(player(pd as u32) + 0x2ba4) != 0;
        if t % 1000 == 0 || launching || t == limit || hp(m, pd) == 0 || hp(m, pf) == 0 {
            report_castle(m, pd, t, castle);
        }
        let david = player(pd as u32);
        if m.i32(david + 0x209c) == 0 { hungry += 1; }
        let war = m.i32(david + 0x2ba4);
        if ai::strategy::revision(m, pd) == 4 { lessons.tick(l.mem(), pd, t, state[0]); }
        let m = l.mem_ref();
        if ai::strategy::revision(m, pd) == 4 && (t % 2000 == 0 || war != state[0]) { eprintln!("WAR {t} {}", ai::scout::report(m, pd)); }
        if trace > 0 && t % trace == 0 && war != 0 { report_squads(m, pd, t); }
        if t % 200 == 0 && matches!(ai::strategy::revision(m, pd), 2 | 3) {
            let metrics = ai::strategy::metrics(m, pd);
            if metrics != last_strategy {
                eprintln!("STRATEGY {t} plan/iron/dry/wet/import/switches/good/buys/cost/success/pauses/reroutes/diverted={metrics:?}");
                last_strategy = metrics;
            }
        }
        if attacks[0] == 0 && !launching && t % 200 == 0 && check_raids {
            let blocked = ai::siege::obstacles(m, pd);
            let count = blocked.iter().filter(|&&b| b).count();
            if count == 0 { clear += 1; }
            for (i, b) in blocked.into_iter().enumerate() {
                if b { held[i] += 1; alone[i] += i32::from(count == 1); }
            }
        }
        if check_raids {
            for (k, last) in raids.iter_mut().enumerate() {
                let s = raid_group(m, david, k as u64);
                let g = GROUPS + s as u64 * 0x688;
                let target = if s > 0 { m.i16(g + 0x64c) as i32 } else { 0 };
                let current = (m.i32(g + 0x34), target, m.i32(g + 0x650));
                if target > 0 && current != *last {
                    let men = m.i16(g + 0x5c) as i32;
                    check_raiders(m, s, men);
                    eprintln!("RAID {t} spearmen={men} building={target} kind={}", b::kind(m, target));
                }
                *last = current;
            }
        }
        for (peak, offset) in peaks.iter_mut().zip([0x2180, 0x50c, 0x209c, 0x30e8, 0x30f0]) {
            *peak = (*peak).max(m.i32(david + offset));
        }
        if launching || t % 10000 == 0 { report_force(m, pd, t, launching); }
        for (k, p) in [pd, pf].into_iter().enumerate() {
            let r = player(p as u32);
            let health = hp(m, p);
            if t == 600 {
                assert!(health > 0 && m.i32(r + ai::P_LORD) > 0);
                assert_eq!(m.i32(0x188571bbc + p as u64 * 4), -1);
                initial[k] = health;
            }
            low[k] = low[k].min((100 * health as i64 / initial[k] as i64) as i32);
            let s = m.i32(r + 0x2ba4);
            if s != 0 && state[k] == 0 { attacks[k] += 1; }
            if s != state[k] || t % 10000 == 0 {
                eprintln!("{t} {k} state={s} hp={health} gold={} people={} food={} home={} raid={} siege={} target={}",
                    m.i32(r + 0x50c), m.i32(r + 0x2180), m.i32(r + 0x209c), m.i32(r + 0x30e8),
                    m.i32(r + 0x30ec), m.i32(r + 0x30f0), m.i32(r + 0x2bd8));
            }
            state[k] = s;
        }
        if hp(m, pd) == 0 || hp(m, pf) == 0 {
            result = match (hp(m, pd), hp(m, pf)) { (0, 0) => "draw", (0, _) => "loss", _ => "win" };
            break;
        }
    }
    assert!(l.tick() >= 600 && (result != "timeout" || l.tick() >= limit), "simulation stopped at {}", l.tick());
    eprintln!("BLOCKS every=200 home/guard/storm/cover/reserve/crew/gold/ring/open/danger/collapse/target/counters any={held:?} sole={alone:?} clear={clear}");
    eprintln!("FOOD empty_ticks={hungry}");
    eprintln!("PEAK people/gold/food/home/siege={peaks:?}");
    println!("DUEL {} slot={pd} {result} tick={} low={low:?} attacks={attacks:?}", crate::skirmish::LORDS.get(foe).unwrap_or(&"Rival"), l.tick());
    custom_lords::set_in_game(pd as usize, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The David of this code against the one of another commit (`david versus`), each with his own config and castles
/// (PROBE_RIVAL: the other one's folder). Who has what after every minute, his attacks as lessons, and in the end who won.
#[cfg(feature = "rival")]
#[test]
#[ignore = "see viewer/src/bin/david/versus.rs"]
fn david_versus() {
    use shc_sim::{game::player, units};
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    let dir = folder("versus", &[1, 2, 3, 4, 5, 6, 7, 8]);
    let (his, rival, from) = (dir.join("CustomLords").join(NAME), dir.join("CustomLords/Rival"), PathBuf::from(std::env::var_os("PROBE_RIVAL").expect("PROBE_RIVAL")));
    std::fs::create_dir_all(&rival).unwrap();
    for f in ["avatar.png", "face.png"] { std::fs::copy(his.join(f), rival.join(f)).unwrap(); }
    for f in std::fs::read_dir(from.join("castles")).unwrap().flatten() { std::fs::copy(f.path(), rival.join(f.file_name())).unwrap(); }
    std::fs::copy(from.join(format!("{NAME}.lordjson")), rival.join("Rival.lordjson")).unwrap();
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let lord = |name: &str| BASE + custom_lords::names().iter().position(|n| n == name).unwrap();
    // PROBE_TWO=1..3: one David from that place against two allied older ones; PROBE_SOLO=old: he is an older one himself
    let (two, solo_old) = (arg("PROBE_TWO", 0), std::env::var("PROBE_SOLO").as_deref() == Ok("old"));
    let (new, old) = if two > 0 { (two, two % 3 + 1) } else if arg("PROBE_SWAP", 0) != 0 { (2, 1) } else { (1, 2) };
    let ally = if two > 0 { 6 - new - old } else { old };
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Edessa.map".into()));
    let mut ais = vec![(lord(if solo_old { "Rival" } else { NAME }), new), (lord("Rival"), old)];
    if two > 0 { ais.push((lord("Rival"), ally)); }
    ais.sort_by_key(|a| a.1);
    // the second number is the team
    for a in &mut ais { a.1 = if a.1 == new { 1 } else { 2 }; }
    let lobby = crate::skirmish::Lobby { ais, keeps: Some([0, 1, if two > 0 { 2 } else { -10 }, -10, -10, -10, -10, -10]), seed: arg("PROBE_SEED", 1), goods: 1, outposts: false, ..crate::skirmish::Lobby::new(map.clone()) };
    let mut setup = crate::skirmish::setup_at(&lobby, 1);
    setup.humans.clear();
    let mut m = Mem::default();
    shc_sim::terrain::init_static(&mut m);
    shc_sim::setup::new_skirmish(&mut m, &setup, &std::fs::read(map).unwrap(), 1, Some(lobby.seed));
    shc_sim::RIVALS.store(1 << old | 1 << ally | (solo_old as u32) << new, std::sync::atomic::Ordering::Relaxed);
    let mut l = crate::live::Live::from_mem(m);
    headless(&mut l);
    let (limit, mut result, mut end, mut lessons, mut war) = (arg("PROBE_TICKS", 33_600), "open", 0, Lessons::default(), 0);
    for t in 1..=limit {
        l.step();
        end = t;
        if t < 600 { continue; }
        lessons.tick(l.mem(), new, t, war);
        let m = l.mem_ref();
        war = m.i32(player(new as u32) + 0x2ba4);
        let lords = [new, old].map(|p| ai::build::lord_unit(m, p));
        if t % 2400 == 0 {
            let side = |p: i32, lord: i32| format!("{} {} {} {}", m.i32(player(p as u32) + 0x2180), m.i32(player(p as u32) + 0x50c), ai::scout::look(m, p)[p as usize].all,
                if lord == 0 { 0 } else { m.i32(units::u(lord) + 0x3c8) as i64 * 100 / m.i32(units::u(lord) + 0x3cc).max(1) as i64 });
            println!("AT {} {} {}{}", t / 2400, side(new, lords[0]), side(old, lords[1]), if two > 0 { format!(" {}", side(ally, ai::build::lord_unit(m, ally))) } else { String::new() });
        }
        let lords = [lords[0], lords[1].max(ai::build::lord_unit(m, ally))];
        if lords.contains(&0) { result = match lords { [0, 0] => "open", [0, _] => "old", _ => "new" }; break; }
    }
    println!("VERSUS {result} tick={end}");
    for p in [new, old, ally] { custom_lords::set_in_game(p as usize, None); }
    let _ = std::fs::remove_dir_all(&dir);
}

/// From the middle of a real match (PROBE_STATE, written by `david study --states`) the two versions of David go on: what
/// becomes of castles that people have built? The people give no more orders, but as soon as his men come close they spend
/// two thirds of their gold on guards. PROBE_SOLO=old: the older David plays him.
#[cfg(feature = "rival")]
#[test]
#[ignore = "see viewer/src/bin/david/sieges.rs"]
fn david_resumes() {
    use shc_sim::{ext, game::player, units};
    let arg = |key: &str, default| std::env::var(key).ok().map_or(default, |v| v.parse::<i32>().unwrap());
    let dir = folder("resume", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    let m = crate::game_replay::restore(&std::fs::read(std::env::var_os("PROBE_STATE").expect("PROBE_STATE=file.state")).unwrap());
    custom_lords::restore(&m);
    let david = (1..=8).find(|&p| custom_lords::in_game(p).is_some_and(|c| c.name == NAME)).expect("David is in it") as i32;
    if std::env::var("PROBE_SOLO").as_deref() == Ok("old") { shc_sim::RIVALS.store(1 << david, std::sync::atomic::Ordering::Relaxed); }
    let foes: Vec<i32> = people(&m).into_iter().filter(|&q| !ai::allied(&m, david, q)).collect();
    let mut m = m;
    // PROBE_ARMY=73:100,25:20: instead of his army these troops (type:number), and they march at once
    if let Ok(army) = std::env::var("PROBE_ARMY") {
        for i in 1..m.i32(units::OBJ) { let u = units::u(i); if m.i16(u + 0x96) as i32 == david && m.i16(u + 0x8c) == 2 && ai::scout::marches(m.i16(u + 0x42a)) { m.set_i16(u + 0x2c0, 0x6e); m.set_i16(u + 0x2a0, 1); } }
        let (x, y) = (m.i32(player(david as u32) + 0x1d8), m.i32(player(david as u32) + 0x1dc));
        let region = |m: &Mem, x: i32, y: i32| if (1..799).contains(&x) && (1..799).contains(&y) { m.i16(0x1850ea620 + units::tile(m, x, y) as u64 * 2) } else { 0 };
        let ground = region(&m, x, y);
        let spots: Vec<_> = (0..40).flat_map(|r| (-r..=r).flat_map(move |d| [(d, -r), (d, r), (-r, d), (r, d)])).map(|(dx, dy)| (x + dx, y + dy)).filter(|&(x, y)| region(&m, x, y) == ground).collect();
        let men: Vec<i32> = army.split(',').filter_map(|a| a.split_once(':')).flat_map(|(ty, n)| vec![ty.parse().unwrap(); n.parse().unwrap()]).collect();
        let fresh: Vec<_> = men.into_iter().zip(spots).map(|(ty, (x, y))| { let h = units::height(&m, units::tile(&m, x, y)) as i16; (units::helpers::spawn(&mut m, david, 1, (x * 8) as i16, (y * 8) as i16, h, ty), if ty == 73 { 12 } else { 16 }) }).collect();
        for _ in 0..3 { shc_sim::core::tick(&mut m, true); }
        for (i, role) in fresh { ai::army::enroll(&mut m, i, role); }
        for f in [346, 347, 351, 370] { m.set_i32(ai::F + (david + 29) as u64 * ai::CFG_STRIDE as u64 + f * 4, 1); }
        m.set_i32(player(david as u32) + 0x2ba4, 0);
    }
    // PROBE_LUCK=7: a few coins more for him, and the match takes another course
    { let chest = player(david as u32) + 0x50c; let v = m.i32(chest) + arg("PROBE_LUCK", 0); m.set_i32(chest, v); }
    // PROBE_RAZE=towers|gates|all: what if somebody had torn those down before
    if let Ok(what) = std::env::var("PROBE_RAZE") {
        for i in 1..b::SLOTS { let k = b::kind(&m, i); if foes.contains(&b::owner(&m, i)) && b::state(&m, i) == 2 && (matches!(k, 74..=78) || what == "all" && matches!(k, 45 | 46)) { let r = b::rec(i); let (x, y) = (m.i16(r + 0xee) as i32, m.i16(r + 0xf0) as i32);
            for _ in 0..60 { if b::state(&m, i) != 2 { break; } let t = units::tile(&m, x + 1, y + 1); shc_sim::buildings::fire::damage(&mut m, t, x + 1, y + 1, 100, 0, david, 0, 0); } } }
        for _ in 0..3 { shc_sim::core::tick(&mut m, true); }
    }
    if std::env::var_os("PROBE_GROUND").is_some() { println!("{}", ai::battery::map(&mut m, david)); return; }
    // PROBE_GUNS=39:8: so many manned engines out of everybody's reach
    let mut guns: Vec<i32> = vec![];
    if let Some((ty, n)) = std::env::var("PROBE_GUNS").ok().and_then(|v| v.split_once(':').map(|(a, b)| (a.parse::<i32>().unwrap(), b.parse::<i32>().unwrap()))) {
        guns = give_guns(&mut m, david, ty, n as usize);
        eprintln!("GIVEN {}", guns.len());
    }
    let mut l = crate::live::Live::from_mem(m);
    headless(&mut l);
    let (first, r) = (l.tick(), player(david as u32));
    let gap = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
    let (mut fell, mut alarm, mut hired, mut state) = (vec![], [false; 9], [0usize; 9], 0);
    let mut before: std::collections::BTreeMap<(i32, i32), (i16, (i32, i32))> = Default::default();
    let mut wounds = std::collections::BTreeMap::new();
    let mut ticks: Vec<i32> = vec![];
    let mut work = [(0usize, 0usize); 6];
    let mut out: Vec<(i32, i32)> = vec![];
    let income = std::env::var("PROBE_INCOME").ok().map(|v| v.parse::<i32>().unwrap());
    let mut purses = [0; 9];
    for &q in &foes { purses[q as usize] = l.mem_ref().i32(player(q as u32) + 0x50c); }
    let probe = arg("PROBE_STEP", 0);
    for t in 1..=arg("PROBE_TICKS", 28_800) {
        let clock = std::time::Instant::now();
        l.step();
        let took = clock.elapsed().as_micros() as i32;
        if std::env::var_os("PROBE_CLOCK").is_some() { ticks.push(took); }
        for &i in &guns { let m = l.mem_ref(); let u = units::u(i); let (hp, was) = (m.i32(u + 0x3c8), wounds.get(&i).copied().unwrap_or(0));
            if hp != was && wounds.insert(i, hp).is_some() && std::env::var_os("PROBE_WOUNDS").is_some() {
                let xy = (m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32);
                let by = m.i16(u + 0x3da) as i32;
                let mut near: Vec<_> = (1..m.i32(units::OBJ)).map(units::u).filter(|&v| m.i16(v + 0x8c) == 2 && m.i16(v + 0x2a0) == 0 && foes.contains(&(m.i16(v + 0x96) as i32))).map(|v| { let (dx, dy) = (m.i16(v + 0xc4) as i32 - xy.0, m.i16(v + 0xc6) as i32 - xy.1); ((dx * dx + dy * dy).isqrt(), m.i16(v + 0x8e), m.i16(v + 0x2c0)) }).filter(|v| !matches!(v.1, 1..=21)).collect(); near.sort_unstable(); near.truncate(4);
                let shots: Vec<_> = (1..m.i32(0x183666dc8)).map(shc_sim::projectiles::rec).filter(|&f| m.i16(f + 0x3c) != 0 && (m.i16(f + 0x4c) as i32 / 8 - xy.0).abs().max((m.i16(f + 0x4e) as i32 / 8 - xy.1).abs()) <= 3).map(|f| (m.i16(f + 0x3e), m.i16(f + 0x40), m.i16(units::u(m.i16(f + 0xb6) as i32) + 0x8e), m.i16(units::u(m.i16(f + 0xb6) as i32) + 0xc4), m.i16(units::u(m.i16(f + 0xb6) as i32) + 0xc6))).collect();
                eprintln!("WOUND {t} gun {i} at {xy:?} {was} -> {hp} act {} unit3da {by} nearest (tiles, type, action) {near:?} shots (kind, owner, shooter type, at) {shots:?}", m.i16(u + 0x2c0)); } }
        if std::env::var_os("PROBE_DEATHS").is_some() && t % 25 == 0 {
            // who fell since the last look, and which shooters had that place in range: on walls, towers, gates, the ground
            let m = l.mem_ref();
            let now: std::collections::BTreeMap<(i32, i32), (i16, (i32, i32))> = (1..m.i32(units::OBJ)).map(|i| (i, units::u(i))).filter(|&(_, u)| m.i16(u + 0x96) as i32 == david && m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 && ai::scout::marches(m.i16(u + 0x42a))).map(|(i, u)| ((i, m.i32(u + 0x98)), (m.i16(u + 0x8e), (m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32)))).collect();
            for (id, (ty, xy)) in &before { if now.contains_key(id) { continue; }
                let (mut wall, mut tower, mut ground) = (0, 0, 0);
                for u in (1..m.i32(units::OBJ)).map(units::u).filter(|&u| m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 && foes.contains(&(m.i16(u + 0x96) as i32)) && matches!(m.i16(u + 0x8e), 22 | 23 | 72 | 74 | 76 | 77 | 61)) {
                    let (dx, dy) = (m.i16(u + 0xc4) as i32 - xy.0, m.i16(u + 0xc6) as i32 - xy.1); if dx * dx + dy * dy > 54 * 54 { continue; }
                    let tile = m.i32(u + 0xd4); if units::bld(m, tile) > 0 { tower += 1 } else if units::flags(m, tile) & 0x1000_0100 != 0 { wall += 1 } else { ground += 1 } }
                eprintln!("DEAD {t} type {ty} at {xy:?} in range of tower {tower} wall {wall} ground {ground}"); }
            before = now;
        }
        // PROBE_KEEP=x.sav with PROBE_KEEP_AT=12000: that moment as a saved game, to look at it in the app (`--live`)
        if t == arg("PROBE_KEEP_AT", 0) { if let Some(f) = std::env::var_os("PROBE_KEEP") { std::fs::write(f, shc_sim::save::save_game(&mut l.mem_ref().clone(), 0)).unwrap(); eprintln!("KEPT {t} {}", ai::battery::report(l.mem(), david)); } }
        if t % 50 != 0 { continue; }
        let m = l.mem();
        for &q in &foes { if ai::build::lord_unit(m, q) == 0 && !fell.iter().any(|f: &(i32, i32)| f.0 == q) { fell.push((q, t)); } }
        if !guns.is_empty() && t % 1200 == 0 {
            let men: Vec<usize> = foes.iter().map(|&q| (1..m.i32(units::OBJ)).map(units::u).filter(|&u| m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 && m.i16(u + 0x96) as i32 == q && shc_sim::scenario::military(m.i16(u + 0x8e) as i32)).count()).collect();
            let alive: Vec<_> = guns.iter().map(|&i| units::u(i)).filter(|&u| m.i16(u + 0x8c) == 2 && matches!(m.i16(u + 0x8e), 39 | 40) && m.i16(u + 0x96) as i32 == david && m.i16(u + 0x2a0) == 0).collect();
            eprintln!("GUNS {t} left {} shots {} at {:?} men {men:?}", alive.len(), alive.iter().map(|&u| 1000 - m.i16(u + 0x362) as i32).sum::<i32>(), alive.first().map(|&u| (m.i16(u + 0x3e8), m.i16(u + 0x3ea), m.i16(u + 0x39c), m.i16(u + 0x2c0))));
        }
        // PROBE_SALLY=12: every two minutes so many swordsmen of each player go for the nearest engine
        let sally = arg("PROBE_SALLY", 0);
        if sally > 0 && t % 4800 == 0 { for &q in &foes {
            if ai::build::lord_unit(m, q) == 0 { continue; }
            let home = shc_sim::ext::raid_home(m, q).unwrap_or_default();
            let mark = (1..m.i32(units::OBJ)).filter(|&i| { let u = units::u(i); m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 && m.i16(u + 0x96) as i32 == david && matches!(m.i16(u + 0x8e), 39 | 40) }).min_by_key(|&i| { let u = units::u(i); (m.i16(u + 0xc4) as i32 - home.0).abs().max((m.i16(u + 0xc6) as i32 - home.1).abs()) });
            let Some(mark) = mark else { continue };
            let chest = player(q as u32) + 0x50c;
            let sally = sally.min(m.i32(chest) / 156);
            if sally < 4 { continue; }
            m.set_i32(chest, m.i32(chest) - sally * 156);
            let men: Vec<i32> = (0..sally).map(|k| { let (x, y) = (home.0 + k % 4 - 2, home.1 + k / 4 + 4); let h = units::height(m, units::tile(m, x, y)) as i16; units::helpers::spawn(m, q, 1, (x * 8) as i16, (y * 8) as i16, h, 27) }).collect();
            for _ in 0..3 { shc_sim::core::tick(m, true); }
            let to = units::u(mark); let (x, y) = (m.i16(to + 0xc4) as i32, m.i16(to + 0xc6) as i32);
            for &i in &men { shc_sim::orders::drive(m, i, x, y); }
            out.extend(men.into_iter().map(|i| (i, m.i32(units::u(i) + 0x98))));
            eprintln!("SALLY {t} player {q}");
        } }
        if t % 200 == 0 {
            out.retain(|&(i, uid)| { let u = units::u(i); m.i32(u + 0x98) == uid && m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 });
            for &(i, _) in &out { let u = units::u(i); let here = (m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32);
                if matches!(m.i16(u + 0x2c0), 0x6a) || m.i16(u + 0x39c) == 4 { continue; }
                let gun = (1..m.i32(units::OBJ)).filter(|&k| { let v = units::u(k); m.i16(v + 0x8c) == 2 && m.i16(v + 0x2a0) == 0 && m.i16(v + 0x96) as i32 == david && matches!(m.i16(v + 0x8e), 39 | 40) }).map(|k| { let v = units::u(k); (gap((m.i16(v + 0xc4) as i32, m.i16(v + 0xc6) as i32), here), k) }).min();
                match gun { Some((d, k)) if d <= 10 => go_for(m, i, k), Some((_, k)) if m.i16(u + 0x2c0) != 0x65 => { let v = units::u(k); let (x, y) = (m.i16(v + 0xc4) as i32, m.i16(v + 0xc6) as i32); shc_sim::orders::drive(m, i, x, y) } _ => {} } }
        }
        if sally > 0 && t % 600 == 0 && std::env::var_os("PROBE_SALLIED").is_some() { eprintln!("SALLIED {t} {:?}", (1..m.i32(units::OBJ)).map(units::u).filter(|&u| m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 && foes.contains(&(m.i16(u + 0x96) as i32)) && m.i16(u + 0x8e) == 27).take(8).map(|u| ((m.i16(u + 0xc4), m.i16(u + 0xc6)), format!("{:x}", m.i16(u + 0x2c0)), m.i16(u + 0x39c), m.i16(u + 0x39e))).collect::<Vec<_>>()); }
        // PROBE_INCOME=50: the players keep only half of what they earn, as if somebody had ruined their villages
        if let Some(keep) = income { for &q in &foes { let chest = player(q as u32) + 0x50c; let (now, was) = (m.i32(chest), purses[q as usize]); if now > was { m.set_i32(chest, was + (now - was) * keep / 100); } purses[q as usize] = m.i32(chest); } }
        let war = m.i32(r + 0x2ba4);
        if war != state { eprintln!("STATE {} {state}->{war} target={} field={} gold={}", l.tick(), l.mem_ref().i32(r + 0x2bd8), ai::scout::field(l.mem_ref(), david), l.mem_ref().i32(r + 0x50c)); state = war; }
        let m = l.mem();
        // PROBE_WORK=1: what he had going at least once in every minute: torch bearers, men with shovels, raids, field guards, spearmen
        // ahead, engines
        if std::env::var_os("PROBE_WORK").is_some() && t % 400 == 0 {
            let role = |k: i16| (1..m.i32(units::OBJ)).map(units::u).filter(|&u| m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 && m.i16(u + 0x96) as i32 == david && m.i16(u + 0x42a) == k).count();
            let now = [role(40) + role(41), role(42), (m.i32(r + 0x2ba4) == 0 && ai::army::razes(m, david)) as usize, role(6), role(19), (1..m.i32(units::OBJ)).map(units::u).filter(|&u| m.i16(u + 0x8c) == 2 && m.i16(u + 0x96) as i32 == david && matches!(m.i16(u + 0x8e), 39 | 40)).count()];
            for (w, n) in work.iter_mut().zip(now) { w.0 += (n > 0) as usize; w.1 = w.1.max(n); }
        }
        if std::env::var_os("PROBE_BATTERY").is_some() && t % arg("PROBE_BATTERY", 1200) == 0 { let f = ai::scout::look(m, david); let works: Vec<_> = foes.iter().map(|&q| (1..b::SLOTS).filter(|&i| b::owner(m, i) == q && b::state(m, i) == 2 && matches!(b::kind(m, i), 1 | 3..=7 | 10 | 12..=20 | 22 | 26 | 30..=34)).count()).collect(); eprintln!("TIDE {t} works {works:?} stone {} gold {} people {} army {} foes {:?} | {}", m.i32(r + 0x4e0), m.i32(r + 0x50c), m.i32(r + 0x2180), ai::scout::field(m, david), foes.iter().map(|&q| (q, m.i32(player(q as u32) + 0x50c), f[q as usize].all, f[q as usize].home, f[q as usize].shooters)).collect::<Vec<_>>(), ai::scout::report(m, david)); eprintln!("BATTERY {t} gold {} {}", m.i32(r + 0x50c), ai::battery::report(m, david)); }
        if probe > 0 && t % probe == 0 { eprintln!("PROBE {} {}\nSTRIKE {}", first + t, ai::scout::report(m, david), if war != 0 { ai::army::report(m, david) } else { String::new() }); }
        if fell.len() == foes.len() || ai::build::lord_unit(m, david) == 0 { break; }
        if t % 200 != 0 { continue; }
        for &q in foes.iter().filter(|q| !fell.iter().any(|f| f.0 == **q)) { hire_guards(m, david, q, &mut alarm[q as usize], &mut hired[q as usize]); }
    }
    let m = l.mem_ref();
    if work.iter().any(|w| w.0 > 0) { println!("WORK looks={} (seen, most) torches {:?} shovels {:?} raids {:?} fieldguards {:?} vanguard {:?} engines {:?}", (l.tick() - first) / 400, work[0], work[1], work[2], work[3], work[4], work[5]); }
    if !ticks.is_empty() { ticks.sort_unstable(); println!("CLOCK average {} us, one in a hundred {} us, one in a thousand {} us, longest {} us", ticks.iter().map(|&t| t as i64).sum::<i64>() / ticks.len() as i64, ticks[ticks.len() * 99 / 100], ticks[ticks.len() * 999 / 1000], ticks[ticks.len() - 1]); }
    println!("RESUMED from={first} ticks={} of={} fell={fell:?} alive={} people={} army={} hired={}", l.tick() - first, foes.len(), ai::build::lord_unit(m, david) != 0, m.i32(r + 0x2180), ai::scout::look(m, david)[david as usize].all, hired.iter().sum::<usize>());
    custom_lords::set_in_game(david as usize, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Head to head: Lord David against a built-in lord (PROBE_LORD, lobby index, default 8 = Frederick), you idle and on
/// his team so the two fight each other; PROBE_MAP / PROBE_SEED, PROBE_TICKS (default 120 000), PROBE_SWAP=1 gives
/// the other lord the first AI slot. Every 10 000 ticks both armies; at the end whose lord still lives.
#[test]
#[ignore] // minutes: run explicitly
fn lindschied_war() {
    use shc_sim::game::player;
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<i32>().ok());
    let map = crate::skirmish::maps_dir().join(std::env::var("PROBE_MAP").unwrap_or("Crater Lake.map".into()));
    if !map.exists() { return; } // needs the game install
    let dir = folder("war", &[1, 2, 3, 4, 5, 6, 7, 8]);
    crate::skirmish::set_test_profile(dir.clone());
    custom_lords::rescan();
    let lind = BASE + custom_lords::names().iter().position(|n| n == NAME).unwrap();
    let foe = env("PROBE_LORD").unwrap_or(8) as usize;
    let swap = env("PROBE_SWAP").unwrap_or(0) != 0;
    let ais = if swap { vec![(foe, 2), (lind, 1)] } else { vec![(lind, 1), (foe, 2)] };
    let (pd, pf) = if swap { (3, 2) } else { (2, 3) };
    let lobby = crate::skirmish::Lobby { ais, team: 1, seed: env("PROBE_SEED").unwrap_or(1234), extended: env("PROBE_EXT") == Some(1), ..crate::skirmish::Lobby::new(map.clone()) };
    let mut l = crate::live::Live::from_mem(crate::skirmish::start(&lobby).unwrap());
    headless(&mut l);
    let mil = |m: &Mem, p: i32| (1..m.i32(shc_sim::units::OBJ).max(1)).filter(|&i| {
        let r = shc_sim::units::u(i);
        m.i16(r + 0x8c) == 2 && m.i16(r + 0x96) as i32 == p && matches!(m.i16(r + 0x8e), 22..=28 | 70..=76 | 78..=85)
    }).count();
    let alive = |m: &Mem, p: i32| ai::build::lord_unit(m, p) != 0;
    let mut was = [0i32; 4];
    // David's soldiers lost, by his attack state at the time (0 home, 2..4 marching / gathering / bombarding, 5..6
    // assault, 7..9 retreat)
    let (mut last, mut lost) = (0usize, [0usize; 10]);
    for t in 0..env("PROBE_TICKS").unwrap_or(120_000) {
        l.step();
        let m = l.mem();
        if t % 50 == 49 {
            let n = mil(m, pd);
            let s = m.i32(player(pd as u32) + 0x2ba4).clamp(0, 9) as usize;
            if n < last { lost[s] += last - n; }
            last = n;
        }
        for p in [pd, pf] {
            let s = m.i32(player(p as u32) + 0x2ba4);
            if was[p as usize] == 0 && s != 0 { eprintln!("  t{} {} attacks (target {})", t + 1, if p == pd { "David" } else { "foe" }, m.i32(player(p as u32) + 0x2bd8)); }
            was[p as usize] = s;
        }
        if t % 10_000 == 9_999 {
            eprintln!("  t{}: David {} soldiers{}, foe {} soldiers{}", t + 1, mil(m, pd), if alive(m, pd) { "" } else { " (lord dead)" }, mil(m, pf), if alive(m, pf) { "" } else { " (lord dead)" });
            for (who, p) in [("David", pd), ("foe", pf)] {
                let r = player(p as u32);
                let g = |k: u64| m.i32(r + 0x4d0 + k * 4); // goods
                eprintln!("    {who}: people {} housing {} idle {} | gold {} tax {} pop {} | food {} wood {} stone {} iron {} | weapons {}",
                    m.i32(r + 0x2180), m.i32(r + 0x74), m.i32(r + 0x2b08), m.i32(r + 0x50c), m.i32(r + 0x2188), m.i32(r + 0x60) / 100,
                    (10..=13).map(g).sum::<i32>(), g(2), g(4), g(6), (17..=24).map(g).sum::<i32>());
            }
        }
        if t > 3000 && (!alive(m, pd) || !alive(m, pf)) { break; } // the lords walk in after the start
    }
    let m = l.mem();
    // what an army is worth: recruit gold + its arms at market price (TEXT trade_buy for 5, /5): archer 12 + bow 31,
    // crossbow 20 + 58 + leather 25, spear 8 + 20, pike 20 + 36 + metal 58, mace 20 + 58 + leather 25, sword 40 + 58 +
    // 58, knight 40 + 58 + 58 + horse ~25; Arab and Bedouin troops at their mercenary price ~40..80 (60)
    let worth = |m: &Mem, p: i32| (1..m.i32(shc_sim::units::OBJ).max(1)).map(|i| {
        let r = shc_sim::units::u(i);
        if m.i16(r + 0x8c) != 2 || m.i16(r + 0x96) as i32 != p { return 0; }
        match m.i16(r + 0x8e) { 22 => 43, 23 => 103, 24 => 28, 25 => 114, 26 => 103, 27 => 156, 28 => 181, 70..=76 | 78..=85 => 60, _ => 0 }
    }).sum::<i32>();
    println!("David's losses by attack state (0 home, 1..4 out and waiting, 5..6 assault, 7..9 back): {lost:?}");
    println!("war on {} (seed {}, swap {swap}): David {} ({} soldiers, worth {}), lord {foe} {} ({} soldiers, worth {})", map.display(), lobby.seed,
        if alive(m, pd) { "alive" } else { "DEAD" }, mil(m, pd), worth(m, pd), if alive(m, pf) { "alive" } else { "DEAD" }, mil(m, pf), worth(m, pf));
    custom_lords::set_in_game(pd as usize, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What stands around the lords David would have to beat: PROBE_SNAPS=a.state,b.state.
#[test]
#[ignore = "probe"]
fn david_fortress() {
    use shc_sim::{buildings as b, game::player, units};
    use std::collections::BTreeMap;
    crate::skirmish::set_test_profile(folder("fortress", &[1, 2, 3, 4, 5, 6, 7, 8]));
    for snap in std::env::var("PROBE_SNAPS").unwrap().split(',') {
        let m = crate::game_replay::restore(&std::fs::read(snap).unwrap());
        custom_lords::restore(&m);
        let d = (1..=8).find(|&p| custom_lords::in_game(p).is_some_and(|c| c.name == NAME)).unwrap() as i32;
        let r = player(d as u32);
        let price = |k: i32| [0u64, 4, 8, 12, 16].map(|o| m.i32((0x1867e2b7c + k as i64 * 0x14) as u64 + o));
        println!("prices (wood stone iron pitch gold): guild {:?} catapult {:?} trebuchet {:?} shield {:?} ballista tent {:?}; guild built {}", price(24), price(80), price(81), price(84), price(54), m.i32(r + 0x1fc));
        println!("== {snap} tick {} David gold {} people {} home {:?} stone {} wood {}", m.i32(shc_sim::core::TICK_COUNTER), m.i32(r + 0x50c), m.i32(r + 0x2180), shc_sim::ext::raid_home(&m, d), m.i32(r + 0x4d0 + 4 * 4), m.i32(r + 0x4d0 + 2 * 4));
        for q in 1..=8 { if q == d || ai::build::lord_unit(&m, q) == 0 { continue; }
            let l = units::u(ai::build::lord_unit(&m, q)); let lord = (m.i16(l + 0xc4) as i32, m.i16(l + 0xc6) as i32);
            let gap = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
            let mut men: BTreeMap<(i16, i32), i32> = BTreeMap::new();
            for i in 1..m.i32(units::OBJ) { let u = units::u(i); if m.i16(u + 0x8c) != 2 || m.i16(u + 0x2a0) != 0 || m.i16(u + 0x96) as i32 != q || !(shc_sim::scenario::military(m.i16(u + 0x8e) as i32) || matches!(m.i16(u + 0x8e), 30 | 39..=41 | 58..=61 | 77)) { continue; }
                let bid = units::bld(&m, m.i32(u + 0xd4)) as i32;
                let place = if bid > 0 { b::kind(&m, bid) } else if units::flags(&m, m.i32(u + 0xd4)) & 0x1000_0100 != 0 { 1 } else { 0 };
                *men.entry((m.i16(u + 0x8e), place)).or_default() += 1; }
            println!("  player {q} lord {lord:?} gold {} men (type, on kind): {men:?}", m.i32(player(q as u32) + 0x50c));
            for i in 1..b::SLOTS { if b::owner(&m, i) == q && b::state(&m, i) == 2 && matches!(b::kind(&m, i), 45..=47 | 49 | 74..=78) { let r = b::rec(i); let at = (m.i16(r + 0xee) as i32, m.i16(r + 0xf0) as i32);
                let on = (1..m.i32(units::OBJ)).filter(|&k| { let u = units::u(k); m.i16(u + 0x8c) == 2 && m.i16(u + 0x2a0) == 0 && m.i16(u + 0x96) as i32 == q && units::bld(&m, m.i32(u + 0xd4)) as i32 == i }).count();
                println!("     kind {} at {at:?} gap {} size {} hp {}/{} men {on}", b::kind(&m, i), gap(at, lord), m.i32(r + 0xf8), m.i16(r + 0x10c), m.i16(r + 0x10e)); } }
        }
    }
}
