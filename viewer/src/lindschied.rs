//! David's text replies use the displayed game state only. They never enter
//! the simulation, a replay or the LAN chat stream.
use crate::hud::HudState;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

pub(crate) const NAME: &str = "Lord David von Lindschied";
pub(crate) const V15_CHECKSUM: u64 = 2178671389865578895;
pub(crate) const V16_CHECKSUM: u64 = 17084045399404188445;
pub(crate) const V17_CHECKSUM: u64 = 7665664517318106139;
pub(crate) const V20_CHECKSUM: u64 = 14971416520348099156;
pub(crate) const V21_CHECKSUM: u64 = 14912183795598955306;

pub const DIALOGUE: &str = "DavidLocalDialogue";
pub const LEARN: &str = "DavidLocalLearning";
pub const EXPORT: &str = "DavidExportForecasts";
/// Existing choices take precedence. Only the two local features start enabled.
pub fn enabled(key: &str) -> bool {
    crate::menu::opt(key, matches!(key, DIALOGUE | LEARN))
}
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
            !l.in_game[d] || l.human[d] != -1 || l.who[d] != NAME ||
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
fn run_helper(exe: &std::path::Path, args: &[&str], started: Instant) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(exe).args(args).stdin(Stdio::null())
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() && started.elapsed() <= DEADLINE => break,
            Ok(Some(_)) => return None,
            Ok(None) if started.elapsed() < DEADLINE => std::thread::sleep(Duration::from_millis(25)),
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
    let line = run_helper(exe, &tags, started)?;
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
            let result = run_helper(exe, &["--availability"], now);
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
    pending: Option<Pending>,
    previous: Option<String>,
}

impl Banter {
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
        if let Some(path) = enabled.then(helper).flatten() {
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
        let david = (1..=8).find(|&p| p != me && l.in_game[p] && l.human[p] == -1 && l.who[p] == NAME)?;
        let allied = l.team[me] == l.team[david];
        let say = |tag, fallback| Some(Event { tag, fallback, david, ally: allied });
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
        if let Some(sent) = self.taunt {
            let age = now.duration_since(sent);
            if age < Duration::from_secs(3) { return None; } // let the player's line finish
            self.taunt = None;
            if age <= Duration::from_secs(10) && elapsed >= Duration::from_secs(8) {
                let choices = if allied {
                    ["David: Save it for the other side, Freund.", "David: We still share a banner."]
                } else if fort == david as i32 {
                    ["David: Louder. The wind is strong up here.", "David: Come up and say that, Kleiner."]
                } else if fort == l.me {
                    ["David: Enjoy the view while it lasts.", "David: Keep an eye on those stairs."]
                } else {
                    ["David: A fine speech. Now show me your army.", "David: Words are cheap, Kleiner."]
                };
                let reply = choices[self.replies % choices.len()];
                self.replies += 1;
                self.last = Some(now);
                return say("taunt", reply);
            }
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
    let result = run_helper(&exe, &["--availability"], Instant::now());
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
    hud.lords.in_game[2] = false;
    b.taunted(at(75));
    assert_eq!(b.line(&hud, at(78)), None);
}
