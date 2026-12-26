//! Keeps two sound clocks in step. Every sound card, and the network, runs at a slightly different
//! speed, so a buffer between them would slowly fill up or run dry. This reads from the buffer very
//! slightly faster or slower to keep it at the right level, using a high quality resampler.

use crate::engine::Frame;
use rtrb::Consumer;

/// How many input samples go into each output sample. More is cleaner, and more work.
const TAPS: usize = 64;
/// How many places between two samples the filter is worked out for
const PHASES: usize = 256;

/// An "asynchronous sample rate converter"
pub struct Asrc {
    /// The filter: see `filter_table`
    table: Vec<f32>,
    /// The last `TAPS` input samples, twice over (see `push`)
    hist: [Frame; TAPS * 2],
    head: usize,
    /// How far it has got from one input sample to the next: 0 to 1
    phase: f64,
    nominal: f64, // input samples per output sample
    out_rate: f64,
    target: f64, // wanted buffer level, in input samples
    fill: f64,   // smoothed buffer level
    trim: f64,   // slow part of the speed correction
    age: f64,    // seconds since it began
    /// The buffer has filled up to its level once, so sound is coming out
    running: bool,
    /// Times it ran dry, or had to skip
    pub dropouts: u32,
}

/// The Bessel function that a Kaiser window is made from.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut t, mut k) = (1.0, 1.0, 1.0);
    while t > 1e-12 {
        t *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += t;
        k += 1.0;
    }
    sum
}

/// Works out a resampling filter: a windowed sinc (Kaiser, beta 9), as `rows` rows of `taps` numbers.
/// Row `p` gives the sound at `p / phases` of the way from one sample to the next. `cutoff` is the highest
/// frequency let through, as a share of the incoming rate. Every row adds up to 1, so the level is kept.
pub fn filter_table(rows: usize, phases: usize, taps: usize, cutoff: f64) -> Vec<f32> {
    let mut table = vec![0.0f32; rows * taps];
    for (p, row) in table.chunks_mut(taps).enumerate() {
        let mut sum = 0.0;
        for (t, v) in row.iter_mut().enumerate() {
            let x = t as f64 - (taps / 2 - 1) as f64 - p as f64 / phases as f64;
            let a = 2.0 * std::f64::consts::PI * cutoff * x;
            let sinc = if x.abs() < 1e-9 { 1.0 } else { a.sin() / a };
            let w = (x / (taps as f64 / 2.0)).abs().min(1.0);
            let y = sinc * bessel(9.0 * (1.0 - w * w).sqrt());
            *v = y as f32;
            sum += y;
        }
        for v in row {
            *v /= sum as f32;
        }
    }
    table
}

impl Asrc {
    /// `target_ms` is how much sound to keep waiting: more copes with a rougher PC, and adds delay.
    pub fn new(in_rate: u32, out_rate: u32, target_ms: f64) -> Self {
        let nominal = in_rate as f64 / out_rate as f64;
        let cutoff = 0.46 / nominal.max(1.0);
        Asrc {
            // One row more than there are phases, because `pull` mixes each row with the one after it.
            table: filter_table(PHASES + 1, PHASES, TAPS, cutoff),
            hist: [[0.0; 2]; TAPS * 2],
            head: 0,
            phase: 0.0,
            nominal,
            out_rate: out_rate as f64,
            target: target_ms * in_rate as f64 / 1000.0,
            fill: 0.0,
            trim: 0.0,
            age: 0.0,
            running: false,
            dropouts: 0,
        }
    }

    fn push(&mut self, f: Frame) {
        // Stored twice, so the filter can always read TAPS samples in one straight run.
        self.hist[self.head] = f;
        self.hist[self.head + TAPS] = f;
        self.head = (self.head + 1) % TAPS;
    }

    /// Fill `out` from `src`. Gives silence, and returns false, while the buffer is (re)filling.
    pub fn pull(&mut self, src: &mut Consumer<Frame>, out: &mut [Frame]) -> bool {
        let slots = src.slots() as f64;
        if !self.running {
            if slots < self.target {
                out.fill([0.0; 2]);
                return false;
            }
            self.running = true;
            self.fill = slots;
        }
        let dt = out.len() as f64 / self.out_rate;
        self.fill += (slots - self.fill) * (dt / 0.5).min(1.0);

        // Far too much waiting (the PC paused, or the other end started again): skip to the right level.
        if slots > self.target * 4.0 + 4800.0 {
            let skip = (slots - self.target) as usize;
            if let Ok(c) = src.read_chunk(skip) {
                c.commit_all();
            }
            self.fill = self.target;
            self.dropouts += 1;
        }

        let err = (self.fill - self.target) / (self.nominal * self.out_rate); // seconds
        // Settle quickly at first, then correct so gently that the speed never audibly wanders.
        self.age += dt;
        let k = if self.age < 20.0 { 0.3 } else { 0.06 };
        self.trim = (self.trim + k * k / 4.0 * err * dt).clamp(-0.001, 0.001);
        let step = self.nominal * (1.0 + (k * err + self.trim).clamp(-0.002, 0.002));

        for (i, o) in out.iter_mut().enumerate() {
            while self.phase >= 1.0 {
                match src.pop() {
                    Ok(f) => self.push(f),
                    Err(_) => {
                        // Ran dry. Go silent and wait for the buffer to refill.
                        self.dropouts += 1;
                        self.running = false;
                        out[i..].fill([0.0; 2]);
                        self.hist = [[0.0; 2]; TAPS * 2];
                        self.phase = 0.0;
                        return false;
                    }
                }
                self.phase -= 1.0;
            }
            // The place needed falls between two rows of the table, so mix the two.
            let pf = self.phase * PHASES as f64;
            let p = pf as usize;
            let mix = (pf - p as f64) as f32;
            let (a, b) = (
                &self.table[p * TAPS..(p + 1) * TAPS],
                &self.table[(p + 1) * TAPS..(p + 2) * TAPS],
            );
            let h = &self.hist[self.head..self.head + TAPS];
            let (mut l, mut r) = (0.0f32, 0.0f32);
            for t in 0..TAPS {
                let c = a[t] + (b[t] - a[t]) * mix;
                l += c * h[t][0];
                r += c * h[t][1];
            }
            *o = [l, r];
            self.phase += step;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed a sine through with the source clock off by `ppm`, and return (error in dB, dropouts, final fill).
    fn run(in_rate: u32, ppm: f64, burst: usize) -> (f64, u32, f64) {
        let (mut p, mut c) = rtrb::RingBuffer::new(48000);
        let mut a = Asrc::new(in_rate, 48000, 20.0);
        let (mut made, mut t, mut out) = (0usize, 0.0f64, vec![]);
        let real = in_rate as f64 * (1.0 + ppm / 1e6);
        let hz = 1000.0;
        for _ in 0..90_000 {
            t += 0.001;
            while ((made + burst) as f64) < t * real {
                for _ in 0..burst {
                    let v = (0.5
                        * (2.0 * std::f64::consts::PI * hz * made as f64 / in_rate as f64).sin())
                        as f32;
                    p.push([v, v]).unwrap();
                    made += 1;
                }
            }
            let mut o = [[0.0; 2]; 48];
            a.pull(&mut c, &mut o);
            out.extend(o.iter().map(|f| f[0] as f64));
        }
        // Best-fit sine over short pieces at the end; what is left over is distortion and noise.
        let tail = &out[out.len() - 4800..];
        let f = hz * (1.0 + ppm / 1e6);
        let mut best = f64::MAX;
        for d in -400..=400 {
            let w = 2.0 * std::f64::consts::PI * f * (1.0 + d as f64 * 2.5e-7) / 48000.0;
            let (mut s, mut k, n) = (0.0, 0.0, tail.len() as f64);
            for (i, v) in tail.iter().enumerate() {
                s += v * (w * i as f64).sin();
                k += v * (w * i as f64).cos();
            }
            let (s, k) = (2.0 * s / n, 2.0 * k / n);
            let e: f64 = tail
                .iter()
                .enumerate()
                .map(|(i, v)| (v - s * (w * i as f64).sin() - k * (w * i as f64).cos()).powi(2))
                .sum();
            best = best.min(e / n);
        }
        (10.0 * (best / 0.125).log10(), a.dropouts, a.fill)
    }

    #[test]
    fn each_gap_is_counted_once() {
        let (mut p, mut c) = rtrb::RingBuffer::new(48000);
        let mut a = Asrc::new(48000, 48000, 20.0);
        let mut o = [[0.0; 2]; 480];
        assert!(!a.pull(&mut c, &mut o));
        assert_eq!(a.dropouts, 0, "filling at the start is not a gap");
        for gap in 1..=2 {
            for _ in 0..960 {
                p.push([0.5; 2]).unwrap();
            }
            assert!(a.pull(&mut c, &mut o));
            for _ in 0..5 {
                a.pull(&mut c, &mut o);
            }
            assert_eq!(a.dropouts, gap);
        }
    }
    #[test]
    fn follows_clock_drift_cleanly() {
        for (rate, ppm, burst) in [
            (48000, 0.0, 48),
            (48000, 100.0, 48),
            (48000, -150.0, 48),
            (48000, 50.0, 240),
            (44100, 80.0, 441),
            (96000, -30.0, 96),
        ] {
            let (db, drops, fill) = run(rate, ppm, burst);
            println!("{rate} {ppm} {burst}: {db:.0} dB, {drops} dropouts, fill {fill:.0}");
            assert_eq!(drops, 0);
            // What is left is a pitch wander of a few parts per million, not noise.
            assert!(db < -70.0, "{rate} {ppm}: {db}");
        }
    }
}
