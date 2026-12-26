//! Reads the playlist from the disk ahead of time, on its own thread, so the audio thread never waits
//! for a file. It also carries out Start, Stop, Next and so on, one at a time and in order.
//!
//! Each station has one `Player`, on a thread called `tape-<station>`. Its `Feed` is what it is reading
//! now. A jump (Next, for example) starts a new feed and a new deck. The audio thread plays on from the
//! old one until the new one has enough in it, so there is never a gap.

use crate::app::Unit;
use crate::decode::Decoder;
use crate::engine::*;
use crate::library::Tape;
use crate::settings::{Play, StartFrom};
use rtrb::{Producer, RingBuffer};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

/// Sound kept ready. A slow disk, or one that has to wake up, has this long to answer.
const AHEAD: usize = 10 * RATE as usize;
/// Nothing is turned up by more than this, however quiet it is.
const MOST_GAIN: f64 = 20.0;

/// What the reading thread can be asked to do
#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    Start,
    Stop,
    Restart,
    Next,
    Previous,
    /// Place in the playlist from 0, and seconds into it
    Play(usize, f64),
    /// The playlist or the settings are different now
    Changed,
    /// The other copy plays now. Go quiet and stay ready.
    Standby,
    Quit,
}

/// How much to turn a tape up or down, in dB, so all of them are equally loud (EBU R128).
pub fn gain_db(p: &Play, t: &Tape) -> f64 {
    let Some(lufs) = t.report.lufs.filter(|_| p.normalise) else {
        return 0.0;
    };
    let room = -1.0 - t.report.peak.unwrap_or(0.0); // never above -1 dBTP
    (p.target_lufs - lufs).min(room).min(MOST_GAIN)
}

/// What is being read: one run of sound, from a starting point onwards, through as many tapes as it takes
struct Feed {
    /// Where the sound goes: the other end is the `Deck` that the audio thread has
    tx: Producer<Frame>,
    info: Arc<DeckInfo>,
    /// Frames handed over so far
    written: u64,
    /// The file being read. None = open the next one
    file: Option<Decoder>,
    /// How much to turn this tape up or down (`gain_db`), as a number to multiply by
    gain: f32,
    /// Read, but not yet handed over
    ready: Vec<Frame>,
    /// How many of `ready` have been handed over
    used: usize,
    /// The last place in the playlist that was opened
    at: Option<(usize, String)>,
    /// Tapes that could not be read, one after the other
    failed: usize,
    /// The tape being read, which may be a jingle
    reading: String,
    /// Frames of it read so far, and where the next track may start over its end
    pos: u64,
    cut: u64,
    /// Silence at its beginning, still to be left out
    trim: u64,
    /// The end of the tape before, still to be heard underneath what is read next
    over: VecDeque<Frame>,
    /// The end of this tape, from its mix point
    tail: VecDeque<Frame>,
    /// Tracks since the last jingle
    since: u32,
}

impl Feed {
    /// Overlaps tracks. What was just read is in `ready`. The end of the track before is mixed into it,
    /// and what comes after this track's own mix point is kept back, to be heard under the next one.
    /// With overlapping off, this leaves the sound exactly as it is in the file.
    fn join(&mut self) {
        let n = self.ready.len() as u64;
        let began = self.pos;
        self.pos += n;
        if self.trim > began {
            let cut = (self.trim - began).min(n) as usize;
            self.ready.drain(..cut);
        }
        let past = self
            .pos
            .saturating_sub(self.cut.max(self.trim))
            .min(self.ready.len() as u64);
        let keep = self.ready.len() - past as usize;
        for f in &mut self.ready[..keep] {
            let Some(o) = self.over.pop_front() else {
                break;
            };
            *f = [f[0] + o[0], f[1] + o[1]];
        }
        // `over` now lines up with the mix point.
        for f in self.ready.drain(keep..) {
            self.tail.push_back(f);
        }
    }
    /// The track has ended: its own tail joins whatever is still left of the one before.
    fn next_track(&mut self) {
        for (i, t) in std::mem::take(&mut self.tail).into_iter().enumerate() {
            match self.over.get_mut(i) {
                Some(o) => *o = [o[0] + t[0], o[1] + t[1]],
                None => self.over.push_back(t),
            }
        }
    }
}

/// One station's reading thread, and everything it remembers
struct Player {
    u: Arc<Unit>,
    /// Should be playing
    want: bool,
    /// Whether "Always running" was on when we last looked
    always: bool,
    /// What is being read
    feed: Option<Feed>,
    /// The number of the last deck, so that each has its own
    ids: u32,
    /// Shuffle: places not yet played in this round
    bag: Vec<usize>,
    /// Not before this moment, if nothing could be played
    retry: Instant,
    /// Tapes already complained about, so a repeating problem is one line in the log
    moaned: HashSet<String>,
    /// The jingle to play next
    jingle: usize,
}

/// Where the playlist goes after `now`, coping with changes made since `now` was opened.
fn after(list: &[Tape], now: Option<&(usize, String)>) -> usize {
    match now {
        None => 0,
        Some((i, id)) if list.get(*i).is_some_and(|t| t.id == *id) => i + 1,
        // It was moved, or taken off. If it was taken off, what came after it has its place now.
        Some((i, id)) => list.iter().position(|t| t.id == *id).map_or(*i, |p| p + 1),
    }
}

impl Player {
    /// This station's playback settings, as they are now
    fn cfg(&self) -> Play {
        self.u.cfg().map(|c| c.play).unwrap_or_default()
    }
    /// The playlist, as it is now
    fn list(&self) -> Vec<Tape> {
        self.u.library.playable()
    }

    /// The next place to play, or None at the end.
    fn next(&mut self, now: Option<&(usize, String)>) -> Option<usize> {
        let (list, p) = (self.list(), self.cfg());
        if list.is_empty() {
            return None;
        }
        if p.shuffle {
            self.bag.retain(|i| *i < list.len());
            if self.bag.is_empty() {
                if now.is_some() && !p.repeat {
                    return None;
                }
                self.bag = (0..list.len()).collect();
                // Mixes them so that every order is equally likely (Fisher-Yates).
                for i in (1..self.bag.len()).rev() {
                    self.bag.swap(i, crate::auth::pick(i + 1));
                }
                // Not the same one twice in a row.
                if self.bag.len() > 1 && self.bag.last().copied() == now.map(|n| n.0) {
                    let n = self.bag.len();
                    self.bag.swap(0, n - 1);
                }
            }
            return self.bag.pop();
        }
        let i = after(&list, now);
        if i < list.len() {
            Some(i)
        } else {
            p.repeat.then_some(0)
        }
    }

    /// What can be heard now, or is just about to be: when Next is pressed twice quickly, the second
    /// press counts from where the first one was going. The reader itself is several seconds further on.
    fn heard(&self) -> Option<(usize, String)> {
        let mark = match &self.feed {
            Some(f) if f.info.id != self.u.live.deck.load(Relaxed) => f.info.now(),
            _ => self.u.now(),
        };
        mark.map(|(m, _)| (m.item, m.track))
    }

    /// Starts reading from a new place, and gives it to the audio thread. With no place, it is an empty deck
    /// that is finished already.
    fn deck(&mut self, first: Option<usize>, seconds: f64) {
        self.ids += 1;
        let (tx, ring) = RingBuffer::new(AHEAD);
        let info = Arc::new(DeckInfo {
            id: self.ids,
            ..Default::default()
        });
        let mut f = Feed {
            tx,
            info: info.clone(),
            written: 0,
            file: None,
            gain: 1.0,
            ready: Vec::with_capacity(96000),
            used: 0,
            at: None,
            failed: 0,
            reading: String::new(),
            pos: 0,
            cut: u64::MAX,
            trim: 0,
            over: VecDeque::new(),
            tail: VecDeque::new(),
            since: 0,
        };
        match first {
            Some(i) => self.open(&mut f, i, seconds),
            None => info.done.store(true, Relaxed),
        }
        self.feed = Some(f);
        self.u.remember(info.clone());
        self.u.send(Cmd::Deck(Box::new(Deck { ring, info })));
        if self.want {
            self.u.send(Cmd::Play);
        }
    }

    /// Opens the tape at one place in the playlist
    fn open(&mut self, f: &mut Feed, i: usize, seconds: f64) {
        let list = self.list();
        let Some(t) = list.get(i) else { return };
        f.at = Some((i, t.id.clone()));
        f.since += 1;
        self.open_tape(f, t, seconds);
    }
    /// Plays the next jingle, if it is time for one.
    fn open_jingle(&mut self, f: &mut Feed) -> bool {
        let every = self.cfg().jingle_every;
        if every == 0 || f.since < every {
            return false;
        }
        f.since = 0;
        let list = self.u.library.playable_jingles();
        if list.is_empty() {
            return false;
        }
        let t = &list[self.jingle % list.len()];
        self.jingle = (self.jingle + 1) % list.len();
        self.open_tape(f, t, 0.0);
        f.file.is_some()
    }
    /// Opens a file, ready to be read by `fill_one`, and notes where in the sound it begins
    fn open_tape(&mut self, f: &mut Feed, t: &Tape, seconds: f64) {
        f.reading = t.id.clone();
        let path = self.u.library.path(t);
        // Caught for the same reason as in `fill_one`.
        let r = std::panic::catch_unwind(|| {
            let mut d = Decoder::open(&path)?;
            if seconds > 0.0 {
                d.seek(seconds)?;
            }
            Ok(d)
        })
        .unwrap_or_else(|_| Err("it could not be read".to_string()));
        match r {
            Ok(d) => {
                f.file = Some(d);
                let p = self.cfg();
                f.gain = 10f64.powf(gain_db(&p, t) / 20.0) as f32;
                let frames = |s: f64| (s * RATE as f64) as u64;
                f.pos = frames(seconds);
                (f.trim, f.cut) = (0, u64::MAX);
                if p.overlap {
                    f.cut = t.report.mix_at.map_or(u64::MAX, frames);
                    if seconds == 0.0 {
                        f.trim = frames(t.report.start_at);
                    }
                }
                // What is already waiting to be handed over is heard before this tape.
                let from = seconds + f.trim as f64 / RATE as f64;
                let (item, track) = f.at.clone().unwrap_or((0, t.id.clone()));
                f.info.marks.lock().unwrap().push_back(Mark {
                    at: f.written + (f.ready.len() - f.used) as u64,
                    item,
                    tape: t.id.clone(),
                    track,
                    from,
                });
            }
            Err(e) => self.bad(f, t, &e),
        }
    }
    /// Leaves out a tape that cannot be read
    fn bad(&mut self, f: &mut Feed, t: &Tape, e: &str) {
        f.file = None;
        f.failed += 1;
        if self.moaned.insert(t.id.clone()) {
            self.u
                .log("problem", format!("\"{}\" was skipped: {e}", t.name));
        }
    }

    /// Reads a little more. Returns false when there is nothing to do for now.
    fn fill(&mut self) -> bool {
        let Some(mut f) = self.feed.take() else {
            return false;
        };
        let busy = self.fill_one(&mut f);
        self.feed = Some(f);
        busy
    }
    /// One small step, so that a button press never waits long. Either hands over what has been read, or reads
    /// a little more, or opens the next tape.
    fn fill_one(&mut self, f: &mut Feed) -> bool {
        if f.info.done.load(Relaxed) {
            return false;
        }
        // First, hand over what is left from the last time. The ring being full is what paces the reading.
        if f.used < f.ready.len() {
            let n = f.tx.slots().min(f.ready.len() - f.used);
            if n == 0 {
                return false;
            }
            if let Ok(c) = f.tx.write_chunk_uninit(n) {
                c.fill_from_iter(f.ready[f.used..f.used + n].iter().copied());
            }
            f.used += n;
            f.written += n as u64;
            return true;
        }
        f.ready.clear();
        f.used = 0;
        if let Some(d) = &mut f.file {
            // A damaged file must never stop a station, whatever goes wrong inside the reader.
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.read(&mut f.ready)));
            match r.unwrap_or_else(|_| Err("it could not be read".into())) {
                Ok(true) => {
                    f.failed = 0;
                    if !self.moaned.is_empty() {
                        self.moaned.remove(&f.reading);
                    }
                    for v in f.ready.as_flattened_mut() {
                        *v *= f.gain;
                    }
                    f.join();
                    return true;
                }
                Ok(false) => f.file = None,
                Err(e) => {
                    let name = self.u.library.get(&f.reading);
                    f.ready.clear();
                    if let Some(t) = name {
                        self.bad(f, &t, &e);
                    } else {
                        f.file = None;
                        f.failed += 1;
                    }
                }
            }
        }
        f.next_track();
        let at = f.at.clone();
        // Every one of them failed: stop, rather than go round and round.
        match self
            .next(at.as_ref())
            .filter(|_| f.failed <= self.list().len())
        {
            Some(i) => {
                if self.open_jingle(f) {
                    // The track waits until after the jingle.
                    if self.cfg().shuffle {
                        self.bag.push(i);
                    }
                } else {
                    self.open(f, i, 0.0);
                }
            }
            // The very end: let the last of the sound out.
            None if !f.over.is_empty() => f.ready.extend(f.over.drain(..)),
            None => f.info.done.store(true, Relaxed),
        }
        true
    }

    /// Should it be playing? Also written to the disk, so that a restart carries on.
    fn set_want(&mut self, w: bool) {
        self.want = w;
        self.u.want(w);
    }
    /// Gets the start of the playlist ready
    fn top(&mut self) {
        self.bag.clear();
        let i = self.next(None);
        self.deck(i, 0.0);
    }

    /// Carries out one thing: a button, a command from the API, or a change
    fn job(&mut self, j: Job) {
        match j {
            // Seen to in `run`
            Job::Quit => {}
            Job::Standby => {
                self.want = false; // not written down: the station is still meant to be playing
                self.u.send(Cmd::Stop(480));
                self.top();
            }
            Job::Start => {
                self.set_want(true);
                self.u.send(Cmd::Play);
            }
            Job::Stop => {
                self.set_want(false);
                let p = self.cfg();
                self.u
                    .send(Cmd::Stop((p.fade_seconds * RATE as f64) as u32));
                if p.start_from == StartFrom::Top {
                    self.top();
                }
            }
            Job::Restart => {
                self.set_want(true);
                self.top();
            }
            Job::Play(i, s) => {
                self.set_want(true);
                self.deck(Some(i), s);
            }
            Job::Next => {
                let now = self.heard();
                let i = self.next(now.as_ref()).or(Some(0));
                self.deck(i, 0.0);
            }
            Job::Previous => {
                let n = self.list().len().max(1);
                let i = self.heard().map_or(0, |h| (h.0 + n - 1) % n);
                self.deck(Some(i), 0.0);
            }
            Job::Changed => {
                let always = self.cfg().auto_start && self.u.active();
                if always && !self.always && !self.want {
                    self.set_want(true);
                    self.u.send(Cmd::Play);
                }
                self.always = always;
                let list = self.list();
                let gone = self
                    .heard()
                    .is_none_or(|h| list.iter().all(|t| t.id != h.1));
                let stopped = self.u.live.state() == State::Stopped;
                let empty = self
                    .feed
                    .as_ref()
                    .is_none_or(|f| f.info.done.load(Relaxed) && f.written == 0);
                // Get the new top of the list ready. What is playing is left to carry on.
                if empty || (stopped && (gone || self.cfg().start_from == StartFrom::Top)) {
                    self.top();
                }
            }
        }
    }

    /// The tape ran out.
    fn ended(&mut self) {
        let nothing = self.list().is_empty();
        if !self.cfg().repeat && !nothing && self.feed.as_ref().is_some_and(|f| f.written > 0) {
            self.set_want(false);
            self.u
                .log("info", "Finished. Ready to start again from the top");
            self.top();
        } else if self.want && Instant::now() >= self.retry {
            // Nothing could be played. Keep trying: a disk may only have been unplugged.
            self.retry = Instant::now() + Duration::from_secs(5);
            if !nothing {
                self.top();
            }
        }
    }
}

/// One station's reading thread. `want` = start playing straight away.
pub fn run(u: Arc<Unit>, jobs: Receiver<Job>, want: bool) {
    let mut p = Player {
        always: u.active() && u.cfg().is_some_and(|c| c.play.auto_start),
        u,
        want,
        feed: None,
        ids: 0,
        bag: vec![],
        retry: Instant::now(),
        moaned: HashSet::new(),
        jingle: 0,
    };
    p.top();
    let mut busy = true;
    loop {
        // While there is reading to do, only look whether a job has come. Otherwise wait for one, but not for
        // long, because the audio thread keeps making room.
        let j = if busy {
            jobs.try_recv().map_err(|e| e == TryRecvError::Disconnected)
        } else {
            jobs.recv_timeout(Duration::from_millis(20))
                .map_err(|e| e == RecvTimeoutError::Disconnected)
        };
        match j {
            Ok(Job::Quit) | Err(true) => return,
            Ok(j) => p.job(j),
            Err(false) => {}
        }
        busy = p.fill();
        if let Some(f) = &p.feed {
            f.info.ready.store((AHEAD - f.tx.slots()) as u32, Relaxed);
            if f.info.done.load(Relaxed)
                && (p.u.live.ended.load(Relaxed) == f.info.id || f.written == 0)
            {
                p.ended();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Report;

    fn tapes(ids: &str) -> Vec<Tape> {
        ids.chars()
            .map(|c| Tape {
                id: c.into(),
                ..Default::default()
            })
            .collect()
    }
    #[test]
    fn next_copes_with_a_changed_playlist() {
        let at = |i: usize, c: &str| Some((i, c.to_string()));
        let go = |l: &str, n: Option<(usize, String)>| after(&tapes(l), n.as_ref());
        assert_eq!(go("abc", None), 0);
        assert_eq!(go("abc", at(1, "b")), 2);
        assert_eq!(
            go("bac", at(1, "b")),
            1,
            "b moved to the front, so a is next"
        );
        assert_eq!(go("ac", at(1, "b")), 1, "b was taken off, so c is next");
        assert_eq!(go("aab", at(1, "a")), 2, "the same tape twice");
    }
    #[test]
    fn overlapping_adds_the_end_of_one_to_the_start_of_the_next() {
        let (tx, _rx) = RingBuffer::new(1);
        let mut f = Feed {
            tx,
            info: Default::default(),
            written: 0,
            file: None,
            gain: 1.0,
            ready: vec![],
            used: 0,
            at: None,
            failed: 0,
            reading: String::new(),
            pos: 0,
            cut: 250,
            trim: 20,
            over: VecDeque::new(),
            tail: VecDeque::new(),
            since: 0,
        };
        let mut out = vec![];
        let mut play = |f: &mut Feed, v: f32, n: usize, cut: u64, trim: u64| {
            (f.pos, f.cut, f.trim) = (0, cut, trim);
            for i in 0..n / 50 {
                f.ready = vec![[v + (i * 50) as f32; 2]; 50];
                for (j, x) in f.ready.iter_mut().enumerate() {
                    *x = [v + (i * 50 + j) as f32; 2];
                }
                f.join();
                out.append(&mut f.ready);
            }
            f.next_track();
        };
        play(&mut f, 0.0, 400, 250, 20); // heard from 20, and 150 more after its mix point
        play(&mut f, 1000.0, 100, 100, 0); // shorter than that tail
        play(&mut f, 5000.0, 200, u64::MAX, 0);
        let o: Vec<f32> = out.iter().map(|x| x[0]).collect();
        assert_eq!((o.len(), o[0], o[229]), (230 + 100 + 200, 20.0, 249.0));
        assert_eq!(o[230], 1000.0 + 250.0, "both at once");
        assert_eq!(o[329], 1099.0 + 349.0);
        assert_eq!(
            o[330],
            5000.0 + 350.0,
            "the first is still fading under the third"
        );
        assert_eq!((o[379], o[380]), (5049.0 + 399.0, 5050.0));
        assert!(f.over.is_empty());
    }
    #[test]
    fn loudness_never_makes_it_clip() {
        let t = |lufs, peak| Tape {
            report: Report {
                lufs,
                peak: Some(peak),
                ..Default::default()
            },
            ..Default::default()
        };
        let p = Play::default();
        assert_eq!(gain_db(&p, &t(Some(-9.0), 0.5)), -14.0);
        assert_eq!(gain_db(&p, &t(Some(-30.0), -20.0)), 7.0);
        assert_eq!(gain_db(&p, &t(Some(-30.0), -3.0)), 2.0, "peaks stop at -1");
        assert_eq!(gain_db(&p, &t(Some(-60.0), -50.0)), 20.0);
        assert_eq!(gain_db(&p, &t(None, -90.0)), 0.0);
        let off = Play {
            normalise: false,
            ..p
        };
        assert_eq!(gain_db(&off, &t(Some(-9.0), 0.5)), 0.0);
    }
}
