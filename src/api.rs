//! The web page and the API. The page uses nothing that is not in the public API.
//!
//! Every request goes: `headers`, then `guard` (who is it, and may they), then the function that `router`
//! names for that path. Most of those are short: they check what was sent, ask another file to do the work,
//! write a line in the event log and answer `{"ok": true}` or `{"ok": false, "error": "..."}`.
//!
//! To add something: write the function, give it a path in `router`, say in `need` who may use it (or else it
//! needs an admin), and describe it in docs/API.md. What is in v1 already must not change.

use crate::app::{App, Unit};
use crate::auth::{No, Refused, Role, Step, Who};
use crate::player::Job;
use crate::server::{Entry, Via};
use crate::settings::*;
use crate::uploads::{Fail, Upload};
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as WsMessage, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Extension, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

/// Short names for what most functions here are given: the program, and where the request came from
type A = State<Arc<App>>;
type From = ConnectInfo<SocketAddr>;

/// The station a request is about: the number in `/stations/<number>/...`. `guard` has already checked
/// that whoever is asking may use it.
struct This(Arc<Unit>);
impl axum::extract::FromRequestParts<Arc<App>> for This {
    type Rejection = Response;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        app: &Arc<App>,
    ) -> Result<Self, Response> {
        let p = axum::extract::RawPathParams::from_request_parts(parts, app)
            .await
            .map_err(IntoResponse::into_response)?;
        let id = p
            .iter()
            .find(|x| x.0 == "id")
            .and_then(|x| x.1.parse().ok());
        id.and_then(|i| app.unit(i))
            .map(This)
            .ok_or_else(no_station)
    }
}
/// Who is asking, and from which address, for the event log. Shown as "name, address".
struct By {
    name: String,
    from: std::net::IpAddr,
}
impl std::fmt::Display for By {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}, {}", self.name, self.from)
    }
}
impl axum::extract::FromRequestParts<Arc<App>> for By {
    type Rejection = Response;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _: &Arc<App>,
    ) -> Result<Self, Response> {
        let e = &parts.extensions;
        match (e.get::<Who>(), e.get::<From>()) {
            (Some(who), Some(ConnectInfo(from))) => Ok(By {
                name: who.name.clone(),
                from: from.ip(),
            }),
            _ => Err(bad(StatusCode::INTERNAL_SERVER_ERROR, "Unknown connection")),
        }
    }
}
/// The answer for a station that does not exist, and for one that this person may not know about
fn no_station() -> Response {
    bad(
        StatusCode::NOT_FOUND,
        "There is no station with that number",
    )
}
/// The parts of a path that have names, such as `{tape}`
type Names = Path<std::collections::HashMap<String, String>>;

/// An error, in words that can be shown to a person
fn bad(code: StatusCode, text: impl Into<String>) -> Response {
    (code, Json(json!({ "ok": false, "error": text.into() }))).into_response()
}
/// It worked, and there is nothing to add
fn ok() -> Response {
    Json(json!({ "ok": true })).into_response()
}
/// It worked, or it could not be done just now
fn done(r: Result<(), String>) -> Response {
    r.map_or_else(|e| bad(StatusCode::CONFLICT, e), |_| ok())
}

/// The sign-in cookie, or nothing
fn cookie(h: &HeaderMap) -> &str {
    h.get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| c.split(';').find_map(|p| p.trim().strip_prefix("obt=")))
        .unwrap_or("")
}

/// What a request needs: how high a key, and for which station.
#[derive(Debug, PartialEq)]
struct Need {
    role: Role,
    station: Option<Option<u32>>, // Some(None) = a number that makes no sense
}
/// Anything not listed here needs an admin key, so a new part of the API starts out closed.
fn need(method: &str, path: &str) -> Need {
    let mut p = path.split('/');
    let first = p.next().unwrap_or("");
    let looking = matches!(method, "GET" | "HEAD");
    if first == "stations" {
        let Some(id) = p.next() else {
            return Need {
                role: if looking { Role::Operator } else { Role::Admin },
                station: None,
            };
        };
        let role = match (p.next().unwrap_or("status"), looking) {
            (
                "status" | "ws" | "state" | "ready" | "playing" | "tapes" | "playlist" | "logo",
                true,
            ) => Role::Operator,
            ("actions", _) => Role::Operator,
            ("tapes" | "playlist" | "jingles" | "uploads", _) => Role::Manager,
            _ => Role::Admin,
        };
        return Need {
            role,
            station: Some(id.parse().ok()),
        };
    }
    let role = match (first, looking) {
        ("status" | "ws" | "events", true) | ("sign-out" | "password", _) => Role::Operator,
        _ => Role::Admin,
    };
    Need {
        role,
        station: None,
    }
}

/// Every request comes through here first. In order: is it for us, is it from our own page, who is
/// it, and may they do this.
async fn guard(State(app): A, mut req: Request, next: Next) -> Response {
    let h = req.headers();
    let text = |k: header::HeaderName| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("");
    let (Some(entry), Some(ConnectInfo(from))) = (
        req.extensions().get::<Entry>().cloned(),
        req.extensions().get::<ConnectInfo<SocketAddr>>().copied(),
    ) else {
        return bad(StatusCode::INTERNAL_SERVER_ERROR, "Unknown connection");
    };

    // A hostile web site can point its own name at this PC (DNS rebinding). Its name gives it away.
    let host = text(header::HOST).to_ascii_lowercase();
    let name = host.rsplit_once(':').map_or(host.as_str(), |h| h.0);
    if !entry.names.iter().any(|n| n == name) {
        return bad(
            StatusCode::MISDIRECTED_REQUEST,
            "Use the address shown in this program's settings",
        );
    }
    // Browsers say which site a request comes from. Only our own page may use the API.
    let scheme = if entry.encrypted { "https" } else { "http" };
    let origin = text(header::ORIGIN).to_ascii_lowercase();
    let site = text(header::HeaderName::from_static("sec-fetch-site"));
    if (!origin.is_empty() && origin != format!("{scheme}://{host}"))
        || !matches!(site, "" | "same-origin" | "none")
    {
        return bad(
            StatusCode::FORBIDDEN,
            "Requests from other web sites are not allowed",
        );
    }

    let path = req
        .uri()
        .path()
        .trim_start_matches("/api/v1")
        .trim_start_matches('/')
        .to_string();
    // The secondary has a key of its own, which opens these paths and nothing else.
    if matches!(path.as_str(), "pair/hello" | "pair/beat" | "pair/bundle")
        || path.starts_with("pair/file/")
    {
        if !entry.encrypted {
            return bad(StatusCode::FORBIDDEN, "This needs an encrypted connection");
        }
        let k = h.get("x-pair-key").and_then(|k| k.to_str().ok());
        let hash = crate::pair::key_hash(&app);
        if let Err(e) = app.auth.check_pair(k.unwrap_or(""), &hash, from.ip()) {
            return refused(&app, e, from.ip());
        }
        if app.settings.lock().unwrap().pair.role != crate::settings::Role::Primary {
            return bad(StatusCode::CONFLICT, "That PC is not set to be the primary");
        }
        return next.run(req).await;
    }
    // These say nothing secret, or are how to sign in.
    let open = matches!(path.as_str(), "hello" | "me" | "sign-in" | "setup");
    // Who is it? In order: anyone at all, a cookie, a key, or someone at this PC itself.
    let mode = app.settings.lock().unwrap().access.sign_in;
    let who = if mode == SignIn::Never {
        Some(Who::anyone())
    } else if let Some(w) = app.auth.session(cookie(h)) {
        Some(w)
    } else if let Some(k) = h.get("x-api-key").filter(|_| !open) {
        match check_key(&app, k.to_str().unwrap_or(""), from.ip()) {
            Ok(w) => Some(w),
            Err(e) => return e,
        }
    } else {
        (entry.via == Via::ThisPc && mode == SignIn::Network).then(Who::this_pc)
    };
    if !open {
        let n = need(req.method().as_str(), &path);
        let Some(w) = &who else {
            return bad(StatusCode::UNAUTHORIZED, "Sign in first, or send a key");
        };
        // The same answer for a station that is not theirs as for one that does not exist.
        if n.station.is_some_and(|s| s.is_none_or(|s| !w.may_see(s))) {
            return no_station();
        }
        if w.role < n.role {
            let t = if n.role == Role::Admin {
                "This needs an admin key"
            } else {
                "This needs a manager or admin key"
            };
            return bad(StatusCode::FORBIDDEN, t);
        }
        // Everything the two copies share is set up in one place, or changes here would be lost.
        let second = app.settings.lock().unwrap().pair.role == crate::settings::Role::Secondary;
        if second && belongs_to_primary(req.method().as_str(), &path) {
            return bad(
                StatusCode::CONFLICT,
                "This PC is the secondary, so change that on the primary. It is copied here by itself",
            );
        }
        req.extensions_mut().insert(w.clone());
    }
    req.extensions_mut().insert(who);
    let mut r = next.run(req).await;
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Whose key is this? Or the answer to give instead.
fn check_key(app: &App, key: &str, from: std::net::IpAddr) -> Result<Who, Response> {
    app.auth.check(key, from).map_err(|e| refused(app, e, from))
}
/// What to answer to a wrong key. A wrong one is logged, but not each time.
fn refused(app: &App, e: Refused, from: std::net::IpAddr) -> Response {
    match e {
        Refused::Wrong { first } => {
            if first {
                app.log(
                    "warning",
                    format!("Security: a wrong key was used from {from}"),
                );
            }
            bad(StatusCode::UNAUTHORIZED, "That key is not right")
        }
        Refused::TooMany => bad(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many wrong keys. Wait a few minutes and try again",
        ),
    }
}
/// On a secondary: does this change something that is copied from the primary?
fn belongs_to_primary(method: &str, path: &str) -> bool {
    if matches!(method, "GET" | "HEAD" | "OPTIONS") {
        return false;
    }
    let p: Vec<&str> = path.split('/').collect();
    match p[0] {
        "stations" => !matches!(p.get(2), Some(&"actions" | &"message-test")),
        "users" | "keys" | "password" => true,
        _ => false,
    }
}

// ---------- primary and secondary ----------

/// The secondary's question, four times a second
async fn beat(State(app): A, Json(b): Json<crate::pair::Beat>) -> Response {
    // Starting to play again can wait for a file, so it is kept away from other web requests.
    let r = tokio::task::spawn_blocking(move || crate::pair::beat(&app, b)).await;
    match r {
        Ok(Ok(a)) => Json(a).into_response(),
        Ok(Err(e)) => bad(StatusCode::CONFLICT, e),
        Err(_) => bad(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong"),
    }
}
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Piece {
    /// The first byte wanted
    at: u64,
}
/// One piece of a tape, or a logo.
async fn pair_file(
    State(app): A,
    Path((id, name)): Path<(u32, String)>,
    axum::extract::Query(q): axum::extract::Query<Piece>,
) -> Response {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let Some(u) = app.unit(id) else {
        return no_station();
    };
    let path = if name == "logo" {
        u.library.dir.join(crate::library::LOGO)
    } else {
        match u.library.get(&name) {
            Some(t) => u.library.path(&t),
            None => return bad(StatusCode::NOT_FOUND, "There is no tape with that number"),
        }
    };
    let read = async {
        let mut f = tokio::fs::File::open(path).await?;
        f.seek(std::io::SeekFrom::Start(q.at)).await?;
        let mut b = Vec::new();
        f.take(crate::pair::PIECE).read_to_end(&mut b).await?;
        std::io::Result::Ok(b)
    };
    match read.await {
        Ok(b) => ([(header::CONTENT_TYPE, "application/octet-stream")], b).into_response(),
        Err(e) => bad(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("The file could not be read: {e}"),
        ),
    }
}
/// Makes a pairing code, for the secondary
async fn pair_code(State(app): A, by: By) -> Response {
    match crate::pair::new_code(&app) {
        Err(e) => bad(StatusCode::CONFLICT, e),
        Ok(c) => {
            app.log(
                "warning",
                format!("Security: a pairing code was made ({by})"),
            );
            Json(json!({ "ok": true, "code": c })).into_response()
        }
    }
}
/// Where the primary is, and the pairing code it showed
#[derive(serde::Deserialize)]
struct Join {
    address: String,
    code: String,
}
/// Makes this PC the secondary of another
async fn pair_join(State(app): A, Json(j): Json<Join>) -> Response {
    let r = tokio::task::spawn_blocking(move || crate::pair::join(&app, &j.address, &j.code)).await;
    match r {
        Ok(Ok(name)) => Json(json!({ "ok": true, "name": name })).into_response(),
        Ok(Err(e)) => bad(StatusCode::BAD_REQUEST, e),
        Err(_) => bad(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong"),
    }
}
/// The Hand over and Hand back buttons
async fn pair_hand(State(app): A, by: By) -> Response {
    let r = crate::pair::hand(&app);
    if r.is_ok() {
        app.log("info", format!("Hand over pressed ({by})"));
    }
    done(r)
}

/// Tells browsers to be strict with this page. Added to every answer.
async fn headers(req: Request, next: Next) -> Response {
    let mut r = next.run(req).await;
    for (k, v) in [
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src 'self' data:; media-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=(), usb=(), payment=()",
        ),
    ] {
        r.headers_mut().insert(k, v.parse().unwrap());
    }
    r
}

/// Nobody can sign in yet, so whoever is at the player's own PC may make the first account.
fn first_time(app: &App, e: &Entry) -> bool {
    let mode = app.settings.lock().unwrap().access.sign_in;
    e.via == Via::ThisPc && mode == SignIn::Always && !app.auth.has_admin_user()
}
/// Who the page is being shown to, so it knows what to show
async fn me(
    State(app): A,
    Extension(who): Extension<Option<Who>>,
    Extension(e): Extension<Entry>,
) -> Response {
    Json(json!({
        "role": who.as_ref().map(|w| w.role),
        "name": who.as_ref().map(|w| &w.name),
        "account": who.as_ref().is_some_and(|w| w.user.is_some()),
        "thisPc": e.via == Via::ThisPc,
        "signIn": app.settings.lock().unwrap().access.sign_in,
        "encrypted": e.encrypted,
        "setup": who.is_none() && first_time(&app, &e),
    }))
    .into_response()
}

/// Passwords take real work to check. One at a time, so a flood of tries can never use up the processor.
async fn one_at_a_time<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Response> {
    static ROOM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let busy = || {
        bad(
            StatusCode::TOO_MANY_REQUESTS,
            "The player is busy with other sign-ins. Try again in a moment",
        )
    };
    let place = tokio::time::timeout(Duration::from_secs(10), ROOM.acquire()).await;
    let Ok(Ok(_place)) = place else {
        return Err(busy());
    };
    tokio::task::spawn_blocking(f).await.map_err(|_| busy())
}

/// The first admin account
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Setup {
    username: String,
    password: String,
    #[serde(default = "yes")]
    two_step: bool,
    /// Turn sign-ins off instead
    #[serde(default)]
    no_sign_in: bool,
}
/// For `serde(default)`, which wants a function
fn yes() -> bool {
    true
}
/// Makes the first account, or turns sign-ins off, on the player's own PC
async fn setup(State(app): A, Extension(e): Extension<Entry>, Json(b): Json<Setup>) -> Response {
    if !first_time(&app, &e) {
        return bad(
            StatusCode::FORBIDDEN,
            "That can only be done once, on the player's own PC",
        );
    }
    if b.no_sign_in {
        let mut s = app.settings.lock().unwrap();
        s.access.sign_in = SignIn::Never;
        let r = s.save();
        drop(s);
        app.log("warning", "Security: sign-ins were turned off on this PC");
        return done(r);
    }
    let a = app.clone();
    let r = one_at_a_time(move || {
        if a.auth.has_admin_user() {
            return Err("There is already an admin account".to_string());
        }
        a.auth.make_user(
            &b.username,
            Some(&b.password),
            Role::Admin,
            vec![],
            b.two_step,
        )
    });
    match r.await {
        Err(e) => e,
        Ok(Err(e)) => bad(StatusCode::BAD_REQUEST, e),
        Ok(Ok(_)) => {
            app.log(
                "warning",
                "Security: the first admin account was made on this PC",
            );
            app.rebind.notify_one();
            ok()
        }
    }
}

/// A sign-in, with whatever has been asked for so far
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entering {
    username: String,
    password: String,
    new_password: Option<String>,
    code: Option<String>,
}
/// Either signs in, or says what is needed next. The page then sends everything again with that added.
async fn sign_in(
    State(app): A,
    ConnectInfo(from): From,
    Extension(e): Extension<Entry>,
    Json(b): Json<Entering>,
) -> Response {
    if b.password.len() > 1000 || b.new_password.as_ref().is_some_and(|p| p.len() > 1000) {
        return bad(StatusCode::BAD_REQUEST, "That password is too long");
    }
    let a = app.clone();
    let ip = from.ip();
    let r = one_at_a_time(move || {
        a.auth.enter(
            ip,
            &b.username,
            &b.password,
            b.new_password.as_deref(),
            b.code.as_deref(),
        )
    });
    let next = |v: Value| Json(v).into_response();
    match r.await {
        Err(e) => e,
        Ok(Err(No::Bad(t))) => bad(StatusCode::BAD_REQUEST, t),
        Ok(Err(No::Refused(Refused::TooMany))) => bad(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many wrong tries. Wait a few minutes and try again",
        ),
        Ok(Err(No::Refused(Refused::Wrong { first }))) => {
            if first {
                app.log(
                    "warning",
                    format!("Security: a wrong username or password was used from {ip}"),
                );
            }
            bad(
                StatusCode::UNAUTHORIZED,
                "That username or password is not right",
            )
        }
        Ok(Ok(Step::NewPassword)) => next(json!({ "next": "new-password" })),
        Ok(Ok(Step::Code)) => next(json!({ "next": "code" })),
        Ok(Ok(Step::SetUp(secret))) => next(json!({ "next": "set-up", "secret": secret })),
        Ok(Ok(Step::In { token, who })) => {
            app.log("info", format!("Signed in: {} ({ip})", who.name));
            let secure = if e.encrypted { "; Secure" } else { "" };
            // The page's scripts cannot read this cookie, and other web sites cannot make the browser send it.
            let c =
                format!("obt={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000{secure}");
            (
                [(header::SET_COOKIE, c)],
                Json(json!({ "ok": true, "role": who.role })),
            )
                .into_response()
        }
    }
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewPassword {
    password: String,
    new_password: String,
}
/// Someone changes their own password
async fn password(
    State(app): A,
    Extension(who): Extension<Who>,
    h: HeaderMap,
    Json(b): Json<NewPassword>,
) -> Response {
    let (a, keep) = (app.clone(), cookie(&h).to_string());
    if b.password.len() > 1000 || b.new_password.len() > 1000 {
        return bad(StatusCode::BAD_REQUEST, "That password is too long");
    }
    let id = who.user.unwrap_or(0);
    let r = one_at_a_time(move || a.auth.new_password(id, &b.password, &b.new_password, &keep));
    match r.await {
        Err(e) => e,
        Ok(Err(e)) => bad(StatusCode::BAD_REQUEST, e),
        Ok(Ok(())) => {
            app.log(
                "info",
                format!("Security: {} chose a new password", who.name),
            );
            ok()
        }
    }
}
/// Ends this sign-in, and has the browser forget the cookie
async fn sign_out(State(app): A, h: HeaderMap) -> Response {
    app.auth.sign_out(cookie(&h));
    ([(header::SET_COOKIE, "obt=; Path=/; Max-Age=0")], ok()).into_response()
}

// ---------- keys and settings ----------

/// What the security page shows. Never the keys themselves.
async fn security(State(app): A) -> Response {
    let a = app.access.lock().unwrap().clone();
    let keys: Vec<Value> = app
        .auth
        .keys()
        .iter()
        .map(|k| json!({ "id": k.id, "name": k.name, "role": k.role, "stations": k.stations, "made": k.made }))
        .collect();
    let users: Vec<Value> = app
        .auth
        .users()
        .iter()
        .map(|u| json!({ "id": u.id, "username": u.username, "role": u.role, "stations": u.stations, "made": u.made, "twoStep": u.two_step, "started": !u.must_change }))
        .collect();
    Json(json!({
        "users": users,
        "keys": keys,
        "address": a.address,
        "fingerprint": a.fingerprint,
        "pin": a.pin,
        "problem": a.problem,
    }))
    .into_response()
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewUser {
    username: String,
    role: Role,
    #[serde(default)]
    stations: Vec<u32>,
    #[serde(default = "yes")]
    two_step: bool,
}
/// Makes an account with a password that works once. Its owner then chooses their own, so not even an
/// admin knows it.
async fn make_user(State(app): A, by: By, Json(b): Json<NewUser>) -> Response {
    let (a, name) = (app.clone(), b.username.trim().to_string());
    match one_at_a_time(move || {
        a.auth
            .make_user(&b.username, None, b.role, b.stations, b.two_step)
    })
    .await
    {
        Err(e) => e,
        Ok(Err(e)) => bad(StatusCode::BAD_REQUEST, e),
        Ok(Ok(p)) => {
            app.log(
                "warning",
                format!(
                    "Security: an account for {name} was made by {} ({})",
                    by.name, by.from
                ),
            );
            app.rebind.notify_one();
            Json(json!({ "ok": true, "password": p })).into_response()
        }
    }
}
/// For a forgotten password or a lost phone: a new password that works once
async fn reset_user(State(app): A, by: By, Path(id): Path<u32>) -> Response {
    let a = app.clone();
    match one_at_a_time(move || a.auth.reset_user(id)).await {
        Err(e) => e,
        Ok(Err(e)) => bad(StatusCode::NOT_FOUND, e),
        Ok(Ok(p)) => {
            let name = app
                .auth
                .users()
                .iter()
                .find(|u| u.id == id)
                .map_or(String::new(), |u| u.username.clone());
            app.log(
                "warning",
                format!(
                    "Security: the sign-in of {name} was reset by {} ({})",
                    by.name, by.from
                ),
            );
            app.server_generation.fetch_add(1, Relaxed); // closes their open pages at once
            Json(json!({ "ok": true, "password": p })).into_response()
        }
    }
}
/// Removes an account
async fn remove_user(State(app): A, by: By, Path(id): Path<u32>) -> Response {
    let r = app.auth.remove_user(id);
    if let Ok(u) = &r {
        app.log(
            "warning",
            format!(
                "Security: the account of {} was removed by {} ({})",
                u.username, by.name, by.from
            ),
        );
    }
    app.server_generation.fetch_add(1, Relaxed); // closes their open pages at once
    done(r.map(|_| ()))
}
#[derive(serde::Deserialize)]
struct NewKey {
    name: String,
    role: Role,
    #[serde(default)]
    stations: Vec<u32>,
}
/// Makes a key and shows it once. The connection code is the key plus the certificate's fingerprint, so
/// a program can tell the real player from an impostor before it sends anything.
async fn make_key(State(app): A, by: By, Json(k): Json<NewKey>) -> Response {
    let key = match app.auth.make_key(&k.name, k.role, k.stations) {
        Ok(k) => k,
        Err(e) => return bad(StatusCode::BAD_REQUEST, e),
    };
    let t = format!(
        "Security: a key called \"{}\" was made by {} ({})",
        k.name.trim(),
        by.name,
        by.from
    );
    app.log("warning", t);
    app.rebind.notify_one();
    // The certificate's own key never changes, so this is right even before network access is on.
    let code = crate::auth::certificate_pin()
        .ok()
        .map(|p| format!("{key}.{p}"));
    Json(json!({ "ok": true, "key": key, "connectionCode": code })).into_response()
}
/// Takes a key away
async fn remove_key(
    State(app): A,
    by: By,
    Extension(e): Extension<Entry>,
    Path(id): Path<u32>,
) -> Response {
    let keys = app.auth.keys();
    let others =
        app.auth.has_admin_user() || keys.iter().any(|k| k.id != id && k.role == Role::Admin);
    if e.via == Via::Network && !others {
        return bad(
            StatusCode::CONFLICT,
            "That is the last admin key. Removing it would lock you out, so it can only be done on the player's own PC",
        );
    }
    match app.auth.remove_key(id) {
        Err(e) => bad(StatusCode::INTERNAL_SERVER_ERROR, e),
        Ok(None) => bad(StatusCode::NOT_FOUND, "There is no key with that number"),
        Ok(Some(k)) => {
            let t = format!(
                "Security: the key \"{}\" was removed by {} ({})",
                k.name, by.name, by.from
            );
            app.log("warning", t);
            app.server_generation.fetch_add(1, Relaxed); // live pages must prove who they are again
            app.rebind.notify_one();
            ok()
        }
    }
}
/// The certificate as a file, to install on other computers
async fn certificate(State(app): A) -> Response {
    let c = app.access.lock().unwrap().cert_pem.clone();
    if c.is_empty() {
        return bad(StatusCode::NOT_FOUND, "Network access is off");
    }
    let name = "attachment; filename=\"emergency-tape.crt\"";
    (
        [
            (header::CONTENT_TYPE, "application/x-x509-ca-cert"),
            (header::CONTENT_DISPOSITION, name),
        ],
        c,
    )
        .into_response()
}

/// All the settings. There are no secrets in them.
async fn get_settings(State(app): A) -> Response {
    Json(&*app.settings.lock().unwrap()).into_response()
}
/// What has to be true for two copies never to play at once when one of them changes its part.
fn change_role(app: &App, old: &Settings, new: &mut Settings) -> Result<(), String> {
    use crate::settings::Role::*;
    let (was, now) = (old.pair.role, new.pair.role);
    if was == Secondary && now == Secondary {
        let own = new.clone();
        new.take_shared(old);
        new.pair = PairSettings {
            address: own.pair.address,
            ..old.pair.clone()
        };
        return Ok(());
    }
    if now == Secondary {
        return Err("A PC becomes the secondary with a pairing code from the primary".into());
    }
    if was == Primary && now == Alone && !app.pair.active() {
        return Err("The secondary is playing. Press Hand back first".into());
    }
    if was == Secondary && !app.pair.active() {
        // It has the primary's stream addresses, and two PCs on one address would spoil the sound.
        for s in &mut new.stations {
            s.output.aes67.enabled = false;
        }
        app.log(
            "warning",
            "This PC is no longer the secondary. Its AES67 outputs were turned off, because the primary uses the same addresses",
        );
    }
    Ok(())
}
/// Takes a whole new set of settings: checks them, saves them, then puts them to use. In that order, so
/// that a mistake changes nothing.
async fn put_settings(State(app): A, by: By, body: Bytes) -> Response {
    let mut new: Settings = match serde_json::from_slice(&body) {
        Ok(s) => s,
        Err(e) => {
            return bad(
                StatusCode::BAD_REQUEST,
                format!("Those settings could not be read: {e}"),
            );
        }
    };
    new.schema_version = SCHEMA;
    if let Err(e) = new.check() {
        return bad(StatusCode::BAD_REQUEST, e);
    }
    let old = app.settings.lock().unwrap().clone();
    if let Err(e) = change_role(&app, &old, &mut new) {
        return bad(StatusCode::CONFLICT, e);
    }
    if new.general.port != old.general.port
        && std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, new.general.port)).is_err()
    {
        let t = format!(
            "Port {} is already used by another program",
            new.general.port
        );
        return bad(StatusCode::BAD_REQUEST, t);
    }
    let open = new.access.sign_in == SignIn::Never;
    if new.access.network && !open && !app.auth.has_admin() {
        return bad(StatusCode::BAD_REQUEST, "Make an admin account first");
    }
    if new.general.start_with_windows != old.general.start_with_windows
        && let Err(e) = crate::platform::start_with_windows(new.general.start_with_windows)
    {
        return bad(StatusCode::BAD_REQUEST, e);
    }
    if let Err(e) = new.save() {
        return bad(StatusCode::INTERNAL_SERVER_ERROR, e);
    }
    if new.access.sign_in != old.access.sign_in {
        app.server_generation.fetch_add(1, Relaxed); // open pages must prove who they are again
    }
    let server = new.access != old.access || new.general.port != old.general.port;
    if new.access != old.access {
        app.log(
            "warning",
            format!("Security: network access settings changed ({by})"),
        );
        if open && old.access.sign_in != SignIn::Never {
            app.log(
                "warning",
                format!("Security: SIGN-INS WERE TURNED OFF ({by})"),
            );
        }
        if !new.access.encrypt && old.access.encrypt {
            app.log(
                "warning",
                format!("Security: ENCRYPTION WAS TURNED OFF ({by})"),
            );
        }
    }
    *app.settings.lock().unwrap() = new;
    // Removing a station waits for its files to be closed, so it is kept away from other web requests.
    let a = app.clone();
    tokio::task::spawn_blocking(move || a.apply(false))
        .await
        .ok();
    app.log("info", format!("Settings changed ({by})"));
    if server {
        let a = app.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await; // let this answer get back first
            a.rebind.notify_one();
        });
    }
    ok()
}
/// The sound cards and network adapters to choose from
async fn devices() -> Response {
    // Asking Windows about sound cards can take a moment, so it is kept away from the other web requests.
    let r = tokio::task::spawn_blocking(
        || json!({ "outputs": crate::io::card_names(), "adapters": crate::net::adapters() }),
    )
    .await;
    Json(r.unwrap_or(Value::Null)).into_response()
}
/// The AES67 streams found on the network
async fn streams(State(a): A) -> Response {
    let v: Vec<_> = a.streams.lock().unwrap().values().cloned().collect();
    Json(v).into_response()
}

// ---------- playing ----------

/// Where to play from
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Where {
    /// Place in the playlist, from 1
    item: Option<usize>,
    /// Seconds into it
    at: f64,
}
/// The buttons: start, stop, toggle, restart, next, previous and play
async fn action(This(u): This, by: By, Path(names): Names, body: Bytes) -> Response {
    if !u.active() {
        return bad(
            StatusCode::CONFLICT,
            "This PC is on standby. Use the one that is playing",
        );
    }
    let list = u.library.playable();
    let playing = u.live.state() == crate::engine::State::Playing;
    let name = names.get("name").map_or("", String::as_str);
    let name = match name {
        "toggle" if playing => "stop",
        "toggle" => "start",
        n => n,
    };
    if name != "stop" && list.is_empty() {
        return bad(StatusCode::CONFLICT, "There is nothing on the playlist");
    }
    let (job, text) = match name {
        "start" => (Job::Start, "Start".to_string()),
        "stop" => (Job::Stop, "Stop".into()),
        "restart" => (Job::Restart, "Start from the top".into()),
        "next" => (Job::Next, "Next".into()),
        "previous" => (Job::Previous, "Previous".into()),
        "play" => {
            let w: Where = match serde_json::from_slice(&body) {
                Ok(w) => w,
                Err(e) => {
                    return bad(
                        StatusCode::BAD_REQUEST,
                        format!("Send something like {{\"item\": 2, \"at\": 30}}: {e}"),
                    );
                }
            };
            let i = w.item.unwrap_or(1);
            let Some(t) = i.checked_sub(1).and_then(|i| list.get(i)) else {
                return bad(
                    StatusCode::BAD_REQUEST,
                    format!("The playlist has {} tapes", list.len()),
                );
            };
            if !(w.at >= 0.0 && w.at < t.report.seconds) {
                return bad(
                    StatusCode::BAD_REQUEST,
                    format!("\"{}\" is {} seconds long", t.name, t.report.seconds),
                );
            }
            (Job::Play(i - 1, w.at), format!("Play number {i}"))
        }
        _ => return bad(StatusCode::NOT_FOUND, "There is no action with that name"),
    };
    u.log("info", format!("{text} pressed ({by})"));
    u.job(job);
    ok()
}

/// A live connection with everything the viewer may see
async fn ws_all(
    State(app): A,
    Extension(w): Extension<Who>,
    h: HeaderMap,
    up: WebSocketUpgrade,
) -> Response {
    let a = app.clone();
    ws(app, h, up, move || Some(a.status(&w)))
}
/// A live connection with one station
async fn ws_one(State(app): A, This(u): This, h: HeaderMap, up: WebSocketUpgrade) -> Response {
    ws(app, h, up, move || (!u.stopped()).then(|| u.status()))
}
/// Sends `status` ten times a second, until the page is closed or has to sign in again. The page never sends
/// anything back: it uses ordinary requests for that.
fn ws(
    app: Arc<App>,
    h: HeaderMap,
    up: WebSocketUpgrade,
    status: impl Fn() -> Option<Value> + Send + 'static,
) -> Response {
    let Ok(place) = app.viewers.clone().try_acquire_owned() else {
        return bad(StatusCode::SERVICE_UNAVAILABLE, "Too many pages are open");
    };
    let token = cookie(&h).to_string();
    let signed_in = app.auth.session(&token).is_some();
    let up = up.max_message_size(1024).max_frame_size(1024);
    up.on_upgrade(move |mut s| async move {
        let _place = place;
        let mut checked = Instant::now();
        let mine = app.server_generation.load(Relaxed);
        let mut t = tokio::time::interval(Duration::from_millis(100));
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = t.tick() => {
                    if app.server_generation.load(Relaxed) != mine { break; }
                    if signed_in && checked.elapsed() > Duration::from_secs(20) {
                        // Notices a sign-out, and keeps the sign-in of an open page alive.
                        checked = Instant::now();
                        if app.auth.session(&token).is_none() { break; }
                    }
                    let Some(now) = status() else { break };
                    let send = s.send(WsMessage::Text(now.to_string().into()));
                    // A stuck viewer is dropped rather than queued up for.
                    if !matches!(tokio::time::timeout(Duration::from_secs(5), send).await, Ok(Ok(()))) { break; }
                }
                m = s.recv() => if !matches!(m, Some(Ok(_))) { break },
            }
        }
    })
}

// ---------- tapes ----------

/// Everything on the Tapes page: the tapes, the lists, and uploads that are not finished
async fn tapes(State(app): A, This(u): This) -> Response {
    let uploads: Vec<Value> = app
        .uploads
        .of(u.id)
        .iter()
        .map(|x| {
            let mut v = json!(x.info);
            v["offset"] = x.offset().into();
            v
        })
        .collect();
    let p = u.cfg().unwrap_or_default().play;
    let tapes: Vec<Value> = u
        .library
        .tapes()
        .iter()
        .map(|t| {
            let mut v = json!(t);
            v["gainDb"] = ((crate::player::gain_db(&p, t) * 10.0).round() / 10.0).into();
            v
        })
        .collect();
    Json(json!({
        "tapes": tapes,
        "playlist": u.library.playlist(),
        "jingles": u.library.jingles(),
        "jingleEvery": p.jingle_every,
        "uploads": uploads,
        "freeBytes": app.free.load(Relaxed).saturating_sub(crate::uploads::SPARE),
        "maxFileBytes": (app.settings.lock().unwrap().general.max_file_gb * 1e9) as u64,
        "types": crate::decode::TYPES,
    }))
    .into_response()
}
/// The playlist, as tape IDs
async fn get_playlist(This(u): This) -> Response {
    Json(json!({ "items": u.library.playlist() })).into_response()
}
/// A list of tape IDs
#[derive(serde::Deserialize)]
struct Items {
    items: Vec<String>,
}
/// Changes the playlist, whole
async fn put_playlist(This(u): This, by: By, Json(i): Json<Items>) -> Response {
    let r = u.library.set_playlist(i.items);
    if r.is_ok() {
        u.log("info", format!("Playlist changed ({by})"));
        u.job(Job::Changed);
    }
    done(r)
}
/// The station's logo
async fn get_logo(This(u): This) -> Response {
    match tokio::fs::read(u.library.dir.join(crate::library::LOGO)).await {
        Ok(b) => ([(header::CONTENT_TYPE, "image/png")], b).into_response(),
        Err(_) => bad(StatusCode::NOT_FOUND, "This station has no logo"),
    }
}
/// Changes the logo. The page has made it into a small PNG already.
async fn put_logo(This(u): This, by: By, body: Bytes) -> Response {
    if let Err(e) = u.library.set_logo(&body) {
        return bad(StatusCode::BAD_REQUEST, e);
    }
    u.log("info", format!("Logo changed ({by})"));
    ok()
}
/// Takes the logo away
async fn delete_logo(This(u): This, by: By) -> Response {
    let r = u.library.remove_logo();
    if r.is_ok() {
        u.log("info", format!("Logo removed ({by})"));
    }
    done(r)
}
/// The jingles, as tape IDs
async fn get_jingles(This(u): This) -> Response {
    Json(json!({ "items": u.library.jingles() })).into_response()
}
/// Changes the jingles, whole
async fn put_jingles(This(u): This, by: By, Json(i): Json<Items>) -> Response {
    let r = u.library.set_jingles(i.items);
    if r.is_ok() {
        u.log("info", format!("Jingles changed ({by})"));
    }
    done(r)
}
/// The settings to try, which need not be saved yet, and which of the messages to send
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestMessage {
    message: Message,
    what: String,
}
/// The Test buttons for messages to other equipment
async fn test_message(This(u): This, Json(t): Json<TestMessage>) -> Response {
    use crate::messages::What;
    let w = match t.what.as_str() {
        "song" => What::Song,
        "stopped" => What::Stopped,
        "problem" => What::Problem,
        "problemOver" => What::ProblemOver,
        _ => return bad(StatusCode::BAD_REQUEST, "There is no test with that name"),
    };
    // Waiting for other equipment must never hold up the web page.
    let r =
        tokio::task::spawn_blocking(move || crate::messages::test(u.title(), &t.message, w)).await;
    match r {
        Ok(Ok(t)) => Json(json!({ "ok": true, "reply": t })).into_response(),
        Ok(Err(e)) => bad(StatusCode::CONFLICT, e),
        Err(_) => bad(StatusCode::INTERNAL_SERVER_ERROR, "The test did not finish"),
    }
}
/// `{tape}` in the path
fn tape_id(n: &std::collections::HashMap<String, String>) -> &str {
    n.get("tape").map_or("", String::as_str)
}
#[derive(serde::Deserialize)]
struct Name {
    name: String,
}
/// Changes a tape's name
async fn rename_tape(This(u): This, Path(n): Names, Json(b): Json<Name>) -> Response {
    done(u.library.rename(tape_id(&n), &b.name))
}
/// Checks a tape that failed once more
async fn check_tape(This(u): This, Path(n): Names) -> Response {
    done(u.library.recheck(tape_id(&n)))
}
/// Deletes a tape
async fn delete_tape(This(u): This, by: By, Path(n): Names) -> Response {
    let r = u.library.remove(tape_id(&n));
    if let Ok(t) = &r {
        u.log("info", format!("\"{}\" was deleted ({by})", t.name));
    }
    done(r.map(|_| ()))
}
/// The sound of a tape, for listening to it in a browser. Given out in pieces, as browsers ask for it.
async fn sound(This(u): This, Path(n): Names, h: HeaderMap) -> Response {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    const PIECE: u64 = 2 << 20;
    let Some(t) = u.library.get(tape_id(&n)) else {
        return bad(StatusCode::NOT_FOUND, "There is no tape with that number");
    };
    if t.state != crate::library::TapeState::Ready {
        return bad(StatusCode::CONFLICT, "That tape has not passed its check");
    }
    let range = h.get(header::RANGE).and_then(|v| v.to_str().ok());
    let Some((from, to)) = range.and_then(|r| r.strip_prefix("bytes=")?.split_once('-')) else {
        return bad(StatusCode::BAD_REQUEST, "Ask for a range of bytes");
    };
    let from = from.parse::<u64>().unwrap_or(u64::MAX);
    if from >= t.bytes {
        let all = [(header::CONTENT_RANGE, format!("bytes */{}", t.bytes))];
        return (StatusCode::RANGE_NOT_SATISFIABLE, all).into_response();
    }
    let to = to
        .parse()
        .unwrap_or(u64::MAX)
        .min(from.saturating_add(PIECE - 1))
        .min(t.bytes - 1);
    let read = async {
        let mut f = tokio::fs::File::open(u.library.path(&t)).await?;
        f.seek(std::io::SeekFrom::Start(from)).await?;
        let mut b = Vec::new();
        f.take((to + 1).saturating_sub(from))
            .read_to_end(&mut b)
            .await?;
        std::io::Result::Ok(b)
    };
    let kind = match t.ext.as_str() {
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "mp3" | "mp2" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "oga" => "audio/ogg",
        _ => "audio/aiff",
    };
    match read.await {
        Err(e) => bad(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("The tape could not be read: {e}"),
        ),
        Ok(b) => (
            StatusCode::PARTIAL_CONTENT,
            [
                (header::CONTENT_TYPE, kind.to_string()),
                (header::ACCEPT_RANGES, "bytes".into()),
                (
                    header::CONTENT_RANGE,
                    format!("bytes {from}-{to}/{}", t.bytes),
                ),
            ],
            b,
        )
            .into_response(),
    }
}

// ---------- uploads (tus 1.0) ----------

/// Every upload request has to say which version of the standard it speaks, and so does every answer.
async fn tus(req: Request, next: Next) -> Response {
    let get = req.method() == "GET";
    let v = req
        .headers()
        .get("tus-resumable")
        .and_then(|v| v.to_str().ok());
    let mut r = if get || req.method() == "OPTIONS" || v == Some("1.0.0") {
        next.run(req).await
    } else {
        bad(
            StatusCode::PRECONDITION_FAILED,
            "Uploads need the header Tus-Resumable: 1.0.0",
        )
    };
    let h = r.headers_mut();
    h.insert("tus-resumable", HeaderValue::from_static("1.0.0"));
    h.insert("tus-version", HeaderValue::from_static("1.0.0"));
    h.insert(
        "tus-extension",
        HeaderValue::from_static("creation,termination,expiration"),
    );
    r
}
/// An upload's error, as an answer
fn fail(f: Fail) -> Response {
    bad(f.0, f.1)
}
/// Begins an upload, and says where to send it
async fn new_upload(
    State(app): A,
    This(u): This,
    Extension(who): Extension<Who>,
    h: HeaderMap,
) -> Response {
    match app.uploads.create(&u, &h, &who) {
        Err(e) => fail(e),
        Ok(up) => {
            let to = format!("/api/v1/stations/{}/uploads/{}", u.id, up.info.id);
            (StatusCode::CREATED, [(header::LOCATION, to)]).into_response()
        }
    }
}
/// `{upload}` in the path
fn upload(
    app: &App,
    u: &Unit,
    n: &std::collections::HashMap<String, String>,
) -> Result<Arc<Upload>, Response> {
    let id = n.get("upload").map_or("", String::as_str);
    app.uploads.get(u.id, id).map_err(fail)
}
/// How much has arrived? This is how an upload carries on after a break.
async fn ask_upload(State(app): A, This(u): This, Path(n): Names) -> Response {
    match upload(&app, &u, &n) {
        Err(e) => e,
        Ok(up) => [
            ("upload-offset", up.offset().to_string()),
            ("upload-length", up.info.length.to_string()),
        ]
        .into_response(),
    }
}
/// Takes the next part of an upload
async fn add_upload(
    State(app): A,
    This(u): This,
    Path(n): Names,
    h: HeaderMap,
    body: Body,
) -> Response {
    let up = match upload(&app, &u, &n) {
        Err(e) => return e,
        Ok(up) => up,
    };
    if h.get(header::CONTENT_TYPE)
        .is_none_or(|c| c != "application/offset+octet-stream")
    {
        return bad(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type must be application/offset+octet-stream",
        );
    }
    let at = h
        .get("upload-offset")
        .and_then(|v| v.to_str().ok()?.parse().ok());
    let Some(at) = at else {
        return bad(StatusCode::BAD_REQUEST, "Upload-Offset is missing");
    };
    match app.uploads.add(&u, &up, at, body).await {
        Err(e) => fail(e),
        Ok(n) => (StatusCode::NO_CONTENT, [("upload-offset", n.to_string())]).into_response(),
    }
}
/// Gives up on an upload
async fn cancel_upload(State(app): A, This(u): This, Path(n): Names) -> Response {
    match upload(&app, &u, &n).map(|up| app.uploads.cancel(&u, &up)) {
        Err(e) => e,
        Ok(Err(e)) => fail(e),
        Ok(Ok(())) => StatusCode::NO_CONTENT.into_response(),
    }
}

/// Ends the program, once this answer has had time to get back
async fn finish(code: i32) -> Response {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        std::process::exit(code);
    });
    ok()
}

// A file of the web page. They are inside the program, so there is nothing to install beside it, and nothing
// on the disk that somebody could change.
macro_rules! file {
    ($kind:literal, $path:literal) => {
        get(|| async {
            (
                [
                    (header::CONTENT_TYPE, $kind),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                &include_bytes!($path)[..],
            )
        })
    };
}

/// The stations, in short
async fn list(State(app): A, Extension(who): Extension<Who>) -> Response {
    let v: Vec<Value> = app
        .units()
        .iter()
        .filter(|u| who.may_see(u.id))
        .map(|u| json!({ "id": u.id, "name": u.title(), "state": u.state_name(), "ready": u.ready() }))
        .collect();
    Json(v).into_response()
}

/// Every address there is: the API, and the files of the web page
pub fn router(app: Arc<App>) -> Router {
    let uploads = Router::new()
        .route(
            "/uploads",
            post(new_upload).options(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            "/uploads/{upload}",
            axum::routing::head(ask_upload)
                .patch(add_upload)
                .delete(cancel_upload),
        )
        .layer(from_fn(tus));
    let station = Router::new()
        .route(
            "/status",
            get(|This(u): This| async move { Json(u.status()) }),
        )
        .route("/ws", get(ws_one))
        .route("/actions/{name}", post(action))
        .route("/tapes", get(tapes))
        .route("/tapes/{tape}", delete(delete_tape).put(rename_tape))
        .route("/tapes/{tape}/check", post(check_tape))
        .route("/tapes/{tape}/sound", get(sound))
        .route("/playlist", get(get_playlist).put(put_playlist))
        .route("/jingles", get(get_jingles).put(put_jingles))
        .route("/message-test", post(test_message))
        .route(
            "/logo",
            get(get_logo)
                .put(put_logo)
                .delete(delete_logo)
                .layer(DefaultBodyLimit::max(crate::library::MAX_LOGO)),
        )
        .route(
            "/sdp",
            get(|This(a): This| async move {
                match a.our_sdp.lock().unwrap().clone() {
                    Some(s) => ([(header::CONTENT_TYPE, "application/sdp")], s).into_response(),
                    None => bad(StatusCode::NOT_FOUND, "The AES67 output is off"),
                }
            }),
        )
        .merge(read_only())
        .merge(uploads);
    let api = Router::new()
        .route(
            "/status",
            get(|State(a): A, Extension(w): Extension<Who>| async move { Json(a.status(&w)) }),
        )
        .route("/ws", get(ws_all))
        .route("/stations", get(list))
        .nest("/stations/{id}", station)
        .route("/settings", get(get_settings).put(put_settings))
        .route("/devices", get(devices))
        .route("/streams", get(streams))
        .route(
            "/events",
            get(|State(a): A, Extension(w): Extension<Who>| async move { Json(a.events(&w)) }),
        )
        .route("/restart", post(|| finish(crate::EXIT_RESTART)))
        .route("/stop", post(|| finish(crate::EXIT_STOP)))
        .route(
            "/hello",
            get(|| async { Json(json!({ "product": "jackfield-emergency-tape" })) }),
        )
        .route("/me", get(me))
        .route("/sign-in", post(sign_in))
        .route("/setup", post(setup))
        .route("/password", post(password))
        .route("/users", post(make_user))
        .route("/users/{id}", delete(remove_user))
        .route("/users/{id}/reset", post(reset_user))
        .route("/sign-out", post(sign_out))
        .route("/security", get(security))
        .route("/keys", post(make_key))
        .route("/keys/{id}", delete(remove_key))
        .route("/certificate", get(certificate))
        .route(
            "/pair/hello",
            post(|| async { Json(json!({ "ok": true, "name": crate::pair::my_name() })) }),
        )
        .route("/pair/beat", post(beat))
        .route(
            "/pair/bundle",
            get(|State(a): A| async move { Json(crate::pair::bundle(&a)) }),
        )
        .route("/pair/file/{id}/{name}", get(pair_file))
        .route("/pair/code", post(pair_code))
        .route("/pair/join", post(pair_join))
        .route("/pair/hand", post(pair_hand))
        .fallback(|| async { bad(StatusCode::NOT_FOUND, "There is nothing at that address") })
        .layer(DefaultBodyLimit::max(256 * 1024))
        .layer(from_fn_with_state(app.clone(), guard));
    Router::new()
        .nest("/api/v1", api)
        .route("/", file!("text/html; charset=utf-8", "../web/index.html"))
        .route(
            "/theme.js",
            file!("text/javascript; charset=utf-8", "../web/theme.js"),
        )
        .route(
            "/qr.js",
            file!("text/javascript; charset=utf-8", "../web/qr.js"),
        )
        .route(
            "/basics.js",
            file!("text/javascript; charset=utf-8", "../web/basics.js"),
        )
        .route(
            "/status.js",
            file!("text/javascript; charset=utf-8", "../web/status.js"),
        )
        .route(
            "/signin.js",
            file!("text/javascript; charset=utf-8", "../web/signin.js"),
        )
        .route(
            "/player.js",
            file!("text/javascript; charset=utf-8", "../web/player.js"),
        )
        .route(
            "/tapes.js",
            file!("text/javascript; charset=utf-8", "../web/tapes.js"),
        )
        .route(
            "/uploads.js",
            file!("text/javascript; charset=utf-8", "../web/uploads.js"),
        )
        .route(
            "/settings.js",
            file!("text/javascript; charset=utf-8", "../web/settings.js"),
        )
        .route(
            "/settings-sections.js",
            file!(
                "text/javascript; charset=utf-8",
                "../web/settings-sections.js"
            ),
        )
        .route(
            "/settings-pair.js",
            file!("text/javascript; charset=utf-8", "../web/settings-pair.js"),
        )
        .route(
            "/settings-access.js",
            file!(
                "text/javascript; charset=utf-8",
                "../web/settings-access.js"
            ),
        )
        .route(
            "/app.js",
            file!("text/javascript; charset=utf-8", "../web/app.js"),
        )
        .route(
            "/app.css",
            file!("text/css; charset=utf-8", "../web/app.css"),
        )
        .route(
            "/fonts/label.woff2",
            file!("font/woff2", "../web/fonts/label.woff2"),
        )
        .route(
            "/fonts/label-bold.woff2",
            file!("font/woff2", "../web/fonts/label-bold.woff2"),
        )
        .route(
            "/fonts/mono.woff2",
            file!("font/woff2", "../web/fonts/mono.woff2"),
        )
        .layer(from_fn(headers))
        .with_state(app)
}

/// Three questions with one-word answers, for equipment that is too simple for JSON
fn read_only() -> Router<Arc<App>> {
    let bit = |b: bool| if b { "1" } else { "0" };
    Router::new()
        .route(
            "/ready",
            get(move |This(u): This| async move { bit(u.ready()) }),
        )
        .route(
            "/playing",
            get(move |This(u): This| async move {
                bit(u.live.state() == crate::engine::State::Playing)
            }),
        )
        .route("/state", get(|This(u): This| async move { u.state_name() }))
}
/// The whole of the plain port. There is nothing here that can change anything.
pub fn simple_router(app: Arc<App>) -> Router {
    Router::new()
        .nest("/api/v1/stations/{id}", read_only())
        .layer(from_fn(headers))
        .with_state(app)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn who_may_do_what() {
        let is = |m: &str, p: &str| need(m, p);
        let n = |role, station| Need { role, station };
        let two = Some(Some(2));
        assert_eq!(is("GET", "stations"), n(Role::Operator, None));
        assert_eq!(
            is("POST", "stations/2/actions/start"),
            n(Role::Operator, two)
        );
        assert_eq!(is("GET", "stations/2/tapes"), n(Role::Operator, two));
        assert_eq!(is("GET", "stations/2/logo"), n(Role::Operator, two));
        assert_eq!(is("PUT", "stations/2/logo"), n(Role::Admin, two));
        assert_eq!(is("DELETE", "stations/2/logo"), n(Role::Admin, two));
        assert_eq!(is("DELETE", "stations/2/tapes/x"), n(Role::Manager, two));
        assert_eq!(is("PUT", "stations/2/playlist"), n(Role::Manager, two));
        assert_eq!(is("PUT", "stations/2/jingles"), n(Role::Manager, two));
        assert_eq!(is("POST", "stations/2/message-test"), n(Role::Admin, two));
        assert_eq!(is("PATCH", "stations/2/uploads/x"), n(Role::Manager, two));
        assert_eq!(is("POST", "stations/2/something-new"), n(Role::Admin, two));
        assert_eq!(is("GET", "stations/%32/tapes").station, Some(None));
        for p in [
            "settings", "keys", "security", "devices", "stop", "", "anything",
        ] {
            assert_eq!(is("GET", p).role, Role::Admin, "{p}");
        }
        assert_eq!(is("POST", "events").role, Role::Admin);
    }
}
