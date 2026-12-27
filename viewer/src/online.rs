//! Playing over the internet by invite code (docs/INVITE_CODES.md). lan.rs keeps speaking TCP to an address on this
//! machine; this file carries that TCP through iroh: a direct connection between the two computers where the routers
//! allow it, else through one of iroh's free relay servers, always encrypted from end to end. The code is the public
//! key of the host's connection, a new one per hosted game.
//!
//! friend's lan.rs -TCP-> 127.0.0.1 - `Line` == internet == `Line` - 127.0.0.1 -TCP-> host's lan.rs
//!
//! Nothing here runs, and nobody is contacted, until a player clicks Invite friends or uses a code.
use crate::lan::Found;
use flate2::write::{DeflateDecoder, DeflateEncoder};
use iroh::endpoint::{presets, Connection, ConnectionError, QuicTransportConfig, RecvStream, SendStream};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use std::collections::HashMap;
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Semaphore};
use tokio::time::timeout;

const ALPN: &[u8] = b"strong-hold/game/1";
/// A stream's first byte: what the friend wants.
const ASK: u8 = b'?'; // the announce text (Net::set_announce)
const PLAY: u8 = b'='; // the game port
/// No sign of life this long = the connection is gone (iroh's own default is 30 s; the game waits 30 s for a rejoin).
const SILENCE: Duration = Duration::from_secs(10);
const CONNECT: Duration = Duration::from_secs(20);
/// Bytes taken from the game and not sent yet, per connection: the game writes from its own thread and must not wait
/// (a joining player's 2 MB; a map file).
const BUFFER: usize = 16 << 20;
/// Connections a host takes at once (8 players and their spectators; whoever has the code can knock).
const GUESTS: usize = 32;
/// A relay server lets 48 KB/s through per sender. A host with more than `FEW` guests on it gathers what it sends for this
/// long: a packet's own weight is several times that of a tick (8 players: 20 s of game took 46 s without it).
const FEW: usize = 3;
const GATHER: Duration = Duration::from_millis(30);
/// How long lan.rs waits for its welcome when it reconnects (`Net::reconnect`).
const RECONNECT: Duration = Duration::from_millis(900);

fn rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("online").enable_all().build().expect("online threads"))
}

/// The internet side of one hosted or joined game. Dropped = offline, the others are told at once.
pub struct Line {
    ep: Endpoint,
    /// By the local TCP port the game sees as its peer (host), or 0 (guest: the one connection to the host).
    conns: Conns,
    over: Arc<AtomicBool>,
}
type Conns = Arc<Mutex<HashMap<u16, Connection>>>;

impl Line {
    pub fn code(&self) -> String { self.ep.id().to_z32() }
    /// Host: the game's peer on TCP port `port` came over the internet.
    pub fn carries(&self, port: u16) -> bool { self.conns.lock().unwrap().contains_key(&port) }
    /// The connection behind `port` (guest: 0) runs through a relay server; None = not known (yet).
    pub fn relayed(&self, port: u16) -> Option<bool> {
        by_relay(self.conns.lock().unwrap().get(&port)?)
    }
    /// Guest: the host closed the game on purpose: no use in trying it again.
    pub fn over(&self) -> bool { self.over.load(Relaxed) }
}

fn by_relay(c: &Connection) -> Option<bool> { c.paths().iter().find(|p| p.is_selected()).map(|p| p.is_relay()) }

static CLOSING: Mutex<Vec<tokio::task::JoinHandle<()>>> = Mutex::new(vec![]);
impl Drop for Line {
    fn drop(&mut self) {
        let ep = self.ep.clone();
        let mut closing = CLOSING.lock().unwrap();
        closing.retain(|t| !t.is_finished());
        closing.push(rt().spawn(async move { ep.close().await }));
    }
}

/// The app quits: the goodbyes of `Line::drop` get out first (else the others wait `SILENCE` for us).
pub fn finish() {
    let closing = std::mem::take(&mut *CLOSING.lock().unwrap());
    if closing.is_empty() { return; }
    rt().block_on(async { let _ = timeout(Duration::from_secs(1), async { for t in closing { let _ = t.await; } }).await; });
}

/// How to reach the others. The app: `Internet`. Tests: only this machine, or only through a relay server.
#[derive(Clone, Copy, PartialEq)]
enum Way { Internet, #[cfg(test)] Local, #[cfg(test)] Relay }

async fn endpoint(way: Way) -> Result<Endpoint, String> {
    // BBR: iroh's free relays let 48 KB/s through per sender. The default (Cubic) fills their queue: 5 s of delay and
    // 6 s stalls while a match is sent; BBR finds the rate (measured 2026-12-27, docs/INVITE_CODES.md)
    let transport = QuicTransportConfig::builder()
        .max_idle_timeout(Some(SILENCE.try_into().expect("10 s")))
        .keep_alive_interval(Duration::from_secs(2))
        .max_concurrent_bidi_streams(8u32.into())
        .max_concurrent_uni_streams(0u32.into())
        .congestion_controller_factory(Arc::new(noq_proto::congestion::Bbr3Config::default()))
        .build();
    let b = match way {
        Way::Internet => Endpoint::builder(presets::N0),
        #[cfg(test)]
        Way::Local => Endpoint::builder(presets::Minimal).relay_mode(iroh::RelayMode::Disabled),
        #[cfg(test)]
        Way::Relay => Endpoint::builder(presets::N0).clear_ip_transports(),
    };
    b.secret_key(SecretKey::generate()).alpns(vec![ALPN.to_vec()]).transport_config(transport).bind().await.map_err(|e| {
        eprintln!("online: {e}");
        NO_INTERNET.to_string()
    })
}
const NO_INTERNET: &str = "Can't reach the internet. Check your connection and try again.";
const NO_ANSWER: &str = "No game answers to this code. Ask your friend for a new one: a code ends with its game.";

/// Go online with the game on `port`: whoever has the code reaches it. `announce` = what the game says about itself
/// (`Net::set_announce`). Takes a second or two: not for the UI thread.
pub fn host(port: u16, announce: Arc<Mutex<String>>) -> Result<Line, String> { host_by(Way::Internet, port, announce) }

fn host_by(way: Way, port: u16, announce: Arc<Mutex<String>>) -> Result<Line, String> {
    rt().block_on(async {
        let line = Line { ep: endpoint(way).await?, conns: Default::default(), over: Default::default() };
        #[cfg(test)]
        let wait = way != Way::Local;
        #[cfg(not(test))]
        let wait = true;
        if wait && timeout(CONNECT, line.ep.online()).await.is_err() { return Err(NO_INTERNET.into()); }
        rt().spawn(serve(line.ep.clone(), port, announce, line.conns.clone()));
        Ok(line)
    })
}

async fn serve(ep: Endpoint, port: u16, announce: Arc<Mutex<String>>, conns: Conns) {
    let room = Arc::new(Semaphore::new(GUESTS));
    while let Some(incoming) = ep.accept().await {
        let Ok(seat) = room.clone().try_acquire_owned() else { incoming.refuse(); continue };
        let (announce, conns) = (announce.clone(), conns.clone());
        rt().spawn(async move {
            let _seat = seat;
            let Ok(c) = incoming.await else { return };
            while let Ok((w, r)) = c.accept_bi().await { rt().spawn(answer(c.clone(), w, r, port, announce.clone(), conns.clone())); }
        });
    }
}

/// Host: one stream of a guest.
async fn answer(c: Connection, mut w: SendStream, mut r: RecvStream, port: u16, announce: Arc<Mutex<String>>, conns: Conns) {
    let mut what = [0u8; 1];
    if !matches!(timeout(SILENCE, r.read_exact(&mut what)).await, Ok(Ok(()))) { return; }
    match what[0] {
        ASK => {
            let text = announce.lock().unwrap().clone();
            if w.write_all(text.as_bytes()).await.is_ok() && w.finish().is_ok() { let _ = w.stopped().await; }
        }
        PLAY => {
            let Ok(tcp) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await else { return };
            let Ok(ours) = tcp.local_addr().map(|a| a.port()) else { return };
            conns.lock().unwrap().insert(ours, c); // before the first byte: the game asks `carries` at the Hello
            let crowded = { let conns = conns.clone(); move || conns.lock().unwrap().values().filter(|c| by_relay(c) == Some(true)).count() > FEW };
            pipe(tcp, w, r, crowded).await;
            conns.lock().unwrap().remove(&ours);
        }
        _ => {}
    }
}

/// An invite code in `text` (the code alone, or a whole message around it).
pub fn code_in(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric()).map(str::to_ascii_lowercase).find(|w| w.len() == 52 && EndpointId::from_z32(w).is_ok())
}

/// The game behind `code`, at an address on this machine that leads to it while the Line lives. Can take seconds: not
/// for the UI thread.
pub fn find(code: &str) -> Result<(Found, Line), String> {
    let id = EndpointId::from_z32(code).map_err(|_| "That is not an invite code.".to_string())?;
    find_by(Way::Internet, id.into())
}

fn find_by(way: Way, host: EndpointAddr) -> Result<(Found, Line), String> {
    rt().block_on(async {
        let line = Line { ep: endpoint(way).await?, conns: Default::default(), over: Default::default() };
        let g = Guest { ep: line.ep.clone(), host, conns: line.conns.clone(), over: line.over.clone(), dialing: Default::default() };
        let c = g.connection().await.ok_or(NO_ANSWER)?;
        let text = timeout(SILENCE, async {
            let (mut w, mut r) = c.open_bi().await.ok()?;
            w.write_all(&[ASK]).await.ok()?;
            r.read_to_end(4096).await.ok()
        }).await.ok().flatten().ok_or(NO_ANSWER)?;
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.map_err(|e| e.to_string())?;
        let at = door.local_addr().map_err(|e| e.to_string())?;
        let found = crate::lan::parse_found(&String::from_utf8_lossy(&text), at.ip()).ok_or("Different game version.")?;
        let g = Arc::new(g);
        let ep = line.ep.clone();
        rt().spawn(async move {
            loop {
                tokio::select! {
                    _ = ep.closed() => return,
                    s = door.accept() => if let Ok((tcp, _)) = s { rt().spawn(carry(g.clone(), tcp)); },
                }
            }
        });
        Ok((Found { addr: SocketAddr::new(at.ip(), at.port()), ..found }, line))
    })
}

struct Guest { ep: Endpoint, host: EndpointAddr, conns: Conns, over: Arc<AtomicBool>, dialing: tokio::sync::Mutex<()> }

impl Guest {
    /// The connection to the host, a new one if the last is gone.
    async fn connection(&self) -> Option<Connection> {
        let _one = self.dialing.lock().await;
        let had = self.conns.lock().unwrap().get(&0).filter(|c| c.close_reason().is_none()).cloned();
        if had.is_some() { return had; }
        let c = match timeout(CONNECT, self.ep.connect(self.host.clone(), ALPN)).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => { eprintln!("online: {e}"); return None }
            Err(_) => return None,
        };
        self.conns.lock().unwrap().insert(0, c.clone());
        let (over, gone) = (self.over.clone(), c.clone());
        rt().spawn(async move { if let ConnectionError::ApplicationClosed(_) = gone.closed().await { over.store(true, Relaxed); } });
        Some(c)
    }
}

/// Guest: one TCP connection of the game to the host's.
async fn carry(g: Arc<Guest>, tcp: TcpStream) {
    let asked = Instant::now();
    let Some(c) = g.connection().await else { return };
    // the game has given up on this one meanwhile and tries again: its Hello must not arrive twice
    if asked.elapsed() > RECONNECT { return; }
    let Ok((mut w, r)) = c.open_bi().await else { return };
    if w.write_all(&[PLAY]).await.is_ok() { pipe(tcp, w, r, || false).await; }
}

/// Both directions until each has ended. What the game writes is taken at once (`BUFFER`) and goes out deflated as one
/// stream (a tick's messages look like the last one's); while `crowded`, gathered for `GATHER`.
async fn pipe(tcp: TcpStream, mut w: SendStream, mut r: RecvStream, crowded: impl Fn() -> bool) {
    let _ = tcp.set_nodelay(true);
    let (mut from_game, mut to_game) = tcp.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let room = Arc::new(Semaphore::new(BUFFER));
    let take = async move {
        let mut b = vec![0u8; 64 << 10];
        while let Ok(n @ 1..) = from_game.read(&mut b).await {
            let Ok(held) = room.clone().acquire_many_owned(n as u32).await else { return };
            if tx.send((b[..n].to_vec(), held)).is_err() { return; }
        }
    };
    let send = async move {
        let mut z = DeflateEncoder::new(vec![], flate2::Compression::fast());
        while let Some(first) = rx.recv().await {
            if crowded() { tokio::time::sleep(GATHER).await; }
            let mut batch = vec![first];
            while batch.len() < 64 { let Ok(b) = rx.try_recv() else { break }; batch.push(b); }
            for (b, _held) in &batch { let _ = z.write_all(b); } // into a Vec: can't fail
            let _ = z.flush();
            if w.write_all(&std::mem::take(z.get_mut())).await.is_err() { return; }
        }
        if w.finish().is_ok() { let _ = w.stopped().await; }
    };
    let receive = async move {
        let mut b = vec![0u8; 64 << 10];
        let mut z = DeflateDecoder::new(vec![]);
        while let Ok(Some(n)) = r.read(&mut b).await {
            if z.write_all(&b[..n]).is_err() || z.flush().is_err() { break; }
            if to_game.write_all(&std::mem::take(z.get_mut())).await.is_err() { return; }
        }
        let _ = to_game.shutdown().await;
    };
    tokio::join!(take, send, receive);
}

/// lan.rs tests: lines without the internet (`relay` false), or through iroh's real relay servers.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    fn way(relay: bool) -> Way { if relay { Way::Relay } else { Way::Local } }
    pub fn host(port: u16, announce: Arc<Mutex<String>>, relay: bool) -> Line { host_by(way(relay), port, announce).expect("online") }
    pub fn find(host: &Line, relay: bool) -> Result<(Found, Line), String> {
        if relay { return find_by(Way::Relay, EndpointId::from_z32(&code_in(&host.code()).unwrap()).unwrap().into()); }
        let port = host.ep.bound_sockets().iter().find(|a| a.is_ipv4()).unwrap().port();
        find_by(Way::Local, EndpointAddr::new(host.ep.id()).with_ip_addr((Ipv4Addr::LOCALHOST, port).into()))
    }
    impl Line {
        /// The guest's connection breaks.
        pub fn cut(&self) { self.conns.lock().unwrap()[&0].close(0u32.into(), b""); }
    }
}

#[test]
fn code_out_of_a_message() {
    let code = SecretKey::generate().public().to_z32();
    assert_eq!(code.len(), 52);
    for text in [code.clone(), format!("Join me!\n{code}."), format!("  \"{}\"", code.to_uppercase())] { assert_eq!(code_in(&text).as_deref(), Some(&*code), "{text}"); }
    for text in ["", "192.168.1.20:47778", &code[1..], &format!("{code}a"), &"l".repeat(52)] { assert_eq!(code_in(text), None, "{text}"); }
}
