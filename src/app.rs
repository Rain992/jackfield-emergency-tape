//! What the parts of the program share: settings, status, alarms and the event log.
//!
//! `App` is the whole program, and there is one. `Unit` is one running station, with four threads of its own:
//!
//! - `audio-<n>` makes the sound (`engine::run`)
//! - `tape-<n>` reads the files and carries out commands (`player::run`)
//! - `io-<n>` looks after the sound card and the AES67 stream (`io::manage`)
//! - `monitor-<n>` watches for problems (`monitor`, below)
//!
//! When more than one lock is needed, hold each for as short a time as possible, and never hold one while
//! waiting for the network or the disk to answer.

use crate::auth::Who;
use crate::clock::{MediaClock, SyncNews};
use crate::engine::*;
use crate::io::Counters;
use crate::library::Library;
use crate::player::Job;
use crate::proto::Stream;
use crate::settings::*;
use rtrb::{Consumer, Producer};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// One line of the event log
#[derive(Clone, serde::Serialize)]
pub struct Event {
    /// Milliseconds since 1970, UTC. The web page shows it in the viewer's own time.
    pub time: u64,
    pub level: &'static str,
    pub text: String,
    /// The station it is about. None = the whole program
    pub station: Option<u32>,
}
/// Why each output is not working. Empty = it is, or it is turned off
#[derive(Default, Clone)]
pub struct IoErrors {
    pub card: String,
    pub aes67: String,
}
/// An AES67 stream that was announced on the network
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    #[serde(flatten)]
    pub stream: Stream,
    /// Announced by this program
    pub ours: bool,
    #[serde(skip)]
    pub seen: Option<Instant>,
}

/// What every station shares: settings, the network clock, keys, the web servers and the event log.
pub struct App {
    pub settings: Mutex<Settings>,
    pub clock: Arc<MediaClock>,
    units: Mutex<Vec<Arc<Unit>>>,
    /// Streams found on the network, by the number in their announcement
    pub streams: Mutex<BTreeMap<u64, Found>>,
    pub uploads: crate::uploads::Uploads,
    /// The newest first. The file `events.log` goes back further
    events: Mutex<VecDeque<Event>>,
    /// Goes up with every event, so pages know when to look again
    pub event_count: AtomicU64,
    /// Problems that affect every station
    problems: Mutex<Vec<String>>,
    pub cpu: Mutex<Cpu>,
    /// Bytes left on the disk
    pub free: AtomicU64,
    /// The whole size of that disk. 0 until it is known
    pub disk: AtomicU64,
    /// Which stations should be playing, kept so that a restart carries on
    wants: Mutex<BTreeMap<u32, bool>>,
    /// Accounts, keys and sign-ins
    pub auth: crate::auth::Auth,
    /// How the network page is doing: problem text, certificate details
    pub access: Mutex<crate::server::AccessInfo>,
    /// Tells the web servers to look at the settings again now
    pub rebind: tokio::sync::Notify,
    /// Goes up when open pages must be closed, and prove who they are again
    pub server_generation: AtomicU32,
    /// Room for this many live pages
    pub viewers: Arc<tokio::sync::Semaphore>,
    /// The other copy of this program, if there is one
    pub pair: crate::pair::Pair,
    /// Different each time the program starts
    pub boot: u64,
}

/// How busy the PC is, in percent of all its processor cores together.
#[derive(Clone, Copy, Default, serde::Serialize)]
pub struct Cpu {
    pub pc: f64,
    pub program: f64,
}

/// One running station. It has its own threads, so one station's sound never waits for another's.
pub struct Unit {
    pub id: u32,
    app: Arc<App>,
    /// What the audio thread is doing
    pub live: Arc<Live>,
    pub counters: Arc<Counters>,
    pub library: Library,
    /// The way to the audio thread, and the way back for what it has finished with
    cmds: Mutex<Producer<Cmd>>,
    trash: Mutex<Consumer<Trash>>,
    /// The way to the reading thread
    jobs: mpsc::Sender<Job>,
    /// The last few runs of sound that were given to the audio thread
    decks: Mutex<VecDeque<Arc<DeckInfo>>>,
    pub io_errors: Mutex<IoErrors>,
    /// To wake it when something changes
    io_thread: OnceLock<Thread>,
    /// To wait for it when the station is removed
    reader: Mutex<Option<JoinHandle<()>>>,
    /// The description of this station's own stream, for other equipment
    pub our_sdp: Mutex<Option<String>>,
    /// What is wrong with this station now, in words
    alarms: Mutex<Vec<String>>,
    /// The station has been removed, so its threads are to end
    stop: AtomicBool,
}
/// Lets a station use everything that is shared as if it were its own.
impl std::ops::Deref for Unit {
    type Target = App;
    fn deref(&self) -> &App {
        &self.app
    }
}

/// Milliseconds since 1970, UTC
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// The same as an ISO 8601 UTC time, worked out by hand to save adding a library.
pub fn iso(ms: u64) -> String {
    let (s, days) = (ms / 1000 % 86400, (ms / 86_400_000) as i64 + 719_468);
    let era = days / 146_097;
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!(
        "{y:04}-{m:02}-{:02}T{:02}:{:02}:{:02}Z",
        doy - (153 * mp + 2) / 5 + 1,
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

/// Where one station's tapes are kept
fn station_dir(id: u32) -> std::path::PathBuf {
    crate::dir().join("tapes").join(id.to_string())
}

impl App {
    pub fn new(settings: Settings) -> Self {
        let wants = std::fs::read(crate::dir().join("playing.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        App {
            pair: crate::pair::Pair::load(settings.pair.role),
            boot: now_ms(),
            settings: Mutex::new(settings),
            clock: Arc::new(MediaClock::new()),
            units: Default::default(),
            streams: Default::default(),
            uploads: Default::default(),
            events: Default::default(),
            event_count: Default::default(),
            problems: Default::default(),
            cpu: Default::default(),
            free: AtomicU64::new(u64::MAX),
            disk: AtomicU64::new(0),
            wants: Mutex::new(wants),
            auth: crate::auth::Auth::load(),
            access: Default::default(),
            rebind: Default::default(),
            server_generation: Default::default(),
            viewers: Arc::new(tokio::sync::Semaphore::new(40)),
        }
    }

    pub fn units(&self) -> Vec<Arc<Unit>> {
        self.units.lock().unwrap().clone()
    }
    /// The station with this number, if there is one
    pub fn unit(&self, id: u32) -> Option<Arc<Unit>> {
        self.units
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.id == id)
            .cloned()
    }

    /// Starts stations that were added, stops ones that were removed, and passes on changed settings.
    pub fn apply(self: &Arc<Self>, starting_up: bool) {
        let want = self.settings.lock().unwrap().stations.clone();
        let mut units = self.units.lock().unwrap();
        units.retain(|u| {
            let keep = want.iter().any(|d| d.id == u.id);
            if !keep {
                u.shut_down();
            }
            keep
        });
        for d in &want {
            if !units.iter().any(|u| u.id == d.id) {
                // A new station must never find an old one's tapes in its folder.
                let dir = station_dir(d.id);
                if !starting_up && dir.exists() {
                    crate::library::put_aside(&dir, d.id);
                }
                units.push(Unit::start(self.clone(), d));
            }
        }
        units.sort_by_key(|u| want.iter().position(|d| d.id == u.id));
        for u in units.iter() {
            u.job(Job::Changed);
            u.wake_io();
        }
    }

    /// Writes a line in the event log. `level` is "info", "warning" or "problem".
    pub fn log(&self, level: &'static str, text: impl Into<String>) {
        self.write(level, text.into(), None);
    }
    /// Puts an event in the file and in the list that the page shows
    fn write(&self, level: &'static str, text: String, station: Option<u32>) {
        let e = Event {
            time: now_ms(),
            level,
            // One event is one line, whatever is in a name.
            text: text.replace(|c: char| c.is_control(), " "),
            station,
        };
        let path = crate::dir().join("events.log");
        // One old file is kept, so the log can never fill the disk.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 5_000_000) {
            std::fs::rename(&path, path.with_extension("old.log")).ok();
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            writeln!(f, "{} {:7} {}", iso(e.time), e.level, e.text).ok();
        }
        let mut v = self.events.lock().unwrap();
        v.push_front(e);
        v.truncate(500);
        self.event_count.fetch_add(1, Relaxed);
    }
    /// Someone limited to some stations sees only what is about those.
    pub fn events(&self, who: &Who) -> Vec<Event> {
        let all = self.events.lock().unwrap();
        all.iter()
            .filter(|e| who.stations.is_empty() || e.station.is_some_and(|s| who.may_see(s)))
            .cloned()
            .collect()
    }

    /// Everything the page shows, for the stations this person may see. Described in docs/API.md.
    pub fn status(&self, who: &Who) -> Value {
        let mine: Vec<Value> = self
            .units()
            .iter()
            .filter(|u| who.may_see(u.id))
            .map(|u| u.status())
            .collect();
        json!({
            "product": "jackfield-emergency-tape",
            "version": env!("CARGO_PKG_VERSION"),
            "programName": self.settings.lock().unwrap().general.name,
            "stations": mine,
            "pair": crate::pair::status(self),
            "clock": *self.clock.info.lock().unwrap(),
            "problems": *self.problems.lock().unwrap(),
            "cpu": *self.cpu.lock().unwrap(),
            "freeBytes": self.free.load(Relaxed),
            "diskBytes": self.disk.load(Relaxed),
            "eventCount": self.event_count.load(Relaxed),
        })
    }
}

/// Starts a thread with a name. The name matters: a panic in a thread called `tape-` is survived, and a
/// panic in any other ends the program, so that the supervisor starts a clean one (see main.rs).
pub fn thread(name: impl Into<String>, f: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .expect("thread")
}

/// See `Unit::active`.
fn plays_here(app: &App, id: u32) -> bool {
    let s = app.settings.lock().unwrap();
    let shares = s
        .stations
        .iter()
        .any(|x| x.id == id && x.output.aes67.enabled);
    match s.pair.role {
        Role::Alone => true,
        Role::Primary => app.pair.active() || !shares,
        Role::Secondary => app.pair.active() && shares,
    }
}

impl Unit {
    /// Opens a station's tapes and starts its threads
    fn start(app: Arc<App>, s: &Station) -> Arc<Unit> {
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(64);
        let (trash_tx, trash_rx) = rtrb::RingBuffer::new(64);
        let (jobs, job_rx) = mpsc::channel();
        let (library, news) = Library::open(station_dir(s.id));
        // Playing already when it starts: "Always running" is on, or it was playing before a restart.
        let want = plays_here(&app, s.id)
            && (s.play.auto_start || app.wants.lock().unwrap().get(&s.id) == Some(&true));
        let u = Arc::new(Unit {
            id: s.id,
            live: Default::default(),
            counters: Default::default(),
            library,
            cmds: Mutex::new(cmd_tx),
            trash: Mutex::new(trash_rx),
            jobs,
            decks: Default::default(),
            io_errors: Default::default(),
            io_thread: OnceLock::new(),
            reader: Default::default(),
            our_sdp: Default::default(),
            alarms: Default::default(),
            stop: AtomicBool::new(false),
            app,
        });
        for n in news {
            u.log("warning", n);
        }
        u.uploads.find(&u);
        let (clock, live) = (u.clock.clone(), u.live.clone());
        thread(format!("audio-{}", s.id), move || {
            crate::engine::run(clock, live, cmd_rx, trash_tx)
        });
        let a = u.clone();
        let io = thread(format!("io-{}", s.id), move || crate::io::manage(a));
        u.io_thread.set(io.thread().clone()).ok();
        let a = u.clone();
        let r = thread(format!("tape-{}", s.id), move || {
            crate::player::run(a, job_rx, want)
        });
        *u.reader.lock().unwrap() = Some(r);
        let a = u.clone();
        thread(format!("monitor-{}", s.id), move || monitor(a));
        u
    }
    /// Ends a removed station's threads and puts its tapes aside
    fn shut_down(&self) {
        self.stop.store(true, Relaxed);
        self.job(Job::Quit);
        self.send(Cmd::Quit);
        self.wake_io();
        // The reader has a file open. Windows will not move the folder until that is closed.
        if let Some(r) = self.reader.lock().unwrap().take() {
            r.join().ok();
        }
        self.uploads.forget_station(self.id);
        crate::library::put_aside(&self.library.dir, self.id);
        self.app.log(
            "warning",
            format!(
                "Station {} was removed. Its tapes are kept for 7 days",
                self.id
            ),
        );
    }
    /// Has it been removed?
    pub fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }
    /// This station's settings, as they are now. None if it has just been removed
    pub fn cfg(&self) -> Option<Station> {
        self.settings.lock().unwrap().station(self.id).cloned()
    }
    /// Its name, or "Station 2" if it has none
    pub fn title(&self) -> String {
        self.cfg()
            .map_or_else(|| format!("Station {}", self.id), |c| c.title())
    }
    /// Says which station it is about, when there is more than one.
    pub fn log(&self, level: &'static str, text: impl Into<String>) {
        let many = self.settings.lock().unwrap().stations.len() > 1;
        let mut text = text.into();
        if many {
            text = format!("{}: {text}", self.title());
        }
        self.app.write(level, text, Some(self.id));
    }

    /// Tells the audio thread something. It never waits.
    pub fn send(&self, c: Cmd) {
        self.cmds.lock().unwrap().push(c).ok();
    }
    /// Asks the reading thread to do something
    pub fn job(&self, j: Job) {
        self.jobs.send(j).ok();
    }
    /// Frees what the audio thread has finished with
    pub fn empty_trash(&self) {
        let mut t = self.trash.lock().unwrap();
        while t.pop().is_ok() {}
    }
    /// Remembers whether this station should be playing, so that a restart carries on.
    pub fn want(&self, w: bool) {
        let mut m = self.wants.lock().unwrap();
        if m.insert(self.id, w) != Some(w) {
            let b = serde_json::to_vec(&*m).unwrap();
            crate::auth::write_private(&crate::dir().join("playing.json"), &b).ok();
        }
    }
    /// Should it be playing?
    pub fn wanted(&self) -> bool {
        self.wants.lock().unwrap().get(&self.id) == Some(&true)
    }
    /// Does this station play from this PC? With a second copy, only one of them does. A station with no
    /// AES67 cannot be taken over, so it always plays from the primary.
    pub fn active(&self) -> bool {
        plays_here(&self.app, self.id)
    }
    /// Has the outputs looked at now, rather than in half a second
    pub fn wake_io(&self) {
        if let Some(t) = self.io_thread.get() {
            t.unpark();
        }
    }
    /// What this station is doing, for the other copy.
    pub fn snap(&self) -> crate::pair::Snap {
        let now = self.now();
        crate::pair::Snap {
            id: self.id,
            playing: self.active() && self.wanted(),
            jingle: now.as_ref().is_some_and(|n| n.0.tape != n.0.track),
            item: now.as_ref().map_or(0, |n| n.0.item),
            position: now.as_ref().map_or(0.0, |n| n.1),
            track: now.map_or(String::new(), |n| n.0.track),
        }
    }
    /// Keeps the facts about a new deck, so the page can show what is being heard from it
    pub fn remember(&self, d: Arc<DeckInfo>) {
        let mut v = self.decks.lock().unwrap();
        v.push_back(d);
        while v.len() > 8 {
            v.pop_front();
        }
    }
    /// The deck that is being heard
    fn deck(&self) -> Option<Arc<DeckInfo>> {
        let id = self.live.deck.load(Relaxed);
        self.decks
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.id == id)
            .cloned()
    }
    /// What is being heard, or would be heard first if Start were pressed.
    pub fn now(&self) -> Option<(Mark, f64)> {
        self.deck()?.now()
    }
    /// Safe to put on air: there is sound waiting, and a working output for it.
    pub fn ready(&self) -> bool {
        let Some(c) = self.cfg() else { return false };
        let sound = self.deck().is_some_and(|d| {
            let n = d.ready.load(Relaxed);
            n >= RATE / 10 || (n > 0 && d.done.load(Relaxed))
        });
        if !self.active() {
            return false; // nothing would come out of this PC
        }
        let e = self.io_errors.lock().unwrap();
        let (card, net) = (&c.output.card, &c.output.aes67);
        sound
            && (card.enabled || net.enabled)
            && (!card.enabled || e.card.is_empty())
            && (!net.enabled || e.aes67.is_empty())
    }
    /// The state in words, as the API gives it
    pub fn state_name(&self) -> &'static str {
        match self.live.state() {
            State::Playing => "playing",
            State::Stopping => "stopping",
            State::Stopped => "stopped",
        }
    }

    /// Everything the page shows about one station. Described in docs/API.md.
    pub fn status(&self) -> Value {
        let s = self.cfg().unwrap_or_default();
        let l = &self.live;
        let e = self.io_errors.lock().unwrap().clone();
        let (items, playlist_seconds) = self.library.playlist_size();
        let now = self.now();
        let tape = now.as_ref().and_then(|(m, _)| self.library.get(&m.tape));
        let round = |x: f64| (x * 10.0).round() / 10.0;
        let at = now.as_ref().map_or(0.0, |n| n.1);
        let long = tape.as_ref().map_or(0.0, |t| t.report.seconds);
        let checking = self.library.checking.lock().unwrap().clone();
        json!({
            "id": self.id,
            "name": s.title(),
            "state": self.state_name(),
            "playing": l.state() == State::Playing,
            "ready": self.ready(),
            "standby": !self.active(),
            "pair": crate::pair::for_equipment(self),
            "tape": tape.as_ref().map(|t| {
                let (artist, title) = t.song();
                json!({ "id": t.id, "name": t.name, "artist": artist, "title": title })
            }),
            "jingle": now.as_ref().is_some_and(|n| n.0.tape != n.0.track),
            "item": now.as_ref().map(|n| n.0.item + 1),
            "items": items,
            "playlistSeconds": round(playlist_seconds),
            "position": round(at),
            "seconds": round(long),
            "secondsLeft": round((long - at).max(0.0)),
            "repeat": s.play.repeat,
            "autoStart": s.play.auto_start,
            "levelDb": [Live::db(&l.peak[0]), Live::db(&l.peak[1])],
            "bufferSeconds": round(self.deck().map_or(0, |d| d.ready.load(Relaxed)) as f64 / RATE as f64),
            "dropouts": l.dropouts.load(Relaxed),
            "output": {
                "card": { "enabled": s.output.card.enabled, "error": e.card },
                "aes67": { "enabled": s.output.aes67.enabled, "error": e.aes67, "packets": self.counters.sent.load(Relaxed) },
            },
            "problems": *self.alarms.lock().unwrap(),
            "checking": checking.map(|c| json!({ "id": c.0, "seconds": c.1 })),
            "logo": match self.library.logo.load(Relaxed) { 0 => Value::Null, n => n.into() },
            "libraryVersion": self.library.version.load(Relaxed),
            "load": (f32::from_bits(l.load.load(Relaxed)) as f64 * 1000.0).round() / 10.0,
            "lateBlocks": l.late_blocks.load(Relaxed),
        })
    }
}

/// Logs each problem once when it starts and once when it ends.
fn news(old: &Mutex<Vec<String>>, now: Vec<String>, log: impl Fn(&'static str, String)) {
    let before = std::mem::replace(&mut *old.lock().unwrap(), now.clone());
    for a in now.iter().filter(|a| !before.contains(a)) {
        log("problem", a.clone());
    }
    for a in before.iter().filter(|a| !now.contains(a)) {
        log("info", format!("Over: {a}"));
    }
}

/// Watches everything the stations share: the processor, the disk, the network page and the clock.
pub fn watch(app: Arc<App>) {
    let mut before = crate::platform::cpu_times();
    let mut busy_since: Option<Instant> = None;
    let mut tidied: Option<Instant> = None;
    let mut sync = crate::clock::SyncWatch::default();
    loop {
        if tidied.is_none_or(|t| t.elapsed() > Duration::from_secs(3600)) {
            tidied = Some(Instant::now());
            app.uploads.clear_old(&app);
            crate::library::clear_old();
        }
        std::thread::sleep(Duration::from_secs(1));
        // How busy the PC is, from how far its counters have moved in the last second.
        if let (Some(a), Some(b)) = (before, crate::platform::cpu_times()) {
            let total = b.0.saturating_sub(a.0).max(1) as f64;
            let part =
                |x: u64, y: u64| (y.saturating_sub(x) as f64 / total * 1000.0).round() / 10.0;
            let program = part(a.2, b.2).min(100.0);
            let c = Cpu {
                pc: ((1000.0 - part(a.1, b.1) * 10.0).round() / 10.0).clamp(program, 100.0),
                program,
            };
            *app.cpu.lock().unwrap() = c;
            if c.pc < 90.0 {
                busy_since = None;
            } else if busy_since.is_none() {
                busy_since = Some(Instant::now());
            }
            before = Some(b);
        }

        // What is wrong now. `news` compares it with a second ago, and logs what is different.
        let mut now = vec![];
        if busy_since.is_some_and(|t| t.elapsed() > Duration::from_secs(120)) {
            now.push("This PC's processor has been nearly full for two minutes, so the sound may break up. Close other programs, or remove a station".to_string());
        }
        if let Some((n, all)) = crate::platform::disk_space(&crate::dir()) {
            app.free.store(n, Relaxed);
            app.disk.store(all, Relaxed);
            if n < crate::uploads::SPARE {
                now.push("The disk is nearly full. Delete some tapes".to_string());
            }
        }
        let n = app.access.lock().unwrap().problem.clone();
        if !n.is_empty() {
            now.push(format!("Network access: {n}"));
        }
        news(&app.problems, now, |l, t| app.log(l, t));

        // The network clock
        let said: Vec<String> = app.clock.news.lock().unwrap().drain(..).collect();
        for t in said {
            app.log("info", t);
        }
        let info = app.clock.info.lock().unwrap().clone();
        let set = app.settings.lock().unwrap().clone();
        let needed = set.stations.iter().any(|s| s.output.aes67.enabled);
        match sync.update(info.locked, needed, Instant::now()) {
            Some(SyncNews::Synced) => app.log("info", "Clock synced to the network"),
            Some(SyncNews::Back(t)) => app.log(
                "info",
                format!("Clock synced again, after {} seconds", t.as_secs()),
            ),
            Some(n) => {
                let why = if crate::net::adapter_ip(&set.network.adapter).is_none() {
                    "the audio network adapter is not connected"
                } else if n == SyncNews::NeverFound && info.from.is_none() {
                    "no clock has been found on the network"
                } else if info.offset_us.is_none() {
                    "nothing is arriving from the network's clock"
                } else {
                    "the network's clock is there, but this PC is not in step with it"
                };
                app.log(
                    "warning",
                    format!("Clock not synced: {why}. This PC is keeping time by itself for now"),
                );
            }
            None => {}
        }
        // Someone ran the program with `--reset-keys`.
        if crate::dir().join(crate::RESET_FILE).exists() {
            crate::reset_keys(&app);
            std::process::exit(crate::EXIT_RESTART);
        }
    }
}

/// Watches one station, ten times a second: writes the event log, raises alarms, and sends messages to
/// other equipment.
fn monitor(app: Arc<Unit>) {
    let l = app.live.clone();
    let started = Instant::now();
    let mut playing = false;
    // The audio thread's count of blocks, and when it last moved
    let mut beat = (0, Instant::now());
    // When something could last be heard, and when there was last something ready to play
    let mut heard = Instant::now();
    let mut empty = Instant::now();
    // For each kind of fault: how many there have been, and when that last went up
    let mut slow: (u32, Option<Instant>) = (0, None);
    let mut dry: (u32, Option<Instant>) = (0, None);
    let mut gaps: (u32, Option<Instant>) = (0, None);
    // What other equipment has been told: the song, and the problems
    let mut post = crate::messages::Post::default();
    let (mut song, mut wrong) = (None, String::new());
    loop {
        std::thread::sleep(Duration::from_millis(100));
        if app.stopped() {
            return;
        }
        // ---- Is the audio thread alive?
        let b = l.blocks.load(Relaxed);
        if b != beat.0 {
            beat = (b, Instant::now());
        } else if beat.1.elapsed() > Duration::from_secs(3) {
            // Nothing is coming out. A clean restart is the quickest way back to air.
            app.log(
                "problem",
                "The audio engine stopped, so the program is restarting itself",
            );
            std::process::exit(crate::EXIT_RESTART);
        }
        // ---- Has it started or stopped?
        let p = l.state() == State::Playing;
        if p != playing {
            playing = p;
            let name = app.now().and_then(|(m, _)| app.library.get(&m.tape));
            let name = name.map_or(String::new(), |t| format!(": \"{}\"", t.name));
            app.log(
                "info",
                if p {
                    format!("Playing{name}")
                } else {
                    "Stopped".into()
                },
            );
        }

        // ---- What is wrong now?
        let Some(cfg) = app.cfg() else { continue };
        let loud = Live::db(&l.peak[0]).max(Live::db(&l.peak[1])) > -60.0;
        if loud || !p {
            heard = Instant::now();
        }
        let e = app.io_errors.lock().unwrap().clone();
        let out = cfg.output.card.enabled || cfg.output.aes67.enabled;
        let mut now = vec![];
        if !e.card.is_empty() {
            now.push(format!("Sound card output: {}", e.card));
        }
        if !e.aes67.is_empty() {
            now.push(format!("AES67 output: {}", e.aes67));
        }
        if p || app.deck().is_some_and(|d| d.ready.load(Relaxed) > 0) {
            empty = Instant::now();
        }
        if out && app.library.playlist_size().0 == 0 {
            now.push("There is nothing on the playlist, so there is no backup".to_string());
        } else if out && empty.elapsed() > Duration::from_secs(3) {
            now.push("None of the tapes on the playlist can be played".to_string());
        }
        let limit = cfg.play.silence_seconds as u64;
        if limit > 0 && heard.elapsed() > Duration::from_secs(limit) {
            now.push("The tape is playing silence".to_string());
        }
        // Has this count gone up in the last ten seconds?
        let recent = |x: &mut (u32, Option<Instant>), v: u32| {
            if v != x.0 {
                *x = (v, Some(Instant::now()));
            }
            x.1.is_some_and(|t| t.elapsed() < Duration::from_secs(10))
        };
        if recent(&mut dry, l.dropouts.load(Relaxed)) {
            now.push("The disk cannot keep up, so the sound is breaking up".to_string());
        }
        let gap = recent(&mut gaps, app.counters.card_gaps.load(Relaxed) as u32);
        // The first few seconds are always uneven, while everything starts.
        let late = recent(&mut slow, l.late_blocks.load(Relaxed));
        if started.elapsed() > Duration::from_secs(15) && late {
            now.push("The PC is not keeping up with the sound. Close other programs, or remove a station".to_string());
        }
        if started.elapsed() > Duration::from_secs(15) && gap {
            now.push("The sound card ran out of sound for a moment, so there was a gap. If this keeps happening, choose a larger buffer for it in Settings".to_string());
        }
        let mut all = [app.problems.lock().unwrap().clone(), now.clone()].concat();
        all.extend(crate::pair::problem(&app));
        news(&app.alarms, now, |l, t| app.log(l, t));

        // ---- Tell other equipment
        use crate::messages::{Facts, What};
        let facts = |problem: &str| Facts {
            station: cfg.title(),
            problem: problem.into(),
            ..Default::default()
        };
        let all = all.join(". ");
        // The first few seconds are left alone, because outputs are still being opened.
        // The copy that is waiting leaves the talking to the one that plays.
        let talk = app.pair.active();
        if all != wrong && talk && started.elapsed() > Duration::from_secs(5) {
            let w = if all.is_empty() {
                What::ProblemOver
            } else {
                What::Problem
            };
            post.tell(&app, &cfg.messages, w, &facts(&all));
            wrong = all;
        }
        // Jingles are not announced: the last song stays up.
        let on = app.now().filter(|(m, _)| p && m.tape == m.track);
        let on = on.map(|(m, _)| (l.deck.load(Relaxed), m.at, m.tape));
        if on.is_some() && on != song {
            song = on;
            let id = &song.as_ref().unwrap().2;
            if let Some(t) = app.library.get(id) {
                let (artist, title) = t.song();
                let f = Facts {
                    name: t.name,
                    artist,
                    title,
                    seconds: t.report.seconds,
                    ..facts("")
                };
                post.tell(&app, &cfg.messages, What::Song, &f);
            }
        } else if !p && song.is_some() {
            song = None;
            post.tell(&app, &cfg.messages, What::Stopped, &facts(""));
        }
    }
}

#[cfg(test)]
#[test]
fn iso_time() {
    assert_eq!(iso(1_798_034_400_000), "2026-12-23T14:00:00Z");
    assert_eq!(iso(1_709_164_800_000), "2024-02-29T00:00:00Z");
}
