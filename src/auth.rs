//! Keys, sign-ins and the certificate.
//!
//! - People have an account: a username, a password and, unless it is turned off for them, a code from an
//!   authenticator app on their phone. Neither half is any use to a thief without the other.
//! - Equipment has a key. As many as are needed, each with a name, so one can be taken away without
//!   changing the rest.
//! - Three levels, and an account or a key can be limited to some of the stations.
//! - Keys are made by the program, never by a person, so they cannot be guessed. Only a fingerprint
//!   (hash) of each is kept, so a stolen file does not give the key away.
//! - A browser swaps the password for a sign-in cookie that scripts on the page cannot read.
//!
//! This file says who somebody is. What they may do is decided in `api.rs` (`need` and `guard`).

use crate::app::now_ms;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::{digest, hmac, pbkdf2, rand::SecureRandom, rand::SystemRandom};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How much somebody may do. Each level can do everything that the one before can.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Sees what is happening, and presses the buttons
    Operator,
    /// Also uploads tapes and changes the playlist
    Manager,
    /// Everything, on every station
    Admin,
}

/// How long a closed page stays signed in. An open one keeps its sign-in alive.
fn idle_ms(r: Role) -> u64 {
    let hours = if r == Role::Operator { 12 } else { 1 };
    hours * 3600 * 1000
}
/// Sign-ins at once. After that, the one not used for longest is ended.
const MAX_SESSIONS: usize = 200;
/// The most keys there can be, and the most accounts
pub const MAX_KEYS: usize = 100;

/// A key for equipment. The key itself is not here, only its hash.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Key {
    pub id: u32,
    pub name: String,
    pub role: Role,
    /// The stations it works for. Empty = all of them.
    pub stations: Vec<u32>,
    /// In milliseconds since 1970
    pub made: u64,
    hash: String,
}

/// Someone who signs in with a username and a password.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: u32,
    pub username: String,
    pub role: Role,
    /// Empty = all of them
    pub stations: Vec<u32>,
    /// Needs a code from an authenticator app as well
    pub two_step: bool,
    pub made: u64,
    /// `rounds$salt$hash`. Never the password.
    hash: String,
    /// The password was made by an admin, so it only works once, to choose a new one
    pub must_change: bool,
    /// Shared with the authenticator app
    secret: Option<String>,
    /// A right code has been given once, so the app is set up
    pub app_ready: bool,
    /// The last code used, so nobody can use it again
    last_code: u64,
    /// Wrong codes lately, and when the last one was. Ten close the account for 15 minutes.
    wrong_codes: u32,
    wrong_since: u64,
}

/// Who a request is from.
#[derive(Clone, Debug, PartialEq)]
pub struct Who {
    pub key: Option<u32>,
    pub user: Option<u32>,
    pub name: String,
    pub role: Role,
    pub stations: Vec<u32>,
}
impl Who {
    /// Someone at the player's own PC, when no sign-in is needed there
    pub fn this_pc() -> Self {
        Who {
            key: None,
            user: None,
            name: "This PC".into(),
            role: Role::Admin,
            stations: vec![],
        }
    }
    /// Sign-ins are turned off.
    pub fn anyone() -> Self {
        Who {
            name: "No sign-in".into(),
            ..Self::this_pc()
        }
    }
    /// May they use this station?
    pub fn may_see(&self, station: u32) -> bool {
        self.stations.is_empty() || self.stations.contains(&station)
    }
}
impl From<&Key> for Who {
    fn from(k: &Key) -> Self {
        Who {
            key: Some(k.id),
            user: None,
            name: k.name.clone(),
            role: k.role,
            stations: k.stations.clone(),
        }
    }
}

impl From<&User> for Who {
    fn from(u: &User) -> Self {
        Who {
            key: None,
            user: Some(u.id),
            name: u.username.clone(),
            role: u.role,
            stations: u.stations.clone(),
        }
    }
}

/// What is in keys.json
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Store {
    keys: Vec<Key>,
    users: Vec<User>,
    /// Never goes back, so an old sign-in can never belong to a new key
    last_id: u32,
    /// hash of the cookie -> (account, last used)
    sessions: HashMap<String, (u32, u64)>,
}

/// Wrong tries from one address
struct Tries {
    wrong: u32,
    /// Everything from there is refused until this moment
    until: Instant,
    last: Instant,
}

/// Accounts, keys and sign-ins. Every change is written to the disk at once.
pub struct Auth {
    store: Mutex<Store>,
    tries: Mutex<HashMap<IpAddr, Tries>>,
    path: std::path::PathBuf,
}

/// Why a key or a password was not taken
pub enum Refused {
    /// It was wrong. `first` = worth a line in the event log, so that guessing cannot fill it up
    Wrong { first: bool },
    /// Too many wrong ones from that address, so it was not even looked at
    TooMany,
}

/// Random bytes from the operating system, good enough for secrets
pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    SystemRandom::new()
        .fill(&mut b)
        .expect("the PC's random number source has failed");
    b
}
/// A random whole number below `n`.
pub fn pick(n: usize) -> usize {
    (u64::from_le_bytes(random::<8>()) % n.max(1) as u64) as usize
}
/// A name for a file or an upload that cannot be guessed.
pub fn new_id() -> String {
    random::<8>().iter().map(|b| format!("{b:02x}")).collect()
}
/// SHA-256. Quick, so only for things that are too long to guess: keys and cookies. Passwords use
/// `hash_password`.
fn hash(s: &str) -> String {
    B64.encode(digest::digest(&digest::SHA256, s.as_bytes()))
}
/// Compares every character, so the time taken gives nothing away.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}
/// Forgives lower case, spaces and dashes.
fn tidy(key: &str) -> String {
    key.chars()
        .filter(char::is_ascii_alphanumeric)
        .take(100)
        .collect::<String>()
        .to_ascii_uppercase()
}
/// 24 characters from an alphabet of 32 with no lookalikes: 120 bits.
fn new_key() -> String {
    const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let s: Vec<u8> = random::<24>()
        .iter()
        .map(|b| LETTERS[(b & 31) as usize])
        .collect();
    s.chunks(6)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join("-")
}

/// Written to a temporary file first. On Linux only the owner may read it; on Windows the folder
/// itself is private to the Windows user.
pub fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    std::fs::remove_file(&tmp).ok();
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(tmp, path)
}

// ---------- passwords and codes ----------

/// Slow on purpose: a thief with the file could only try a few guesses a second. More than the 210,000
/// that OWASP recommends for this method.
const ROUNDS: u32 = 400_000;

/// PBKDF2 with SHA-512
fn slow_hash(password: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut out = [0; 32];
    let rounds = std::num::NonZeroU32::new(rounds.max(1)).unwrap();
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA512,
        rounds,
        salt,
        password.as_bytes(),
        &mut out,
    );
    out
}
/// What is kept of a password: how many rounds, a random salt, and the hash
fn hash_password(password: &str) -> String {
    let salt = random::<16>();
    let h = slow_hash(password, &salt, ROUNDS);
    format!("{ROUNDS}${}${}", B64.encode(salt), B64.encode(h))
}
/// Is this the password that was hashed? Uses the rounds it was made with, so `ROUNDS` can go up later.
fn right_password(password: &str, stored: &str) -> bool {
    let mut p = stored.split('$');
    let (Some(n), Some(salt), Some(h)) = (p.next(), p.next(), p.next()) else {
        return false;
    };
    let (Ok(n), Ok(salt)) = (n.parse(), B64.decode(salt)) else {
        return false;
    };
    same(&B64.encode(slow_hash(password, &salt, n)), h)
}
/// Long matters most. Capitals and symbols are not demanded, because they mostly lead to "Password1!".
fn good_password(p: &str, username: &str, two_step: bool) -> Result<(), String> {
    let (n, low) = (p.chars().count(), p.to_lowercase());
    let least = if two_step { 12 } else { 15 };
    if n < least {
        return Err(format!(
            "Use at least {least} characters. Four or five words that do not belong together work well"
        ));
    }
    if n > 200 {
        return Err("Use no more than 200 characters".into());
    }
    let mut seen: Vec<char> = low.chars().collect();
    seen.sort_unstable();
    seen.dedup();
    const EASY: [&str; 9] = [
        "password",
        "qwerty",
        "123456",
        "letmein",
        "welcome",
        "iloveyou",
        "abcdef",
        "111111",
        "administrator",
    ];
    let easy = EASY.iter().any(|e| low.contains(e)) && n < 20;
    if seen.len() < 6 || easy || low.contains(&username.to_lowercase()) {
        return Err(
            "That password is too easy to guess. Do not use your username, or common ones".into(),
        );
    }
    Ok(())
}
/// Tidies a username, or says what is wrong with it
fn good_username(u: &str) -> Result<String, String> {
    let u = u.trim();
    let ok = (2..=40).contains(&u.len())
        && u.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c));
    if ok {
        Ok(u.into())
    } else {
        Err("A username is 2 to 40 letters, numbers, dots, dashes or @, with no spaces".into())
    }
}

/// Base 32, which is how authenticator apps want a secret written
const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
/// 160 random bits, in the letters that authenticator apps take.
fn new_secret() -> String {
    random::<32>()
        .iter()
        .map(|b| B32[(b & 31) as usize] as char)
        .collect()
}
/// Base 32 back into bytes
fn unbase32(s: &str) -> Vec<u8> {
    let (mut out, mut hold, mut bits) = (vec![], 0u32, 0);
    for c in s.bytes().filter_map(|c| B32.iter().position(|b| *b == c)) {
        hold = hold << 5 | c as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((hold >> bits) as u8);
        }
    }
    out
}
/// The six numbers an authenticator app shows (RFC 6238). `step` counts half minutes since 1970.
fn app_code(secret: &str, step: u64) -> String {
    let k = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &unbase32(secret));
    let t = hmac::sign(&k, &step.to_be_bytes());
    let h = t.as_ref();
    let o = (h[19] & 15) as usize;
    let n = u32::from_be_bytes([h[o] & 127, h[o + 1], h[o + 2], h[o + 3]]);
    format!("{:06}", n % 1_000_000)
}
/// Allows half a minute either way, for clocks that are a little out. Returns which code it was.
fn which_code(secret: &str, code: &str, last: u64) -> Option<u64> {
    let now = now_ms() / 30_000;
    let code: String = code.chars().filter(char::is_ascii_digit).collect();
    (now - 1..=now + 1).find(|s| *s > last && same(&app_code(secret, *s), &code))
}

/// How far a sign-in has got
pub enum Step {
    /// Done. `token` is for the cookie
    In { token: String, who: Who },
    /// Signed in with a password an admin made: choose your own
    NewPassword,
    /// Put this in an authenticator app, and send a code from it
    SetUp(String),
    /// Send the code that the app shows
    Code,
}
/// Why a sign-in went no further
pub enum No {
    /// A wrong username or password. Which of them is never said
    Refused(Refused),
    /// Something else, in words for the person
    Bad(String),
}

impl Auth {
    /// Reads keys.json. None there = nobody can sign in yet
    pub fn load() -> Self {
        Self::at(crate::dir().join("keys.json"))
    }
    /// The same with the file somewhere else, for tests
    fn at(path: std::path::PathBuf) -> Self {
        let store = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Auth {
            store: Mutex::new(store),
            tries: Default::default(),
            path,
        }
    }
    fn save(&self, s: &Store) -> Result<(), String> {
        write_private(&self.path, &serde_json::to_vec(s).unwrap())
            .map_err(|e| format!("Could not save the keys: {e}"))
    }

    pub fn keys(&self) -> Vec<Key> {
        self.store.lock().unwrap().keys.clone()
    }
    /// Is there any way in for an admin?
    pub fn has_admin(&self) -> bool {
        self.has_admin_user() || self.keys().iter().any(|k| k.role == Role::Admin)
    }

    /// Makes a new key. It is shown once, now.
    pub fn make_key(&self, name: &str, role: Role, stations: Vec<u32>) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
            return Err(
                "Give the key a name of up to 40 letters, such as who or what it is for".into(),
            );
        }
        if role == Role::Admin && !stations.is_empty() {
            return Err("An admin key always works for every station".into());
        }
        let mut s = self.store.lock().unwrap();
        if s.keys.iter().any(|k| k.name.eq_ignore_ascii_case(name)) {
            return Err(format!("There is already a key called \"{name}\""));
        }
        if s.keys.len() >= MAX_KEYS {
            return Err("There are too many keys. Remove some first".into());
        }
        let key = new_key();
        s.last_id += 1;
        let k = Key {
            id: s.last_id,
            name: name.into(),
            role,
            stations,
            made: now_ms(),
            hash: hash(&tidy(&key)),
        };
        s.keys.push(k);
        if let Err(e) = self.save(&s) {
            s.keys.pop();
            return Err(e);
        }
        Ok(key)
    }
    /// Takes a key away, and signs out everyone who used it.
    pub fn remove_key(&self, id: u32) -> Result<Option<Key>, String> {
        let mut s = self.store.lock().unwrap();
        let Some(i) = s.keys.iter().position(|k| k.id == id) else {
            return Ok(None);
        };
        let k = s.keys.remove(i);
        s.sessions.retain(|_, v| v.0 != id);
        self.save(&s)?;
        Ok(Some(k))
    }

    /// Whose key is this?
    fn owner_of(&self, key: &str) -> Option<Who> {
        let h = hash(&tidy(key));
        let s = self.store.lock().unwrap();
        // Looks at every key, so the time taken does not say which one was close.
        let mut found = None;
        for k in &s.keys {
            if same(&k.hash, &h) {
                found = Some(k.into());
            }
        }
        found
    }

    /// Has this address to wait because of wrong tries?
    fn waiting(&self, from: IpAddr) -> bool {
        let t = self.tries.lock().unwrap();
        t.get(&from).is_some_and(|x| Instant::now() < x.until)
    }
    /// After 5 wrong tries an address has to wait, longer each time, up to 5 minutes.
    fn wrong(&self, from: IpAddr) -> Refused {
        let now = Instant::now();
        let mut t = self.tries.lock().unwrap();
        t.retain(|_, x| x.last.elapsed() < Duration::from_secs(3600));
        if t.len() >= 1000 {
            t.clear();
        }
        let x = t.entry(from).or_insert(Tries {
            wrong: 0,
            until: now,
            last: now,
        });
        x.wrong += 1;
        x.last = now;
        if x.wrong >= 5 {
            x.until = now + Duration::from_secs((5u64 << (x.wrong - 5).min(6)).min(300));
        }
        Refused::Wrong {
            first: x.wrong == 1 || x.wrong == 5,
        }
    }
    /// A right one: forget the wrong tries from there
    fn right(&self, from: IpAddr) {
        self.tries.lock().unwrap().remove(&from);
    }
    /// Whose key is this? Counts wrong tries against the address they come from.
    pub fn check(&self, key: &str, from: IpAddr) -> Result<Who, Refused> {
        if self.waiting(from) {
            return Err(Refused::TooMany);
        }
        match self.owner_of(key) {
            Some(who) => {
                self.right(from);
                Ok(who)
            }
            None => Err(self.wrong(from)),
        }
    }

    // ---------- accounts ----------

    pub fn users(&self) -> Vec<User> {
        self.store.lock().unwrap().users.clone()
    }
    pub fn has_admin_user(&self) -> bool {
        self.users().iter().any(|u| u.role == Role::Admin)
    }
    /// Changes one account and saves it
    fn change<T>(&self, id: u32, f: impl FnOnce(&mut User) -> T) -> Result<T, String> {
        let mut s = self.store.lock().unwrap();
        let u = s.users.iter_mut().find(|u| u.id == id);
        let r = f(u.ok_or("There is no account with that number")?);
        self.save(&s)?;
        Ok(r)
    }
    /// With no password, makes one that only works once and returns it.
    pub fn make_user(
        &self,
        username: &str,
        password: Option<&str>,
        role: Role,
        stations: Vec<u32>,
        two_step: bool,
    ) -> Result<String, String> {
        let username = good_username(username)?;
        if role == Role::Admin && !stations.is_empty() {
            return Err("An admin account always works for every station".into());
        }
        if let Some(p) = password {
            good_password(p, &username, two_step)?;
        }
        let first = password.map_or_else(new_key, String::from);
        let hash = hash_password(&first);
        let mut s = self.store.lock().unwrap();
        if s.users
            .iter()
            .any(|u| u.username.eq_ignore_ascii_case(&username))
        {
            return Err(format!("There is already an account called \"{username}\""));
        }
        if s.users.len() >= MAX_KEYS {
            return Err("There are too many accounts. Remove some first".into());
        }
        s.last_id += 1;
        let u = User {
            id: s.last_id,
            username,
            role,
            stations,
            two_step,
            made: now_ms(),
            hash,
            must_change: password.is_none(),
            secret: None,
            app_ready: false,
            last_code: 0,
            wrong_codes: 0,
            wrong_since: 0,
        };
        s.users.push(u);
        if let Err(e) = self.save(&s) {
            s.users.pop();
            return Err(e);
        }
        Ok(first)
    }
    /// For a forgotten password or a lost phone. Signs them out everywhere.
    pub fn reset_user(&self, id: u32) -> Result<String, String> {
        let p = new_key();
        let hash = hash_password(&p);
        self.change(id, |u| {
            (u.hash, u.must_change, u.secret, u.app_ready) = (hash, true, None, false);
            (u.wrong_codes, u.last_code) = (0, 0);
        })?;
        self.sign_out_user(id, None);
        Ok(p)
    }
    /// Removes an account and signs them out. The last admin cannot be removed.
    pub fn remove_user(&self, id: u32) -> Result<User, String> {
        let mut s = self.store.lock().unwrap();
        let i = s.users.iter().position(|u| u.id == id);
        let i = i.ok_or("There is no account with that number")?;
        let last = |u: &User| u.role == Role::Admin && u.id != id;
        if s.users[i].role == Role::Admin && !s.users.iter().any(last) {
            return Err("That is the last admin account. Make another one first".into());
        }
        let u = s.users.remove(i);
        s.sessions.retain(|_, v| v.0 != id);
        self.save(&s)?;
        Ok(u)
    }
    /// Someone changes their own password. `keep` is the cookie they are using: their other sign-ins end.
    pub fn new_password(&self, id: u32, old: &str, new: &str, keep: &str) -> Result<(), String> {
        let u = self.users().into_iter().find(|u| u.id == id);
        let u = u.ok_or("This sign-in has no password")?;
        if !right_password(old, &u.hash) {
            return Err("The old password is not right".into());
        }
        good_password(new, &u.username, u.two_step)?;
        let hash = hash_password(new);
        self.change(id, |u| u.hash = hash)?;
        self.sign_out_user(id, Some(keep));
        Ok(())
    }
    /// Ends all of someone's sign-ins, but for the cookie `keep`
    fn sign_out_user(&self, id: u32, keep: Option<&str>) {
        let keep = keep.map(hash);
        let mut s = self.store.lock().unwrap();
        s.sessions
            .retain(|k, v| v.0 != id || Some(k) == keep.as_ref());
        self.save(&s).ok();
    }

    /// One try at signing in. Slow on purpose, so never call it where something else is waiting.
    pub fn enter(
        &self,
        from: IpAddr,
        username: &str,
        password: &str,
        new: Option<&str>,
        code: Option<&str>,
    ) -> Result<Step, No> {
        if self.waiting(from) {
            return Err(No::Refused(Refused::TooMany));
        }
        let u = self
            .users()
            .into_iter()
            .find(|u| u.username.eq_ignore_ascii_case(username.trim()));
        // ---- The password.
        // A name that does not exist takes just as long, so the time does not give away which names do.
        let stored = u
            .as_ref()
            .map_or_else(|| format!("{ROUNDS}$AAAA$"), |u| u.hash.clone());
        let ok = right_password(password, &stored);
        let Some(mut u) = u.filter(|_| ok) else {
            return Err(No::Refused(self.wrong(from)));
        };
        const HOLD: u64 = 15 * 60_000;
        if u.wrong_codes >= 10 && now_ms().saturating_sub(u.wrong_since) < HOLD {
            return Err(No::Bad(
                "Too many wrong codes. This account is closed for 15 minutes".into(),
            ));
        }
        if u.must_change {
            let Some(new) = new else {
                return Ok(Step::NewPassword);
            };
            good_password(new, &u.username, u.two_step).map_err(No::Bad)?;
            if new == password {
                return Err(No::Bad(
                    "Choose a different password from the one you were given".into(),
                ));
            }
            let hash = hash_password(new);
            self.change(u.id, |u| (u.hash, u.must_change) = (hash, false))
                .map_err(No::Bad)?;
        }
        // ---- The code from the app.
        if u.two_step {
            let secret = match u.secret.take() {
                Some(s) => s,
                None => {
                    let s = new_secret();
                    self.change(u.id, |u| u.secret = Some(s.clone()))
                        .map_err(No::Bad)?;
                    s
                }
            };
            let Some(code) = code else {
                return Ok(if u.app_ready {
                    Step::Code
                } else {
                    Step::SetUp(secret)
                });
            };
            // Looked up and used in one go, so the same code cannot get two people in at once.
            let good = self.change(u.id, |u| {
                let used = which_code(&secret, code, u.last_code);
                if let Some(s) = used {
                    (u.last_code, u.app_ready, u.wrong_codes) = (s, true, 0);
                } else {
                    u.wrong_codes = if now_ms().saturating_sub(u.wrong_since) > HOLD {
                        1
                    } else {
                        u.wrong_codes + 1
                    };
                    u.wrong_since = now_ms();
                }
                used.is_some()
            });
            if !good.map_err(No::Bad)? {
                self.wrong(from);
                return Err(No::Bad("That code is not right. Codes change every 30 seconds. If they never work, check that this player's clock and your phone's clock are both right".into()));
            }
        }
        self.right(from);
        let token = self.sign_in(u.id).map_err(No::Bad)?;
        Ok(Step::In {
            token,
            who: Who::from(&u),
        })
    }

    /// Makes a sign-in, and returns the cookie for it. Only its hash is kept.
    fn sign_in(&self, id: u32) -> Result<String, String> {
        let token = B64.encode(random::<32>());
        let mut s = self.store.lock().unwrap();
        let now = now_ms();
        s.sessions
            .retain(|_, v| now.saturating_sub(v.1) < idle_ms(Role::Operator));
        if s.sessions.len() >= MAX_SESSIONS {
            let oldest = s.sessions.iter().min_by_key(|(_, v)| v.1);
            if let Some(k) = oldest.map(|(k, _)| k.clone()) {
                s.sessions.remove(&k);
            }
        }
        s.sessions.insert(hash(&token), (id, now));
        self.save(&s)?;
        Ok(token)
    }
    /// Whose cookie is this? Also keeps the sign-in alive.
    pub fn session(&self, token: &str) -> Option<Who> {
        let mut s = self.store.lock().unwrap();
        let (now, h) = (now_ms(), hash(token));
        let (id, used) = *s.sessions.get(&h)?;
        let u = s.users.iter().find(|u| u.id == id)?;
        let who = Who::from(u);
        let age = now.saturating_sub(used);
        if age > idle_ms(u.role) {
            return None;
        }
        // Written down every five minutes at most, rather than with every request.
        if age > 300_000 {
            s.sessions.insert(h, (id, now));
            self.save(&s).ok(); // so a restart does not sign anyone out
        }
        Some(who)
    }
    /// Is this the secondary? The same limit on wrong tries as for keys.
    pub fn check_pair(&self, key: &str, hashed: &str, from: IpAddr) -> Result<(), Refused> {
        if self.waiting(from) {
            return Err(Refused::TooMany);
        }
        if !hashed.is_empty() && same(&hash(&tidy(key)), hashed) {
            self.right(from);
            return Ok(());
        }
        Err(self.wrong(from))
    }
    /// The accounts and keys, for the secondary. Passwords and keys are only hashes. Sign-ins are left out.
    pub fn export(&self) -> serde_json::Value {
        let s = self.store.lock().unwrap();
        serde_json::json!({ "keys": s.keys, "users": s.users, "lastId": s.last_id })
    }
    /// On the secondary: has the same accounts and keys as the primary. Someone signed in here stays
    /// signed in only if it is the very same account.
    pub fn import(&self, v: &serde_json::Value) -> Result<bool, String> {
        let new: Store = serde_json::from_value(v.clone())
            .map_err(|_| "the accounts could not be read".to_string())?;
        let mut s = self.store.lock().unwrap();
        // A primary with sign-ins off may have no accounts at all. This PC then keeps its own.
        let none = new.keys.is_empty() && new.users.is_empty();
        if none || serde_json::json!([s.keys, s.users]) == serde_json::json!([new.keys, new.users])
        {
            return Ok(false);
        }
        let old = std::mem::take(&mut *s);
        let same_one = |id: u32| {
            let u = |l: &[User]| {
                let u = l.iter().find(|u| u.id == id);
                u.map(|u| (u.made, u.username.clone(), u.hash.clone()))
            };
            u(&old.users).is_some() && u(&old.users) == u(&new.users)
        };
        let sessions = old
            .sessions
            .iter()
            .filter(|x| same_one(x.1.0))
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        *s = Store { sessions, ..new };
        self.save(&s).map(|_| true)
    }
    /// Ends one sign-in
    pub fn sign_out(&self, token: &str) {
        let mut s = self.store.lock().unwrap();
        s.sessions.remove(&hash(token));
        self.save(&s).ok();
    }
    /// For `--reset-keys`: no accounts, no keys, no sign-ins
    pub fn forget_everything(&self) {
        *self.store.lock().unwrap() = Store::default();
        std::fs::remove_file(&self.path).ok();
    }
}

// ---------- certificate ----------

/// What is in certificate.json
#[derive(Serialize, Deserialize)]
struct CertFile {
    key: String,
    cert: String,
    /// The addresses and names it is for
    names: Vec<String>,
    made: u64,
}
/// The certificate that the encrypted page uses. The PC makes its own, because nobody could give one to a
/// PC that is not on the internet.
pub struct Cert {
    pub key: rcgen::KeyPair,
    pub cert_pem: String,
    /// Fingerprint of the certificate, as browsers show it
    pub shown: String,
    /// Fingerprint of the key inside it. Stays the same when the certificate is renewed.
    pub pin: String,
}

/// The fingerprint of a certificate's public key
pub fn pin_of(key: &[u8]) -> String {
    B64.encode(digest::digest(&digest::SHA256, key))
}
/// A new key for the secondary, and the hash of it to keep
pub fn new_hidden_key() -> (String, String) {
    let k = new_key();
    let h = hash(&tidy(&k));
    (k, h)
}

/// The certificate key's fingerprint, making the key first if there is none.
pub fn certificate_pin() -> Result<String, String> {
    let path = crate::dir().join("certificate.json");
    let names = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<CertFile>(&b).ok());
    certificate(&names.map_or(vec!["localhost".into()], |c| c.names)).map(|c| c.pin)
}

/// Loads the certificate, or makes a new one if the PC's address has changed or it is a year old.
pub fn certificate(names: &[String]) -> Result<Cert, String> {
    let path = crate::dir().join("certificate.json");
    let old: Option<CertFile> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let e = |e: rcgen::Error| format!("Could not make the certificate: {e}");
    let key = match old
        .as_ref()
        .and_then(|o| rcgen::KeyPair::from_pem(&o.key).ok())
    {
        Some(k) => k,
        None => rcgen::KeyPair::generate().map_err(e)?,
    };
    let fresh =
        old.filter(|o| o.names == names && now_ms().saturating_sub(o.made) < 365 * 86_400_000);
    let cert_pem = match fresh {
        Some(o) => o.cert,
        None => {
            let mut p = rcgen::CertificateParams::new(names.to_vec()).map_err(e)?;
            p.distinguished_name
                .push(rcgen::DnType::CommonName, "Jackfield Emergency Tape");
            p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
            let day = |ms: u64| {
                let t = crate::app::iso(ms);
                let n = |r: std::ops::Range<usize>| t[r].parse::<u32>().unwrap_or(1);
                rcgen::date_time_ymd(n(0..4) as i32, n(5..7) as u8, n(8..10) as u8)
            };
            p.not_before = day(now_ms().saturating_sub(2 * 86_400_000));
            p.not_after = day(now_ms() + 800 * 86_400_000);
            let pem = p.self_signed(&key).map_err(e)?.pem();
            let f = CertFile {
                key: key.serialize_pem(),
                cert: pem.clone(),
                names: names.to_vec(),
                made: now_ms(),
            };
            write_private(&path, &serde_json::to_vec(&f).unwrap())
                .map_err(|e| format!("Could not save the certificate: {e}"))?;
            pem
        }
    };
    let der = pem_to_der(&cert_pem).ok_or("The certificate file is damaged")?;
    let sha = |b: &[u8]| digest::digest(&digest::SHA256, b).as_ref().to_vec();
    use rcgen::PublicKeyData;
    Ok(Cert {
        shown: sha(&der)
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":"),
        pin: B64.encode(sha(&key.subject_public_key_info())),
        key,
        cert_pem,
    })
}

/// A certificate as text, turned into bytes
pub fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fresh(n: &str) -> Auth {
        let p = std::env::temp_dir().join(format!("obt-auth-{}-{n}.json", std::process::id()));
        std::fs::remove_file(&p).ok();
        Auth::at(p)
    }
    const ME: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(10, 0, 0, 9));

    #[test]
    fn keys_give_the_right_rights_and_are_not_stored() {
        let a = fresh("roles");
        assert!(a.check("", ME).is_err(), "no keys made: nothing may match");
        let admin = a.make_key("Boss", Role::Admin, vec![]).unwrap();
        let op = a.make_key("Switcher", Role::Operator, vec![2]).unwrap();
        let w = a.check(&admin, ME).ok().unwrap();
        assert!(w.role == Role::Admin && w.may_see(1) && w.may_see(9));
        let w = a
            .check(&op.to_lowercase().replace('-', " "), ME)
            .ok()
            .unwrap();
        assert!(w.role == Role::Operator && w.may_see(2) && !w.may_see(1));
        let file = std::fs::read_to_string(&a.path).unwrap();
        assert!(!file.contains(&admin) && !file.contains(&tidy(&admin)));
        assert!(Auth::at(a.path.clone()).check(&admin, ME).is_ok());
        assert!(
            a.make_key("boss", Role::Admin, vec![]).is_err(),
            "names are not used twice"
        );
        assert!(a.make_key("x", Role::Admin, vec![1]).is_err());
        assert!(a.make_key(" ", Role::Operator, vec![]).is_err());
    }
    #[test]
    fn guessing_is_slowed_down_per_address() {
        let a = fresh("guess");
        let k = a.make_key("A", Role::Admin, vec![]).unwrap();
        for _ in 0..5 {
            assert!(matches!(a.check("wrong", ME), Err(Refused::Wrong { .. })));
        }
        assert!(
            matches!(a.check(&k, ME), Err(Refused::TooMany)),
            "even a right key waits"
        );
        assert!(
            a.check(&k, "10.0.0.8".parse().unwrap()).is_ok(),
            "others are not affected"
        );
    }
    fn way_in(r: Result<Step, No>) -> &'static str {
        match r {
            Ok(Step::In { .. }) => "in",
            Ok(Step::NewPassword) => "new password",
            Ok(Step::SetUp(_)) => "set up",
            Ok(Step::Code) => "code",
            Err(No::Refused(Refused::TooMany)) => "wait",
            Err(No::Refused(_)) => "wrong",
            Err(No::Bad(_)) => "bad",
        }
    }
    #[test]
    fn codes_match_the_standard() {
        // The example in RFC 6238, which is "12345678901234567890" in base 32.
        let s = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert_eq!(unbase32(s), b"12345678901234567890");
        assert_eq!(app_code(s, 59 / 30), "287082");
        assert_eq!(app_code(s, 1_111_111_109 / 30), "081804");
        assert_eq!(new_secret().len(), 32);
    }
    #[test]
    fn signing_in_step_by_step() {
        let a = fresh("users");
        let mine = "purple tractor sings loudly";
        let first = a
            .make_user("Sam", None, Role::Manager, vec![2], true)
            .unwrap();
        let go = |p: &str, n: Option<&str>, c: Option<&str>| a.enter(ME, "sam", p, n, c);
        assert_eq!(way_in(go("nope", None, None)), "wrong");
        assert_eq!(way_in(a.enter(ME, "nobody", &first, None, None)), "wrong");
        assert_eq!(way_in(go(&first, None, None)), "new password");
        assert_eq!(way_in(go(&first, Some("short"), None)), "bad");
        assert_eq!(way_in(go(&first, Some(mine), None)), "set up");
        assert_eq!(
            way_in(go(&first, None, None)),
            "wrong",
            "the first one only works once"
        );
        let Ok(Step::SetUp(secret)) = go(mine, None, None) else {
            panic!()
        };
        assert_eq!(way_in(go(mine, None, Some("000"))), "bad");
        let code = app_code(&secret, now_ms() / 30_000);
        let Ok(Step::In { token, who }) = go(mine, None, Some(&code)) else {
            panic!()
        };
        assert!(who.name == "Sam" && who.may_see(2) && !who.may_see(1));
        assert_eq!(a.session(&token).unwrap(), who);
        assert_eq!(way_in(go(mine, None, None)), "code");
        assert_eq!(
            way_in(go(mine, None, Some(&code))),
            "bad",
            "a code works once"
        );
        let file = std::fs::read_to_string(&a.path).unwrap();
        assert!(!file.contains(mine) && !file.contains(&token));
        a.reset_user(1).unwrap();
        assert!(a.session(&token).is_none());
        assert_eq!(way_in(go(mine, None, None)), "wrong");
    }
    #[test]
    fn weak_passwords_and_the_last_admin() {
        let a = fresh("weak");
        for p in [
            "short",
            "aaaaaaaaaaaaaaaaaa",
            "password12345",
            "robin is my name",
        ] {
            assert!(
                a.make_user("robin", Some(p), Role::Admin, vec![], true)
                    .is_err(),
                "{p}"
            );
        }
        assert!(
            a.make_user("robin", Some("green kettle!"), Role::Admin, vec![], false)
                .is_err(),
            "longer without a code"
        );
        a.make_user("robin", Some("green kettle!"), Role::Admin, vec![], true)
            .unwrap();
        assert!(
            a.make_user("ROBIN", None, Role::Operator, vec![], true)
                .is_err()
        );
        assert!(a.remove_user(1).is_err() && a.has_admin());
        a.make_user("other", None, Role::Admin, vec![], true)
            .unwrap();
        a.remove_user(1).unwrap();
        a.forget_everything();
        assert!(!a.has_admin());
    }
    #[test]
    fn many_wrong_codes_close_the_account() {
        let a = fresh("codes");
        a.make_user("kim", Some("green kettle!"), Role::Operator, vec![], true)
            .unwrap();
        for i in 0..10u8 {
            let from = IpAddr::from([10, 0, 1, i]); // somewhere new each time
            assert_eq!(
                way_in(a.enter(from, "kim", "green kettle!", None, Some("1"))),
                "bad"
            );
        }
        let s = a.users()[0].secret.clone().unwrap();
        let code = app_code(&s, now_ms() / 30_000);
        assert_eq!(
            way_in(a.enter(ME, "kim", "green kettle!", None, Some(&code))),
            "bad"
        );
    }
    #[test]
    fn a_removed_key_stops() {
        let a = fresh("remove");
        a.make_key("A", Role::Admin, vec![]).unwrap();
        let k = a.make_key("B", Role::Operator, vec![]).unwrap();
        a.remove_key(2).unwrap().unwrap();
        assert!(a.check(&k, ME).is_err());
        a.make_key("C", Role::Operator, vec![]).unwrap();
        assert_eq!(
            a.keys().last().unwrap().id,
            3,
            "numbers are never used again"
        );
    }
}
