//! One station's tapes and its playlist. Every station has its own folder, and nothing here can reach
//! another station's. Files are kept under names made up by the program, never the name they came with.

use crate::app::{App, now_ms};
use crate::check::Report;
use crate::decode::TYPES;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// For each station
pub const MAX_TAPES: usize = 1000;
pub const MAX_PLAYLIST: usize = 1000;

/// Whether a tape may be played
#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TapeState {
    /// Waiting for its check, or having it now
    #[default]
    Checking,
    /// It passed, so it can go on the playlist
    Ready,
    /// It failed: `Tape::error` says why
    Bad,
}
/// One uploaded file, and everything known about it
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Tape {
    /// 16 letters and numbers made up by the program (`auth::new_id`), and the name of the file on the disk
    pub id: String,
    /// The name people see: the uploaded file's own, until someone changes it
    pub name: String,
    #[serde(rename = "type")]
    pub ext: String,
    pub bytes: u64,
    /// In milliseconds since 1970
    pub added: u64,
    /// The name of the key it was uploaded with
    pub by: String,
    pub state: TapeState,
    pub error: String,
    /// Renamed by a person, so its name is better than the tags inside the file
    pub renamed: bool,
    /// What the check found out
    #[serde(flatten)]
    pub report: Report,
}

/// What is in library.json
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Data {
    schema_version: u32,
    tapes: Vec<Tape>,
    /// The IDs of tapes, in order. The same one may be there more than once.
    playlist: Vec<String>,
    jingles: Vec<String>,
}
impl Tape {
    /// The artist and title to tell others: from the file's tags, or else from a name such as
    /// "Artist - Title".
    pub fn song(&self) -> (String, String) {
        let r = &self.report;
        if !self.renamed && !r.title.is_empty() {
            return (r.artist.clone(), r.title.clone());
        }
        match self.name.split_once(" - ") {
            Some((a, t)) if !a.trim().is_empty() && !t.trim().is_empty() => {
                (a.trim().into(), t.trim().into())
            }
            _ => (String::new(), self.name.clone()),
        }
    }
}

/// One station's tapes and lists
pub struct Library {
    /// This station's folder
    pub dir: PathBuf,
    data: Mutex<Data>,
    /// The tape being checked now, and how far it has got in seconds
    pub checking: Mutex<Option<(String, f64)>>,
    /// Goes up with every change, so pages know when to look again
    pub version: AtomicU64,
    /// When the logo was added, or 0 if there is none
    pub logo: AtomicU64,
}

/// The name of the logo in the station's folder
pub const LOGO: &str = "logo.png";
/// The page makes every logo into a small PNG before it sends it.
pub const MAX_LOGO: usize = 512 * 1024;

/// Is this a small PNG? Only looks at the outside of the file. The player never draws it: browsers do, and
/// they only ever get it as a PNG.
fn good_logo(b: &[u8]) -> Result<(), String> {
    let side = |at: usize| {
        b.get(at..at + 4)
            .map_or(0, |x| u32::from_be_bytes(x.try_into().unwrap()))
    };
    if !b.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") || !b.ends_with(b"IEND\xaeB`\x82") {
        return Err("A logo has to be a PNG picture".into());
    }
    if !(1..=1024).contains(&side(16)) || !(1..=1024).contains(&side(20)) || b.len() > MAX_LOGO {
        return Err("That logo is too big. The most is 1024 by 1024 dots and 512 kB".into());
    }
    Ok(())
}

/// Is this an ID that the program could have made? Checked before it is ever part of a file's name.
pub fn good_id(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
/// The name to show, and the file type. Only ever used as text, never as a place on the disk.
pub fn tidy_name(name: &str) -> Result<(String, String), String> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or("");
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let ext = ext.to_ascii_lowercase();
    if !TYPES.contains(&ext.as_str()) {
        return Err(format!(
            "That type of file cannot be used. Use one of: {}",
            TYPES.join(", ")
        ));
    }
    let stem: String = stem.chars().filter(|c| !c.is_control()).take(120).collect();
    let stem = stem.trim();
    let stem = if stem.is_empty() { "No name" } else { stem };
    Ok((stem.into(), ext))
}

impl Library {
    /// Reads a station's folder, and puts right whatever a power cut or a person may have done to it. Also
    /// returns what there is to say about that, for the event log.
    pub fn open(dir: PathBuf) -> (Self, Vec<String>) {
        let mut news = vec![];
        fs::create_dir_all(dir.join("incoming")).ok();
        let file = dir.join("library.json");
        let read = |p: &Path| -> Option<Data> { serde_json::from_slice(&fs::read(p).ok()?).ok() };
        let mut data = read(&file)
            .or_else(|| read(&file.with_extension("json.bak")))
            .unwrap_or_default();
        data.tapes
            .retain(|t| good_id(&t.id) && TYPES.contains(&t.ext.as_str()));
        data.tapes.retain(|t| {
            let here = dir.join(format!("{}.{}", t.id, t.ext)).exists();
            if !here {
                news.push(format!(
                    "The file of \"{}\" is missing, so it was taken off the list",
                    t.name
                ));
            }
            here
        });
        // The other way round: a power cut can leave a finished upload that is not on the list yet. Take it in.
        for f in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = f.path();
            let part =
                |x: Option<&std::ffi::OsStr>| x.and_then(|x| x.to_str()).unwrap_or("").to_string();
            let (id, ext) = (part(p.file_stem()), part(p.extension()));
            if good_id(&id)
                && TYPES.contains(&ext.as_str())
                && !data.tapes.iter().any(|t| t.id == id)
            {
                news.push(format!(
                    "Found an upload that was not on the list: {id}.{ext}"
                ));
                data.tapes.push(Tape {
                    name: format!("Recovered {id}"),
                    bytes: f.metadata().map_or(0, |m| m.len()),
                    added: now_ms(),
                    id,
                    ext,
                    ..Default::default()
                });
            }
        }
        let ids: Vec<String> = data.tapes.iter().map(|t| t.id.clone()).collect();
        data.playlist.retain(|i| ids.contains(i));
        data.jingles.retain(|i| ids.contains(i));
        let logo = fs::metadata(dir.join(LOGO)).and_then(|m| m.modified()).ok();
        let logo = logo.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        let l = Library {
            dir,
            data: Mutex::new(data),
            checking: Default::default(),
            version: AtomicU64::new(1),
            logo: AtomicU64::new(logo.map_or(0, |t| t.as_millis() as u64)),
        };
        (l, news)
    }

    /// Makes a change and saves it. If it cannot be saved, nothing changes.
    fn change<T>(&self, f: impl FnOnce(&mut Data) -> Result<T, String>) -> Result<T, String> {
        let mut d = self.data.lock().unwrap();
        let mut new = d.clone();
        let r = f(&mut new)?;
        new.schema_version = 1;
        let file = self.dir.join("library.json");
        if file.exists() {
            fs::copy(&file, file.with_extension("json.bak")).ok();
        }
        crate::auth::write_private(&file, &serde_json::to_vec_pretty(&new).unwrap())
            .map_err(|e| format!("Could not save the list of tapes: {e}"))?;
        *d = new;
        self.version.fetch_add(1, Relaxed);
        Ok(r)
    }

    /// For the secondary: what can be played, and the lists.
    pub fn export(&self) -> (Vec<Tape>, Vec<String>, Vec<String>) {
        let d = self.data.lock().unwrap();
        let t = d.tapes.iter().filter(|t| t.state == TapeState::Ready);
        (t.cloned().collect(), d.playlist.clone(), d.jingles.clone())
    }
    /// Is this very tape here already?
    pub fn has(&self, t: &Tape) -> bool {
        let same = |x: &Tape| x.report.sha256 == t.report.sha256 && x.ext == t.ext;
        self.get(&t.id).is_some_and(|x| same(&x)) && self.path(t).exists()
    }
    /// On the secondary: has exactly what the primary has. The files are here already. Returns whether
    /// anything changed. The first time, tapes that were only on this PC are put aside, not deleted.
    pub fn adopt(
        &self,
        tapes: Vec<Tape>,
        playlist: Vec<String>,
        jingles: Vec<String>,
        first: bool,
    ) -> Result<bool, String> {
        let safe = |t: &Tape| good_id(&t.id) && TYPES.contains(&t.ext.as_str());
        let tapes: Vec<Tape> = tapes
            .into_iter()
            .filter(|t| safe(t) && t.state == TapeState::Ready && self.path(t).exists())
            .collect();
        let known = |l: Vec<String>| -> Vec<String> {
            l.into_iter()
                .filter(|i| tapes.iter().any(|t| t.id == *i))
                .collect()
        };
        let (playlist, jingles) = (known(playlist), known(jingles));
        let old = self.data.lock().unwrap().clone();
        if old.tapes == tapes && old.playlist == playlist && old.jingles == jingles {
            return Ok(false);
        }
        let gone: Vec<Tape> = old
            .tapes
            .into_iter()
            .filter(|o| tapes.iter().all(|t| t.id != o.id))
            .collect();
        self.change(|d| {
            d.tapes = tapes;
            d.playlist = playlist;
            d.jingles = jingles;
            Ok(())
        })?;
        let aside = crate::dir()
            .join("removed")
            .join(format!("{}-before-pairing", now_ms()));
        for t in gone {
            let p = self.path(&t);
            if first {
                fs::create_dir_all(&aside).ok();
                fs::rename(&p, aside.join(format!("{}.{}", t.id, t.ext))).ok();
            } else {
                fs::remove_file(&p).ok();
            }
        }
        Ok(true)
    }
    /// Only written if it is a different picture.
    pub fn keep_logo(&self, png: &[u8]) -> Result<(), String> {
        if fs::read(self.dir.join(LOGO)).is_ok_and(|b| b == png) {
            return Ok(());
        }
        self.set_logo(png)
    }
    /// Saves a new logo
    pub fn set_logo(&self, png: &[u8]) -> Result<(), String> {
        good_logo(png)?;
        crate::auth::write_private(&self.dir.join(LOGO), png)
            .map_err(|e| format!("The logo could not be saved: {e}"))?;
        self.logo.store(now_ms(), Relaxed);
        Ok(())
    }
    pub fn remove_logo(&self) -> Result<(), String> {
        match fs::remove_file(self.dir.join(LOGO)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("The logo could not be deleted: {e}"))
            }
            _ => {
                self.logo.store(0, Relaxed);
                Ok(())
            }
        }
    }

    /// Where a tape's file is
    pub fn path(&self, t: &Tape) -> PathBuf {
        self.dir.join(format!("{}.{}", t.id, t.ext))
    }
    /// A copy of every tape. `get`, `count` and `playlist_size` are lighter, when they are enough.
    pub fn tapes(&self) -> Vec<Tape> {
        self.data.lock().unwrap().tapes.clone()
    }
    /// The first tape that `is` says yes to. Only that one is copied.
    fn find(&self, is: impl Fn(&Tape) -> bool) -> Option<Tape> {
        let d = self.data.lock().unwrap();
        d.tapes.iter().find(|t| is(t)).cloned()
    }
    /// The tape with this ID
    pub fn get(&self, id: &str) -> Option<Tape> {
        self.find(|t| t.id == id)
    }
    /// How many tapes there are, whether or not they can be played.
    pub fn count(&self) -> usize {
        self.data.lock().unwrap().tapes.len()
    }
    /// The playlist as IDs
    pub fn playlist(&self) -> Vec<String> {
        self.data.lock().unwrap().playlist.clone()
    }
    pub fn jingles(&self) -> Vec<String> {
        self.data.lock().unwrap().jingles.clone()
    }
    /// The jingles, with everything that is known about each one.
    pub fn playable_jingles(&self) -> Vec<Tape> {
        let d = self.data.lock().unwrap();
        Self::known(&d, &d.jingles).cloned().collect()
    }
    /// The playlist, with everything that is known about each tape. Only checked tapes can be on it.
    pub fn playable(&self) -> Vec<Tape> {
        let d = self.data.lock().unwrap();
        Self::known(&d, &d.playlist).cloned().collect()
    }
    /// How many tapes are on the playlist, and how long it is in seconds. The status is worked out ten
    /// times a second for every open page, so this copies nothing.
    pub fn playlist_size(&self) -> (usize, f64) {
        let d = self.data.lock().unwrap();
        Self::known(&d, &d.playlist).fold((0, 0.0), |(n, s), t| (n + 1, s + t.report.seconds))
    }
    /// The tapes that a list of IDs stands for, in the same order.
    fn known<'a>(d: &'a Data, list: &'a [String]) -> impl Iterator<Item = &'a Tape> {
        let by_id: HashMap<&str, &Tape> = d.tapes.iter().map(|t| (t.id.as_str(), t)).collect();
        list.iter()
            .filter_map(move |i| by_id.get(i.as_str()).copied())
    }
    /// Changes the playlist. Every tape on it must have passed its check.
    pub fn set_playlist(&self, list: Vec<String>) -> Result<(), String> {
        self.set_list(list, |d, l| d.playlist = l)
    }
    pub fn set_jingles(&self, list: Vec<String>) -> Result<(), String> {
        self.set_list(list, |d, l| d.jingles = l)
    }
    /// Checks a new list, and has `put` put it in its place
    fn set_list(
        &self,
        list: Vec<String>,
        put: impl FnOnce(&mut Data, Vec<String>),
    ) -> Result<(), String> {
        if list.len() > MAX_PLAYLIST {
            return Err(format!("A playlist can hold {MAX_PLAYLIST} tapes"));
        }
        self.change(|d| {
            for i in &list {
                match d.tapes.iter().find(|t| t.id == *i) {
                    None => {
                        return Err("One of those tapes is not in this station's library".into());
                    }
                    Some(t) if t.state != TapeState::Ready => {
                        return Err(format!("\"{}\" has not passed its check", t.name));
                    }
                    _ => {}
                }
            }
            put(d, list);
            Ok(())
        })
    }
    /// Puts a new upload on the list, to be checked
    pub fn add(&self, t: Tape) -> Result<(), String> {
        self.change(|d| {
            d.tapes.push(t);
            Ok(())
        })
    }
    /// Changes the name that people see
    pub fn rename(&self, id: &str, name: &str) -> Result<(), String> {
        let name: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
        if name.trim().is_empty() {
            return Err("A tape needs a name".into());
        }
        self.change(|d| {
            let t = d.tapes.iter_mut().find(|t| t.id == id);
            let t = t.ok_or("There is no tape with that number")?;
            t.name = name.trim().into();
            t.renamed = true;
            Ok(())
        })
    }
    /// Deletes a tape and its file, unless it is in use
    pub fn remove(&self, id: &str) -> Result<Tape, String> {
        let t = self.change(|d| {
            if d.playlist.iter().any(|i| i == id) {
                return Err("That tape is on the playlist. Remove it from there first".into());
            }
            if d.jingles.iter().any(|i| i == id) {
                return Err("That is one of the jingles. Remove it from there first".into());
            }
            let i = d.tapes.iter().position(|t| t.id == id);
            Ok(d.tapes
                .remove(i.ok_or("There is no tape with that number")?))
        })?;
        fs::remove_file(self.path(&t))
            .map_err(|e| format!("The file could not be deleted: {e}"))?;
        Ok(t)
    }
    /// Tries a tape that failed its check once more.
    pub fn recheck(&self, id: &str) -> Result<(), String> {
        self.change(|d| {
            let t = d.tapes.iter_mut().find(|t| t.id == id);
            let t = t.ok_or("There is no tape with that number")?;
            if t.state == TapeState::Bad {
                t.state = TapeState::Checking;
            }
            Ok(())
        })
    }
    /// Fills in the mix points of a tape that an older version checked. Nothing else about it changes, so
    /// it can stay on the playlist.
    fn measured(&self, id: &str, r: Result<Report, String>) {
        self.change(|d| {
            if let Some(t) = d.tapes.iter_mut().find(|t| t.id == id) {
                match r {
                    Ok(r) => t.report = r,
                    Err(_) => t.report.mix_at = Some(t.report.seconds),
                }
            }
            Ok(())
        })
        .ok();
    }
    /// Notes what the check said. Returns true if it went straight on to an empty playlist.
    fn checked(&self, id: &str, r: Result<Report, String>) -> Result<bool, String> {
        self.change(|d| {
            let Some(t) = d.tapes.iter_mut().find(|t| t.id == id) else {
                return Ok(false); // deleted in the meantime
            };
            match r {
                Ok(r) => {
                    t.state = TapeState::Ready;
                    t.error = String::new();
                    t.report = r;
                    let first = d.playlist.is_empty();
                    if first {
                        d.playlist.push(id.into());
                    }
                    Ok(first)
                }
                Err(e) => {
                    t.state = TapeState::Bad;
                    t.error = e;
                    Ok(false)
                }
            }
        })
    }
}

/// Checks new uploads, one at a time, for every station. Runs for ever on its own thread.
pub fn checker(app: Arc<App>) {
    loop {
        let mut any = false;
        for u in app.units() {
            let l = &u.library;
            let Some(t) = l.find(|t| t.state == TapeState::Checking) else {
                // Nothing new. With overlapping on, a tape from before version 0.4 still needs its mix points.
                let old = |t: &Tape| t.state == TapeState::Ready && t.report.mix_at.is_none();
                if u.cfg().is_some_and(|c| c.play.overlap)
                    && let Some(t) = l.find(old)
                {
                    any = true;
                    l.measured(&t.id, crate::check::run(&l.path(&t), |_| {}));
                }
                continue;
            };
            any = true;
            *l.checking.lock().unwrap() = Some((t.id.clone(), 0.0));
            let r = crate::check::run(&l.path(&t), |at| {
                *l.checking.lock().unwrap() = Some((t.id.clone(), at));
            });
            // What to say about it: a fault, or that it passed and anything odd that was noticed
            let text = match &r {
                Err(e) => Err(format!("\"{}\" cannot be used: {e}", t.name)),
                Ok(r) => Ok((
                    format!("\"{}\" passed its check", t.name),
                    [
                        (r.silence_seconds >= 5.0)
                            .then(|| format!("{:.0} seconds of silence", r.silence_seconds)),
                        (r.damaged > 0).then(|| format!("{} damaged pieces", r.damaged)),
                    ],
                )),
            };
            let on = l.checked(&t.id, r);
            *l.checking.lock().unwrap() = None;
            l.version.fetch_add(1, Relaxed);
            match text {
                Err(e) => u.log("problem", e),
                Ok((t, warn)) => {
                    let warn: Vec<String> = warn.into_iter().flatten().collect();
                    let first = matches!(on, Ok(true));
                    let first = if first {
                        " and is now the playlist"
                    } else {
                        ""
                    };
                    if warn.is_empty() {
                        u.log("info", t + first);
                    } else {
                        u.log(
                            "warning",
                            format!("{t}{first}, but it has {}", warn.join(" and ")),
                        );
                    }
                }
            }
            if let Err(e) = on {
                u.log("problem", e);
                std::thread::sleep(Duration::from_secs(10));
            }
            u.job(crate::player::Job::Changed);
        }
        if !any {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

/// How long a removed station's tapes are kept, in case it was a mistake: a week
const KEEP_MS: u64 = 7 * 86_400_000;
/// Moves a removed station's folder into `removed`. The time in its new name is what `clear_old` goes by.
pub fn put_aside(dir: &Path, id: u32) {
    let to = crate::dir().join("removed");
    fs::create_dir_all(&to).ok();
    fs::rename(dir, to.join(format!("{}-station-{id}", now_ms()))).ok();
}
/// Deletes what has been in `removed` for more than a week
pub fn clear_old() {
    for f in fs::read_dir(crate::dir().join("removed"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let n = f.file_name();
        let when = n
            .to_str()
            .and_then(|n| n.split('-').next())
            .and_then(|n| n.parse::<u64>().ok());
        if when.is_some_and(|w| now_ms().saturating_sub(w) > KEEP_MS) {
            fs::remove_dir_all(f.path()).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_only_ever_text() {
        let ok = |n: &str| tidy_name(n).unwrap();
        assert_eq!(ok("My Tape.WAV"), ("My Tape".into(), "wav".into()));
        assert_eq!(ok("../../etc/x.mp3").0, "x");
        assert_eq!(ok("C:\\Windows\\a.b.flac").0, "a.b");
        assert_eq!(ok("a\r\nb.mp3").0, "ab");
        assert_eq!(ok(".mp3").0, "No name");
        for bad in ["", "x", "x.exe", "x.mp3.exe", "x.html", "mp3"] {
            assert!(tidy_name(bad).is_err(), "{bad}");
        }
        assert!(
            good_id("0123456789abcdef")
                && !good_id("../3456789abcdef")
                && !good_id("0123456789ABCDEF")
        );
    }
    #[test]
    fn artist_and_title() {
        let mut t = Tape {
            name: "03 track".into(),
            ..Default::default()
        };
        let is = |t: &Tape, a: &str, b: &str| assert_eq!(t.song(), (a.into(), b.into()));
        is(&t, "", "03 track");
        t.name = "Somebody - A Song - Live".into();
        is(&t, "Somebody", "A Song - Live");
        t.report.title = "From the tag".into();
        is(&t, "", "From the tag");
        t.renamed = true;
        is(&t, "Somebody", "A Song - Live");
    }
    #[test]
    fn a_logo_is_a_small_png_and_is_remembered() {
        let dir = crate::decode::tests::temp("logo");
        fs::remove_dir_all(&dir).ok();
        let (l, _) = Library::open(dir.clone());
        let png = |w: u32, h: u32| {
            let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
            b.extend(w.to_be_bytes());
            b.extend(h.to_be_bytes());
            b.extend(b"IEND\xaeB`\x82");
            b
        };
        for bad in [
            vec![],
            b"<svg onload=alert(1)>".to_vec(),
            png(0, 9),
            png(9, 1025),
            png(9, 9)[..20].to_vec(),
        ] {
            assert!(l.set_logo(&bad).is_err());
        }
        assert_eq!(l.logo.load(Relaxed), 0);
        l.set_logo(&png(320, 320)).unwrap();
        assert_ne!(l.logo.load(Relaxed), 0);
        let (l, news) = Library::open(dir.clone());
        assert!(l.logo.load(Relaxed) != 0 && news.is_empty(), "{news:?}");
        l.remove_logo().unwrap();
        l.remove_logo().unwrap();
        assert_eq!(Library::open(dir.clone()).0.logo.load(Relaxed), 0);
        fs::remove_dir_all(dir).ok();
    }
    #[test]
    fn playlist_rules_and_recovery() {
        let dir = crate::decode::tests::temp("lib");
        fs::remove_dir_all(&dir).ok();
        let (l, _) = Library::open(dir.clone());
        for i in ["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb"] {
            fs::write(dir.join(format!("{i}.wav")), "x").unwrap();
            l.add(Tape {
                id: i.into(),
                name: i.into(),
                ext: "wav".into(),
                ..Default::default()
            })
            .unwrap();
        }
        let (a, b) = ("a".repeat(16), "b".repeat(16));
        assert!(l.set_playlist(vec![a.clone()]).is_err(), "not checked yet");
        assert!(
            l.checked(&a, Ok(Report::default())).unwrap(),
            "fills an empty playlist"
        );
        assert!(
            !l.checked(&b, Ok(Report::default())).unwrap(),
            "but never adds to one"
        );
        assert!(l.remove(&a).is_err(), "in use");
        l.set_playlist(vec![b.clone(), b.clone()]).unwrap();
        l.set_jingles(vec![a.clone()]).unwrap();
        assert!(l.remove(&a).is_err(), "still a jingle");
        l.set_jingles(vec![]).unwrap();
        l.remove(&a).unwrap();
        assert!(!dir.join(format!("{a}.wav")).exists());
        fs::write(dir.join("cccccccccccccccc.mp3"), "x").unwrap();
        fs::write(dir.join("library.json"), "{ broken").unwrap();
        let (l, news) = Library::open(dir.clone());
        assert_eq!(news.len(), 2, "{news:?}");
        assert_eq!(
            l.count(),
            2,
            "the copy is used, and the lost upload is found"
        );
        fs::remove_dir_all(dir).ok();
    }
}
