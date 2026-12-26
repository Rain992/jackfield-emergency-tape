//! Primary and secondary: a second copy of this program on another PC, which takes over if the first one
//! fails or cannot be seen.
//!
//! - The secondary asks the primary how it is, four times a second, over an encrypted connection. Each
//!   side can prove who it is: the secondary with a pairing code, the primary with its certificate's key.
//! - Only one of them is `active`: it plays, sends the AES67 streams and announces them. The other waits.
//! - Before taking over, a copy listens to the streams. If the other one is still sending, it stays quiet.
//! - Only AES67 is taken over. A station with just a sound card always plays from the primary
//!   (`Unit::active`), because two PCs cannot hear each other's jacks. The secondary's cards stay quiet.
//! - Going back never happens by itself in the middle of a tape.
//! - Everything is set up on the primary, and copied to the secondary (`copy`).
//!
//! How it is laid out: `beat` is the primary answering a question. `secondary` is the secondary asking it.
//! `primary` is the primary noticing that no questions come. `take` and `rest` start and stop being the one
//! that plays, and nothing else does. `run` and `copy` are the two threads.
//!
//! The danger in this file is both PCs sending at once, which spoils the sound for everyone. If in doubt, a
//! copy stays quiet. Try any change with `tests/run_pair.sh`.

use crate::app::{App, Unit, now_ms};
use crate::library::{Tape, good_id};
use crate::settings::{HandBack, Role, Settings};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_rustls::rustls;

/// Goes up when the two copies would no longer understand each other.
const PROTOCOL: u32 = 1;
/// How often the secondary asks
const EVERY: Duration = Duration::from_millis(250);
/// How long to listen to the streams before taking over
const LISTEN: Duration = Duration::from_millis(250);
/// A primary that has just started waits this long to hear whether the secondary is playing.
const START_WAIT: Duration = Duration::from_secs(3);
/// The primary has to have been well for this long before it takes the tape back by itself.
const WELL: Duration = Duration::from_secs(10);
/// The reason to give when it was a person. `status` compares with this.
const ASKED: &str = "someone pressed Hand over";
/// Tapes are copied in pieces of this size: 4 MB
pub const PIECE: u64 = 4 << 20;

/// What one station was doing, so the other copy can carry on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Snap {
    pub id: u32,
    pub playing: bool,
    pub track: String,
    /// Place in the playlist, from 0
    pub item: usize,
    pub position: f64,
    pub jingle: bool,
}

/// What the secondary says, four times a second
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Beat {
    /// `PROTOCOL`, which has to be the same on both
    protocol: u32,
    /// Which start of the program this is, and a number that goes up. After a break in the network an old
    /// question can still arrive, seconds late, and must not be believed.
    boot: u64,
    number: u64,
    version: String,
    name: String,
    /// It is the one that plays
    active: bool,
    /// It has everything that the primary has
    copied: bool,
    /// What it is copying now, in words
    copying: String,
    problem: String,
    stations: Vec<Snap>,
    /// The address its streams come from
    stream_ip: Option<Ipv4Addr>,
    /// Where other equipment can reach it, and how to know it is the real one
    door: Option<String>,
    pin: String,
    /// Someone pressed Hand over or Hand back on the secondary's page
    hand: bool,
}
/// What the primary tells the secondary to do
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Order {
    #[default]
    None,
    /// Start playing, from these places
    Take,
    /// Stop playing: the primary takes it from here
    Release,
}
/// What the primary answers
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Answer {
    protocol: u32,
    version: String,
    name: String,
    active: bool,
    order: Order,
    /// Why the secondary should take over
    why: String,
    stations: Vec<Snap>,
    stream_ip: Option<Ipv4Addr>,
    door: Option<String>,
    pin: String,
    /// Changes whenever there is something new to copy
    revision: String,
}

/// Kept on the disk, readable only by this user
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Kept {
    /// On the primary: the hash of the pairing code's key
    hash: String,
    /// On the secondary: the key itself, and the primary's fingerprint
    key: String,
    pin: String,
    /// They have met, so this copy knows enough to take over
    met: bool,
    /// The first copy has replaced what was here before
    copied: bool,
    other_name: String,
    other_stream_ip: Option<Ipv4Addr>,
}

/// What is known about the other copy
struct Other {
    seen: Instant,
    seen_ms: u64,
    active: bool,
    copied: bool,
    copying: String,
    problem: String,
    address: Option<String>,
    pin: String,
}
/// A change that has been decided on, but is not finished
#[derive(Clone, Copy, PartialEq, Debug)]
enum Pending {
    /// The secondary is to take over
    Over,
    /// The primary is to have it back
    Back,
}
/// Everything this file remembers
struct State {
    kept: Kept,
    role: Role,
    /// The last question: which start of the secondary, and its number
    last: (u64, u64),
    /// On the secondary: the number of the last question it asked
    asked: u64,
    other: Option<Other>,
    /// Since when this copy has been waiting to hear from the other
    waiting: Instant,
    /// The primary has just started and does not know yet who is playing
    starting: Option<Instant>,
    pending: Option<Pending>,
    /// Why it is changing over, and since when this copy has had no audio network
    why: String,
    deaf: Option<Instant>,
    /// Where the tapes were when the copy that was playing last said so
    handed: Option<(Instant, Vec<Snap>)>,
    /// This PC lost its network, or was asleep, so the other one has probably taken over
    cut: bool,
    /// Why this copy is active, if it is not the usual one, and since when
    took: Option<(u64, String)>,
    /// Something a person should know, already logged
    note: String,
    /// On the secondary: what it is copying now, in words, and the last `revision` it has all of
    copying: String,
    copied: String,
    /// On the secondary: a button was pressed, to be passed on with the next question
    hand: bool,
    /// When the program started
    began: Instant,
}
/// This copy's part in the pair
pub struct Pair {
    /// This is the copy that plays. Only `take` and `rest` change it.
    active: AtomicBool,
    state: Mutex<State>,
}

/// Where `Kept` is kept
fn path() -> std::path::PathBuf {
    crate::dir().join("pair.json")
}
impl Pair {
    /// A primary does not play straight away: `starting` has it wait and see whether the secondary is playing.
    pub fn load(role: Role) -> Self {
        let kept: Kept = std::fs::read(path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let now = Instant::now();
        Pair {
            active: AtomicBool::new(role == Role::Alone),
            state: Mutex::new(State {
                kept,
                role,
                last: (0, 0),
                asked: 0,
                other: None,
                waiting: now,
                starting: (role == Role::Primary).then_some(now),
                pending: None,
                why: String::new(),
                deaf: None,
                handed: None,
                cut: false,
                took: None,
                note: String::new(),
                copying: String::new(),
                copied: String::new(),
                hand: false,
                began: now,
            }),
        }
    }
    /// Is this the copy that plays? Always true when there is no other.
    pub fn active(&self) -> bool {
        self.active.load(Relaxed)
    }
}
impl State {
    /// Writes `Kept` to the disk
    fn save(&self) {
        crate::auth::write_private(&path(), &serde_json::to_vec(&self.kept).unwrap()).ok();
    }
    /// Has the other copy been heard from in this time?
    fn seen_within(&self, t: Duration) -> bool {
        self.other.as_ref().is_some_and(|o| o.seen.elapsed() < t)
    }
    /// How long there has been no sign of the other copy
    fn quiet(&self) -> Duration {
        let last = self.other.as_ref().map_or(self.waiting, |o| o.seen);
        last.max(self.waiting).elapsed()
    }
    /// The last known places, moved on by the time that has gone by.
    fn carry_on(&self) -> Option<Vec<Snap>> {
        let (at, stations) = self.handed.as_ref()?;
        let gone = at.elapsed().as_secs_f64();
        Some(
            stations
                .iter()
                .map(|s| Snap {
                    position: s.position + if s.playing { gone } else { 0.0 },
                    ..s.clone()
                })
                .collect(),
        )
    }
}

/// This PC's name, for people
pub fn my_name() -> String {
    crate::server::pc_name().map_or("This PC".into(), |n| n.to_uppercase())
}
/// The address this PC's streams come from. None if its audio network is not connected.
fn stream_ip(app: &App) -> Option<Ipv4Addr> {
    let name = app.settings.lock().unwrap().network.adapter.clone();
    crate::net::adapter_ip(&name).filter(|ip| crate::net::cable_in(*ip))
}
/// Where other equipment can reach this PC. It may have several adapters, so this is the one that the
/// network page is really on.
fn my_door(app: &App) -> (Option<String>, String) {
    let a = app.access.lock().unwrap().clone();
    let at = a
        .address
        .trim_start_matches("https://")
        .trim_end_matches('/');
    let open = !a.pin.is_empty() && parse_address(at).is_ok();
    (open.then(|| at.to_string()), a.pin)
}
/// Only a station that sends AES67 can be taken over.
fn shares(u: &Unit) -> bool {
    u.cfg().is_some_and(|c| c.output.aes67.enabled)
}
/// What every station is doing now
fn snaps(app: &App) -> Vec<Snap> {
    app.units().iter().map(|u| u.snap()).collect()
}

/// Works out where to carry on, when the place may be past the end of the tape.
fn place(list: &[Tape], s: &Snap) -> Option<(usize, f64)> {
    if list.is_empty() {
        return None;
    }
    let same = list.get(s.item).is_some_and(|t| t.id == s.track);
    let at = if same {
        Some(s.item)
    } else {
        list.iter().position(|t| t.id == s.track)
    };
    let Some(mut i) = at else {
        return Some((0, 0.0)); // that tape is not here
    };
    let mut p = s.position.max(0.0);
    if s.jingle {
        return Some(((i + 1) % list.len(), 0.0));
    }
    for _ in 0..1000 {
        let long = list[i].report.seconds;
        if p < long - 0.5 {
            return Some((i, p));
        }
        p = (p - long).max(0.0);
        i = (i + 1) % list.len();
    }
    Some((i, 0.0))
}

/// Starts being the one that plays.
fn take(app: &Arc<App>, from: Option<Vec<Snap>>) {
    if app.pair.active.swap(true, Relaxed) {
        return;
    }
    for u in app.units() {
        if !shares(&u) {
            continue;
        }
        u.wake_io(); // the stream first: it takes a moment to open
        let s = from.as_ref().and_then(|v| v.iter().find(|s| s.id == u.id));
        let always = u.cfg().is_some_and(|c| c.play.auto_start);
        match s {
            Some(s) if s.playing || always => match place(&u.library.playable(), s) {
                Some((i, p)) => {
                    u.want(true); // at once, or the other copy would think everything has stopped
                    u.job(crate::player::Job::Play(i, p));
                }
                None => u.job(crate::player::Job::Start),
            },
            Some(_) => u.want(false),
            None if always || u.wanted() => u.job(crate::player::Job::Start),
            None => {}
        }
    }
}
/// Stops playing, and waits. The places are read first, so the other copy can carry on from them.
fn rest(app: &Arc<App>) -> Vec<Snap> {
    let s = snaps(app);
    if app.pair.active.swap(false, Relaxed) {
        for u in app.units().iter().filter(|u| !u.active()) {
            u.job(crate::player::Job::Standby);
            u.wake_io();
        }
    }
    s
}
/// While waiting, remembers what the other copy is doing, so that even after a power cut to both the
/// right stations carry on.
fn remember(app: &App, s: &[Snap]) {
    for x in s {
        if let Some(u) = app.unit(x.id).filter(|u| shares(u)) {
            u.want(x.playing);
        }
    }
}

/// Is the other copy still sending any of our streams? Err says why this copy cannot tell.
fn heard(app: &App, from: Option<Ipv4Addr>) -> Result<bool, String> {
    let s = app.settings.lock().unwrap().clone();
    let on: Vec<_> = s
        .stations
        .iter()
        .map(|s| &s.output.aes67)
        .filter(|a| a.enabled)
        .collect();
    if on.is_empty() {
        return Err("no station sends AES67, and that is all it can take over".into());
    }
    let ip = stream_ip(app).ok_or("this PC's own audio network is not connected")?;
    let mut socks = vec![];
    for a in on {
        if let Some(g) = a.address
            && let Ok(k) = crate::net::multicast_rx(g, a.port, ip)
        {
            k.set_nonblocking(true).ok();
            socks.push(k);
        }
    }
    if socks.is_empty() {
        return Err("this PC cannot listen to the audio network".into());
    }
    let end = Instant::now() + LISTEN;
    let mut b = [0u8; 2000];
    while Instant::now() < end {
        for k in &socks {
            while let Ok((_, a)) = k.recv_from(&mut b) {
                // Windows may give us other streams on the same port, so go by who sent it.
                if from.is_some_and(|f| a.ip() == IpAddr::V4(f)) {
                    return Ok(true);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(false)
}

// ---------- the primary's side ----------

/// The secondary's question, and the answer to it.
pub fn beat(app: &Arc<App>, b: Beat) -> Result<Answer, String> {
    if b.protocol != PROTOCOL {
        return Err("The two copies are different versions. Update them both".into());
    }
    let (door, pin) = my_door(app);
    let mut a = Answer {
        protocol: PROTOCOL,
        version: env!("CARGO_PKG_VERSION").into(),
        name: my_name(),
        stream_ip: stream_ip(app),
        door,
        pin,
        revision: revision(app),
        ..Default::default()
    };
    let mut s = app.pair.state.lock().unwrap();
    if s.role != Role::Primary {
        return Err("That PC is not set to be the primary".into());
    }
    if b.boot == s.last.0 && b.number <= s.last.1 {
        return Err("That question is an old one".into());
    }
    s.last = (b.boot, b.number);
    let first = !s.seen_within(Duration::from_secs(10));
    s.other = Some(Other {
        seen: Instant::now(),
        seen_ms: now_ms(),
        active: b.active,
        copied: b.copied,
        copying: b.copying,
        problem: b.problem,
        address: b.door.filter(|d| parse_address(d).is_ok()),
        pin: b.pin,
    });
    let ip = b.stream_ip.or(s.kept.other_stream_ip);
    if s.kept.other_name != b.name || s.kept.other_stream_ip != ip || !s.kept.met {
        s.kept.other_name = b.name.clone();
        s.kept.other_stream_ip = ip;
        s.kept.met = true;
        s.save();
    }
    if first {
        app.log("info", format!("The secondary, {}, is here", b.name));
    }
    if b.active {
        s.handed = Some((Instant::now(), b.stations.clone()));
    }
    let me = app.pair.active();
    if b.hand {
        s.pending = Some(if me { Pending::Over } else { Pending::Back });
        s.why = ASKED.into();
    }
    // Data and audio can be on different network cards. Then only the audio may be cut off, and the two
    // still talk. Whichever one is playing gives it to the other, if the other could do better.
    let shares = app.units().iter().any(|u| shares(u));
    let (here, there) = (a.stream_ip.is_some(), b.stream_ip.is_some());
    let deaf = if me {
        !here && there
    } else {
        b.active && !there && here
    };
    if !deaf || !shares {
        s.deaf = None;
    } else if s.deaf.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(700)
        && s.pending.is_none()
        && s.starting.is_none()
    {
        s.pending = Some(if me { Pending::Over } else { Pending::Back });
        s.why = "the primary's audio network is not connected".into();
    }
    // What to do depends on who is playing now, and on what is under way.
    if s.starting.take().is_some() {
        // This PC has just started, and this is the first it hears.
        if b.active {
            app.log(
                "warning",
                format!(
                    "{} is playing, so this PC is waiting to have it back",
                    b.name
                ),
            );
        } else {
            take(app, None);
        }
    } else if me && b.active {
        // Both of them are playing. Whichever one was cut off gives way.
        if s.cut {
            rest(app);
            app.log(
                "warning",
                format!(
                    "This PC was cut off, and {} took over. It is still playing",
                    b.name
                ),
            );
        } else {
            a.order = Order::Release;
        }
        s.pending = None;
    } else if s.pending == Some(Pending::Back) {
        // Taking it back: the secondary stops first, and only then does this PC start.
        if b.active {
            a.order = Order::Release;
        } else {
            s.pending = None;
            s.took = None;
            take(app, s.carry_on());
            app.log(
                "info",
                format!("Playing here again, taken back from {}", b.name),
            );
        }
    } else if s.pending == Some(Pending::Over) {
        // Handing over: this PC stops first, and then tells the secondary to start from the same place.
        if me {
            s.handed = Some((Instant::now(), rest(app)));
            app.log(
                "info",
                format!("Handing over to {}, because {}", b.name, s.why),
            );
        }
        if b.active {
            s.pending = None;
        } else {
            a.order = Order::Take;
            a.why = s.why.clone();
            a.stations = s.carry_on().unwrap_or_default();
        }
    } else if !me && !b.active {
        // Nobody is playing, which should never last.
        take(app, s.carry_on());
    } else if !me {
        // The secondary is playing, as it should be for now. Has everything stopped, so this PC can have it
        // back without anyone hearing?
        remember(app, &b.stations);
        let done = b.stations.iter().all(|s| !s.playing);
        let by_itself = app.settings.lock().unwrap().pair.hand_back == HandBack::Stopped;
        if by_itself && done && here && s.began.elapsed() > WELL {
            s.pending = Some(Pending::Back);
        }
    }
    s.cut = false;
    drop(s);
    a.active = app.pair.active();
    if a.order != Order::Take {
        a.stations = snaps(app);
    }
    Ok(a)
}

/// Someone pressed Hand over or Hand back.
pub fn hand(app: &Arc<App>) -> Result<(), String> {
    let mut s = app.pair.state.lock().unwrap();
    if s.role == Role::Alone {
        return Err("There is no second copy".into());
    }
    if !s.seen_within(Duration::from_secs(2)) {
        return Err("The other PC cannot be seen, so it cannot take over".into());
    }
    if s.role == Role::Secondary {
        s.hand = true;
    } else {
        s.pending = Some(if app.pair.active() {
            Pending::Over
        } else {
            Pending::Back
        });
        s.why = ASKED.into();
    }
    Ok(())
}

/// Something that is different whenever there is something new to copy.
fn revision(app: &App) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    let s = app.settings.lock().unwrap().clone();
    serde_json::to_string(&shared(&s)).unwrap().hash(&mut h);
    app.auth.export().to_string().hash(&mut h);
    app.boot.hash(&mut h);
    for u in app.units() {
        let l = &u.library;
        (u.id, l.version.load(Relaxed), l.logo.load(Relaxed)).hash(&mut h);
    }
    format!("{:016x}", h.finish())
}
/// The settings that are the same on both. What belongs to one PC is left out: its sound cards, network
/// adapters, ports, and who may connect.
fn shared(s: &Settings) -> Value {
    let mut d = Settings::default();
    d.take_shared(s);
    json!(d)
}

/// One station's tapes and lists, without the sound
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Shelf {
    id: u32,
    tapes: Vec<Tape>,
    playlist: Vec<String>,
    jingles: Vec<String>,
    logo: bool,
}
/// Everything that the secondary copies, but for the sound and the logos
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Bundle {
    settings: Settings,
    auth: Value,
    shelves: Vec<Shelf>,
}
/// Everything but the tapes themselves.
pub fn bundle(app: &App) -> Bundle {
    let settings = app.settings.lock().unwrap().clone();
    let mut s = Settings::default();
    s.take_shared(&settings);
    Bundle {
        settings: s,
        auth: app.auth.export(),
        shelves: app
            .units()
            .iter()
            .map(|u| {
                let l = &u.library;
                let (tapes, playlist, jingles) = l.export();
                Shelf {
                    id: u.id,
                    tapes,
                    playlist,
                    jingles,
                    logo: l.logo.load(Relaxed) != 0,
                }
            })
            .collect(),
    }
}

// ---------- the secondary's side ----------

/// Trusts one certificate key only: the one in the pairing code.
#[derive(Debug)]
struct Pinned {
    pin: String,
    algs: rustls::crypto::WebPkiSupportedAlgorithms,
}
// rustls asks these questions while it connects. The name and dates in the certificate do not matter, only
// whose key it is.
impl rustls::client::danger::ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        cert: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let c = rustls::server::ParsedCertificate::try_from(cert)?;
        if crate::auth::pin_of(&c.subject_public_key_info()) == self.pin {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("IMPOSTOR".into()))
        }
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &rustls::pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.algs)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &rustls::pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.algs)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// One encrypted connection to the primary, kept open between questions.
struct Line {
    to: SocketAddr,
    key: String,
    config: Arc<rustls::ClientConfig>,
    /// How long to wait for an answer
    wait: Duration,
    /// None = not connected. The next question connects again
    s: Option<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>,
}
/// Why a question got no answer. The difference matters: only a primary that is `Lost` may be taken over from.
enum Failed {
    /// No answer, or the connection broke
    Lost(String),
    /// It answered, and said no
    Refused(String),
}
impl Failed {
    fn text(self) -> String {
        match self {
            Failed::Lost(t) | Failed::Refused(t) => t,
        }
    }
}
impl Line {
    /// Gets ready to connect. Nothing is sent yet.
    fn new(address: &str, key: &str, pin: &str, wait: Duration) -> Result<Self, String> {
        let to = parse_address(address)?;
        let provider = Arc::new(crate::server::crypto());
        let algs = provider.signature_verification_algorithms;
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned {
                pin: pin.into(),
                algs,
            }))
            .with_no_client_auth();
        Ok(Line {
            to,
            key: key.into(),
            config: Arc::new(config),
            wait,
            s: None,
        })
    }
    /// Asks, and gives back the body of the answer. A connection that broke is made again next time.
    fn ask(&mut self, method: &str, path: &str, body: &[u8]) -> Result<Vec<u8>, Failed> {
        let r = self.try_ask(method, path, body);
        if matches!(r, Err(Failed::Lost(_))) {
            self.s = None;
        }
        r
    }
    /// The work of `ask`
    fn try_ask(&mut self, method: &str, path: &str, body: &[u8]) -> Result<Vec<u8>, Failed> {
        let lost = |e: std::io::Error| {
            Failed::Lost(if e.to_string().contains("IMPOSTOR") {
                "something else is answering at the primary's address".into()
            } else {
                e.to_string()
            })
        };
        // ---- Connect, if need be.
        if self.s.is_none() {
            let t = TcpStream::connect_timeout(&self.to, self.wait).map_err(lost)?;
            t.set_nodelay(true).ok();
            t.set_read_timeout(Some(self.wait)).ok();
            t.set_write_timeout(Some(self.wait)).ok();
            let name = rustls::pki_types::ServerName::IpAddress(self.to.ip().into());
            let c = rustls::ClientConnection::new(self.config.clone(), name)
                .map_err(|e| Failed::Lost(e.to_string()))?;
            self.s = Some(rustls::StreamOwned::new(c, t));
        }
        // ---- Ask. This is plain HTTP written by hand: one kind of question to one program, so a library
        // would be more to understand, not less.
        let s = self.s.as_mut().unwrap();
        let head = format!(
            "{method} /api/v1/pair/{path} HTTP/1.1\r\nHost: {}\r\nX-Pair-Key: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            self.to,
            self.key,
            body.len()
        );
        s.write_all(&[head.as_bytes(), body].concat())
            .and_then(|_| s.flush())
            .map_err(lost)?;
        // ---- Read the headers, up to the empty line, and then as much as they say there is.
        let mut got = Vec::new();
        let mut b = [0u8; 16384];
        let end = loop {
            if let Some(i) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
            let n = s.read(&mut b).map_err(lost)?;
            if n == 0 || got.len() > 65536 {
                return Err(Failed::Lost("the connection closed".into()));
            }
            got.extend(&b[..n]);
        };
        let head = String::from_utf8_lossy(&got[..end]).to_ascii_lowercase();
        let status = head.split(' ').nth(1).and_then(|c| c.parse::<u16>().ok());
        let long = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| *n <= 64 << 20)
            .ok_or_else(|| Failed::Lost("the answer made no sense".into()))?;
        let mut data = got.split_off(end + 4);
        while data.len() < long {
            let n = s.read(&mut b).map_err(lost)?;
            if n == 0 {
                return Err(Failed::Lost("the connection closed".into()));
            }
            data.extend(&b[..n]);
        }
        match status {
            Some(200 | 206) => Ok(data),
            _ => {
                let v: Value = serde_json::from_slice(&data).unwrap_or_default();
                Err(Failed::Refused(
                    v["error"].as_str().unwrap_or("it said no").to_string(),
                ))
            }
        }
    }
    /// The same, with JSON both ways
    fn json<T: DeserializeOwned>(
        &mut self,
        method: &str,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, Failed> {
        let b = self.ask(method, path, &serde_json::to_vec(body).unwrap())?;
        serde_json::from_slice(&b).map_err(|_| Failed::Refused("the answer made no sense".into()))
    }
}
/// An address with its port, which is 8106 if it is left out
pub fn parse_address(a: &str) -> Result<SocketAddr, String> {
    let a = a.trim();
    let full = if a.contains(':') {
        a.to_string()
    } else {
        format!("{a}:8106")
    };
    full.parse().map_err(|_| {
        "The primary's address should look like 10.10.90.20, or 10.10.90.20:8106".to_string()
    })
}

/// A new pairing code. It is shown once, and an earlier one stops working.
pub fn new_code(app: &App) -> Result<String, String> {
    let s = app.settings.lock().unwrap().clone();
    if s.pair.role != Role::Primary {
        return Err("Make this PC the primary first".into());
    }
    if !s.access.network || !s.access.encrypt {
        return Err("First turn on Allow other computers, with encryption, in Access and security. The secondary comes in that way".into());
    }
    let (key, hash) = crate::auth::new_hidden_key();
    let pin = crate::auth::certificate_pin()?;
    let mut st = app.pair.state.lock().unwrap();
    st.kept.hash = hash;
    st.save();
    Ok(format!("{key}.{pin}"))
}
/// The hash of the secondary's key, for `guard` in api.rs. Empty = there is no pairing code
pub fn key_hash(app: &App) -> String {
    app.pair.state.lock().unwrap().kept.hash.clone()
}

/// Makes this PC the secondary of another one.
pub fn join(app: &Arc<App>, address: &str, code: &str) -> Result<String, String> {
    let (key, pin) = code
        .trim()
        .split_once('.')
        .filter(|(k, p)| !k.is_empty() && p.len() == 43)
        .ok_or("That is not a pairing code. Copy the whole of it from the primary")?;
    let clean: String = key.chars().filter(|c| c.is_ascii_graphic()).collect();
    let mut l = Line::new(address, &clean, pin, Duration::from_secs(5))?;
    let to = l.to;
    let v: Value = l
        .json("POST", "hello", &json!({ "protocol": PROTOCOL }))
        .map_err(|e| format!("The primary could not be reached: {}", e.text()))?;
    let name = v["name"].as_str().unwrap_or("the primary").to_string();
    {
        let mut st = app.pair.state.lock().unwrap();
        st.kept = Kept {
            key: clean,
            pin: pin.into(),
            other_name: name.clone(),
            ..Default::default()
        };
        st.save();
    }
    let mut s = app.settings.lock().unwrap();
    let mut new = s.clone();
    new.pair.role = Role::Secondary;
    new.pair.address = to.to_string();
    new.save()?;
    *s = new;
    drop(s);
    app.log("warning", format!("This PC is now the secondary of {name}"));
    Ok(name)
}

/// Looks after both sides. Runs for ever on its own thread.
pub fn run(app: Arc<App>) {
    let mut line: Option<(String, Line)> = None;
    let mut last = Instant::now();
    loop {
        let cfg = app.settings.lock().unwrap().pair.clone();
        // This loop takes well under a second, so a gap of five means that the PC itself was asleep.
        let asleep = last.elapsed() > Duration::from_secs(5);
        last = Instant::now();
        let after = Duration::from_secs_f64(cfg.take_over_after.clamp(0.5, 60.0));
        {
            let mut s = app.pair.state.lock().unwrap();
            // The settings give this PC another part: forget what went with the old one.
            if s.role != cfg.role {
                s.role = cfg.role;
                s.other = None;
                s.waiting = Instant::now();
                s.starting = None;
                s.pending = None;
                s.took = None;
                s.note.clear();
                s.copied.clear();
                if cfg.role == Role::Secondary {
                    rest(&app);
                } else {
                    take(&app, None);
                }
            }
            if asleep && cfg.role != Role::Alone {
                s.cut = true;
                s.waiting = Instant::now();
            }
        }
        match cfg.role {
            Role::Alone => std::thread::sleep(Duration::from_millis(200)),
            Role::Primary => {
                primary(&app, after);
                std::thread::sleep(Duration::from_millis(100));
            }
            Role::Secondary => {
                let kept = app.pair.state.lock().unwrap().kept.clone();
                // Another address or key needs another connection.
                let id = format!("{} {}", cfg.address, kept.key);
                if line.as_ref().is_none_or(|l| l.0 != id) {
                    let wait = Duration::from_millis(500);
                    line = Line::new(&cfg.address, &kept.key, &kept.pin, wait)
                        .ok()
                        .map(|l| (id, l));
                }
                let again = line
                    .as_mut()
                    .is_some_and(|l| secondary(&app, &mut l.1, after));
                if !again {
                    std::thread::sleep(EVERY.saturating_sub(last.elapsed()));
                }
            }
        }
    }
}

/// Notes something that a person should know, and logs it once. Empty = all is well again
fn why_not(app: &App, s: &mut State, note: String) {
    if s.note != note {
        if !note.is_empty() {
            app.log("warning", note.clone());
        }
        s.note = note;
    }
}

/// The primary's side when nothing is heard: should it start playing? `after` is the setting "Take over after".
/// When the secondary does ask something, `beat` decides.
fn primary(app: &Arc<App>, after: Duration) {
    let here = stream_ip(app).is_some();
    let mut s = app.pair.state.lock().unwrap();
    if !here && s.quiet() > Duration::from_millis(600) && app.pair.active() {
        s.cut = true;
    }
    if app.pair.active() {
        s.pending = s.pending.filter(|_| s.seen_within(Duration::from_secs(3)));
        return;
    }
    let due = match s.starting {
        Some(t) => t.elapsed() > START_WAIT || !s.kept.met,
        None => s.quiet() > after.max(Duration::from_millis(700)),
    };
    if !due {
        return;
    }
    // Listening takes a quarter of a second, so the lock is let go of meanwhile.
    let from = s.kept.other_stream_ip;
    let places = s.carry_on();
    drop(s);
    let r = heard(app, from);
    let mut s = app.pair.state.lock().unwrap();
    if s.starting.is_none() && s.quiet() < after {
        return; // it came back while we were listening
    }
    match r {
        Ok(true) => why_not(
            app,
            &mut s,
            "The secondary cannot be reached, but it is still sending the streams, so this PC stays quiet".into(),
        ),
        // With nobody else to do it, the primary plays whatever it can.
        Ok(false) | Err(_) => {
            let new = s.starting.take().is_some();
            s.pending = None;
            why_not(app, &mut s, String::new());
            take(app, places);
            if !new {
                app.log("warning", "The secondary cannot be seen, so this PC has taken over");
            }
        }
    }
}

/// One question and what follows from the answer. Returns true to ask again straight away.
fn secondary(app: &Arc<App>, line: &mut Line, after: Duration) -> bool {
    let (door, pin) = my_door(app);
    let me = app.pair.active();
    let b = {
        let mut s = app.pair.state.lock().unwrap();
        s.asked += 1;
        Beat {
            protocol: PROTOCOL,
            boot: app.boot,
            number: s.asked,
            version: env!("CARGO_PKG_VERSION").into(),
            name: my_name(),
            active: me,
            copied: s.kept.copied && s.copying.is_empty(),
            copying: s.copying.clone(),
            problem: String::new(),
            stations: vec![],
            stream_ip: None,
            door,
            pin,
            hand: std::mem::take(&mut s.hand),
        }
    };
    let b = Beat {
        stations: snaps(app),
        stream_ip: stream_ip(app),
        ..b
    };
    match line.json::<Answer>("POST", "beat", &b) {
        Ok(a) => {
            let mut s = app.pair.state.lock().unwrap();
            let first = !s.seen_within(Duration::from_secs(10));
            why_not(app, &mut s, String::new());
            if first {
                app.log("info", format!("The primary, {}, is here", a.name));
            }
            if !s.kept.met
                || s.kept.other_name != a.name
                || (a.stream_ip.is_some() && s.kept.other_stream_ip != a.stream_ip)
            {
                s.kept.met = true;
                s.kept.other_name = a.name.clone();
                s.kept.other_stream_ip = a.stream_ip.or(s.kept.other_stream_ip);
                s.save();
            }
            s.other = Some(Other {
                seen: Instant::now(),
                seen_ms: now_ms(),
                active: a.active,
                copied: true,
                copying: a.revision,
                problem: String::new(),
                address: a.door.filter(|d| parse_address(d).is_ok()),
                pin: a.pin,
            });
            s.cut = false;
            match a.order {
                Order::Release if me => {
                    s.took = None;
                    rest(app);
                    app.log("info", format!("Handed back to {}", a.name));
                    return true;
                }
                Order::Take if !me => {
                    s.took = Some((now_ms(), a.why.clone()));
                    take(app, Some(a.stations));
                    app.log(
                        "info",
                        format!("Took over from {}, because {}", a.name, a.why),
                    );
                    return true;
                }
                _ => {}
            }
            if !me && a.active {
                s.handed = Some((Instant::now(), a.stations.clone()));
                remember(app, &a.stations);
            }
            false
        }
        Err(Failed::Refused(e)) => {
            // It is alive, but will not talk to us. That is not a reason to take over.
            let mut s = app.pair.state.lock().unwrap();
            if let Some(o) = &mut s.other {
                o.seen = Instant::now();
            }
            s.waiting = Instant::now();
            why_not(app, &mut s, format!("The primary refused this PC: {e}"));
            drop(s);
            std::thread::sleep(Duration::from_secs(5)); // so it does not lock us out
            false
        }
        Err(Failed::Lost(_)) => {
            let s = app.pair.state.lock().unwrap();
            // Just after starting, give the network a moment.
            let grace = Duration::from_secs(8).saturating_sub(s.began.elapsed());
            if me || !s.kept.met || s.quiet() < after || !grace.is_zero() {
                return false;
            }
            let (from, places, name) = (
                s.kept.other_stream_ip,
                s.carry_on(),
                s.kept.other_name.clone(),
            );
            drop(s);
            let r = heard(app, from);
            let mut s = app.pair.state.lock().unwrap();
            match r {
                Ok(false) => {
                    s.took = Some((now_ms(), "the primary could not be seen".into()));
                    why_not(app, &mut s, String::new());
                    take(app, places);
                    app.log(
                        "warning",
                        format!("Took over, because {name} could not be seen"),
                    );
                }
                Ok(true) => why_not(
                    app,
                    &mut s,
                    format!(
                        "{name} cannot be reached, but it is still sending the streams, so this PC stays quiet"
                    ),
                ),
                Err(e) => why_not(
                    app,
                    &mut s,
                    format!("{name} cannot be seen, and this PC cannot take over: {e}"),
                ),
            }
            true
        }
    }
}

/// Copies everything from the primary, on its own thread, whenever something has changed there.
pub fn copy(app: Arc<App>) {
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let cfg = app.settings.lock().unwrap().pair.clone();
        let (kept, new) = {
            let s = app.pair.state.lock().unwrap();
            let rev = s.other.as_ref().map(|o| o.copying.clone());
            let new =
                rev.filter(|r| cfg.role == Role::Secondary && !r.is_empty() && *r != s.copied);
            (s.kept.clone(), new)
        };
        let Some(rev) = new.filter(|_| !app.pair.active()) else {
            continue;
        };
        let say = |t: &str| app.pair.state.lock().unwrap().copying = t.into();
        say("Looking for changes");
        let r = Line::new(&cfg.address, &kept.key, &kept.pin, Duration::from_secs(20))
            .and_then(|mut l| copy_all(&app, &mut l, !kept.copied, &say));
        let mut s = app.pair.state.lock().unwrap();
        s.copying.clear();
        match r {
            Ok(()) => {
                s.copied = rev;
                if !s.kept.copied {
                    s.kept.copied = true;
                    s.save();
                    app.log("info", "Everything has been copied from the primary");
                }
            }
            Err(e) => {
                let note = format!("Copying from the primary stopped: {e}");
                drop(s);
                app.log("warning", note.clone());
                app.pair.state.lock().unwrap().copying = note;
                std::thread::sleep(Duration::from_secs(10));
            }
        }
    }
}
/// One round of copying. Gives up if this PC starts playing, and carries on another time. `first` = nothing has
/// been copied before. `say` tells the page how it is going.
fn copy_all(app: &Arc<App>, l: &mut Line, first: bool, say: &dyn Fn(&str)) -> Result<(), String> {
    let b: Bundle = l.json("GET", "bundle", &json!({})).map_err(Failed::text)?;
    let quiet = || {
        if app.pair.active() {
            Err("this PC has taken over".to_string())
        } else {
            Ok(())
        }
    };
    // The settings first, so that every station is there to put its tapes in.
    let old = app.settings.lock().unwrap().clone();
    let mut new = old.clone();
    new.take_shared(&b.settings);
    if new != old {
        new.check()?;
        quiet()?;
        new.save()?;
        *app.settings.lock().unwrap() = new;
        app.apply(false);
    }
    if app.auth.import(&b.auth)? {
        app.server_generation.fetch_add(1, Relaxed); // open pages must prove who they are again
        app.rebind.notify_one();
    }
    // Then the tapes that are not here yet.
    let missing: Vec<(Arc<Unit>, &Tape)> = b
        .shelves
        .iter()
        .filter_map(|s| Some((app.unit(s.id)?, s)))
        .flat_map(|(u, s)| {
            s.tapes
                .iter()
                .filter(|t| !u.library.has(t))
                .map(|t| (u.clone(), t))
                .collect::<Vec<_>>()
        })
        .collect();
    let n = missing.len();
    let need: u64 = missing.iter().map(|m| m.1.bytes).sum();
    let free = crate::platform::free_space(&crate::dir()).unwrap_or(u64::MAX);
    if need.saturating_add(crate::uploads::SPARE) > free {
        return Err("there is not enough room on this PC's disk".into());
    }
    for (i, (u, t)) in missing.iter().enumerate() {
        say(&format!("Copying tape {} of {n}: {}", i + 1, t.name));
        fetch(app, l, u, t)?;
    }
    // The lists last, when everything on them is here.
    quiet()?;
    for s in b.shelves {
        let Some(u) = app.unit(s.id) else { continue };
        if u.library.adopt(s.tapes, s.playlist, s.jingles, first)? {
            u.job(crate::player::Job::Changed);
        }
        if s.logo {
            let png = l
                .ask("GET", &format!("file/{}/logo", s.id), b"")
                .map_err(Failed::text)?;
            u.library.keep_logo(&png)?;
        } else if u.library.logo.load(Relaxed) != 0 {
            u.library.remove_logo()?;
        }
    }
    Ok(())
}
/// Fetches one tape, carrying on from where it was if it was broken off, and checks that what arrived is
/// exactly what the primary has.
fn fetch(app: &App, l: &mut Line, u: &Unit, t: &Tape) -> Result<(), String> {
    if !good_id(&t.id) {
        return Err("a tape has a name that makes no sense".into());
    }
    let part = u
        .library
        .dir
        .join("incoming")
        .join(format!("{}.copy", t.id));
    let e = |e: std::io::Error| format!("\"{}\" could not be saved: {e}", t.name);
    let mut at = std::fs::metadata(&part).map_or(0, |m| m.len());
    if at > t.bytes {
        std::fs::remove_file(&part).map_err(e)?;
        at = 0;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&part)
        .map_err(e)?;
    while at < t.bytes {
        if app.pair.active() {
            return Err("this PC has taken over".into());
        }
        let b = l
            .ask("GET", &format!("file/{}/{}?at={at}", u.id, t.id), b"")
            .map_err(Failed::text)?;
        if b.is_empty() || at + b.len() as u64 > t.bytes {
            return Err(format!("\"{}\" is not the size it should be", t.name));
        }
        f.write_all(&b).map_err(e)?;
        at += b.len() as u64;
    }
    f.sync_all().map_err(e)?;
    drop(f);
    if crate::check::sha256(&part).map_err(e)? != t.report.sha256 {
        std::fs::remove_file(&part).ok();
        return Err(format!("\"{}\" was damaged on the way", t.name));
    }
    std::fs::rename(&part, u.library.path(t)).map_err(e)
}

// ---------- what the page is told ----------

/// A sentence if something needs a person's attention.
pub fn problem(app: &App) -> Option<String> {
    let s = app.pair.state.lock().unwrap();
    let name = &s.kept.other_name;
    let long = Duration::from_secs(5);
    match s.role {
        Role::Alone => None,
        _ if !s.note.is_empty() => Some(s.note.clone()),
        Role::Primary if !app.pair.active() && s.starting.is_none() => Some(format!(
            "{name}, the secondary, is playing in place of this PC"
        )),
        Role::Primary if s.kept.met && s.quiet() > long => Some(format!(
            "{name}, the secondary, cannot be seen, so nothing would take over from this PC"
        )),
        Role::Secondary if app.pair.active() => {
            let why = s.took.as_ref().map_or("", |t| &t.1);
            Some(format!("The secondary is playing, because {why}"))
        }
        _ => None,
    }
}
/// For the page
pub fn status(app: &App) -> Value {
    let problem = problem(app);
    let s = app.pair.state.lock().unwrap();
    if s.role == Role::Alone {
        return Value::Null;
    }
    let seen = s.seen_within(Duration::from_millis(2500));
    let o = s.other.as_ref();
    let second = s.role == Role::Secondary;
    let copying = if second {
        s.copying.clone()
    } else {
        o.map_or(String::new(), |o| o.copying.clone())
    };
    let copied = if second {
        s.kept.copied && s.copying.is_empty()
    } else {
        o.is_some_and(|o| o.copied)
    };
    json!({
        "role": s.role,
        "active": app.pair.active(),
        "name": my_name(),
        "met": s.kept.met,
        "took": s.took.as_ref().map(|t| json!({ "time": t.0, "why": t.1, "asked": t.1 == ASKED })),
        "changing": s.pending.is_some() || s.starting.is_some(),
        "problem": problem,
        "copied": copied,
        "copying": copying,
        "other": {
            "name": s.kept.other_name,
            "seen": seen,
            "lastSeen": o.map(|o| o.seen_ms),
            "active": o.is_some_and(|o| o.active) && seen,
            "problem": o.map_or("", |o| &o.problem),
        },
    })
}
/// For equipment such as Companion, so that it finds the other copy by itself.
pub fn for_equipment(app: &App) -> Value {
    let problem = problem(app);
    let s = app.pair.state.lock().unwrap();
    if s.role == Role::Alone {
        return Value::Null;
    }
    let o = s.other.as_ref();
    json!({
        "role": s.role,
        "active": app.pair.active(),
        "problem": problem,
        // Only once the accounts and keys are there, or a key would be refused.
        "otherAddress": o.filter(|o| o.copied).and_then(|o| o.address.clone()),
        "otherFingerprint": o.map(|o| o.pin.clone()).filter(|p| !p.is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Report;

    #[test]
    fn carries_on_from_the_right_place() {
        let list: Vec<Tape> = [("a", 100.0), ("b", 50.0), ("c", 10.0)]
            .map(|(id, seconds)| Tape {
                id: id.into(),
                report: Report {
                    seconds,
                    ..Default::default()
                },
                ..Default::default()
            })
            .into();
        let at = |item, track: &str, position, jingle| {
            place(
                &list,
                &Snap {
                    item,
                    track: track.into(),
                    position,
                    jingle,
                    ..Default::default()
                },
            )
        };
        assert_eq!(at(0, "a", 30.0, false), Some((0, 30.0)));
        assert_eq!(at(0, "a", 102.0, false), Some((1, 2.0)), "on into the next");
        assert_eq!(at(2, "c", 13.0, false), Some((0, 3.0)), "and round again");
        assert_eq!(at(0, "a", 155.0, false), Some((2, 5.0)));
        assert_eq!(at(0, "b", 5.0, false), Some((1, 5.0)), "it has moved");
        assert_eq!(at(1, "gone", 5.0, false), Some((0, 0.0)));
        assert_eq!(at(0, "a", 1.0, true), Some((1, 0.0)), "after a jingle");
        assert_eq!(place(&[], &Snap::default()), None);
    }
    #[test]
    fn addresses() {
        assert_eq!(parse_address(" 10.0.0.5 ").unwrap().port(), 8106);
        assert_eq!(parse_address("10.0.0.5:9000").unwrap().port(), 9000);
        assert!(parse_address("nonsense").is_err());
    }
}
