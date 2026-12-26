//! Opens and looks after the sound cards and network streams, and starts them again if they fail.
//!
//! The audio thread never opens anything itself. `manage` opens a card or a stream, and sends the audio
//! thread one end of a queue (`Cmd::Card`, `Cmd::Net`). The card's own callback, or a sending thread,
//! empties the other end.

use crate::app::{App, Unit};
use crate::engine::{Cmd, Frame, NetSide, Packet};
use crate::proto::*;
use crate::resample::Asrc;
use crate::settings::*;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use rtrb::{Producer, RingBuffer};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Counted since the station started
#[derive(Default)]
pub struct Counters {
    /// AES67 packets
    pub sent: AtomicU64,
    /// Times the sound card ran out of sound, or had to skip to catch up. Either can be heard
    pub card_gaps: AtomicU64,
}

/// The sound cards that can play, by name
pub fn card_names() -> Vec<String> {
    let mut v: Vec<String> = cpal::default_host()
        .output_devices()
        .map(|d| d.filter_map(|d| d.name().ok()).collect())
        .unwrap_or_default();
    v.dedup();
    v
}

/// The sound card with this name. Empty = the one the PC normally uses
fn find_card(name: &str) -> Result<cpal::Device, String> {
    let h = cpal::default_host();
    let d = if name.is_empty() {
        h.default_output_device()
    } else {
        h.output_devices()
            .ok()
            .and_then(|mut d| d.find(|d| d.name().is_ok_and(|n| n == name)))
    };
    d.ok_or_else(|| {
        if name.is_empty() {
            "This PC has no default sound card".into()
        } else {
            format!("\"{name}\" is not connected")
        }
    })
}

/// A running sound card, with signs of life.
struct Card {
    /// Closing this closes the card
    _stream: cpal::Stream,
    /// Goes up each time the card asks for sound
    beats: Arc<AtomicU64>,
    /// The card said that something went wrong
    failed: Arc<AtomicBool>,
    /// `beats` when it last moved, and when that was
    seen: (u64, Instant),
}
impl Card {
    /// Is it still asking for sound? One that was unplugged can go quiet without saying anything.
    fn healthy(&mut self) -> bool {
        let b = self.beats.load(Relaxed);
        if b != self.seen.0 {
            self.seen = (b, Instant::now());
        }
        !self.failed.load(Relaxed) && self.seen.1.elapsed() < Duration::from_secs(3)
    }
}

/// Opens a sound card. Returns it, and the end of the queue that the audio thread fills.
fn open_output(cfg: &CardOut, counters: &Arc<Counters>) -> Result<(Card, Producer<Frame>), String> {
    /// The part that depends on how the card wants its numbers (`T`). The card calls the function in here
    /// whenever it needs more, on a thread of its own, so the audio thread's rules go for this too.
    fn go<T: SizedSample + FromSample<f32>>(
        d: &cpal::Device,
        c: &cpal::StreamConfig,
        mut rx: rtrb::Consumer<Frame>,
        mut asrc: Asrc,
        beats: Arc<AtomicU64>,
        failed: Arc<AtomicBool>,
        counters: Arc<Counters>,
    ) -> Result<cpal::Stream, cpal::BuildStreamError> {
        let n = c.channels as usize;
        let mut tmp = [[0.0f32; 2]; 64];
        let mut gaps = 0;
        d.build_output_stream(
            c,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                for piece in data.chunks_mut(n * tmp.len()) {
                    let t = &mut tmp[..piece.len() / n];
                    asrc.pull(&mut rx, t);
                    for (o, f) in piece.chunks_mut(n).zip(t) {
                        // A mono card gets both sides mixed. One with more than two channels uses two.
                        if n == 1 {
                            o[0] = T::from_sample_((f[0] + f[1]) * 0.5);
                        } else {
                            for (i, s) in o.iter_mut().enumerate() {
                                *s = T::from_sample_(if i < 2 {
                                    f[i].clamp(-1.0, 1.0)
                                } else {
                                    0.0
                                });
                            }
                        }
                    }
                }
                if asrc.dropouts != gaps {
                    counters
                        .card_gaps
                        .fetch_add((asrc.dropouts - gaps) as u64, Relaxed);
                    gaps = asrc.dropouts;
                }
                beats.fetch_add(1, Relaxed);
            },
            move |_| failed.store(true, Relaxed),
            None,
        )
    }
    let d = find_card(&cfg.device)?;
    let sup = d
        .default_output_config()
        .map_err(|e| format!("The output sound card cannot be opened: {e}"))?;
    let c: cpal::StreamConfig = sup.config();
    // Room for a second. How much is really kept waiting is `buffer_ms`, which `Asrc` sees to.
    let (tx, rx) = RingBuffer::new(48000);
    let asrc = Asrc::new(48000, c.sample_rate.0, cfg.buffer_ms);
    let (beats, failed) = (Arc::<AtomicU64>::default(), Arc::<AtomicBool>::default());
    let n = counters.clone();
    let s = match sup.sample_format() {
        SampleFormat::F32 => go::<f32>(&d, &c, rx, asrc, beats.clone(), failed.clone(), n),
        SampleFormat::I16 => go::<i16>(&d, &c, rx, asrc, beats.clone(), failed.clone(), n),
        SampleFormat::I32 => go::<i32>(&d, &c, rx, asrc, beats.clone(), failed.clone(), n),
        SampleFormat::U8 => go::<u8>(&d, &c, rx, asrc, beats.clone(), failed.clone(), n),
        f => {
            return Err(format!(
                "The output sound card uses a format that is not supported ({f})"
            ));
        }
    }
    .map_err(|e| format!("The output sound card cannot be opened: {e}"))?;
    s.play()
        .map_err(|e| format!("The output sound card will not start: {e}"))?;
    Ok((
        Card {
            _stream: s,
            beats,
            failed,
            seen: (0, Instant::now()),
        },
        tx,
    ))
}

/// A network thread that stops when dropped.
struct Worker {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}
impl Worker {
    fn new(name: &str, f: impl FnOnce(Arc<AtomicBool>) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        Worker {
            stop,
            join: Some(crate::app::thread(name, move || f(s))),
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(j) = self.join.take() {
            j.thread().unpark();
            j.join().ok();
        }
    }
}

/// Starts a thread that sends AES67. Returns it, and what the audio thread needs to feed it.
fn open_sender(
    cfg: &NetOut,
    iface: Ipv4Addr,
    counters: Arc<Counters>,
) -> Result<(Worker, NetSide), String> {
    let to = SocketAddrV4::new(
        cfg.address.ok_or("The AES67 output has no address")?,
        cfg.port,
    );
    let sock =
        crate::net::multicast_tx(iface).map_err(|e| format!("Cannot send AES67 audio: {e}"))?;
    let (tx, mut rx) = RingBuffer::<Packet>::new(200);
    let (pt, enc) = (cfg.payload_type, cfg.encoding);
    let w = Worker::new("aes67-out", move |stop| {
        crate::platform::audio_thread();
        // The stream's own number, which should differ from every other sender's
        let mut noise = std::process::id() | 1;
        let ssrc = noise.wrapping_mul(2654435761);
        let mut seq = 0u16;
        let mut b = Vec::with_capacity(1500);
        while !stop.load(Relaxed) {
            while let Ok(p) = rx.pop() {
                build_rtp(&mut b, pt, seq, p.ts, ssrc, enc, &p.audio, &mut noise);
                seq = seq.wrapping_add(1);
                if sock.send_to(&b, to).is_ok() {
                    counters.sent.fetch_add(1, Relaxed);
                }
            }
            std::thread::park_timeout(Duration::from_millis(100));
        }
    });
    let thread = w.join.as_ref().unwrap().thread().clone();
    Ok((w, NetSide { ring: tx, thread }))
}

/// One output that is kept open. `K` is everything that means opening it again if it changes.
struct Slot<K> {
    /// What it was opened with
    key: Option<K>,
    card: Option<Card>,
    worker: Option<Worker>,
    /// It failed: when to try again
    retry: Option<Instant>,
}
impl<K: PartialEq> Slot<K> {
    fn new() -> Self {
        Slot {
            key: None,
            card: None,
            worker: None,
            retry: None,
        }
    }
    /// Does this need to be opened (again)?
    fn needs(&mut self, want: &K) -> bool {
        if self.key.as_ref() != Some(want) {
            return true;
        }
        if self.card.as_mut().is_some_and(|c| !c.healthy()) {
            self.card = None;
            self.retry = Some(Instant::now());
        }
        self.retry.is_some_and(|t| Instant::now() >= t)
    }
}

/// Follows the network's clock, which every station shares. Runs for ever on its own thread.
pub fn manage_clock(app: Arc<App>) {
    let mut now = None;
    let mut worker: Option<Worker> = None;
    loop {
        let n = app.settings.lock().unwrap().network.clone();
        let want = (
            crate::net::adapter_ip(&n.adapter),
            n.ptp_domain,
            n.ptp_only_from,
        );
        if now != Some(want) {
            drop(worker.take());
            worker = want.0.map(|ip| {
                let c = app.clock.clone();
                Worker::new("ptp", move |stop| {
                    crate::clock::follow_ptp(c, ip, want.1, want.2, stop)
                })
            });
            now = Some(want);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Looks after one station's sound card and stream, on its own thread, until the station is removed.
pub fn manage(app: Arc<Unit>) {
    let mut card = Slot::new();
    let mut net = Slot::new();
    loop {
        if app.stopped() {
            return; // closes everything this station had open
        }
        let s = app.settings.lock().unwrap().clone();
        let Some(cfg) = s.station(app.id).cloned() else {
            std::thread::park_timeout(Duration::from_millis(100));
            continue;
        };
        let iface = crate::net::adapter_ip(&s.network.adapter);
        let no_net = || {
            if s.network.adapter.is_empty() {
                "No audio network adapter has been chosen".to_string()
            } else {
                format!(
                    "The network adapter \"{}\" is not connected",
                    s.network.adapter
                )
            }
        };
        // When to try again after a failure
        let again = || Some(Instant::now() + Duration::from_secs(2));

        // ---- The sound card. A secondary never opens one.
        let mut want = cfg.output.card.clone();
        want.enabled &= s.pair.role != Role::Secondary;
        if card.needs(&want) {
            app.send(Cmd::Card(None));
            card.card = None;
            card.retry = None;
            card.key = Some(want.clone());
            app.io_errors.lock().unwrap().card = if want.enabled {
                match open_output(&want, &app.counters) {
                    Ok((c, p)) => {
                        card.card = Some(c);
                        app.send(Cmd::Card(Some(p)));
                        String::new()
                    }
                    Err(e) => {
                        card.retry = again();
                        e
                    }
                }
            } else {
                String::new()
            };
        }

        // ---- AES67. Only one of the two copies ever sends. The stream's name is left out of the
        // comparison, because changing it is no reason to interrupt the sound.
        let want = (
            NetOut {
                enabled: cfg.output.aes67.enabled && app.active(),
                name: String::new(),
                ..cfg.output.aes67.clone()
            },
            iface,
        );
        if net.needs(&want) {
            app.send(Cmd::Net(None));
            net.worker = None;
            net.retry = None;
            net.key = Some(want.clone());
            app.io_errors.lock().unwrap().aes67 = if want.0.enabled {
                match iface
                    .ok_or_else(no_net)
                    .and_then(|ip| open_sender(&want.0, ip, app.counters.clone()))
                {
                    Ok((w, side)) => {
                        net.worker = Some(w);
                        app.send(Cmd::Net(Some(side)));
                        String::new()
                    }
                    Err(e) => {
                        net.retry = again();
                        e
                    }
                }
            } else {
                String::new()
            };
        }

        app.empty_trash();
        // Wakes straight away when settings change.
        std::thread::park_timeout(Duration::from_millis(500));
    }
}
