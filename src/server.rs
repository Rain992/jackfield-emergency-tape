//! The web servers. There can be three:
//!
//! 1. `http://localhost` for a browser on this PC. It cannot be reached from the network at all.
//! 2. `https://` on one chosen network adapter. Encrypted, and always needs a key.
//! 3. A plain, read-only address for simple equipment. It can only say whether a tape is ready or playing.
//!
//! 2 and 3 are off to begin with.

use crate::app::App;
use crate::auth::Cert;
use crate::net::Range;
use axum::Router;
use axum::extract::ConnectInfo;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::{self, ServerConfig, pki_types::PrivateKeyDer};

/// Which server a request came in by
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Via {
    /// 1 in the list above
    ThisPc,
    /// 2
    Network,
    /// 3
    Simple,
}
/// Put on every request: how it came in, and the names this server answers to.
#[derive(Clone)]
pub struct Entry {
    pub via: Via,
    pub names: Arc<Vec<String>>,
    pub encrypted: bool,
}

/// How the network page is doing. All of it is empty when that is off
#[derive(Default, Clone)]
pub struct AccessInfo {
    pub problem: String,
    pub address: String,
    pub fingerprint: String,
    pub pin: String,
    pub cert_pem: String,
}

/// Connections at once, to each server
const MAX_CONNECTIONS: usize = 100;
/// Connections at once from one address
const MAX_FROM_ONE: usize = 20;

/// This PC's name on the network, if it is one that can be used in a web address
pub fn pc_name() -> Option<String> {
    let n = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())?;
    let n = n.trim().to_ascii_lowercase();
    (!n.is_empty() && n.len() < 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .then_some(n)
}

// "Deprecated" here only means it lacks protection against future quantum computers. The library that
// has it is much harder to build for Windows, and nothing secret for decades passes over this link.
#[allow(deprecated)]
pub fn crypto() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}
/// Encryption with this certificate
fn tls(cert: &Cert) -> Result<TlsAcceptor, String> {
    let der = crate::auth::pem_to_der(&cert.cert_pem).ok_or("The certificate is damaged")?;
    let key = PrivateKeyDer::try_from(cert.key.serialize_der()).map_err(|e| e.to_string())?;
    let mut c = ServerConfig::builder_with_provider(Arc::new(crypto()))
        .with_safe_default_protocol_versions()
        .and_then(|b| {
            b.with_no_client_auth()
                .with_single_cert(vec![der.into()], key)
        })
        .map_err(|e| e.to_string())?;
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(c)))
}

/// Answers everything that comes over one connection
async fn talk<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    io: S,
    app: Router,
    from: SocketAddr,
    entry: Entry,
) {
    use tower_service::Service;
    let service = tower_service_fn(
        move |mut r: axum::extract::Request<hyper::body::Incoming>| {
            r.extensions_mut().insert(ConnectInfo(from));
            r.extensions_mut().insert(entry.clone());
            app.clone().call(r)
        },
    );
    // A connection that sends nothing, or dribbles its request, is dropped after 10 seconds.
    hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(10))
        .max_buf_size(32 * 1024)
        .serve_connection(TokioIo::new(io), TowerToHyperService::new(service))
        .with_upgrades()
        .await
        .ok();
}

// A very small stand-in for tower::service_fn, to save adding the whole library.
#[derive(Clone)]
struct ServiceFn<F>(F);
fn tower_service_fn<F>(f: F) -> ServiceFn<F> {
    ServiceFn(f)
}
impl<F, R, Fut, T, E> tower_service::Service<R> for ServiceFn<F>
where
    F: FnMut(R) -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    type Response = T;
    type Error = E;
    type Future = Fut;
    fn poll_ready(&mut self, _: &mut std::task::Context<'_>) -> std::task::Poll<Result<(), E>> {
        std::task::Poll::Ready(Ok(()))
    }
    fn call(&mut self, r: R) -> Fut {
        (self.0)(r)
    }
}

/// Takes connections until it is told to stop. `tls` = encrypt them. `allowed` = who may connect, or None for
/// anyone.
async fn listen(
    l: TcpListener,
    router: Router,
    entry: Entry,
    tls: Option<TlsAcceptor>,
    allowed: Option<Vec<Range>>,
) {
    let room = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let each: Arc<Mutex<HashMap<IpAddr, usize>>> = Default::default();
    let mut tasks = JoinSet::new(); // everything in here ends when this listener does
    loop {
        while tasks.try_join_next().is_some() {}
        let Ok((s, from)) = l.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        if let (Some(a), IpAddr::V4(ip)) = (&allowed, from.ip())
            && !a.iter().any(|r| r.has(ip))
        {
            continue; // hung up on, before it can say anything
        }
        // Too many from one address: hung up on before it takes one of the shared
        // places, so a flood from there cannot keep anybody else out.
        if each
            .lock()
            .unwrap()
            .get(&from.ip())
            .is_some_and(|n| *n >= MAX_FROM_ONE)
        {
            continue;
        }
        let Ok(place) = room.clone().try_acquire_owned() else {
            continue;
        };
        *each.lock().unwrap().entry(from.ip()).or_insert(0) += 1;
        s.set_nodelay(true).ok();
        let (router, entry, tls, each) = (router.clone(), entry.clone(), tls.clone(), each.clone());
        tasks.spawn(async move {
            match tls {
                None => talk(s, router, from, entry).await,
                Some(t) => {
                    if let Ok(Ok(s)) =
                        tokio::time::timeout(Duration::from_secs(5), t.accept(s)).await
                    {
                        talk(s, router, from, entry).await
                    }
                }
            }
            let mut e = each.lock().unwrap();
            if let Some(n) = e.get_mut(&from.ip()) {
                *n -= 1;
                if *n == 0 {
                    e.remove(&from.ip());
                }
            }
            drop(place);
        });
    }
}

/// A server that is running. `K` is everything that means starting it again if it changes.
struct Running<K> {
    key: Option<K>,
    task: Option<JoinHandle<()>>,
}
impl<K: PartialEq> Running<K> {
    fn new() -> Self {
        Running {
            key: None,
            task: None,
        }
    }
    /// Stops it, and closes everything that is connected to it
    async fn stop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
            t.await.ok();
        }
    }
}

/// Runs until the program ends, and follows changes to the settings and to the PC's address.
pub async fn run(app: Arc<App>) {
    let page = crate::api::router(app.clone());
    let mut local = Running::<u16>::new();
    let mut network = Running::<(Ipv4Addr, u16, Vec<Range>, bool)>::new();
    let mut simple = Running::<(Ipv4Addr, u16, Vec<Range>)>::new();
    let mut first = true;
    loop {
        let s = app.settings.lock().unwrap().clone();
        let a = s.access;

        // ---- 1. This PC. The old one is kept until the new port is known to work.
        if local.key != Some(s.general.port) {
            match TcpListener::bind((Ipv4Addr::LOCALHOST, s.general.port)).await {
                Ok(l) => {
                    local.stop().await;
                    app.server_generation.fetch_add(1, Relaxed);
                    let names = Arc::new(vec!["localhost".to_string(), "127.0.0.1".to_string()]);
                    let e = Entry {
                        via: Via::ThisPc,
                        names,
                        encrypted: false,
                    };
                    local.task = Some(tokio::spawn(listen(l, page.clone(), e, None, None)));
                    local.key = Some(s.general.port);
                }
                Err(_) if first => std::process::exit(crate::EXIT_PORT),
                Err(_) => {}
            }
            first = false;
        }

        let ip = crate::net::adapter_ip(&a.adapter);
        let ranges = ip
            .map(|ip| crate::net::allowed(&a.allowed, &a.adapter, ip))
            .unwrap_or_default();
        let mut problem = String::new();
        if (a.network || a.simple_port_on) && ip.is_none() {
            problem = format!("the adapter \"{}\" is not connected", a.adapter);
        }

        // ---- 2. The network.
        // Never opens without an admin, unless sign-ins have been turned off on purpose.
        let keyed = a.sign_in == crate::settings::SignIn::Never || app.auth.has_admin();
        if a.network && !keyed {
            problem = "it stays closed until an admin account has been made".into();
        }
        let want = ip
            .filter(|_| a.network && keyed)
            .map(|ip| (ip, a.port, ranges.clone(), a.encrypt));
        if want != network.key {
            network.stop().await;
            if network.key.take().is_some() {
                app.server_generation.fetch_add(1, Relaxed); // closes live connections too
            }
            *app.access.lock().unwrap() = AccessInfo::default();
            if let Some((ip, port, ranges, encrypt)) = want.clone() {
                let mut names = vec![ip.to_string()];
                names.extend(
                    pc_name()
                        .into_iter()
                        .flat_map(|n| [format!("{n}.local"), n]),
                );
                let ready = crate::auth::certificate(&names).and_then(|c| Ok((tls(&c)?, c)));
                match (ready, TcpListener::bind((ip, port)).await) {
                    (Ok((t, c)), Ok(l)) => {
                        *app.access.lock().unwrap() = AccessInfo {
                            problem: String::new(),
                            address: format!(
                                "{}://{ip}:{port}/",
                                if encrypt { "https" } else { "http" }
                            ),
                            fingerprint: c.shown,
                            pin: c.pin,
                            cert_pem: c.cert_pem,
                        };
                        let e = Entry {
                            via: Via::Network,
                            names: Arc::new(names),
                            encrypted: a.encrypt,
                        };
                        network.task = Some(tokio::spawn(listen(
                            l,
                            page.clone(),
                            e,
                            encrypt.then_some(t),
                            Some(ranges),
                        )));
                        network.key = want;
                    }
                    (Err(e), _) => problem = e,
                    (_, Err(e)) => problem = format!("port {port} cannot be used ({e})"),
                }
            }
        }

        // ---- 3. The simple port.
        let want = ip
            .filter(|_| a.simple_port_on)
            .map(|ip| (ip, a.simple_port, ranges));
        if want != simple.key {
            simple.stop().await;
            simple.key = None;
            if let Some((ip, port, ranges)) = want.clone() {
                match TcpListener::bind((ip, port)).await {
                    Ok(l) => {
                        let e = Entry {
                            via: Via::Simple,
                            names: Arc::new(vec![]),
                            encrypted: false,
                        };
                        let r = crate::api::simple_router(app.clone());
                        simple.task = Some(tokio::spawn(listen(l, r, e, None, Some(ranges))));
                        simple.key = want;
                    }
                    Err(e) => problem = format!("the simple port {port} cannot be used ({e})"),
                }
            }
        }
        app.access.lock().unwrap().problem = problem;

        // Look again in two seconds, or at once if something has changed.
        tokio::select! {
            _ = app.rebind.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
        }
    }
}
