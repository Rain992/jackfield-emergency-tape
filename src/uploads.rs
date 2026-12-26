//! Large uploads that can be broken off and carried on, using the open "tus" standard, version 1.0
//! (https://tus.io). A file goes straight to the disk as it arrives, so its size makes no difference to
//! memory, and nothing is played until all of it has arrived and been checked.

use crate::app::{App, Unit, now_ms};
use crate::auth::Who;
use crate::library::{Tape, TapeState, good_id, tidy_name};
use axum::body::Body;
use axum::http::{HeaderMap, StatusCode};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// Always left free, so a full disk can never stop the settings and the log from being saved.
pub const SPARE: u64 = 1 << 30;
/// Unfinished uploads allowed at once, for each station
const MAX_WAITING: usize = 8;
/// A half-finished upload that nobody has touched for this long is deleted.
const KEEP_MS: u64 = 48 * 3600 * 1000;
/// A connection that sends nothing for this long is given up on. The upload can be carried on later.
const SLOW: Duration = Duration::from_secs(30);

/// What is known about an upload before it has all arrived. Kept beside it on the disk, as JSON.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub ext: String,
    /// How long it will be, in bytes
    pub length: u64,
    /// Who is sending it
    pub by: String,
    /// In milliseconds since 1970
    pub started: u64,
}
/// An upload that is not finished. What has arrived is in `incoming/<id>.part`, in the station's folder.
pub struct Upload {
    pub info: Info,
    station: u32,
    /// The station's folder
    dir: PathBuf,
    /// Only one connection may add to it at a time
    busy: tokio::sync::Mutex<()>,
}
impl Upload {
    /// What has arrived so far
    fn part(&self) -> PathBuf {
        self.dir
            .join("incoming")
            .join(format!("{}.part", self.info.id))
    }
    /// Its `Info`
    fn about(&self) -> PathBuf {
        self.part().with_extension("json")
    }
    /// How many bytes have arrived. The file itself is what says so, so it is right even after a power cut.
    pub fn offset(&self) -> u64 {
        std::fs::metadata(self.part()).map_or(0, |m| m.len())
    }
    /// When something last arrived, in milliseconds since 1970
    fn touched(&self) -> u64 {
        let t = std::fs::metadata(self.part())
            .and_then(|m| m.modified())
            .ok();
        t.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(self.info.started, |d| d.as_millis() as u64)
    }
    /// Deletes it from the disk
    fn forget(&self) {
        std::fs::remove_file(self.part()).ok();
        std::fs::remove_file(self.about()).ok();
    }
}

/// Every unfinished upload, by its ID
#[derive(Default)]
pub struct Uploads(Mutex<HashMap<String, Arc<Upload>>>);
/// What to answer when something is wrong: the HTTP status, and a sentence
pub type Fail = (StatusCode, String);
fn no(c: StatusCode, t: impl Into<String>) -> Fail {
    (c, t.into())
}

/// Reads the name out of the `Upload-Metadata` header: `filename <base64>,filetype <base64>`.
fn file_name(h: &HeaderMap) -> Option<String> {
    let m = h.get("upload-metadata")?.to_str().ok()?;
    let v = m
        .split(',')
        .find_map(|p| p.trim().strip_prefix("filename "))?;
    String::from_utf8(STANDARD.decode(v.trim()).ok()?).ok()
}

impl Uploads {
    /// Picks up half-finished uploads after a restart.
    pub fn find(&self, u: &Unit) {
        let dir = &u.library.dir;
        let list = std::fs::read_dir(dir.join("incoming"));
        for f in list.into_iter().flatten().flatten() {
            let p = f.path();
            if p.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let info = std::fs::read(&p)
                .ok()
                .and_then(|b| serde_json::from_slice::<Info>(&b).ok());
            if let Some(info) =
                info.filter(|i| good_id(&i.id) && p.file_stem().is_some_and(|s| s == i.id.as_str()))
            {
                self.0.lock().unwrap().insert(
                    info.id.clone(),
                    Arc::new(Upload {
                        info,
                        station: u.id,
                        dir: dir.clone(),
                        busy: Default::default(),
                    }),
                );
            }
        }
    }
    /// One station's unfinished uploads, the oldest first
    pub fn of(&self, station: u32) -> Vec<Arc<Upload>> {
        let m = self.0.lock().unwrap();
        let mut v: Vec<_> = m
            .values()
            .filter(|u| u.station == station)
            .cloned()
            .collect();
        v.sort_by_key(|u| u.info.started);
        v
    }
    /// The upload with this ID, if it is this station's
    pub fn get(&self, station: u32, id: &str) -> Result<Arc<Upload>, Fail> {
        let m = self.0.lock().unwrap();
        m.get(id)
            .filter(|u| u.station == station)
            .cloned()
            .ok_or_else(|| no(StatusCode::NOT_FOUND, "There is no upload with that number"))
    }
    /// What is still to come for every unfinished upload.
    fn promised(&self) -> u64 {
        let all: Vec<_> = self.0.lock().unwrap().values().cloned().collect();
        all.iter()
            .map(|u| u.info.length.saturating_sub(u.offset()))
            .sum()
    }

    /// Begins an upload, if it is a file that could be played and there is room for all of it
    pub fn create(&self, u: &Unit, h: &HeaderMap, who: &Who) -> Result<Arc<Upload>, Fail> {
        let length = h
            .get("upload-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                no(
                    StatusCode::BAD_REQUEST,
                    "Upload-Length is missing, or the file is empty",
                )
            })?;
        let name = file_name(h)
            .ok_or_else(|| no(StatusCode::BAD_REQUEST, "Upload-Metadata needs a filename"))?;
        let (name, ext) =
            tidy_name(&name).map_err(|e| no(StatusCode::UNSUPPORTED_MEDIA_TYPE, e))?;
        let most = u.settings.lock().unwrap().general.max_file_gb;
        if length as f64 > most * 1e9 {
            let t = format!(
                "That file is {:.1} GB. The largest allowed is {most} GB",
                length as f64 / 1e9
            );
            return Err(no(StatusCode::PAYLOAD_TOO_LARGE, t));
        }
        if self.of(u.id).len() >= MAX_WAITING {
            let t = "This station has too many unfinished uploads. Finish or cancel some first";
            return Err(no(StatusCode::TOO_MANY_REQUESTS, t));
        }
        if u.library.count() >= crate::library::MAX_TAPES {
            return Err(no(
                StatusCode::CONFLICT,
                "This station's library is full. Delete some tapes first",
            ));
        }
        let free = crate::platform::free_space(&u.library.dir).ok_or_else(|| {
            no(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The free disk space could not be read",
            )
        })?;
        if self.promised().saturating_add(length).saturating_add(SPARE) > free {
            return Err(no(
                StatusCode::INSUFFICIENT_STORAGE,
                "There is not enough room on the disk for that file",
            ));
        }
        let up = Arc::new(Upload {
            info: Info {
                id: crate::auth::new_id(),
                name,
                ext,
                length,
                by: who.name.clone(),
                started: now_ms(),
            },
            station: u.id,
            dir: u.library.dir.clone(),
            busy: Default::default(),
        });
        let e = |e: std::io::Error| {
            no(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("The upload could not be saved: {e}"),
            )
        };
        crate::auth::write_private(&up.about(), &serde_json::to_vec(&up.info).unwrap())
            .map_err(e)?;
        std::fs::File::create_new(up.part()).map_err(e)?;
        self.0
            .lock()
            .unwrap()
            .insert(up.info.id.clone(), up.clone());
        u.log(
            "info",
            format!("Upload of \"{}\" started ({})", up.info.name, who.name),
        );
        Ok(up)
    }

    /// Adds what arrives to the file. Whatever got here before a break is kept. Returns the new length.
    pub async fn add(
        &self,
        u: &Unit,
        up: &Arc<Upload>,
        at: u64,
        mut body: Body,
    ) -> Result<u64, Fail> {
        let Ok(_one) = up.busy.try_lock() else {
            return Err(no(
                StatusCode::LOCKED,
                "Another connection is still sending this file",
            ));
        };
        let have = up.offset();
        if at != have {
            return Err(no(
                StatusCode::CONFLICT,
                format!("The next byte should be number {have}"),
            ));
        }
        let e = |e: std::io::Error| match e.kind() {
            std::io::ErrorKind::StorageFull => {
                no(StatusCode::INSUFFICIENT_STORAGE, "The disk is full")
            }
            _ => no(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("The upload could not be saved: {e}"),
            ),
        };
        let mut f = tokio::fs::OpenOptions::new()
            .append(true)
            .open(up.part())
            .await
            .map_err(e)?;
        let mut n = have;
        let r = loop {
            use hyper::body::Body as _;
            let next = std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx));
            match tokio::time::timeout(SLOW, next).await {
                Ok(None) => break Ok(()),
                Ok(Some(Ok(frame))) => {
                    let Ok(data) = frame.into_data() else {
                        continue;
                    };
                    if n + data.len() as u64 > up.info.length {
                        break Err(no(
                            StatusCode::BAD_REQUEST,
                            "More arrived than the file's length",
                        ));
                    }
                    if let Err(x) = f.write_all(&data).await {
                        break Err(e(x));
                    }
                    n += data.len() as u64;
                }
                Ok(Some(Err(_))) => {
                    break Err(no(StatusCode::BAD_REQUEST, "The connection broke off"));
                }
                Err(_) => {
                    break Err(no(
                        StatusCode::REQUEST_TIMEOUT,
                        "Nothing arrived for 30 seconds",
                    ));
                }
            }
        };
        f.flush().await.map_err(e)?;
        if n == up.info.length {
            f.sync_all().await.map_err(e)?;
        }
        drop(f);
        r?;
        if n == up.info.length {
            self.finish(u, up)?;
        }
        Ok(n)
    }
    /// All of it has arrived: moves it in with the station's tapes, to be checked
    fn finish(&self, u: &Unit, up: &Upload) -> Result<(), Fail> {
        let e = |e: String| no(StatusCode::INTERNAL_SERVER_ERROR, e);
        let i = &up.info;
        let t = Tape {
            id: i.id.clone(),
            name: i.name.clone(),
            ext: i.ext.clone(),
            bytes: i.length,
            added: now_ms(),
            by: i.by.clone(),
            state: TapeState::Checking,
            ..Default::default()
        };
        std::fs::rename(up.part(), u.library.path(&t))
            .map_err(|x| e(format!("The upload could not be moved: {x}")))?;
        self.0.lock().unwrap().remove(&i.id);
        up.forget();
        u.library.add(t).map_err(e)?;
        u.log(
            "info",
            format!("Upload of \"{}\" finished ({})", i.name, i.by),
        );
        Ok(())
    }
    /// Gives up on an upload and deletes what arrived
    pub fn cancel(&self, u: &Unit, up: &Upload) -> Result<(), Fail> {
        let Ok(_one) = up.busy.try_lock() else {
            return Err(no(
                StatusCode::LOCKED,
                "It is still being sent. Stop that first",
            ));
        };
        self.0.lock().unwrap().remove(&up.info.id);
        up.forget();
        u.log(
            "info",
            format!("Upload of \"{}\" was cancelled", up.info.name),
        );
        Ok(())
    }
    /// The station is gone, and its folder with it
    pub fn forget_station(&self, id: u32) {
        self.0.lock().unwrap().retain(|_, u| u.station != id);
    }
    /// Deletes uploads that were given up on.
    pub fn clear_old(&self, app: &Arc<App>) {
        for u in app.units() {
            for up in self.of(u.id) {
                if now_ms().saturating_sub(up.touched()) > KEEP_MS {
                    self.cancel(&u, &up).ok();
                }
            }
        }
    }
}
