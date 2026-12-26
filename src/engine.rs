//! The audio thread. Every millisecond it takes sound from the tape and feeds the outputs.
//! Rules for this file: never allocate, never wait for a slow lock, never touch files or the network.
//! Breaking one can make the sound stop for a moment, and perhaps only on a busy PC, so it is easy to miss.
//!
//! How sound gets here: `player.rs` reads files into a `Deck`, a queue of about 10 seconds of sound, and
//! sends the deck here as a `Cmd`. `Machine` plays from it. `run` hands each millisecond on to the sound
//! card and the AES67 sender, through queues of their own (see `io.rs`). Whatever is finished with goes
//! back as `Trash`, to be freed by another thread.

use crate::clock::MediaClock;
use rtrb::{Consumer, Producer};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::Thread;
use std::time::Duration;

/// One moment of stereo sound, left and right. 1.0 is full level.
pub type Frame = [f32; 2];
/// Everything inside the program runs at 48 kHz, the rate that AES67 uses.
pub const RATE: u32 = 48000;
/// How many frames are handled at a time: 1 ms, which is also one AES67 packet
pub const BLOCK: usize = 48;
/// How long a jump from one place to another takes to fade out, and in again. Just enough not to click.
const JUMP: u32 = 480;
/// A new deck must have this much ready before it takes over, so a jump is never a gap.
const READY: usize = 4800;

/// One millisecond of audio with its AES67 timestamp.
pub struct Packet {
    pub ts: u32,
    pub audio: [Frame; BLOCK],
}
/// The way to the thread that sends AES67: its queue, and the thread itself, to wake it
pub struct NetSide {
    pub ring: Producer<Packet>,
    pub thread: Thread,
}

/// Where in the sound each tape begins, so the page can show what is being heard right now.
#[derive(Clone)]
pub struct Mark {
    /// Frames since the start of the deck
    pub at: u64,
    /// Place in the playlist, from 0
    pub item: usize,
    pub tape: String,
    /// The tape from the playlist: the same one, or the one before if this is a jingle
    pub track: String,
    /// Where in the tape it began, in seconds
    pub from: f64,
}
/// A run of sound read from the playlist, from one starting point onwards.
#[derive(Default)]
pub struct DeckInfo {
    pub id: u32,
    /// Frames heard so far
    pub played: AtomicU64,
    /// Frames that have been read and are waiting to be heard
    pub ready: AtomicU32,
    /// Nothing more will be added
    pub done: AtomicBool,
    pub marks: Mutex<VecDeque<Mark>>, // never used by the audio thread
}
impl DeckInfo {
    /// What is being heard, and how far into it we are, in seconds.
    pub fn now(&self) -> Option<(Mark, f64)> {
        let p = self.played.load(Relaxed);
        let mut m = self.marks.lock().unwrap();
        while m.len() > 1 && m[1].at <= p {
            m.pop_front();
        }
        m.front()
            .map(|m| (m.clone(), m.from + (p - m.at.min(p)) as f64 / RATE as f64))
    }
}
/// The sound itself, and what everyone may know about it
pub struct Deck {
    pub ring: Consumer<Frame>,
    pub info: Arc<DeckInfo>,
}

/// `Live::state` holds one of these as a number.
#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u8)]
pub enum State {
    Stopped,
    Playing,
    Stopping,
}

/// What the audio thread can be told to do
pub enum Cmd {
    /// Move to this deck, as soon as enough of it is ready
    Deck(Box<Deck>),
    Play,
    /// Fade out over this many frames, then stop
    Stop(u32),
    /// Use this sound card from now on. None = no sound card
    Card(Option<Producer<Frame>>),
    /// The same for AES67
    Net(Option<NetSide>),
    /// This station has been removed
    Quit,
}
/// Things the audio thread has finished with. Freed elsewhere, because freeing memory can be slow.
#[allow(dead_code)] // nobody looks inside: they are only ever thrown away
pub enum Trash {
    Deck(Box<Deck>),
    Card(Option<Producer<Frame>>),
    Net(Option<NetSide>),
}

/// What the rest of the program can see of the audio thread.
#[derive(Default)]
pub struct Live {
    /// Goes up every millisecond. If it stops, so has the sound (see `monitor` in app.rs)
    pub blocks: AtomicU64,
    /// A `State`, as its number
    pub state: AtomicU8,
    /// The deck being used
    pub deck: AtomicU32,
    /// The last deck that played to its end
    pub ended: AtomicU32,
    /// The level of each side now, 1.0 being full level, as an f32
    pub peak: [AtomicU32; 2],
    /// Times the disk could not keep up
    pub dropouts: AtomicU32,
    /// Times the audio fell more than 20 ms behind
    pub late_blocks: AtomicU32,
    /// Share of its time this station's audio thread needs, as an f32: 1.0 would be all of it
    pub load: AtomicU32,
}
impl Live {
    pub fn state(&self) -> State {
        match self.state.load(Relaxed) {
            1 => State::Playing,
            2 => State::Stopping,
            _ => State::Stopped,
        }
    }
    /// A level as decibels, to one decimal place. -100 stands for silence.
    pub fn db(v: &AtomicU32) -> f64 {
        let p = f32::from_bits(v.load(Relaxed));
        if p > 1e-5 {
            (200.0 * p.log10()).round() as f64 / 10.0
        } else {
            -100.0
        }
    }
}

/// The tape machine itself. No clocks or outputs in here, so it can be tested by itself.
pub struct Machine {
    live: Arc<Live>,
    /// What is being played from
    deck: Option<Box<Deck>>,
    /// What to move to, once enough of it is ready
    next: Option<Box<Deck>>,
    /// Should be playing
    run: bool,
    /// Where the fade has got to: 0 is silent, 1 is full level
    gain: f32,
    /// How far `gain` moves with each frame
    step: f32,
    /// The deck has run out too early, and that has been counted
    dry: bool,
}
impl Machine {
    pub fn new(live: Arc<Live>) -> Self {
        Machine {
            live,
            deck: None,
            next: None,
            run: false,
            gain: 0.0,
            step: 1.0 / JUMP as f32,
            dry: false,
        }
    }
    /// Gets a deck ready to move to. One that was still waiting is not needed any more.
    pub fn load(&mut self, d: Box<Deck>, trash: &mut Producer<Trash>) {
        if let Some(old) = self.next.replace(d) {
            trash.push(Trash::Deck(old)).ok();
        }
    }
    /// Plays, now or as soon as there is something to play
    pub fn play(&mut self) {
        self.run = true;
        self.step = 1.0 / JUMP as f32;
    }
    /// Fades out over this many frames, then stops
    pub fn stop(&mut self, fade: u32) {
        self.run = false;
        self.step = 1.0 / fade.max(JUMP) as f32;
    }
    /// Makes the next millisecond of sound.
    ///
    /// A jump goes: carry on with the old deck until enough of the new one is ready, fade the old one out,
    /// swap, fade the new one in.
    pub fn process(&mut self, out: &mut [Frame; BLOCK], trash: &mut Producer<Trash>) {
        // Is there a new deck, with enough in it to start? A very short one may be complete with less.
        let waiting = self
            .next
            .as_ref()
            .is_some_and(|d| d.ring.slots() >= READY || d.info.done.load(Relaxed));
        // The old one is silent now (or there never was one), so this is the moment to swap.
        if waiting && (self.gain == 0.0 || self.deck.is_none()) {
            if let Some(old) = std::mem::replace(&mut self.deck, self.next.take()) {
                trash.push(Trash::Deck(old)).ok();
            }
            self.gain = 0.0;
            self.dry = false;
            if self.run {
                self.step = 1.0 / JUMP as f32;
            }
        }
        // Fade in, or stay at full level, unless it is time to leave this deck.
        let up = self.run && self.next.as_ref().is_none_or(|_| !waiting);
        if self.run && !up {
            self.step = 1.0 / JUMP as f32; // out of the old deck quickly
        }
        out.fill([0.0; 2]);
        let Some(d) = &mut self.deck else {
            self.show(0);
            return;
        };
        if self.run || self.gain > 0.0 {
            let mut n = 0;
            for o in out.iter_mut() {
                if !up && self.gain == 0.0 {
                    break;
                }
                let Ok(f) = d.ring.pop() else { break };
                n += 1;
                self.gain = if up {
                    (self.gain + self.step).min(1.0)
                } else {
                    (self.gain - self.step).max(0.0)
                };
                // An S-shaped curve sounds smoother than a straight line. At full level it is exactly 1, so
                // the sound is not changed at all.
                let g = self.gain * self.gain * (3.0 - 2.0 * self.gain);
                *o = [f[0] * g, f[1] * g];
            }
            let p = d.info.played.load(Relaxed) + n;
            d.info.played.store(p, Relaxed);
            if n < BLOCK as u64 && d.ring.is_empty() {
                // It ran out: is that the end, or could the disk not keep up? The ring is looked at once
                // more on purpose, because the last of the sound may have been added a moment ago, just
                // before `done` was set.
                if d.info.done.load(Relaxed) && d.ring.is_empty() {
                    self.live.ended.store(d.info.id, Relaxed);
                    if self.next.is_none() {
                        self.run = false;
                    }
                    self.gain = 0.0;
                } else if !self.dry {
                    self.dry = true;
                    self.live.dropouts.fetch_add(1, Relaxed);
                }
            } else {
                self.dry = false;
            }
        }
        let state = match (self.run, self.gain > 0.0) {
            (true, _) => State::Playing,
            (false, true) => State::Stopping,
            _ => State::Stopped,
        };
        self.live.deck.store(d.info.id, Relaxed);
        self.show(state as u8);
    }
    /// Lets everyone see the state
    fn show(&self, s: u8) {
        self.live.state.store(s, Relaxed);
    }
}

/// The level meters
struct Peaks([f32; 2]);
impl Peaks {
    fn update(&mut self, audio: &[Frame], show: &[AtomicU32; 2]) {
        for c in 0..2 {
            // Falls by 20 dB a second, like a normal studio meter.
            let p = audio
                .iter()
                .fold(self.0[c] * 0.9977, |m, f| m.max(f[c].abs()));
            self.0[c] = p;
            show[c].store(p.to_bits(), Relaxed);
        }
    }
}

/// The audio thread of one station. Time is counted in whole milliseconds of the media clock (`index`):
/// `due` is the one it is now, and `next` is the one to make next. The number of the millisecond also
/// gives the AES67 timestamp, which is why every device on the network agrees about it.
pub fn run(
    clock: Arc<MediaClock>,
    live: Arc<Live>,
    mut cmds: Consumer<Cmd>,
    mut trash: Producer<Trash>,
) {
    crate::platform::audio_thread();
    let mut machine = Machine::new(live.clone());
    let mut card: Option<Producer<Frame>> = None;
    let mut net: Option<NetSide> = None;
    let mut peaks = Peaks([0.0; 2]);
    let mut b = [[0.0f32; 2]; BLOCK];

    let index = |c: &MediaClock| c.now() / 1_000_000;
    let mut epoch = clock.epoch.load(Relaxed);
    let mut next = index(&clock);
    let (mut load, mut behind) = (0.0f32, false);

    loop {
        while let Ok(c) = cmds.pop() {
            match c {
                Cmd::Quit => return,
                Cmd::Deck(d) => machine.load(d, &mut trash),
                Cmd::Play => machine.play(),
                Cmd::Stop(fade) => machine.stop(fade),
                Cmd::Card(p) => {
                    trash
                        .push(Trash::Card(std::mem::replace(&mut card, p)))
                        .ok();
                }
                Cmd::Net(p) => {
                    trash.push(Trash::Net(std::mem::replace(&mut net, p))).ok();
                }
            }
        }

        let e = clock.epoch.load(Relaxed);
        let due = index(&clock);
        if e != epoch || (due - next).abs() > 200 {
            // The clock moved to the network's time, or the PC was asleep.
            if e == epoch {
                live.late_blocks.fetch_add(1, Relaxed);
            }
            epoch = e;
            next = due;
        }
        if due - next > 20 && !behind {
            live.late_blocks.fetch_add(1, Relaxed);
        }
        behind = due - next > 20;
        // Nothing to do yet. Sleep until the next millisecond begins.
        if next >= due {
            let wait = (next + 1) * 1_000_000 - clock.now();
            std::thread::sleep(Duration::from_nanos(wait.clamp(100_000, 1_000_000) as u64));
            continue;
        }

        let began = std::time::Instant::now();
        machine.process(&mut b, &mut trash);
        peaks.update(&b, &live.peak);

        // Both outputs carry on with silence when the tape is stopped, so whatever is listening stays
        // connected and is ready at once.
        if let Some(p) = &mut card {
            // If the card has stopped the ring is full. The far end notices and starts again.
            for f in &b {
                if p.push(*f).is_err() {
                    break;
                }
            }
        }
        if let Some(n) = &mut net {
            let p = Packet {
                ts: (next as u64).wrapping_mul(BLOCK as u64) as u32,
                audio: b,
            };
            if n.ring.push(p).is_ok() {
                n.thread.unpark();
            }
        }
        next += 1;

        let used = began.elapsed().as_secs_f32() * 1000.0; // out of 1 ms
        load += (used - load) * 0.001; // the average over about a second
        live.load.store(load.to_bits(), Relaxed);
        live.blocks.fetch_add(1, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deck(id: u32, n: usize, v: f32, done: bool) -> Box<Deck> {
        let (mut tx, ring) = rtrb::RingBuffer::new(n.max(1));
        for _ in 0..n {
            tx.push([v; 2]).unwrap();
        }
        let info = Arc::new(DeckInfo {
            id,
            ..Default::default()
        });
        info.done.store(done, Relaxed);
        Box::new(Deck { ring, info })
    }
    struct Rig {
        m: Machine,
        live: Arc<Live>,
        trash: Producer<Trash>,
        _rx: Consumer<Trash>,
    }
    impl Rig {
        fn new() -> Self {
            let live = Arc::<Live>::default();
            let (trash, _rx) = rtrb::RingBuffer::new(64);
            Rig {
                m: Machine::new(live.clone()),
                live,
                trash,
                _rx,
            }
        }
        fn run(&mut self, ms: usize) -> Vec<f32> {
            let mut b = [[0.0; 2]; BLOCK];
            (0..ms)
                .flat_map(|_| {
                    self.m.process(&mut b, &mut self.trash);
                    b.map(|f| f[0])
                })
                .collect()
        }
        fn load(&mut self, d: Box<Deck>) {
            self.m.load(d, &mut self.trash)
        }
    }
    fn no_click(v: &[f32]) {
        for w in v.windows(2) {
            assert!((w[0] - w[1]).abs() < 0.01, "a click: {} to {}", w[0], w[1]);
        }
    }

    #[test]
    fn starts_at_once_and_never_clicks() {
        let mut r = Rig::new();
        r.load(deck(1, 96000, 0.8, false));
        assert!(r.run(20).iter().all(|v| *v == 0.0), "waits for Play");
        r.m.play();
        let v = r.run(50);
        assert!(v[47] > 0.0, "heard within the first millisecond");
        assert_eq!(v[600], 0.8, "then exactly as it is in the file");
        no_click(&v);
        assert_eq!(r.live.state(), State::Playing);
        r.m.stop(9600);
        let v = r.run(100);
        assert_eq!(r.live.state(), State::Stopping);
        assert!(v.iter().all(|v| *v > 0.0));
        no_click(&v);
        r.run(110);
        assert_eq!(r.live.state(), State::Stopped);
    }
    #[test]
    fn a_jump_waits_for_the_new_sound_and_has_no_gap() {
        let mut r = Rig::new();
        r.load(deck(1, 96000, 0.5, false));
        r.m.play();
        r.run(100);
        r.load(deck(2, 100, 0.9, false)); // not enough of it yet
        assert!(r.run(50).iter().all(|v| *v == 0.5));
        assert_eq!(r.live.deck.load(Relaxed), 1);
        r.load(deck(3, 20000, 0.9, false));
        let v = r.run(100);
        no_click(&v);
        assert_eq!((r.live.deck.load(Relaxed), v[4799]), (3, 0.9));
        let gap = v.iter().filter(|v| **v < 0.05).count();
        assert!(gap < 480, "{gap} quiet samples");
    }
    #[test]
    fn stop_then_a_fresh_tape_keeps_the_fade() {
        let mut r = Rig::new();
        r.load(deck(1, 96000, 0.5, false));
        r.m.play();
        r.run(50);
        r.m.stop(4800);
        r.load(deck(2, 9600, 0.9, false));
        let v = r.run(200);
        no_click(&v);
        assert!(v[2400] > 0.1 && v[9599] == 0.0);
        assert_eq!(
            (r.live.deck.load(Relaxed), r.live.state()),
            (2, State::Stopped)
        );
    }
    #[test]
    fn the_end_and_an_empty_buffer_are_different() {
        let mut r = Rig::new();
        r.load(deck(7, 9600, 0.5, true));
        r.m.play();
        r.run(300);
        assert_eq!(
            (r.live.state(), r.live.ended.load(Relaxed)),
            (State::Stopped, 7)
        );
        assert_eq!(r.live.dropouts.load(Relaxed), 0);
        r.load(deck(8, 9600, 0.5, false));
        r.m.play();
        r.run(300);
        assert_eq!(
            (r.live.state(), r.live.dropouts.load(Relaxed)),
            (State::Playing, 1)
        );
    }
}
