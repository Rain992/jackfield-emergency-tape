//! Checks an uploaded file from start to end before it may be played: that all of it can be read, how
//! long it is, how loud it is (EBU R128), and whether there is a silence in it.
//!
//! This runs as a separate program (`--check <file>`), so a file made to crash the reader can only
//! crash the check, never the stations that are playing.

use crate::decode::Decoder;
use crate::engine::RATE;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What the check found out. Kept with the tape in library.json, and given out by the API.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub kind: String,
    pub rate: u32,
    pub channels: usize,
    pub seconds: f64,
    /// Loudness of the whole file, in LUFS. None if it is silent.
    pub lufs: Option<f64>,
    /// The highest peak, in dBTP
    pub peak: Option<f64>,
    /// The longest silence: how long, and where it starts
    pub silence_seconds: f64,
    pub silence_at: f64,
    pub damaged: u32,
    pub sha256: String,
    /// Where the sound really begins, in seconds
    pub start_at: f64,
    /// Where the next track may start over the end of this one. None if it was checked by a version
    /// that did not look for it.
    pub mix_at: Option<f64>,
    /// From the file's own tags
    pub artist: String,
    pub title: String,
}

/// The longest one track may run on under the next, in seconds
pub const MOST_OVERLAP: f64 = 10.0;

/// Finds where a track begins and where it has faded far enough for the next to start. `levels` is the
/// level of every tenth of a second, in dB.
fn mix_points(levels: &[f32], lufs: Option<f64>, seconds: f64) -> (f64, f64) {
    let Some(lufs) = lufs else {
        return (0.0, seconds); // silent from start to end
    };
    let at = |i: usize| i as f64 / 10.0;
    // The first tenth of a second above -50 dB, and the last one within 14 dB of how loud the track is.
    let start = levels.iter().position(|v| *v > -50.0).map_or(0.0, at);
    let loud = levels.iter().rposition(|v| *v as f64 > lufs - 14.0);
    let mix = loud.map_or(seconds, |i| at(i + 1));
    let mix = mix.max(seconds - MOST_OVERLAP).max(seconds / 2.0);
    (start.min(seconds / 2.0), mix.min(seconds))
}

/// Quieter than this counts as silence.
const QUIET: f32 = 0.001; // -60 dBFS

/// The file's fingerprint, read a piece at a time so its size does not matter
pub fn sha256(path: &Path) -> std::io::Result<String> {
    let mut sha = ring::digest::Context::new(&ring::digest::SHA256);
    let mut f = std::fs::File::open(path)?;
    let mut b = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut b)? {
            0 => break,
            n => sha.update(&b[..n]),
        }
    }
    let d = sha.finish();
    Ok(d.as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

/// Reads the whole file and measures it. `progress` is told how many seconds have been done.
pub fn measure(path: &Path, mut progress: impl FnMut(f64)) -> Result<Report, String> {
    let sha = sha256(path).map_err(|e| e.to_string())?;
    progress(0.0);

    let mut d = Decoder::open(path)?;
    use ebur128::{EbuR128, Mode};
    let mut r128 = EbuR128::new(2, RATE, Mode::I | Mode::TRUE_PEAK | Mode::HISTOGRAM)
        .map_err(|e| e.to_string())?;
    let mut v = Vec::with_capacity(48000);
    // Frames so far, how long it has been quiet, and the longest quiet: (how long, where it began)
    let (mut n, mut quiet, mut longest) = (0u64, 0u64, (0u64, 0u64));
    // The level of every tenth of a second, for `mix_points`
    let (mut levels, mut power) = (vec![], 0.0f64);
    while d.read(&mut v)? {
        r128.add_frames_f32(v.as_flattened())
            .map_err(|e| e.to_string())?;
        for f in &v {
            n += 1;
            power += (f[0] * f[0] + f[1] * f[1]) as f64;
            if n % (RATE as u64 / 10) == 0 {
                levels.push((10.0 * (power / (RATE as f64 / 10.0)).log10()) as f32);
                power = 0.0;
            }
            if f[0].abs().max(f[1].abs()) < QUIET {
                quiet += 1;
                if quiet > longest.0 {
                    longest = (quiet, n - quiet);
                }
            } else {
                quiet = 0;
            }
        }
        v.clear();
        progress(n as f64 / RATE as f64);
    }
    if n < RATE as u64 / 2 {
        return Err("it is less than half a second long".into());
    }
    let round = |x: f64, by: f64| (x * by).round() / by;
    let real = |x: f64| x.is_finite().then(|| round(x, 10.0));
    let peak = r128
        .true_peak(0)
        .unwrap_or(0.0)
        .max(r128.true_peak(1).unwrap_or(0.0));
    let lufs = r128.loudness_global().ok().and_then(real);
    let seconds = round(n as f64 / RATE as f64, 1000.0);
    let (start_at, mix_at) = mix_points(&levels, lufs, seconds);
    let (artist, title) = d.tags();
    Ok(Report {
        kind: d.kind.clone(),
        rate: d.rate,
        channels: d.channels,
        seconds,
        lufs,
        start_at,
        mix_at: Some(mix_at),
        artist,
        title,
        peak: real(20.0 * peak.log10()),
        silence_seconds: round(longest.0 as f64 / RATE as f64, 10.0),
        silence_at: round(longest.1 as f64 / RATE as f64, 10.0),
        damaged: d.damaged,
        sha256: sha,
    })
}

/// The separate program. Speaks in lines: `at <seconds>` now and then, and one `ok` or `bad` at the end.
pub fn child(path: &Path) {
    let mut last = Instant::now();
    let r = measure(path, |at| {
        if last.elapsed() > Duration::from_millis(500) {
            last = Instant::now();
            println!("at {at:.0}");
        }
    });
    match r {
        Ok(r) => println!("ok {}", serde_json::to_string(&r).unwrap()),
        Err(e) => println!("bad {e}"),
    }
}

/// Starts the separate program and waits for its answer.
pub fn run(path: &Path, mut progress: impl FnMut(f64)) -> Result<Report, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut c = crate::platform::background(&exe);
    c.arg("--check")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = c
        .spawn()
        .map_err(|e| format!("the check could not start: {e}"))?;
    let out = child.stdout.take().expect("piped");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for l in std::io::BufReader::new(out.take(1 << 20)).lines() {
            if l.is_err() || tx.send(l.unwrap()).is_err() {
                break;
            }
        }
    });
    let r = loop {
        // It speaks twice a second, so a minute of nothing means it is stuck.
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(l) => {
                if let Some(t) = l.strip_prefix("at ") {
                    progress(t.parse().unwrap_or(0.0));
                } else if let Some(t) = l.strip_prefix("ok ") {
                    break serde_json::from_str(t).map_err(|e| e.to_string());
                } else if let Some(t) = l.strip_prefix("bad ") {
                    break Err(t.to_string());
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break Err("checking it took too long".into()),
            Err(_) => break Err("it crashed the check, so it is not safe to play".into()),
        }
    };
    child.kill().ok();
    child.wait().ok();
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::{temp, tone, wav};

    #[test]
    fn loudness_length_and_silence() {
        let p = temp("measure.wav");
        // EBU Tech 3341: a stereo 1 kHz tone at -23 dBFS measures -23 LUFS.
        let g = 2.0 * 10f32.powf(-23.0 / 20.0);
        wav(&p, 48000, 48000 * 20, |i| {
            let on = !(48000 * 5..48000 * 9).contains(&i);
            [if on { g * tone(1000.0, 48000, i) } else { 0.0 }; 2]
        });
        let r = measure(&p, |_| {}).unwrap();
        std::fs::remove_file(&p).ok();
        assert_eq!(r.seconds, 20.0);
        assert!((r.lufs.unwrap() + 23.0).abs() < 0.2, "{:?}", r.lufs);
        assert!((r.peak.unwrap() + 23.0).abs() < 0.3, "{:?}", r.peak);
        assert_eq!((r.silence_seconds, r.silence_at), (4.0, 5.0));
        assert_eq!((r.rate, r.channels, r.sha256.len()), (48000, 2, 64));
        assert_eq!((r.start_at, r.mix_at), (0.0, Some(20.0)), "no fade");
    }
    #[test]
    fn the_mix_point_is_where_a_track_has_faded() {
        // 2 s of nothing, 60 s at full level, then a fade of 3 dB a second.
        let v: Vec<f32> = (0..800)
            .map(|i| match i {
                0..20 => -90.0,
                20..620 => -15.0,
                i => -15.0 - (i - 620) as f32 * 0.3,
            })
            .collect();
        let (start, mix) = mix_points(&v, Some(-15.0), 80.0);
        assert_eq!(start, 2.0);
        assert_eq!(mix, 70.0, "never more than ten seconds of overlap");
        let (_, mix) = mix_points(&v[..700], Some(-15.0), 70.0);
        assert!((66.0..67.5).contains(&mix), "{mix}");
        assert_eq!(mix_points(&[-90.0; 50], None, 5.0), (0.0, 5.0));
        let (_, mix) = mix_points(&v[..40], Some(-15.0), 4.0);
        assert_eq!(mix, 4.0, "a cold ending has no overlap");
    }
}
