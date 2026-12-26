//! The media clock. It follows the network's PTP master when there is one, and otherwise runs on the
//! PC's own clock. The audio engine takes its timing from here.
//!
//! PTP in short: the master says what time it is (Sync, and Follow_Up with the exact figure). That arrives a
//! little late, so we ask how long the way takes (Delay_Req) and it answers (Delay_Resp). `follow_ptp` does
//! the talking, `Servo` works out what to do about it, and `MediaClock` is the result.
//!
//! This file came from Open Profanity Delay. A fault fixed here should be fixed there too.

use crate::proto::*;
use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Lets go of the oldest things in a queue, so it never holds more than `n`.
trait KeepLast {
    fn keep_last(&mut self, n: usize);
}
impl<T> KeepLast for VecDeque<T> {
    fn keep_last(&mut self, n: usize) {
        while self.len() > n {
            self.pop_front();
        }
    }
}

/// The media clock as a straight line. `mono` is this PC's own time, and both are in nanoseconds:
/// media time = `media` + (now - `mono`) * `rate`
#[derive(Clone, Copy)]
struct Line {
    mono: i64,
    media: i64,
    rate: f64,
}
impl Line {
    fn at(&self, mono: i64) -> i64 {
        self.media + ((mono - self.mono) as f64 * self.rate) as i64
    }
}

/// How the clock is doing, for the page
#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockInfo {
    /// "ptp" or "internal"
    pub source: String,
    pub locked: bool,
    pub grandmaster: Option<String>,
    /// Network address the clock comes from
    pub from: Option<Ipv4Addr>,
    pub domain: u8,
    pub offset_us: Option<f64>,
    pub path_delay_us: Option<f64>,
    pub note: String,
}

/// The time that every device on the audio network agrees about
pub struct MediaClock {
    start: Instant,
    // Only ever held for a few nanoseconds, so the audio thread may use it.
    line: Mutex<Line>,
    /// Goes up when the time jumps, so the audio engine knows to start counting again.
    pub epoch: AtomicU64,
    pub info: Mutex<ClockInfo>,
    /// Things worth writing in the event log
    pub news: Mutex<Vec<String>>,
}

impl MediaClock {
    pub fn new() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as i64;
        MediaClock {
            start: Instant::now(),
            line: Mutex::new(Line {
                mono: 0,
                media: now,
                rate: 1.0,
            }),
            epoch: AtomicU64::new(0),
            news: Default::default(),
            info: Mutex::new(ClockInfo {
                source: "internal".into(),
                ..Default::default()
            }),
        }
    }
    /// This PC's own time, in nanoseconds since the program started. It never jumps.
    pub fn mono(&self) -> i64 {
        self.start.elapsed().as_nanos() as i64
    }
    /// Media time, in nanoseconds since 1970 (TAI, if a PTP master says so)
    pub fn now(&self) -> i64 {
        let m = self.mono();
        self.line.lock().unwrap().at(m)
    }
    fn get(&self) -> Line {
        *self.line.lock().unwrap()
    }
    /// Changes the clock's speed from now on, without a jump
    fn set_rate(&self, rate: f64) {
        let m = self.mono();
        let mut l = self.line.lock().unwrap();
        *l = Line {
            mono: m,
            media: l.at(m),
            rate,
        };
    }
    /// Moves the clock, which can be heard
    fn step(&self, by: i64) {
        self.line.lock().unwrap().media += by;
        self.epoch.fetch_add(1, Relaxed);
    }
}

/// Notices when the clock syncs, is lost, and comes back. A gap of a few seconds is ignored, so a brief
/// wobble does not fill the event log.
#[derive(Default)]
pub struct SyncWatch {
    was_synced: bool,
    lost: Option<Instant>,
    warned: bool,
}
/// What `SyncWatch` has noticed
#[derive(Debug, PartialEq)]
pub enum SyncNews {
    Synced,
    Lost,
    /// A stream needs the clock, but there has not been one since the program started
    NeverFound,
    /// How long it was away
    Back(Duration),
}
impl SyncWatch {
    /// Call often. `needed` = a stream depends on the clock. Returns something only when it is worth telling.
    pub fn update(&mut self, synced: bool, needed: bool, now: Instant) -> Option<SyncNews> {
        if synced {
            let (first, lost) = (!self.was_synced, self.lost.take());
            let warned = std::mem::take(&mut self.warned);
            self.was_synced = true;
            return match lost {
                _ if first => Some(SyncNews::Synced),
                Some(t) if warned => Some(SyncNews::Back(now - t)),
                _ => None,
            };
        }
        if !self.was_synced && !needed {
            self.lost = None;
            return None;
        }
        let (wait, news) = if self.was_synced {
            (5, SyncNews::Lost)
        } else {
            (30, SyncNews::NeverFound)
        };
        let since = *self.lost.get_or_insert(now);
        if self.warned || now - since < Duration::from_secs(wait) {
            return None;
        }
        self.warned = true;
        Some(news)
    }
}

/// A clock on the network that offers to be the master
struct Master {
    port: [u8; 10],
    rank: [u8; 14],
    grandmaster: [u8; 8],
    seen: Instant,
    from: Ipv4Addr,
}

/// Turns PTP timestamps into a steady clock. Windows only gives rough arrival times, so it keeps the
/// packets that got through fastest and ignores the ones that were held up.
///
/// Each measurement is worked out against the clock as it was when the measurement arrived, and kept
/// as a number. Working old ones out again later, after the clock's speed had been changed, made
/// them wrong, and the clock swung further each time until it lost the lock (fixed in 0.4.3).
///
/// Masters send anything from 16 Syncs a second to one every two seconds, so how far back it looks
/// depends on how often they really arrive (0.4.4). Looking further back is safe because each
/// measurement is kept with how far the clock had been nudged by then, and later nudges are added.
#[derive(Default)]
struct Servo {
    /// One for each Sync, oldest first
    syncs: VecDeque<Seen>,
    /// (sent, path delay): from each Delay_Resp and the Syncs just around it, so the offset cancels out
    paths: VecDeque<(i64, i64)>,
    /// When the clock last jumped. Delay_Reqs sent before it are ignored.
    stepped: Option<i64>,
    /// How far the servo has nudged the clock, in nanoseconds, up to the PC time `nudged_at`
    nudged: f64,
    nudged_at: i64,
    /// How fast it is being nudged now, on top of `drift`
    nudge: f64,
    drift: f64,
    jumps: u32,
    good: u32,
    bad: u32,
}

/// One Sync that arrived
struct Seen {
    /// When it arrived, in PC time
    at: i64,
    /// Our time minus master time: the offset plus the path
    late: i64,
    /// `Servo::nudged_by` at that moment
    nudged: f64,
}

/// What the servo wants done to the clock.
#[derive(Debug, PartialEq)]
enum Fix {
    Step(i64),
    Rate(f64),
}

impl Servo {
    /// How far the servo has nudged the clock in all, up to the PC time `at`
    fn nudged_by(&self, at: i64) -> f64 {
        self.nudged + (at - self.nudged_at) as f64 * self.nudge
    }
    /// The usual time between Syncs, from the last few
    fn gap(&self) -> Option<i64> {
        let n = self.syncs.len().min(9);
        let first = self.syncs.get(self.syncs.len() - n)?;
        (n > 1).then(|| (self.syncs[self.syncs.len() - 1].at - first.at) / (n as i64 - 1))
    }
    /// The fastest Sync within `reach` of the PC time `at`, brought up to date to `at`
    fn fastest(&self, at: i64, reach: i64) -> Option<i64> {
        let now = self.nudged_by(at);
        let near = self.syncs.iter().filter(|s| (s.at - at).abs() < reach);
        near.map(|s| s.late + (now - s.nudged) as i64).min()
    }
    /// A Sync arrived at PC time `rx`, sent at master time `tx`.
    fn sync(&mut self, rx: i64, tx: i64, line: &Line) {
        self.syncs.push_back(Seen {
            at: rx,
            late: line.at(rx) - tx,
            nudged: self.nudged_by(rx),
        });
        self.syncs.keep_last(64);
    }
    /// A Delay_Req sent at PC time `tx` reached the master at master time `rx`.
    fn delay(&mut self, tx: i64, rx: i64, line: &Line) {
        if self.stepped.is_some_and(|s| tx < s) {
            return; // measured against the clock from before the jump
        }
        let back = rx - line.at(tx); // the path minus the offset
        // The fastest Sync from around the same moment: the path plus the same offset.
        let reach = (self.gap().unwrap_or(0) * 5 / 4).clamp(250_000_000, 3_000_000_000);
        if let Some(there) = self.fastest(tx, reach) {
            self.paths.push_back((tx, (there + back) / 2));
            self.paths.keep_last(64);
        }
    }
    /// Does it to the clock
    fn apply(clock: &MediaClock, fix: Option<Fix>) {
        match fix {
            Some(Fix::Step(by)) => clock.step(by),
            Some(Fix::Rate(rate)) => clock.set_rate(rate),
            None => {}
        }
    }
    /// Call once a second. Returns (offset, path delay) in nanoseconds, and what to do to the clock.
    fn update(&mut self, now: i64) -> (Option<(f64, f64)>, Option<Fix>) {
        // The path hardly changes, so it can be taken over 10 seconds. The offset is taken over the
        // last four Syncs or half a second, so the servo reacts to what the clock is doing now.
        self.syncs.retain(|s| now - s.at < 10_000_000_000);
        self.paths.retain(|p| now - p.0 < 10_000_000_000);
        let reach = self
            .gap()
            .map(|g| (g * 4).clamp(500_000_000, 8_000_000_000));
        let (Some(there), Some(path)) = (
            reach.and_then(|r| self.fastest(now, r)),
            self.paths.iter().map(|p| p.1).min(),
        ) else {
            return (None, None);
        };
        let (offset, path) = ((there - path) as f64, path as f64);
        if offset.abs() > 10_000_000.0 {
            // A locked clock does not jump. Ignore it unless it goes on for 5 seconds.
            if self.locked() && self.jumps < 5 {
                self.jumps += 1;
                return (Some((offset, path)), None);
            }
            let by = -offset as i64;
            // The Syncs already kept move with the clock. The path does not change.
            for s in &mut self.syncs {
                s.late += by;
            }
            self.stepped = Some(now);
            self.jumps = 0;
            self.good = 0;
            return (Some((offset, path)), Some(Fix::Step(by)));
        }
        self.jumps = 0;
        self.drift = (self.drift - 0.04 * offset / 1e9).clamp(-3e-4, 3e-4);
        self.nudged = self.nudged_by(now);
        self.nudged_at = now;
        self.nudge = (-0.3 * offset / 1e9).clamp(-5e-4, 5e-4);
        let rate = 1.0 + self.drift + self.nudge;
        if offset.abs() < 1_000_000.0 {
            self.good += 1;
            self.bad = 0;
        } else {
            self.bad += 1;
            if self.bad > 3 {
                self.good = 0;
            }
        }
        (Some((offset, path)), Some(Fix::Rate(rate)))
    }
    /// Close enough to the master for long enough?
    fn locked(&self) -> bool {
        self.good >= 5
    }
}

/// Runs until `stop` is set.
pub fn follow_ptp(
    clock: Arc<MediaClock>,
    iface: Ipv4Addr,
    domain: u8,
    only_from: Option<Ipv4Addr>,
    stop: Arc<AtomicBool>,
) {
    let group = Ipv4Addr::new(224, 0, 1, 129);
    let open = |port| crate::net::multicast_rx(group, port, iface);
    let (event, general) = match (open(319), open(320)) {
        (Ok(e), Ok(g)) => (e, g),
        (Err(e), _) | (_, Err(e)) => {
            let mut i = clock.info.lock().unwrap();
            *i = ClockInfo {
                source: "internal".into(),
                domain,
                note: format!("Cannot listen for the network clock (UDP ports 319 and 320): {e}"),
                ..Default::default()
            };
            return;
        }
    };
    // Our own name on the network: any will do, if nobody else has it.
    let mut me = [0u8; 10];
    me[..4].copy_from_slice(&iface.octets());
    me[4..8].copy_from_slice(&std::process::id().to_be_bytes());
    me[9] = 1;

    let events = Arc::new(Mutex::new(VecDeque::<(i64, Ipv4Addr, Ptp)>::new()));
    std::thread::scope(|scope| {
        // Two threads only note when each packet arrived, because every microsecond of waiting is an error.
        for sock in [&event, &general] {
            let (events, clock, stop) = (events.clone(), clock.clone(), stop.clone());
            scope.spawn(move || {
                crate::platform::audio_thread();
                sock.set_read_timeout(Some(Duration::from_millis(200))).ok();
                let mut b = [0u8; 512];
                while !stop.load(Relaxed) {
                    if let Ok((n, std::net::SocketAddr::V4(a))) = sock.recv_from(&mut b) {
                        if only_from.is_some_and(|o| o != *a.ip()) {
                            continue;
                        }
                        let at = clock.mono();
                        if let Some(p) = parse_ptp(&b[..n]).filter(|p| p.domain == domain) {
                            let mut e = events.lock().unwrap();
                            if e.len() < 1000 {
                                e.push_back((at, *a.ip(), p));
                            }
                        }
                    }
                }
            });
        }

        let mut masters: Vec<Master> = vec![];
        let mut current: Option<[u8; 10]> = None; // the one we follow
        let mut servo = Servo::default();
        // Waiting for their other half: Syncs, Follow_Ups, and the questions we have asked
        let mut sync_rx: VecDeque<(u16, i64, i64)> = VecDeque::new();
        let mut follow: VecDeque<(u16, i64)> = VecDeque::new();
        let mut asked: VecDeque<(u16, i64)> = VecDeque::new();
        let mut seq = 0u16;
        let (mut next_ask, mut next_update) = (Instant::now(), Instant::now());

        while !stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
            let batch: Vec<_> = events.lock().unwrap().drain(..).collect();
            for (at, from, p) in batch {
                if let PtpBody::Announce { rank, grandmaster } = p.body {
                    masters.retain(|m| m.port != p.source);
                    if masters.len() >= 32 {
                        continue; // no real network has this many clocks
                    }
                    masters.push(Master {
                        port: p.source,
                        rank,
                        grandmaster,
                        seen: Instant::now(),
                        from,
                    });
                    continue;
                }
                if Some(p.source) != current {
                    continue;
                }
                match p.body {
                    PtpBody::Sync {
                        two_step: false,
                        time,
                    } => servo.sync(at, time + p.correction, &clock.get()),
                    PtpBody::Sync { .. } => sync_rx.push_back((p.seq, at, p.correction)),
                    PtpBody::FollowUp { time } => follow.push_back((p.seq, time + p.correction)),
                    PtpBody::DelayResp { time, to } if to == me => {
                        if let Some((_, sent)) = asked.iter().find(|a| a.0 == p.seq) {
                            servo.delay(*sent, time - p.correction, &clock.get());
                        }
                    }
                    _ => {}
                }
            }
            // Pair them up here, because a Follow_Up can be read before its Sync.
            follow.retain(|(s, t)| match sync_rx.iter().position(|x| x.0 == *s) {
                Some(i) => {
                    let (_, at, corr) = sync_rx.remove(i).unwrap();
                    servo.sync(at, t + corr, &clock.get());
                    false
                }
                None => true,
            });
            sync_rx.keep_last(32);
            follow.keep_last(32);
            asked.keep_last(16);

            masters.retain(|m| m.seen.elapsed() < Duration::from_secs(7));
            let best = masters.iter().min_by_key(|m| (m.rank, m.port));
            if best.map(|m| m.port) != current {
                // Losing the clock is logged by `SyncWatch`, which also notices a pulled cable.
                if let Some(m) = best {
                    let mut news = clock.news.lock().unwrap();
                    if news.len() < 20 {
                        news.push(format!(
                            "Network clock: following {} at {}",
                            clock_id(&m.grandmaster),
                            m.from
                        ));
                    }
                }
                current = best.map(|m| m.port);
                let drift = servo.drift;
                servo = Servo {
                    drift,
                    ..Default::default()
                };
                sync_rx.clear();
                follow.clear();
                clock.set_rate(1.0 + drift); // carry on at the last known speed
            }
            if current.is_some() && Instant::now() >= next_ask {
                seq = seq.wrapping_add(1);
                let at = clock.mono();
                if event
                    .send_to(
                        &build_delay_req(domain, me, seq),
                        SocketAddrV4::new(group, 319),
                    )
                    .is_ok()
                {
                    asked.push_back((seq, at));
                }
                // Not perfectly regular, so many devices do not all ask at the same moment.
                next_ask = Instant::now() + Duration::from_millis(700 + (at / 1000 % 500) as u64);
            }
            if Instant::now() >= next_update {
                next_update = Instant::now() + Duration::from_secs(1);
                let (r, fix) = servo.update(clock.mono());
                Servo::apply(&clock, fix);
                let gm = best.map(|m| clock_id(&m.grandmaster));
                let locked = servo.locked() && r.is_some();
                *clock.info.lock().unwrap() = ClockInfo {
                    source: if locked { "ptp" } else { "internal" }.into(),
                    locked,
                    domain,
                    offset_us: r.map(|x| x.0 / 1000.0),
                    path_delay_us: r.map(|x| x.1 / 1000.0),
                    note: match (&gm, locked) {
                        (None, _) => "No PTP clock found on this network".into(),
                        (Some(_), false) => "PTP clock found, syncing to it".into(),
                        _ => String::new(),
                    },
                    grandmaster: gm,
                    from: best.map(|m| m.from),
                };
            }
        }
    });
    clock.set_rate(1.0);
    *clock.info.lock().unwrap() = ClockInfo {
        source: "internal".into(),
        ..Default::default()
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pretend network for `secs` seconds: a master whose clock runs `ppm` fast against this PC, 80 µs
    /// away, sending a Sync every `sync_ms`, and arrival times as rough as Windows gives them. Each second
    /// it gives whether the servo says it is locked, and how far the clock really is from the master's, in
    /// nanoseconds.
    fn simulate(ppm: f64, secs: i64, seed: u64, sync_ms: i64) -> Vec<(bool, i64)> {
        let mut rng = seed;
        // How late Windows notes a packet: mostly 20-150 µs, and one in ten up to 3 ms.
        let mut late = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let u = (rng >> 11) as f64 / (1u64 << 53) as f64;
            if u < 0.9 {
                (20_000.0 + u / 0.9 * 130_000.0) as i64
            } else {
                ((u - 0.9) / 0.1 * 3_000_000.0) as i64
            }
        };
        const PATH: i64 = 80_000;
        let start = 1_798_000_000_000_000_000i64; // this PC's idea of the time at the start
        let master = |t: i64| start + 37_000_123_456 + (t as f64 * (1.0 + ppm * 1e-6)) as i64;
        let mut line = Line {
            mono: 0,
            media: start,
            rate: 1.0,
        };
        let mut servo = Servo::default();
        let mut seconds = vec![];
        for ms in 0..secs * 1000 {
            let t = ms * 1_000_000; // this PC's own time, in nanoseconds
            if ms % sync_ms == 0 {
                servo.sync(t + PATH + late(), master(t), &line);
            }
            if ms % 1000 == 500 {
                // The time is taken just before sending, and Windows may hold the packet a little.
                servo.delay(t, master(t + late() + PATH), &line);
            }
            if ms % 1000 == 999 {
                let (r, fix) = servo.update(t);
                match fix {
                    Some(Fix::Step(by)) => line.media += by,
                    Some(Fix::Rate(rate)) => {
                        line = Line {
                            mono: t,
                            media: line.at(t),
                            rate,
                        }
                    }
                    None => {}
                }
                seconds.push((servo.locked() && r.is_some(), line.at(t) - master(t)));
            }
        }
        seconds
    }

    #[test]
    fn locks_to_a_master_and_stays_locked() {
        // From 16 Syncs a second to one every two seconds
        for sync_ms in [63, 125, 250, 500, 1000, 2000] {
            for (ppm, seed) in [(0.0, 1), (50.0, 2), (-30.0, 3), (100.0, 4), (-100.0, 5)] {
                let run = simulate(ppm, 900, seed, sync_ms);
                let what = format!("{ppm} ppm, a Sync every {sync_ms} ms");
                let first = run.iter().position(|s| s.0);
                let first = first.filter(|s| *s < 60).expect(&what);
                let worst = run[first + 60..].iter().map(|s| s.1.abs()).max();
                println!(
                    "{what}: locked at {first} s, worst {} µs",
                    worst.unwrap() / 1000
                );
                let lost = run[first..].iter().position(|s| !s.0);
                assert_eq!(lost, None, "{what}: lost the lock");
                // It was more than 1 ms before 0.4.3.
                assert!(worst.unwrap() < 300_000, "{what}: {worst:?} ns out");
            }
        }
    }

    #[test]
    fn syncing_and_losing_the_clock_are_each_reported_once() {
        let (mut w, t) = (SyncWatch::default(), Instant::now());
        let at = |s| t + Duration::from_secs(s);
        assert_eq!(w.update(false, false, at(0)), None);
        assert_eq!(w.update(false, false, at(90)), None, "not needed");
        assert_eq!(w.update(true, true, at(91)), Some(SyncNews::Synced));
        assert_eq!(w.update(false, true, at(92)), None);
        assert_eq!(w.update(true, true, at(94)), None, "a short wobble");
        assert_eq!(w.update(false, true, at(100)), None);
        assert_eq!(w.update(false, true, at(105)), Some(SyncNews::Lost));
        assert_eq!(w.update(false, true, at(120)), None, "only once");
        let back = SyncNews::Back(Duration::from_secs(30));
        assert_eq!(w.update(true, true, at(130)), Some(back));
        assert_eq!(w.update(true, true, at(131)), None);

        let mut w = SyncWatch::default();
        assert_eq!(w.update(false, true, at(0)), None);
        assert_eq!(w.update(false, true, at(30)), Some(SyncNews::NeverFound));
        assert_eq!(w.update(false, true, at(60)), None);
        assert_eq!(w.update(true, true, at(61)), Some(SyncNews::Synced));
    }
}
