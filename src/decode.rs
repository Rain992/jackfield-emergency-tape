//! Reads an audio file and gives stereo sound at 48 kHz, whatever is in the file.
//! Anyone with a key can upload a file, so nothing in here trusts what a file says about itself.

use crate::engine::{Frame, RATE};
use std::path::Path;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::units::Time;

/// File types that may be uploaded.
pub const TYPES: [&str; 10] = [
    "wav", "aif", "aiff", "flac", "mp3", "mp2", "m4a", "aac", "ogg", "oga",
];

/// An open file. Read it with `read` until that returns false.
pub struct Decoder {
    /// Takes the file apart (WAV, MP4 and so on)
    format: Box<dyn FormatReader>,
    /// Turns what is inside into sound (PCM, MP3 and so on)
    codec: Box<dyn AudioDecoder>,
    /// The track with the sound in it: a file can hold others, such as video
    track: u32,
    /// Such as "MP3", for the page
    pub kind: String,
    /// What the file itself has, before it is changed to 48 kHz stereo
    pub rate: u32,
    pub channels: usize,
    resampler: Resampler,
    /// The piece just read, all channels one after the other, at the file's own rate
    samples: Vec<f32>,
    /// Damaged pieces that were left out
    pub damaged: u32,
    /// Frames, at the file's own rate, still to throw away after moving to a new place
    skip: u64,
    /// The end of the file has been reached
    ended: bool,
    /// The library was told to read on until the end: see bigwav.rs
    open_ended: bool,
}

/// The library's faults, in plain words
fn say(e: Error) -> String {
    match e {
        Error::IoError(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            "the file is cut short".into()
        }
        Error::Unsupported(_) => "this is not a kind of audio that can be played".into(),
        e => e.to_string(),
    }
}

impl Decoder {
    /// Opens a file and reads the first piece of it. The path has to end in the right file type.
    pub fn open(path: &Path) -> Result<Self, String> {
        let f = std::fs::File::open(path).map_err(|e| format!("it cannot be opened: {e}"))?;
        let mut hint = Hint::new();
        if let Some(e) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(e);
        }
        let f = crate::bigwav::Source::open(f).map_err(|e| format!("it cannot be read: {e}"))?;
        let open_ended = f.open_ended();
        let mss = MediaSourceStream::new(Box::new(f), Default::default());
        let format = symphonia::default::get_probe()
            .probe(&hint, mss, Default::default(), Default::default())
            .map_err(say)?;
        let t = format
            .default_track(TrackType::Audio)
            .ok_or("there is no sound in it")?;
        let p = t
            .codec_params
            .as_ref()
            .and_then(|c| c.audio())
            .ok_or("there is no sound in it")?;
        let codec = symphonia::default::get_codecs()
            .make_audio_decoder(p, &AudioDecoderOptions::default())
            .map_err(say)?;
        let kind = symphonia::default::get_codecs()
            .get_audio_decoder(p.codec)
            .map_or(String::new(), |c| c.codec.info.short_name.to_uppercase());
        let track = t.id;
        let mut d = Decoder {
            format,
            codec,
            track,
            kind,
            rate: 0,
            channels: 0,
            resampler: Resampler::new(RATE)?,
            samples: vec![],
            damaged: 0,
            skip: 0,
            ended: false,
            open_ended,
        };
        // The first piece of sound says what the file really holds.
        d.packet()?;
        if d.samples.is_empty() {
            return Err("there is no sound in it".into());
        }
        Ok(d)
    }

    /// The artist and title in the file's own tags. Only ever used as text.
    pub fn tags(&mut self) -> (String, String) {
        use symphonia::core::meta::StandardTag;
        let (mut artist, mut title) = (String::new(), String::new());
        let clean = |s: &str| -> String {
            let s: String = s.chars().filter(|c| !c.is_control()).take(200).collect();
            s.trim().to_string()
        };
        let mut m = self.format.metadata();
        if let Some(r) = m.skip_to_latest() {
            let own = r.per_track.iter().flat_map(|t| &t.metadata.tags);
            for t in r.media.tags.iter().chain(own) {
                match &t.std {
                    Some(StandardTag::Artist(a)) if artist.is_empty() => artist = clean(a),
                    Some(StandardTag::TrackTitle(a)) if title.is_empty() => title = clean(a),
                    _ => {}
                }
            }
        }
        (artist, title)
    }

    /// Reads the next piece into `samples`. Leaves it empty at the end of the file.
    fn packet(&mut self) -> Result<(), String> {
        self.samples.clear();
        let mut bad = 0;
        while !self.ended {
            let p = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) | Err(Error::ResetRequired) => break,
                // The end came sooner than the file said it would. Play what there was.
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    self.damaged += !self.open_ended as u32;
                    break;
                }
                Err(e) => return Err(say(e)),
            };
            if p.track_id != self.track {
                continue;
            }
            match self.codec.decode(&p) {
                Ok(b) => {
                    let (rate, ch) = (b.spec().rate(), b.num_planes());
                    if ch == 0 || ch > 32 {
                        return Err(format!("{ch} channels is not supported"));
                    }
                    if rate != self.rate {
                        if self.rate != 0 {
                            return Err("its sample rate changes part of the way through".into());
                        }
                        self.resampler = Resampler::new(rate)?;
                        self.rate = rate;
                    }
                    self.channels = ch;
                    b.copy_to_vec_interleaved(&mut self.samples);
                    let n = self.samples.len() as u64 / ch as u64;
                    if self.skip > 0 {
                        let s = self.skip.min(n);
                        self.skip -= s;
                        self.samples.drain(..s as usize * ch);
                    }
                    if !self.samples.is_empty() {
                        return Ok(());
                    }
                }
                Err(Error::DecodeError(_) | Error::IoError(_)) => {
                    self.damaged += 1;
                    bad += 1;
                    if bad > 200 {
                        return Err("too much of it is damaged".into());
                    }
                }
                Err(e) => return Err(say(e)),
            }
        }
        self.ended = true;
        Ok(())
    }

    /// Adds the next piece of sound to `out`. Returns false when there is no more.
    pub fn read(&mut self, out: &mut Vec<Frame>) -> Result<bool, String> {
        if self.samples.is_empty() {
            if self.ended {
                return Ok(false);
            }
            self.packet()?;
        }
        if self.ended && self.samples.is_empty() {
            self.resampler.finish(out);
            return Ok(true);
        }
        let c = self.channels;
        for f in self.samples.chunks_exact(c) {
            // Mono goes to both sides. From more than two channels, the first two are used.
            let f = [f[0], f[1.min(c - 1)]];
            // A floating point file can hold anything, even things that are not numbers.
            let f = f.map(|v| {
                if v.is_finite() {
                    v.clamp(-4.0, 4.0)
                } else {
                    0.0
                }
            });
            self.resampler.push(f, out);
        }
        self.samples.clear();
        Ok(true)
    }

    /// Moves to a place in the file, in seconds.
    pub fn seek(&mut self, seconds: f64) -> Result<(), String> {
        let time = Time::try_from_secs_f64(seconds).ok_or("that is not a time")?;
        let to = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track),
                },
            )
            .map_err(say)?;
        self.codec.reset();
        let t = self
            .format
            .tracks()
            .iter()
            .find(|t| t.id == self.track)
            .and_then(|t| t.time_base);
        let gap = (to.required_ts.get() - to.actual_ts.get()).max(0) as u64;
        // Usually a tick is one frame, but not in every kind of file.
        self.skip = t.map_or(gap, |b| {
            (gap as u128 * b.numer.get() as u128 * self.rate as u128 / b.denom.get() as u128) as u64
        });
        self.samples.clear();
        self.ended = false;
        self.resampler = Resampler::new(self.rate)?;
        Ok(())
    }
}

/// Changes a file's sample rate to 48 kHz. The two rates are exact fractions of each other, so it
/// never drifts and an hour in is exactly an hour out.
struct Resampler {
    /// For every `down` frames in, `up` come out. 44.1 kHz is 160 for 147.
    up: usize,
    down: usize,
    /// How many input frames go into each output frame. 0 = the file is 48 kHz already, so leave it alone
    taps: usize,
    /// See `resample::filter_table`
    table: Vec<f32>,
    hist: Vec<Frame>, // stored twice, so it can be read in one straight run
    head: usize,
    /// Where the next output frame falls after the newest input frame, in parts of 1/`up`
    phase: usize,
    /// Frames taken in so far. Nothing comes out for the first few, so the filter's own delay is not
    /// heard as a gap.
    got: usize,
}

impl Resampler {
    fn new(rate: u32) -> Result<Self, String> {
        let gcd = |mut a: u32, mut b: u32| {
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a
        };
        if !(8_000..=192_000).contains(&rate) {
            return Err(format!("a sample rate of {rate} is not supported"));
        }
        let g = gcd(rate, RATE);
        let (up, down) = ((RATE / g) as usize, (rate / g) as usize);
        if up > 1000 {
            return Err(format!("a sample rate of {rate} is not supported"));
        }
        if rate == RATE {
            return Ok(Resampler {
                up: 1,
                down: 1,
                taps: 0,
                table: vec![],
                hist: vec![],
                head: 0,
                phase: 0,
                got: 0,
            });
        }
        let ratio = (rate as f64 / RATE as f64).max(1.0);
        // Going down in rate needs a longer filter, to keep out what 48 kHz cannot hold.
        let taps = (80.0 * ratio).ceil() as usize / 2 * 2;
        let cutoff = 0.465 / ratio; // of the file's own rate
        Ok(Resampler {
            up,
            down,
            taps,
            table: crate::resample::filter_table(up, up, taps, cutoff),
            hist: vec![[0.0; 2]; taps * 2],
            head: 0,
            phase: 0,
            got: 0,
        })
    }
    /// Takes one frame in, and adds to `out` however many that makes.
    fn push(&mut self, f: Frame, out: &mut Vec<Frame>) {
        if self.taps == 0 {
            out.push(f);
            return;
        }
        self.hist[self.head] = f;
        self.hist[self.head + self.taps] = f;
        self.head = (self.head + 1) % self.taps;
        self.got += 1;
        if self.got <= self.taps / 2 {
            return; // the filter needs to see this far ahead before its first answer
        }
        while self.phase < self.up {
            let row = &self.table[self.phase * self.taps..][..self.taps];
            let h = &self.hist[self.head..][..self.taps];
            let (mut l, mut r) = (0.0, 0.0);
            for (f, c) in h.iter().zip(row) {
                l += f[0] * c;
                r += f[1] * c;
            }
            out.push([l, r]);
            self.phase += self.down;
        }
        self.phase -= self.up;
    }
    /// Lets the last of the sound out of the filter.
    fn finish(&mut self, out: &mut Vec<Frame>) {
        for _ in 0..self.taps / 2 {
            self.push([0.0; 2], out);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Writes a 16-bit WAV file for tests. `f` gives each frame.
    pub fn wav(path: &Path, rate: u32, n: usize, f: impl Fn(usize) -> Frame) {
        let mut b = b"RIFF".to_vec();
        b.extend((36 + n as u32 * 4).to_le_bytes());
        b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        b.extend(rate.to_le_bytes());
        b.extend((rate * 4).to_le_bytes());
        b.extend(b"\x04\0\x10\0data");
        b.extend((n as u32 * 4).to_le_bytes());
        for i in 0..n {
            for v in f(i) {
                b.extend(((v * 32767.0).round() as i16).to_le_bytes());
            }
        }
        std::fs::write(path, b).unwrap();
    }
    pub fn tone(hz: f64, rate: u32, i: usize) -> f32 {
        (0.5 * (2.0 * std::f64::consts::PI * hz * i as f64 / rate as f64).sin()) as f32
    }
    /// A place for a test's file, different for each run
    pub fn temp(n: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("obt-{}-{n}", std::process::id()))
    }
    fn all(d: &mut Decoder) -> Vec<Frame> {
        let mut v = vec![];
        while d.read(&mut v).unwrap() {}
        v
    }

    #[test]
    fn every_rate_comes_out_right() {
        for rate in [
            8000u32, 11025, 16000, 22050, 32000, 44100, 48000, 88200, 96000, 192000,
        ] {
            let p = temp(&format!("rate{rate}.wav"));
            wav(&p, rate, rate as usize, |i| {
                [tone(1000.0, rate, i), tone(500.0, rate, i)]
            });
            let mut d = Decoder::open(&p).unwrap();
            assert_eq!(d.rate, rate);
            let v = all(&mut d);
            std::fs::remove_file(&p).ok();
            assert!(v.len().abs_diff(48000) <= 1, "{rate}: {} frames", v.len());
            // In step from the first sample, and clean.
            let worst = (500..47500)
                .map(|i| {
                    (v[i][0] - tone(1000.0, 48000, i))
                        .abs()
                        .max((v[i][1] - tone(500.0, 48000, i)).abs())
                })
                .fold(0.0, f32::max);
            assert!(worst < 0.001, "{rate}: off by {worst}");
        }
    }
    #[test]
    fn seeking_lands_on_the_exact_sample() {
        let p = temp("seek.wav");
        wav(&p, 44100, 44100 * 5, |i| [i as f32 / 44100.0 / 5.0; 2]);
        let mut d = Decoder::open(&p).unwrap();
        d.seek(2.5).unwrap();
        let v = all(&mut d);
        std::fs::remove_file(&p).ok();
        assert!(v.len().abs_diff(120_000) < 3, "{}", v.len());
        assert!((v[100][0] - 0.5).abs() < 0.001, "{}", v[100][0]);
    }
    #[test]
    fn rubbish_is_always_survivable() {
        let mut x = 7u32;
        let mut rnd = move || {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as u8
        };
        let p = temp("junk.wav");
        std::fs::write(&p, b"").unwrap();
        assert!(Decoder::open(&p).is_err());
        for k in 0..200 {
            // A real start with rubbish in it.
            wav(&p, 44100, 2000, |_| [0.1; 2]);
            let mut b = std::fs::read(&p).unwrap();
            for _ in 0..k % 20 {
                let at = rnd() as usize % 60;
                b[at] = rnd();
            }
            std::fs::write(&p, b).unwrap();
            // The library that reads files can panic on a bad one. That is why uploads are checked in a
            // separate program, and why the player catches it. It must never hang or run on for ever.
            std::panic::catch_unwind(|| {
                if let Ok(mut d) = Decoder::open(&p) {
                    let mut v = vec![];
                    while v.len() < 1_000_000 && d.read(&mut v).unwrap_or(false) {}
                }
            })
            .ok();
        }
        std::fs::remove_file(&p).ok();
    }
}
