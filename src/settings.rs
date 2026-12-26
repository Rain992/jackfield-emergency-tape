//! Settings, saved as JSON. A new install starts with nothing station-specific filled in.
//!
//! These structs are the file `settings.json`, and also what `/api/v1/settings` gives and takes, so changing
//! a name here changes both. Anything missing from the file gets its usual value (`serde(default)`), which
//! is what lets an older file be read. To add a setting: a field here, its usual value in `Default`, a limit
//! in `check` if it has one, and whether a secondary should copy it in `take_shared`.
use crate::proto::Encoding;
use serde::{Deserialize, Serialize};
use std::{fs, net::Ipv4Addr, path::PathBuf};

/// Goes up when an older version of the program could no longer read the file
pub const SCHEMA: u32 = 2;
pub const MAX_STATIONS: usize = 16;

/// Everything that can be set
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub schema_version: u32,
    pub general: General,
    pub access: Access,
    pub network: Network,
    pub pair: PairSettings,
    /// Every station this program plays for. Always at least one.
    pub stations: Vec<Station>,
}
/// One complete tape machine: its own tapes, playlist, buttons and output.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Station {
    /// Never changes, so whatever controls it always talks to the right one
    pub id: u32,
    pub name: String,
    pub play: Play,
    pub output: Output,
    /// Other equipment that is told what is playing, and about problems
    pub messages: Vec<Message>,
}
impl Station {
    /// Its name, or "Station 2" if it has none
    pub fn title(&self) -> String {
        if self.name.trim().is_empty() {
            format!("Station {}", self.id)
        } else {
            self.name.trim().to_string()
        }
    }
}
impl Default for Station {
    fn default() -> Self {
        Station {
            id: 1,
            name: String::new(),
            play: Default::default(),
            output: Default::default(),
            messages: vec![],
        }
    }
}
/// Where Start plays from after a Stop
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum StartFrom {
    /// The top of the playlist
    #[default]
    Top,
    /// Where it was stopped
    Here,
}
/// How a station plays
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Play {
    /// Start by itself when the program starts, so the tape is always running. Off = wait for Start,
    /// from the page or the API (the owner's choice, 23 December 2026)
    pub auto_start: bool,
    pub repeat: bool,
    pub shuffle: bool,
    pub start_from: StartFrom,
    /// How long Stop takes to fade out
    pub fade_seconds: f64,
    /// Bring every tape to the same loudness (EBU R128)
    pub normalise: bool,
    pub target_lufs: f64,
    /// Alarm after this many seconds of silence while playing. 0 = never
    pub silence_seconds: u32,
    /// Start each track while the end of the one before is still fading away
    pub overlap: bool,
    /// Play a jingle after this many tracks. 0 = never
    pub jingle_every: u32,
}
impl Default for Play {
    fn default() -> Self {
        Play {
            auto_start: false,
            repeat: true,
            shuffle: false,
            start_from: StartFrom::Top,
            fade_seconds: 1.0,
            normalise: true,
            target_lufs: -23.0,
            silence_seconds: 10,
            overlap: false,
            jingle_every: 0,
        }
    }
}
/// Which of two copies this is
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    #[default]
    Alone,
    Primary,
    Secondary,
}
/// When the primary has the tape back
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum HandBack {
    /// When everything has stopped, or when someone asks
    #[default]
    Stopped,
    Asked,
}
/// Primary and secondary. The secret half is not in here: see pair.rs.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct PairSettings {
    pub role: Role,
    /// On the secondary: where the primary is
    pub address: String,
    /// Seconds without the other copy before taking over from it
    pub take_over_after: f64,
    pub hand_back: HandBack,
}
impl Default for PairSettings {
    fn default() -> Self {
        PairSettings {
            role: Role::Alone,
            address: String::new(),
            take_over_after: 1.0,
            hand_back: HandBack::Stopped,
        }
    }
}
/// How a message is sent
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    #[default]
    Post,
    Get,
    Tcp,
    Udp,
}
/// How a message is written, which decides how a quote mark in a title is made safe
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Text,
    Json,
    Form,
}
/// Something to tell. An empty text means nothing is sent for that.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Message {
    /// What it is, such as "Studio clock"
    pub name: String,
    pub enabled: bool,
    pub via: Via,
    /// A web address, or an address and port such as 192.168.1.50:3310
    pub address: String,
    pub format: Format,
    /// What to send when a new song starts. The words it can hold are in `messages::fill`.
    pub song: String,
    pub stopped: String,
    pub problem: String,
    pub problem_over: String,
}
/// What belongs to the program as a whole
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct General {
    /// Shown at the top of the page
    pub name: String,
    /// The page's port on this PC itself. Other computers use `Access::port`.
    pub port: u16,
    pub start_with_windows: bool,
    pub max_file_gb: f64,
}
/// When a sign-in or a key is needed.
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum SignIn {
    #[default]
    Always,
    /// Only from other computers
    Network,
    /// Security is turned off: anyone who can reach the page can do everything
    Never,
}
/// Who may reach the web page and the API. The keys are not in here: see auth.rs.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Access {
    /// Let other computers in, encrypted and with a key
    pub network: bool,
    /// The one network adapter to answer on
    pub adapter: String,
    pub port: u16,
    /// Addresses or ranges that may connect. Empty = only the adapter's own network
    pub allowed: Vec<String>,
    pub sign_in: SignIn,
    /// Off = plain http, which anyone on the network can read
    pub encrypt: bool,
    /// A separate, read-only, unencrypted address for simple equipment
    pub simple_port_on: bool,
    pub simple_port: u16,
}
/// The audio network
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Network {
    /// The adapter's name, or its IP address
    pub adapter: String,
    /// Several clocks can share a network, each with its own number. Usually 0
    pub ptp_domain: u8,
    /// Only trust a PTP clock at this address
    pub ptp_only_from: Option<Ipv4Addr>,
}
/// Where a station's sound goes. It can be both at once.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Output {
    pub card: CardOut,
    pub aes67: NetOut,
}
/// A sound card
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct CardOut {
    pub enabled: bool,
    /// Its name. Empty = the one the PC normally uses
    pub device: String,
    /// Sound kept waiting for it. More copes with a rougher PC, and adds delay
    pub buffer_ms: f64,
}
/// An AES67 stream
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct NetOut {
    pub enabled: bool,
    pub name: String,
    pub address: Option<Ipv4Addr>,
    pub port: u16,
    pub payload_type: u8,
    pub encoding: Encoding,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            schema_version: SCHEMA,
            general: Default::default(),
            access: Default::default(),
            network: Default::default(),
            pair: Default::default(),
            stations: vec![Station::default()],
        }
    }
}
impl Default for General {
    fn default() -> Self {
        General {
            name: String::new(),
            port: 8105,
            start_with_windows: false,
            max_file_gb: 10.0,
        }
    }
}
impl Default for Access {
    fn default() -> Self {
        Access {
            network: false,
            adapter: String::new(),
            port: 8106,
            allowed: vec![],
            sign_in: SignIn::Always,
            encrypt: true,
            simple_port_on: false,
            simple_port: 8107,
        }
    }
}
impl Default for CardOut {
    fn default() -> Self {
        CardOut {
            enabled: false,
            device: String::new(),
            buffer_ms: 30.0,
        }
    }
}
impl Default for NetOut {
    fn default() -> Self {
        NetOut {
            enabled: false,
            name: "Emergency tape".into(),
            address: None,
            port: 5004,
            payload_type: 96,
            encoding: Encoding::L24,
        }
    }
}

/// Is it a number between these two? If not, says so.
fn range(v: f64, lo: f64, hi: f64, what: &str) -> Result<(), String> {
    if v.is_finite() && v >= lo && v <= hi {
        Ok(())
    } else {
        Err(format!("{what} must be between {lo} and {hi}"))
    }
}

impl Settings {
    /// Takes everything that a primary and its secondary have in common, and keeps what belongs to this
    /// PC: its sound cards, adapters, ports, who may connect, and whether it starts with Windows.
    pub fn take_shared(&mut self, from: &Settings) {
        let cards: Vec<_> = self
            .stations
            .iter()
            .map(|s| (s.id, s.output.card.clone()))
            .collect();
        self.stations = from.stations.clone();
        for s in &mut self.stations {
            let mine = cards.iter().find(|c| c.0 == s.id);
            s.output.card = mine.map_or_else(CardOut::default, |c| c.1.clone());
        }
        self.general.name = from.general.name.clone();
        self.general.max_file_gb = from.general.max_file_gb;
        self.network.ptp_domain = from.network.ptp_domain;
        self.network.ptp_only_from = from.network.ptp_only_from;
        self.pair.take_over_after = from.pair.take_over_after;
        self.pair.hand_back = from.pair.hand_back;
    }
    /// Where the settings are kept
    pub fn path() -> PathBuf {
        crate::dir().join("settings.json")
    }
    pub fn station(&self, id: u32) -> Option<&Station> {
        self.stations.iter().find(|s| s.id == id)
    }

    /// Can the program run with these settings? If not, says what is wrong, in words for a person.
    pub fn check(&self) -> Result<(), String> {
        let (g, a) = (&self.general, &self.access);
        if g.port < 1024 || a.port < 1024 || a.simple_port < 1024 {
            return Err("Web page ports must be 1024 or higher".into());
        }
        if g.port == a.port || g.port == a.simple_port || a.port == a.simple_port {
            return Err("The three web page ports must be different".into());
        }
        range(g.max_file_gb, 0.1, 1000.0, "The largest file (GB)")?;
        if (a.network || a.simple_port_on) && a.adapter.is_empty() {
            return Err("Choose which network adapter other computers will use".into());
        }
        if a.allowed.len() > 100 {
            return Err("There are too many allowed addresses. Use a range instead".into());
        }
        if let Some(b) = a
            .allowed
            .iter()
            .find(|r| crate::net::Range::parse(r).is_none())
        {
            return Err(format!(
                "\"{b}\" is not an address or a range. Write them like 10.0.0.5 or 10.0.0.0/24"
            ));
        }
        range(
            self.pair.take_over_after,
            0.5,
            60.0,
            "Take over after (seconds)",
        )?;
        if self.pair.role == Role::Secondary {
            crate::pair::parse_address(&self.pair.address)?;
        }
        if self.pair.role == Role::Primary && !(a.network && a.encrypt) {
            return Err("A primary needs Allow other computers, with encryption, in Access and security. The secondary comes in that way".into());
        }
        if self.network.ptp_domain > 127 {
            return Err("The PTP domain must be between 0 and 127".into());
        }
        if self.stations.is_empty() || self.stations.len() > MAX_STATIONS {
            return Err(format!("There can be 1 to {MAX_STATIONS} stations"));
        }
        for (i, s) in self.stations.iter().enumerate() {
            let e = |e: String| format!("{}: {e}", s.title());
            if s.id == 0 || self.stations[..i].iter().any(|o| o.id == s.id) {
                return Err(e("every station needs its own number".into()));
            }
            s.check(self.network.adapter.is_empty()).map_err(e)?;
            // Two stations must never come out of the same place.
            for o in &self.stations[..i] {
                let (x, y) = (&s.output, &o.output);
                if x.card.enabled && y.card.enabled && x.card.device == y.card.device {
                    return Err(format!(
                        "{} and {} use the same sound card, so they would be mixed together",
                        o.title(),
                        s.title()
                    ));
                }
                if x.aes67.enabled && y.aes67.enabled && x.aes67.address == y.aes67.address {
                    return Err(format!(
                        "{} and {} have the same AES67 address",
                        o.title(),
                        s.title()
                    ));
                }
            }
        }
        Ok(())
    }

    /// Returns the settings, and a message if the file could not be read.
    pub fn load() -> (Settings, Option<String>) {
        let read = |p: PathBuf| -> Result<Settings, String> {
            let v: serde_json::Value =
                serde_json::from_slice(&fs::read(p).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            if v["schemaVersion"].as_u64().unwrap_or(1) > SCHEMA as u64 {
                return Err("it was saved by a newer version of this program".into());
            }
            let s: Settings = serde_json::from_value(v).map_err(|e| e.to_string())?;
            s.check()?;
            Ok(s)
        };
        let (main, copy) = (Self::path(), Self::path().with_extension("json.bak"));
        if !main.exists() && !copy.exists() {
            return (Settings::default(), None);
        }
        match read(main.clone()) {
            Ok(s) => (s, None),
            Err(e) => match read(copy) {
                Ok(s) => (
                    s,
                    Some(format!(
                        "The settings file could not be used ({e}), so the previous copy was loaded"
                    )),
                ),
                Err(_) => {
                    fs::copy(&main, main.with_extension("json.broken")).ok();
                    (
                        Settings::default(),
                        Some(format!(
                            "The settings file could not be used ({e}), so settings are back to the start"
                        )),
                    )
                }
            },
        }
    }
    /// Written to a temporary file first, so a power cut can never leave half a file.
    pub fn save(&self) -> Result<(), String> {
        let p = Self::path();
        let e = |e: std::io::Error| format!("Could not save the settings: {e}");
        if p.exists() {
            fs::copy(&p, p.with_extension("json.bak")).map_err(e)?;
        }
        crate::auth::write_private(&p, &serde_json::to_vec_pretty(self).unwrap()).map_err(e)
    }
}

impl Station {
    /// The part of the check that is about one station. `no_adapter` = no audio network has been chosen.
    fn check(&self, no_adapter: bool) -> Result<(), String> {
        let p = &self.play;
        if self.name.chars().count() > 40 || self.name.chars().any(char::is_control) {
            return Err("the name can be up to 40 letters".into());
        }
        range(p.fade_seconds, 0.0, 30.0, "Fade out (seconds)")?;
        range(p.target_lufs, -40.0, -9.0, "Loudness (LUFS)")?;
        range(
            p.silence_seconds as f64,
            0.0,
            3600.0,
            "Silence alarm (seconds)",
        )?;
        range(
            self.output.card.buffer_ms,
            3.0,
            500.0,
            "Sound card buffer (ms)",
        )?;
        range(p.jingle_every as f64, 0.0, 100.0, "Tracks between jingles")?;
        if self.messages.len() > 8 {
            return Err("there can be 8 places to send messages to".into());
        }
        for m in &self.messages {
            crate::messages::check(m)?;
        }
        let n = &self.output.aes67;
        if n.enabled {
            let a = n
                .address
                .ok_or("The AES67 output needs an address, for example 239.69.1.1")?;
            if a.is_unspecified() || a.is_broadcast() || n.port == 0 || n.port % 2 == 1 {
                return Err("The AES67 output needs a valid address and an even port number (normally 5004)".into());
            }
            if a.is_multicast() && a.octets()[0] != 239 {
                return Err("The AES67 output address should start with 239 (the range for use inside a building)".into());
            }
            if !(96..=127).contains(&n.payload_type) {
                return Err("The AES67 payload type must be between 96 and 127".into());
            }
            if no_adapter {
                return Err("Choose the audio network adapter before using AES67".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stations_cannot_share_an_output() {
        let mut s = Settings::default();
        s.stations.push(Station {
            id: 2,
            ..Default::default()
        });
        s.check().unwrap();
        for d in &mut s.stations {
            d.output.card.enabled = true;
        }
        assert!(s.check().unwrap_err().contains("Station 1"));
        s.stations[1].output.card.device = "Other".into();
        s.check().unwrap();
        s.stations[1].id = 1;
        assert!(s.check().is_err());
        s.stations.clear();
        assert!(s.check().is_err());
    }
    #[test]
    fn a_file_with_parts_missing_gets_the_usual_values() {
        let s: Settings =
            serde_json::from_str(r#"{"stations":[{"id":3,"play":{"repeat":false}}]}"#).unwrap();
        s.check().unwrap();
        assert!(!s.stations[0].play.auto_start && !s.stations[0].play.repeat);
        assert_eq!(s.general.port, 8105);
    }
}
