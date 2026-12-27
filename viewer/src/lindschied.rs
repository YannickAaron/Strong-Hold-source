//! David's remarks use the displayed game state only. They never enter the simulation, a replay or the LAN chat stream.
//! They appear in the talk with him (david_chat.rs).
use crate::hud::HudState;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

pub(crate) const NAME: &str = "Lord David von Lindschied";
pub(crate) const V15_CHECKSUM: u64 = 2178671389865578895;
pub(crate) const V16_CHECKSUM: u64 = 17084045399404188445;
pub(crate) const V17_CHECKSUM: u64 = 7665664517318106139;
pub(crate) const V20_CHECKSUM: u64 = 14971416520348099156;
pub(crate) const V21_CHECKSUM: u64 = 14912183795598955306;
pub(crate) const V23_CHECKSUM: u64 = 2063844772567824223; // and 2.4 to 2.6

/// i32 per player: buildings he destroyed (the statistics after a match).
#[cfg(feature = "live")]
pub(crate) const TORN_DOWN: u64 = 0x1887ebf30;
pub const DIALOGUE: &str = "DavidLocalDialogue";
pub const LEARN: &str = "DavidLocalLearning";
pub const KEEP: &str = "DavidKeepMatches";
/// Existing choices take precedence. All of it stays on this computer, so it starts enabled.
pub fn enabled(key: &str) -> bool { crate::menu::opt(key, true) }
const DEADLINE: Duration = Duration::from_secs(3);

pub fn helper() -> Option<&'static std::path::Path> {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        if !cfg!(target_os = "macos") { return None; }
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        let app = dir.join("david-dialogue");
        (dir.ends_with("Contents/MacOS") && app.is_file()).then_some(app)
    }).as_deref()
}

/// What you can see on the map of the war between David and you: men, buildings, his lord and yours. No plans, no gold.
/// Filled once a second on the simulation's thread (live.rs `hud`); it only feeds the lines below.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct View {
    /// your soldiers, and in thousandths how many of them shoot, wear armour or ride
    pub army: i32,
    pub shooters: i32,
    pub armoured: i32,
    pub riders: i32,
    /// your siege engines
    pub engines: i32,
    /// your men near his keep, his near yours, those of other lords near yours, his on the road towards somebody, and
    /// yours far from home but not at his gate
    pub at_his_gate: i32,
    pub at_your_gate: i32,
    pub visitors: i32,
    pub on_the_road: i32,
    pub away: i32,
    /// tiles between his keep and yours
    pub distance: i32,
    /// buildings each of you has torn down so far (the game's own count)
    pub you_burnt: i32,
    pub he_burnt: i32,
    /// health of the two lords in percent
    pub his_health: i32,
    pub your_health: i32,
    /// lords still in the game
    pub lords: i32,
    /// he has met you before (opponent.rs `memory`), and who won the last match (1: you, 2: he)
    pub known: bool,
    pub last: i32,
    /// the player his army is out for (0: nobody) and whether it storms the castle there already
    pub target: i32,
    pub storming: bool,
    /// whom he helps right now, as an ally (0: nobody)
    pub helps: i32,
    /// whose men stand at his gate, not counting yours (0: nobody's)
    pub guest: i32,
    /// buildings on fire: his and yours
    pub his_fires: i32,
    pub your_fires: i32,
    /// ticks of peace left between you, what he asks for five minutes of it (-1: he is past talking), and your gold
    pub truce: i32,
    pub price: i32,
    pub gold: i32,
    /// how angry you have made him, 0 to 8
    pub temper: i32,
    /// his soldiers, and how much of the way to his target the first of them has behind him, in percent
    pub men: i32,
    pub road: i32,
    /// the buildings of each of you that stand (`HOUSES`), and a bit for every lord who lives
    pub his: [i16; 7],
    pub yours: [i16; 7],
    pub alive: i32,
    pub me: i32,
    pub tick: i32,
}

/// What the two of you tear down, for his accounts: one of it, several, and the game's numbers for it.
pub const HOUSES: [(&str, &str, &[i32]); 7] = [("a farm", "farms", &[30, 31, 32, 33]), ("a hut", "huts", &[3]), ("a house", "houses", &[1]), ("a bakery", "bakeries", &[17, 34]),
    ("a mine", "mines", &[5, 20]), ("an inn", "inns", &[22]), ("a building", "buildings", &[])];

/// Something that happened between David and you, for the talk with him (david_chat.rs): `n` men, gold, health in percent or
/// a player's number, or what was torn down.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Note { pub tick: i32, pub what: &'static str, pub n: i32, pub houses: [i16; 7] }

/// The player number of Lord David, as long as the computer plays him.
pub fn seat(l: &crate::hud::Lords) -> Option<usize> { (1..=8).find(|&p| p != l.me as usize && l.human[p] == -1 && l.who[p] == NAME) }

/// A line of his in a chat that several people read: it names the one he speaks to.
pub fn to_one(l: &crate::hud::Lords, name: &str, line: &str) -> String {
    if (1..=8).filter(|&p| l.in_game[p] && l.human[p] != -1).count() < 2 { line.to_owned() } else { format!("{name}: {line}") }
}

#[cfg(feature = "live")]
pub fn view(m: &shc_sim::mem::Mem, david: i32, me: i32) -> View {
    use shc_sim::{ai, buildings as b, ext, game::player, units};
    let mut v = View { tick: m.i32(shc_sim::core::TICK_COUNTER), me, ..Default::default() };
    let homes: [(i32, i32); 9] = std::array::from_fn(|p| if p > 0 { ext::raid_home(m, p as i32).unwrap_or_default() } else { (0, 0) });
    let (his, yours) = (homes[david as usize], homes[me as usize]);
    let gap = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
    v.distance = gap(his, yours);
    let friends = ai::allied(m, david, me);
    // a squad that watches over his far fields is not an army on the march
    let r = player(david as u32);
    let marching = m.i32(r + 0x2ba4) != 0;
    // states 8 and 9: on the way home
    if (1..8).contains(&m.i32(r + 0x2ba4)) { v.target = m.i32(r + 0x2bd8); }
    v.storming = ai::scout::storming(m, david);
    if friends && m.i32(r + 0x384c) == 2 { v.helps = m.i32(r + 0x38e4); }
    (v.truce, v.price, v.gold) = (ai::scout::truce(m, david, me), ai::scout::price(m, david, me).unwrap_or(-1), m.i32(player(me as u32) + 0x50c));
    v.temper = ai::scout::temper(m, david, me);
    for i in 1..b::SLOTS {
        if b::state(m, i) != 2 { continue; }
        let (fires, houses) = match b::owner(m, i) { p if p == david => (&mut v.his_fires, &mut v.his), p if p == me => (&mut v.your_fires, &mut v.yours), _ => continue };
        *fires += (m.i16(b::rec(i) + 0x2be) != 0) as i32;
        houses[HOUSES.iter().position(|h| h.2.contains(&b::kind(m, i))).unwrap_or(6)] += 1;
    }
    let mut left = i32::MAX;
    let mut guests = [0; 9];
    for i in 1..m.i32(units::OBJ) {
        let u = units::u(i);
        if m.i16(u + 0x8c) != 2 || m.i16(u + 0x2a0) != 0 { continue; }
        let (owner, ty, at) = (m.i16(u + 0x96) as i32, m.i16(u + 0x8e), (m.i16(u + 0xc4) as i32, m.i16(u + 0xc6) as i32));
        v.engines += (owner == me && matches!(ty, 39 | 40 | 58 | 59)) as i32;
        if !matches!(ty, 22..=28 | 70..=76 | 78..=85) || !(1..=8).contains(&owner) { continue; }
        // near somebody's keep, and not just at home in a castle next door
        let visits = |keep: (i32, i32)| gap(at, keep) <= 40 && gap(at, keep) < gap(at, homes[owner as usize]);
        if owner == me {
            v.army += 1;
            v.shooters += matches!(ty, 22 | 23 | 70 | 72 | 74 | 76 | 82) as i32;
            v.armoured += matches!(ty, 25 | 27 | 75) as i32;
            v.riders += matches!(ty, 28 | 74) as i32;
            v.at_his_gate += visits(his) as i32;
            v.away += (gap(at, yours) > 60 && !visits(his)) as i32;
        } else if owner == david {
            v.men += 1;
            v.at_your_gate += visits(yours) as i32;
            if marching && ai::scout::marches(m.i16(u + 0x42a)) {
                v.on_the_road += (gap(at, his) > 45) as i32;
                left = left.min(gap(at, homes[v.target.clamp(0, 8) as usize]));
            }
        } else {
            v.visitors += (visits(yours) && !ai::allied(m, owner, me)) as i32;
            guests[owner as usize] += (visits(his) && !ai::allied(m, owner, david)) as i32;
        }
    }
    v.guest = (1..9).max_by_key(|&q| guests[q]).filter(|&q| guests[q] >= 8).unwrap_or(0) as i32;
    if friends { (v.at_his_gate, v.at_your_gate) = (0, 0); }
    for n in [&mut v.shooters, &mut v.armoured, &mut v.riders] { *n = *n * 1000 / v.army.max(1); }
    (v.you_burnt, v.he_burnt) = (m.i32(TORN_DOWN + me as u64 * 4), m.i32(TORN_DOWN + david as u64 * 4));
    let health = |p| match ai::build::lord_unit(m, p) { 0 => 0, u => (m.i32(units::u(u) + 0x3c8) as i64 * 100 / m.i32(units::u(u) + 0x3cc).max(1) as i64) as i32 };
    (v.his_health, v.your_health) = (health(david), health(me));
    v.alive = (1..=8).filter(|&p| ai::build::lord_unit(m, p) != 0).map(|p| 1 << p).sum();
    v.lords = v.alive.count_ones() as i32;
    if v.target > 0 && left < i32::MAX { v.road = 100 - (left * 100 / gap(his, homes[v.target.clamp(0, 8) as usize]).max(1)).clamp(0, 100); }
    let habits = ai::scout::habits(m, david);
    (v.known, v.last) = (habits != Default::default(), habits.last);
    v
}

/// His lines about the war, by occasion, the most urgent last: seconds until the same occasion may come up again, what he
/// says to a rival and what he says to an ally. An empty list: he keeps it to himself.
type Occasion = (&'static str, u64, &'static [&'static str], &'static [&'static str]);
#[rustfmt::skip]
const OCCASIONS: &[Occasion] = &[
    ("hello", 100_000, &["David: Good morning, Kleiner. May the better castle win.", "David: Lindschied greets you. Build well, I like a challenge."],
        &["David: Good to see your banner, Freund. Let us begin."]),
    ("neighbour", 100_000, &["David: So close, Kleiner. I can smell your bread from here.", "David: We are neighbours. Keep your goats off my land."],
        &["David: Neighbours and friends. We share the watch, Freund."]),
    ("again", 100_000, &["David: You again, Kleiner. I remember how you fight.", "David: We have met before. I made a few notes."],
        &["David: Side by side this time, Freund. Good."]),
    ("rematch", 100_000, &["David: You again, Kleiner. The last one was yours. I made a few notes.", "David: You won the last time. I have not slept well since."],
        &["David: Side by side this time, Freund. Good."]),
    ("back", 100_000, &["David: You again? I still have your banner from the last time.", "David: Back for more, Kleiner? I like persistence."],
        &["David: Side by side this time, Freund. Good."]),
    ("archers", 400, &["David: Arrows against good steel? Bold.", "David: All bows and no shields. We shall see."], &[]),
    ("steel", 400, &["David: So much armour. My crossbowmen are delighted.", "David: Expensive men. I will try not to dent them."], &[]),
    ("riders", 400, &["David: Fine horses. A pity about the stairs.", "David: Knights against walls, Kleiner?"], &[]),
    ("recruits", 600, &["David: Drums behind your walls. So you do mean to fight.", "David: Your first soldiers. Do they know which end to hold?"],
        &["David: Soldiers at last. We will need them, Freund."]),
    ("engines", 400, &["David: Siege engines? Somebody takes me seriously.", "David: You brought carpenters. My walls are flattered."],
        &["David: Fine engines, Freund. Point them the right way."]),
    ("unguarded", 240, &["David: I count hardly a soldier behind your walls. Tempting.", "David: No army, Kleiner? You make this too easy.", "David: An open door and nobody home. I may drop by."],
        &["David: You need soldiers, Freund. I cannot be everywhere."]),
    ("away", 300, &["David: Your army is out and your keep is alone. Careless.", "David: Busy elsewhere, Kleiner? I could look after your castle."],
        &["David: Go on, Freund. But leave a watch on your walls."]),
    ("visitors", 180, &["David: You have guests, and they are not mine. Do survive.", "David: Somebody else at your gate? I was here first, Kleiner."],
        &["David: They are at your gate, Freund. Hold on!", "David: Man your walls, Freund. You are under attack."]),
    // `{}`: the lord it is about
    ("guests", 180, &["David: {} is at my gate. A busy day.", "David: Not now, Kleiner. {} wants to see my keep."],
        &["David: {} attacks me, Freund. I could use your bows.", "David: {} is at my gate. Stand by me, Freund."]),
    ("smoke", 240, &["David: Is that smoke over your roofs, Kleiner?", "David: A warm evening over there. Dig a well."], &["David: Your roofs are burning, Freund. Water, quickly!"]),
    ("burning", 180, &["David: Fire! Buckets, all of you!", "David: My roofs! Somebody will pay for that."], &["David: My village is burning, Freund. Watch the road for me."]),
    ("elsewhere", 150, &["David: Not you today, Kleiner. {} is first.", "David: My men are off to visit {}. Enjoy the quiet."], &[]),
    ("march", 150, &["David: My swords are on the road. Light your fires, Kleiner.", "David: I am coming to visit. Do not trouble yourself with supper.", "David: Hear that? Marching boots."],
        &["David: I march on {}. Strike with me, Freund.", "David: My men are on the road to {}. Bring yours."]),
    ("coming", 120, &[], &["David: Hold on, Freund. My men are on the way to you."]),
    ("turned", 200, &["David: I have counted your men. I come back with more.", "David: You filled your walls just in time, Kleiner."], &["David: Too many of them. We turn back, Freund."]),
    ("peaceover", 60, &["David: Our five minutes are over, Kleiner. Man your walls."], &[]),
    ("broken", 60, &["David: So much for your word, Kleiner.", "David: Soldiers on my land? Then the peace is over."], &[]),
    ("razed", 100, &["David: Your barns burn beautifully.", "David: One farm less to worry about, Kleiner.", "David: You really should guard your fields."], &[]),
    ("raided", 100, &["David: My fields! You will pay for every ear of wheat.", "David: Burning farms, Kleiner? I know that game better.", "David: Enjoy the bonfire. My riders are saddled."], &[]),
    ("atgate", 120, &["David: Knock, knock.", "David: A pleasant castle. I shall keep the curtains.", "David: Come down and greet your guests, Kleiner."], &[]),
    ("storm", 150, &["David: Over the wall, men! Mind the carpets.", "David: Ladders up. Your keep looks lonely, Kleiner."], &["David: My men are going in. Now, Freund!"]),
    ("rushed", 120, &["David: At my gate already? Good. I was getting bored.", "David: You brought friends. So did I.", "David: Mind the step. It is a long way down."], &[]),
    ("beaten", 90, &["David: Is that all? Send the next ones.", "David: Your men fought well. Briefly.", "David: I shall send you the bill for the cleaning."], &[]),
    ("repelled", 120, &["David: This round is yours. I learn quickly.", "David: Good walls. I will bring more men next time.", "David: Noted, Kleiner. Noted."],
        &["David: They held. I need more men, Freund."]),
    ("struck", 90, &["David: That one hurt, did it not?", "David: Your lord looks pale, Kleiner."], &["David: Get your lord off the wall, Freund!"]),
    ("wounded", 90, &["David: A scratch. Now it is my turn.", "David: You drew blood, Kleiner. That was a mistake."], &["David: That was close. Watch my back, Freund."]),
    ("fallen", 60, &["David: One chair less at the table.", "David: Another lord gone. Who is next, I wonder?"], &["David: One rival less, Freund."]),
    ("last", 0, &["David: Well fought, Kleiner. I shall remember this.", "David: So this is how it ends. Do not gloat, it is ugly."], &["David: It is up to you now, Freund. Avenge me."]),
];

struct Event {
    tag: &'static str,
    fallback: &'static str,
    david: usize,
    ally: bool,
}

impl Event {
    fn current(&self, hud: &HudState) -> bool {
        let l = &hud.lords;
        let (me, d) = (l.me as usize, self.david);
        if !(1..=8).contains(&me) || hud.end.is_some() || !l.in_game[me] ||
            l.in_game[d] == (self.tag == "last") || l.human[d] != -1 || l.who[d] != NAME ||
            (l.team[me] == l.team[d]) != self.ally { return false; }
        match self.tag {
            "breach" => !hud.keep_enclosed,
            "sealed" => hud.keep_enclosed,
            "hundred" => (100..200).contains(&l.merit[me][3]),
            "twohundred" => l.merit[me][3] >= 200,
            "player" => hud.hill.as_ref().is_some_and(|b| b.fort == l.me),
            "david" => hud.hill.as_ref().is_some_and(|b| b.fort == d as i32),
            _ => true,
        }
    }

    fn tags(&self, hud: &HudState) -> [&'static str; 4] {
        let me = hud.lords.me;
        let size = match hud.lords.merit[me as usize][3] {
            200.. => "huge", 100.. => "large", _ => "small",
        };
        let position = match &hud.hill {
            Some(b) if b.fort == me => "low",
            Some(b) if b.fort == self.david as i32 => "high",
            Some(_) => "contested",
            None if hud.keep_enclosed => "walled",
            None => "open",
        };
        [self.tag, if self.ally { "ally" } else { "rival" }, size, position]
    }
}

// Both availability queries and replies run off the frame thread. Reap
// a stalled helper even if the player already left the menu or match.
pub(crate) fn run_helper(exe: &std::path::Path, args: &[&str], input: &str, started: Instant, deadline: Duration) -> Option<String> {
    use std::{io::Write, process::{Command, Stdio}};
    let mut child = Command::new(exe).args(args).stdin(Stdio::piped())
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    // a few kilobytes at most: they fit the pipe, whether the helper reads them or not
    let _ = child.stdin.take()?.write_all(input.as_bytes());
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() && started.elapsed() <= deadline => break,
            Ok(Some(_)) => return None,
            Ok(None) if started.elapsed() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    Some(std::str::from_utf8(&output.stdout).ok()?.trim().to_owned())
}

fn compose(exe: &std::path::Path, tags: [&str; 4], started: Instant) -> Option<String> {
    let line = run_helper(exe, &tags, "", started, DEADLINE)?;
    if !(6..=60).contains(&line.len()) ||
        !line.bytes().all(|c| c.is_ascii_alphabetic() || b" .,?!'".contains(&c)) { return None; }
    Some(format!("David: {line}"))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Availability {
    Checking, Ready, OldOS, Ineligible, Disabled, NotReady, NoEnglish, Unavailable, Failed,
}

impl Availability {
    fn parse(result: Option<&str>) -> Self {
        match result {
            Some("ready") => Self::Ready,
            Some("oldOS") => Self::OldOS,
            Some("ineligible") => Self::Ineligible,
            Some("disabled") => Self::Disabled,
            Some("notReady") => Self::NotReady,
            Some("noEnglish") => Self::NoEnglish,
            Some("unavailable") => Self::Unavailable,
            _ => Self::Failed,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Checking => "Checking Apple Intelligence…",
            Self::Ready => "Apple Intelligence ready for English replies",
            Self::OldOS => "LLM requires macOS 26+ · Using written replies",
            Self::Ineligible => "Mac unsupported · Using written replies",
            Self::Disabled => "Apple Intelligence is off · Using written replies",
            Self::NotReady => "Model not ready · Using written replies",
            Self::NoEnglish => "English unavailable · Using written replies",
            Self::Unavailable => "LLM unavailable · Using written replies",
            Self::Failed => "Couldn’t check Apple Intelligence",
        }
    }
}

/// One check at a time while the row is visible. The menu result is
/// informational: the helper rechecks availability for every game event.
#[derive(Default)]
pub struct ModelCheck {
    pending: Option<mpsc::Receiver<(Availability, Instant)>>,
    result: Option<(Availability, Instant)>,
}

impl ModelCheck {
    pub fn status(&mut self, exe: &'static std::path::Path, now: Instant) -> Availability {
        if let Some(rx) = &self.pending {
            self.result = Some(match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return Availability::Checking,
                Err(TryRecvError::Disconnected) => (Availability::Failed, now),
            });
            self.pending = None;
        }
        if let Some((result, checked)) = self.result {
            if now.duration_since(checked) < Duration::from_secs(30) { return result; }
        }
        let (tx, rx) = mpsc::channel();
        if std::thread::Builder::new().name("david-availability".into()).spawn(move || {
            let result = run_helper(exe, &["--availability"], "", now, DEADLINE);
            let _ = tx.send((Availability::parse(result.as_deref()), Instant::now()));
        }).is_err() {
            self.result = Some((Availability::Failed, now));
            return Availability::Failed;
        }
        self.pending = Some(rx);
        Availability::Checking
    }
}

struct Pending {
    event: Event,
    started: Instant,
    rx: mpsc::Receiver<Option<String>>,
}

/// His army was on the road and is on its way home without having stormed anything.
pub fn turned(old: &View, now: &View) -> bool { old.on_the_road >= 5 && old.target > 0 && !old.storming && now.target == 0 && now.lords == old.lords && now.truce == 0 }

/// What he has noticed of the war, and when he last spoke about each occasion.
#[derive(Default)]
struct War {
    before: Option<View>,
    /// most of your men seen at his gate, and most of his at yours, in the attack that is going on
    siege: [i32; 2],
    /// buildings torn down by you and by him when he last mentioned it, or when it last was quiet for half a minute
    burnt: Option<(Instant, [i32; 2])>,
    /// occasions he has spoken about: when, and which of its lines he used
    spoken: Vec<(&'static str, Instant, usize)>,
    waiting: Vec<(&'static str, Instant)>,
    lines: usize,
    /// the whole match
    diary: Vec<Note>,
}

impl War {
    /// Compare two looks at the map. Something that happened stays worth a line for ten seconds.
    fn watch(&mut self, now: &View, clock: Instant, allied: bool) {
        let Some(old) = self.before.replace(*now) else { return };
        if now.tick < old.tick || now.tick > old.tick + 2000 { *self = War { before: Some(*now), ..Default::default() }; return; } // another game
        let mut seen = vec![];
        let mut on = |tag, yes: bool| if yes { seen.push(tag) };
        let first = old.tick < 250 && now.tick >= 250;
        on(if now.last == 1 { "rematch" } else if now.last == 2 { "back" } else if now.known { "again" } else if now.distance < 110 { "neighbour" } else { "hello" }, first);
        on("recruits", now.army >= 10 && old.army < 10);
        on("engines", now.engines > 0 && old.engines == 0);
        on("unguarded", now.tick > 3500 && now.army < 6 && now.tick / 750 != old.tick / 750);
        let out = |v: &View| v.away >= 15 && v.away * 10 >= v.army * 6;
        on("away", out(now) && !out(&old));
        on("visitors", now.visitors >= 8 && old.visitors < 8);
        // an army that leaves, whom it is for, and how it ends
        let out = |v: &View| v.on_the_road >= 5 && v.target > 0;
        on(if allied || now.target == now.me { "march" } else { "elsewhere" }, out(now) && !out(&old) && !now.storming && now.at_your_gate < 5);
        on("storm", now.storming && !old.storming && (allied || now.target == now.me));
        on("turned", turned(&old, now) && (allied || old.target == now.me));
        on("coming", now.helps == now.me && old.helps != now.me);
        on("guests", now.guest > 0 && old.guest == 0);
        on("burning", now.his_fires >= 3 && old.his_fires < 3);
        on("smoke", now.your_fires >= 3 && old.your_fires < 3);
        on(if old.truce <= 200 { "peaceover" } else { "broken" }, old.truce > 0 && now.truce == 0);
        on("atgate", now.at_your_gate >= 5 && old.at_your_gate < 5);
        on("rushed", now.at_his_gate >= 8 && old.at_his_gate < 8);
        on("wounded", now.his_health < old.his_health && now.his_health / 20 != old.his_health / 20);
        on("struck", now.your_health < old.your_health && now.your_health / 20 != old.your_health / 20);
        on("fallen", now.lords < old.lords);
        let grown = now.army >= 25 && old.army < 25 || now.army >= 60 && old.army < 60;
        on("archers", grown && now.shooters > 700);
        on("steel", grown && now.armoured > 600);
        on("riders", grown && now.riders > 400);
        // an attack is over when almost nobody of it is left at the gate; it was beaten if it had been a real one
        let [yours, his] = &mut self.siege;
        let mut notes = vec![];
        for (most, count, tag) in [(yours, now.at_his_gate, "beaten"), (his, now.at_your_gate, "repelled")] {
            *most = (*most).max(count);
            if *most >= 8 && count * 6 <= *most {
                on(tag, true);
                notes.push((tag, *most, [0; 7]));
                *most = 0;
            } else if count == 0 { *most = 0; }
        }
        let count = [now.you_burnt, now.he_burnt];
        let (since, base) = self.burnt.get_or_insert((clock, [old.you_burnt, old.he_burnt]));
        for (k, tag) in ["raided", "razed"].into_iter().enumerate() {
            if count[k] >= base[k] + 2 { on(tag, true); base[k] = count[k]; }
        }
        if clock.duration_since(*since) >= Duration::from_secs(30) { (*since, *base) = (clock, count); }
        self.waiting.extend(seen.into_iter().map(|tag| (tag, clock)));

        // His diary. What stood a second ago and is gone was torn down, unless more is gone than the game has counted: then
        // some of it was the owner's own doing, and he only knows how many.
        for (tag, before, after, n) in [("raided", old.his, now.his, now.you_burnt - old.you_burnt), ("razed", old.yours, now.yours, now.he_burnt - old.he_burnt)] {
            let mut gone: [i16; 7] = std::array::from_fn(|k| (before[k] - after[k]).max(0));
            if gone.iter().sum::<i16>() as i32 > n { gone = [0, 0, 0, 0, 0, 0, n as i16]; }
            if n > 0 { notes.push((tag, n, gone)); }
        }
        notes.extend((1..=8).filter(|q| old.alive >> q & 1 == 1 && now.alive >> q & 1 == 0).map(|q| ("fallen", q, [0; 7])));
        for (tag, yes, n) in [("peace", old.truce == 0 && now.truce > 0, old.price.max(0)), ("broken", old.truce > 200 && now.truce == 0, 0), ("turned", turned(&old, now) && old.target == now.me, now.army),
            ("wounded", now.his_health < old.his_health, now.his_health), ("struck", now.your_health < old.your_health, now.your_health)] {
            if yes { notes.push((tag, n, [0; 7])); }
        }
        for (what, n, houses) in notes {
            // one raid is one note, however long it takes
            match self.diary.iter_mut().rev().find(|d| d.what == what && now.tick - d.tick < 2400).filter(|_| what != "fallen") {
                Some(d) => {
                    d.n = if matches!(what, "raided" | "razed") { d.n + n } else { n };
                    for (all, more) in d.houses.iter_mut().zip(houses) { *all += more; }
                }
                None => self.diary.push(Note { tick: now.tick, what, n, houses }),
            }
        }
    }

    /// The next thing worth saying: the most urgent that is fresh and not worn out.
    fn next(&mut self, clock: Instant, allied: bool) -> Option<(&'static str, &'static str)> {
        self.waiting.retain(|w| clock.duration_since(w.1) <= Duration::from_secs(10));
        let (tag, _, rival, ally) = OCCASIONS.iter().rev().find(|o| {
            self.waiting.iter().any(|w| w.0 == o.0) && !(if allied { o.3 } else { o.2 }).is_empty()
                && !self.spoken.iter().any(|s| s.0 == o.0 && clock.duration_since(s.1) < Duration::from_secs(o.1))
        })?;
        self.waiting.retain(|w| w.0 != *tag);
        self.lines += 1;
        let choices = if allied { ally } else { rival };
        // one after the other, so that none comes back before the rest had their turn
        let line = self.spoken.iter().find(|s| s.0 == *tag).map_or(self.lines, |s| s.2 + 1) % choices.len();
        self.spoken.retain(|s| s.0 != *tag);
        self.spoken.push((tag, clock, line));
        Some((tag, choices[line]))
    }
}

#[derive(Default)]
pub(crate) struct Banter {
    fort: Option<i32>,
    close: bool,
    taunt: Option<Instant>,
    last: Option<Instant>,
    replies: usize,
    enclosed: Option<bool>,
    army: Option<i32>,
    milestones: u8,
    war: War,
    pending: Option<Pending>,
    previous: Option<String>,
    /// the occasion of his last remark, and the player it is about: `{}` in the line stands for his name
    pub about: (&'static str, usize),
}

impl Banter {
    /// He has just answered in the chat: his next remark can wait.
    pub fn spoke(&mut self, now: Instant) { self.last = Some(now); }
    pub fn diary(&self) -> &[Note] { &self.war.diary }

    pub fn taunted(&mut self, now: Instant) {
        self.pending = None;
        self.taunt = Some(now);
    }

    pub fn message(&mut self, hud: &HudState, now: Instant, muted: bool, enabled: bool) -> Option<String> {
        let event = self.event(hud, now);
        if muted || hud.game_paused != 0 {
            self.pending = None;
            return None;
        }
        if let Some(p) = self.pending.take() {
            if !enabled || !p.event.current(hud) || now.duration_since(p.started) > DEADLINE + Duration::from_secs(1) {
                return None;
            }
            match p.rx.try_recv() {
                Err(TryRecvError::Empty) if now.duration_since(p.started) < DEADLINE => {
                    self.pending = Some(p);
                    return None;
                }
                Ok(Some(line)) if now.duration_since(p.started) <= DEADLINE && self.previous.as_ref() != Some(&line) => {
                    self.previous = Some(line.clone());
                    return Some(line);
                }
                _ => return Some(p.event.fallback.into()),
            }
        }
        let event = event?;
        self.about = (event.tag, hud.david.map_or(0, |v| if event.tag == "guests" { v.guest } else { v.target }) as usize);
        // the helper knows no names
        if let Some(path) = enabled.then(helper).flatten().filter(|_| !event.fallback.contains("{}")) {
            let tags = event.tags(hud);
            let (tx, rx) = mpsc::channel();
            if std::thread::Builder::new().name("david-dialogue".into()).spawn(move || {
                let _ = tx.send(compose(path, tags, now));
            }).is_ok() {
                self.pending = Some(Pending { event, started: now, rx });
                return None;
            }
        }
        Some(event.fallback.into())
    }

    #[cfg(test)]
    fn line(&mut self, hud: &HudState, now: Instant) -> Option<&'static str> {
        self.event(hud, now).map(|event| event.fallback)
    }

    fn event(&mut self, hud: &HudState, now: Instant) -> Option<Event> {
        let l = &hud.lords;
        let me = l.me as usize;
        if !(1..=8).contains(&me) || hud.end.is_some() || !l.in_game[me] { return None; }
        let david = (1..=8).find(|&p| p != me && l.human[p] == -1 && l.who[p] == NAME)?;
        let allied = l.team[me] == l.team[david];
        let say = |tag, fallback| Some(Event { tag, fallback, david, ally: allied });
        if !l.in_game[david] {
            // his lord has fallen while others fight on
            self.war.before.take()?;
            self.war.waiting.push(("last", now));
            return self.war.next(now, allied).and_then(|(tag, line)| say(tag, line));
        }
        let walls = self.enclosed.replace(hud.keep_enclosed);
        let troops = l.merit[me][3];
        let previous = self.army.replace(troops);
        let fort = hud.hill.as_ref().map_or(0, |b| b.fort);
        let changed = self.fort.replace(fort).is_some_and(|old| old != fort);
        let close = hud.hill.as_ref().is_some_and(|b| {
            let (ours, theirs) = (b.team[me] as usize, b.team[david] as usize);
            (1..=8).contains(&ours) && (1..=8).contains(&theirs) && ours != theirs
                && b.hill.target > 30 && b.hill.score[ours] >= b.hill.target - 30
                && b.hill.score[theirs] >= b.hill.target - 30
        });
        let close_call = close && !self.close;
        self.close |= close;
        let elapsed = self.last.map_or(Duration::MAX, |t| now.duration_since(t));
        if let (Some(view), 0) = (&hud.david, hud.game_paused) { self.war.watch(view, now, allied); }
        if let Some(sent) = self.taunt {
            let age = now.duration_since(sent);
            if age < Duration::from_secs(3) { return None; } // let the player's line finish
            self.taunt = None;
            if age <= Duration::from_secs(10) && elapsed >= Duration::from_secs(8) {
                let v = hud.david.unwrap_or(View { army: 50, ..Default::default() });
                let choices = if allied {
                    ["David: Save it for the other side, Freund.", "David: We still share a banner."]
                } else if fort == david as i32 {
                    ["David: Louder. The wind is strong up here.", "David: Come up and say that, Kleiner."]
                } else if fort == l.me {
                    ["David: Enjoy the view while it lasts.", "David: Keep an eye on those stairs."]
                } else if v.at_your_gate >= 8 {
                    ["David: Speak up. My men at your gate cannot hear you.", "David: Shout from the window. We are right below."]
                } else if v.at_his_gate >= 8 {
                    ["David: Less talk, more climbing.", "David: Brave words from the wrong side of my wall."]
                } else if v.army < 10 {
                    ["David: Big words for so few spears.", "David: And who will do the fighting? You?"]
                } else {
                    ["David: A fine speech. Now show me your army.", "David: Words are cheap, Kleiner."]
                };
                let reply = choices[self.replies % choices.len()];
                self.replies += 1;
                self.last = Some(now);
                return say("taunt", reply);
            }
        }
        if elapsed < Duration::from_secs(12) { return None; }
        if let Some((tag, line)) = self.war.next(now, allied) {
            self.last = Some(now);
            return say(tag, line);
        }
        if elapsed < Duration::from_secs(15) { return None; }
        if close_call {
            self.last = Some(now);
            return say("race", "David: A close race. One last push, Kleiner.");
        }
        // Conquest only. React once per event, on a change since the
        // previous frame, so loading a late save doesn't trigger a greeting.
        if hud.hill.is_none() && hud.game_paused == 0 && elapsed >= Duration::from_secs(45) {
            let event = match () {
                _ if walls == Some(true) && !hud.keep_enclosed => Some((1, "breach",
                    "David: Seal that breach, Freund. Quickly!",
                    "David: There's a gap in your walls, Kleiner.")),
                _ if walls == Some(false) && hud.keep_enclosed => Some((2, "sealed",
                    "David: Good. Your keep is secure.",
                    "David: A fine wall. Let's see how well you man it.")),
                _ if (100..200).contains(&troops) && previous.is_some_and(|n| n < 100) => Some((4, "hundred",
                    "David: A hundred under your banner. Give the word when you're ready.",
                    "David: A hundred men already? Now we have a battle.")),
                _ if troops >= 200 && previous.is_some_and(|n| n < 200) => Some((8, "twohundred",
                    "David: Two hundred strong. Leave some men on your walls, Freund.",
                    "David: Two hundred men. I hope you brought enough bread.")),
                _ => None,
            };
            if let Some((flag, tag, ally, enemy)) = event {
                if self.milestones & flag == 0 {
                    self.milestones |= flag;
                    self.last = Some(now);
                    return say(tag, if allied { ally } else { enemy });
                }
            }
        }
        if !changed { return None; }
        let line = match (fort, allied) {
            (p, true) if p == l.me => "David: Well taken, Freund. Hold those stairs.",
            (p, false) if p == l.me => "David: You have the tower. You still need time.",
            (p, true) if p == david as i32 => "David: The tower is ours. Cover the stairs.",
            (p, false) if p == david as i32 => "David: My banner suits this place.",
            _ => return None,
        };
        self.last = Some(now);
        say(if fort == l.me { "player" } else { "david" }, line)
    }
}

#[test]
fn he_speaks_about_what_happens_and_does_not_repeat_himself() {
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let quiet = View { army: 40, his_health: 100, your_health: 100, lords: 2, tick: 1000, ..Default::default() };
    let mut war = War::default();
    let mut look = |t: u64, v: View, allied: bool| {
        war.watch(&View { tick: 1000 + t as i32 * 25, me: 1, ..v }, at(t), allied);
        war.next(at(t), allied).map(|n| n.0)
    };
    assert_eq!(look(0, quiet, false), None);
    assert_eq!(look(1, quiet, false), None);
    // one hut is no raid; two farms are. Then your army at his gate, then almost nobody left of it
    assert_eq!(look(12, View { you_burnt: 1, ..quiet }, false), None);
    assert_eq!(look(20, View { you_burnt: 2, ..quiet }, false), Some("raided"));
    assert_eq!(look(24, View { you_burnt: 6, ..quiet }, false), None, "he said that seconds ago");
    let quiet = View { you_burnt: 6, ..quiet };
    assert_eq!(look(40, View { at_his_gate: 30, ..quiet }, false), Some("rushed"));
    assert_eq!(look(60, View { at_his_gate: 30, his_health: 71, ..quiet }, false), Some("wounded"));
    assert_eq!(look(90, View { at_his_gate: 3, his_health: 71, army: 12, ..quiet }, false), Some("beaten"));
    // his own march, arrival and defeat; an ally hears of it, but not of what he does to a farm
    let quiet = View { his_health: 71, army: 12, ..quiet };
    assert_eq!(look(100, View { on_the_road: 20, target: 1, ..quiet }, false), Some("march"));
    assert_eq!(look(130, View { on_the_road: 20, target: 1, at_your_gate: 20, ..quiet }, false), Some("atgate"));
    assert_eq!(look(145, View { on_the_road: 20, target: 1, storming: true, at_your_gate: 20, ..quiet }, false), Some("storm"));
    assert_eq!(look(160, View { at_your_gate: 1, ..quiet }, true), Some("repelled"));
    assert_eq!(look(172, View { he_burnt: 5, ..quiet }, true), None);
    // nobody on your walls
    assert_eq!((190..270).filter_map(|t| look(t, View { army: 2, he_burnt: 5, ..quiet }, false)).collect::<Vec<_>>(), ["unguarded"]);
    // an army far from home, engines, and others at your gate, which an ally sees too
    let quiet = View { he_burnt: 5, army: 40, ..quiet };
    assert_eq!(look(300, View { away: 30, ..quiet }, false), Some("away"));
    assert_eq!(look(330, View { engines: 1, away: 30, ..quiet }, false), Some("engines"));
    assert_eq!(look(360, View { engines: 1, away: 30, visitors: 9, ..quiet }, true), Some("visitors"));
    // he turns back before your walls; he leaves for somebody else; guests, fire, and a peace that runs out or is broken
    let quiet = View { engines: 1, away: 30, visitors: 9, ..quiet };
    assert_eq!(look(400, View { on_the_road: 20, target: 1, ..quiet }, false), Some("march"));
    assert_eq!(look(440, quiet, false), Some("turned"));
    assert_eq!(look(480, View { on_the_road: 9, target: 3, ..quiet }, false), Some("elsewhere"));
    assert_eq!(look(520, View { on_the_road: 9, target: 3, guest: 3, ..quiet }, false), Some("guests"));
    assert_eq!(look(560, View { on_the_road: 9, target: 3, guest: 3, his_fires: 4, ..quiet }, false), Some("burning"));
    assert_eq!(look(600, View { truce: 100, ..quiet }, false), None);
    assert_eq!(look(640, quiet, false), Some("peaceover"));
    assert_eq!(look(680, View { truce: 9000, ..quiet }, false), None);
    assert_eq!(look(720, quiet, false), Some("broken"));
    // a jump in time is another game, not a disaster
    assert_eq!(look(20_000, View { lords: 1, he_burnt: 99, ..quiet }, false), None);
    // three raids, three different answers
    let mut war = War::default();
    let mut said = vec![];
    for t in 0..4 {
        war.watch(&View { tick: 1000 + t * 1500, you_burnt: t as i32 * 3, ..quiet }, at(t as u64 * 120), false);
        said.extend(war.next(at(t as u64 * 120), false).filter(|n| n.0 == "raided").map(|n| n.1));
    }
    said.sort_unstable();
    said.dedup();
    assert_eq!(said.len(), 3);
    // his greeting depends on how close you live and whether he knows you
    for (distance, known, last, tag) in [(200, false, 0, "hello"), (80, false, 0, "neighbour"), (80, true, 0, "again"), (80, true, 1, "rematch"), (200, true, 2, "back")] {
        let (mut war, v) = (War::default(), View { distance, known, last, tick: 240, ..quiet });
        war.watch(&v, start, false);
        war.watch(&View { tick: 260, ..v }, at(1), false);
        assert_eq!(war.next(at(1), false).unwrap().0, tag);
    }
    for (tag, _, rival, ally) in OCCASIONS {
        assert!(!rival.is_empty() || !ally.is_empty(), "{tag}");
        for line in rival.iter().chain(ally.iter()) {
            assert!(line.starts_with("David: ") && line.len() <= 76 && !line.contains("  "), "{line}");
        }
    }
}

#[test]
fn his_diary_knows_what_happened() {
    let start = Instant::now();
    let quiet = View { army: 40, his_health: 100, your_health: 100, lords: 3, alive: 0b1110, his: [9, 20, 6, 4, 1, 0, 12], yours: [6, 9, 5, 2, 0, 1, 9], price: 250, me: 1, ..Default::default() };
    let mut war = War::default();
    let mut look = |t: u64, v: View| war.watch(&View { tick: 1000 + t as i32 * 40, ..v }, start + Duration::from_secs(t), false);
    look(0, quiet);
    // you burn two of his farms and a hut within a minute, while he builds a house; then he takes a bakery, and you pull down a farm yourself
    look(20, View { his: [8, 20, 6, 4, 1, 0, 12], you_burnt: 1, ..quiet });
    look(40, View { his: [7, 19, 7, 4, 1, 0, 12], you_burnt: 3, ..quiet });
    let quiet = View { his: [7, 19, 7, 4, 1, 0, 12], you_burnt: 3, ..quiet };
    look(45, quiet);
    look(90, View { yours: [5, 9, 5, 1, 0, 1, 9], he_burnt: 1, ..quiet });
    let quiet = View { yours: [5, 9, 5, 1, 0, 1, 9], he_burnt: 1, ..quiet };
    look(120, View { at_his_gate: 30, ..quiet });
    look(150, View { at_his_gate: 2, ..quiet });
    look(180, View { truce: 12_000, ..quiet });
    look(200, quiet);
    look(230, View { alive: 0b0110, lords: 2, ..quiet });
    let told: Vec<_> = war.diary.iter().map(|n| (n.tick, n.what, n.n, n.houses)).collect();
    let none = [0; 7];
    assert_eq!(told, [(1800, "raided", 3, [2, 1, 0, 0, 0, 0, 0]), (4600, "razed", 1, [0, 0, 0, 0, 0, 0, 1]), (7000, "beaten", 30, none), (8200, "peace", 250, none), (9000, "broken", 0, none), (10_200, "fallen", 3, none)]);
}

#[test]
fn async_replies_expire_and_follow_the_current_game() {
    let mut hud = HudState::default();
    hud.lords.me = 1;
    hud.lords.in_game[1] = true;
    hud.lords.in_game[2] = true;
    hud.lords.human[2] = -1;
    hud.lords.team[2] = 2;
    hud.lords.who[2] = NAME.into();
    let started = Instant::now();
    let request = || {
        let (tx, rx) = mpsc::channel();
        let event = Event { tag: "breach", fallback: "script", david: 2, ally: false };
        let pending = Some(Pending { event, started, rx });
        (Banter { pending, last: Some(started), ..Default::default() }, tx)
    };
    let (mut b, tx) = request();
    assert_eq!(b.pending.as_ref().unwrap().event.tags(&hud), ["breach", "rival", "small", "open"]);
    assert_eq!(b.message(&hud, started, false, true), None);
    tx.send(Some("composed".into())).unwrap();
    assert_eq!(b.message(&hud, started, false, true).as_deref(), Some("composed"));
    assert_eq!(b.message(&hud, started, false, true), None);
    let (mut b, _tx) = request();
    assert_eq!(b.message(&hud, started + DEADLINE, false, true).as_deref(), Some("script"));
    let (mut b, tx) = request();
    tx.send(None).unwrap();
    assert_eq!(b.message(&hud, started, false, true).as_deref(), Some("script"));
    for (muted, enabled, sealed) in [(true, true, false), (false, false, false), (false, true, true)] {
        let (mut b, tx) = request();
        hud.keep_enclosed = sealed;
        tx.send(Some("stale".into())).unwrap();
        assert_eq!(b.message(&hud, started, muted, enabled), None);
        assert!(b.pending.is_none());
    }
}

#[test]
fn availability_checks_expire_and_fail_closed() {
    use Availability::*;
    for (token, expected) in [
        ("ready", Ready), ("oldOS", OldOS), ("ineligible", Ineligible), ("disabled", Disabled),
        ("notReady", NotReady), ("noEnglish", NoEnglish), ("unavailable", Unavailable),
        ("", Failed), ("ready\nwrong", Failed), ("unrecognized", Failed),
    ] {
        assert_eq!(Availability::parse(Some(token)), expected);
    }
    assert_eq!(Availability::parse(None), Failed);
    let exe = std::path::Path::new("/nonexistent/david-dialogue");
    let now = Instant::now();
    let (tx, rx) = mpsc::channel();
    let mut check = ModelCheck { pending: Some(rx), result: None };
    assert_eq!(check.status(exe, now), Checking);
    tx.send((Ready, now)).unwrap();
    assert_eq!(check.status(exe, now), Ready);
    assert_eq!(check.status(exe, now + Duration::from_secs(29)), Ready);
    assert_eq!(check.status(exe, now + Duration::from_secs(30)), Checking);
    assert_eq!(check.pending.take().unwrap().recv_timeout(DEADLINE).unwrap().0, Failed);
}

#[test]
#[ignore = "local Apple Intelligence smoke test with the bundled helper"]
fn bundled_dialogue() {
    let exe = std::env::var_os("DAVID_DIALOGUE_HELPER").map(std::path::PathBuf::from).unwrap_or_else(||
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/david-extras/Strong Hold.app/Contents/MacOS/david-dialogue"));
    let result = run_helper(&exe, &["--availability"], "", Instant::now(), DEADLINE);
    assert_eq!(Availability::parse(result.as_deref()), Availability::Ready);
    let mut successes = 0;
    for (event, size, position) in [
        ("breach", "small", "open"), ("sealed", "small", "walled"),
        ("hundred", "large", "walled"), ("twohundred", "huge", "walled"),
        ("player", "small", "low"), ("david", "large", "high"),
        ("race", "small", "contested"), ("taunt", "large", "low"),
    ] {
        for side in ["ally", "rival"] {
            let start = Instant::now();
            let line = compose(&exe, [event, side, size, position], start);
            eprintln!("{event} {side} {:?} {line:?}", start.elapsed());
            successes += usize::from(line.is_some());
        }
    }
    assert!(successes > 0, "no model responses; check Apple Intelligence availability");
    assert!(compose(&exe, ["invalid"; 4], Instant::now()).is_none());
}

#[test]
fn conquest_replies_follow_visible_changes_once() {
    let mut hud = HudState::default();
    hud.lords.me = 1;
    hud.lords.in_game[1] = true;
    hud.lords.in_game[2] = true;
    hud.lords.human[2] = -1;
    hud.lords.team[2] = 2;
    hud.lords.who[2] = NAME.into();
    hud.keep_enclosed = true;
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let mut b = Banter::default();
    assert_eq!(b.line(&hud, start), None);
    hud.keep_enclosed = false;
    assert!(b.line(&hud, at(1)).unwrap().contains("gap"));
    hud.keep_enclosed = true;
    assert_eq!(b.line(&hud, at(2)), None);
    hud.keep_enclosed = false;
    assert_eq!(b.line(&hud, at(50)), None);
    hud.lords.merit[1][3] = 100;
    assert!(b.line(&hud, at(51)).unwrap().contains("hundred men"));
    hud.lords.team[1] = 2;
    hud.lords.merit[1][3] = 200;
    assert!(b.line(&hud, at(100)).unwrap().contains("Freund"));
}

#[test]
fn responds_to_play_and_respects_the_current_sides() {
    let mut hud = HudState::default();
    hud.hill = Some(Default::default());
    let l = &mut hud.lords;
    l.me = 1;
    l.in_game[1] = true;
    l.in_game[2] = true;
    l.human[2] = -1;
    l.team[2] = 2;
    l.who[2] = NAME.into();
    let t = Instant::now();
    let at = |s| t + Duration::from_secs(s);
    let mut b = Banter::default();
    assert_eq!(b.line(&hud, t), None);
    hud.hill.as_mut().unwrap().fort = 1;
    assert!(b.line(&hud, at(1)).unwrap().contains("You have the tower"));
    assert_eq!(b.line(&hud, at(16)), None);
    hud.hill.as_mut().unwrap().fort = 2;
    assert!(b.line(&hud, at(17)).unwrap().contains("banner"));
    b.taunted(at(26));
    assert_eq!(b.line(&hud, at(27)), None);
    assert!(b.line(&hud, at(29)).unwrap().contains("wind"));
    let board = hud.hill.as_mut().unwrap();
    board.hill.target = 180;
    board.team[1] = 1;
    board.team[2] = 2;
    board.hill.score[1] = 152;
    board.hill.score[2] = 155;
    assert!(b.line(&hud, at(45)).unwrap().contains("close race"));
    assert_eq!(b.line(&hud, at(61)), None);
    hud.lords.team[1] = 2;
    b.taunted(at(62));
    assert!(b.line(&hud, at(65)).unwrap().contains("share"));
    // the reply to a taunt depends on where the armies stand
    hud.lords.team[1] = 1;
    hud.hill = None;
    for (t, view, word) in [(100, View { army: 3, ..Default::default() }, "few spears"), (120, View { army: 40, at_his_gate: 20, ..Default::default() }, "wrong side"),
        (140, View { army: 40, at_your_gate: 20, ..Default::default() }, "cannot hear"), (160, View { army: 40, ..Default::default() }, "Words are cheap")] {
        hud.david = Some(view);
        b.war = War::default();
        b.taunted(at(t));
        let line = b.line(&hud, at(t + 3)).unwrap();
        assert!(line.contains(word), "{line}");
    }
    // his last words, once
    hud.lords.in_game[2] = false;
    b.taunted(at(190));
    assert!(b.line(&hud, at(193)).unwrap().contains("how it ends"));
    assert_eq!(b.line(&hud, at(230)), None);
}
