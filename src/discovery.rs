//! Finds AES67 streams announced on the network with SAP, and announces our own.
use crate::app::{App, Found, Unit};
use crate::proto::*;
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where SAP announcements go (RFC 2974)
const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 255);
const PORT: u16 = 9875;

/// What to announce for one station. None = it is not sending
fn our_stream(u: &Unit) -> Option<Stream> {
    let o = u.cfg()?.output.aes67;
    if !o.enabled || !u.active() || !u.io_errors.lock().unwrap().aes67.is_empty() {
        return None;
    }
    Some(Stream {
        name: o.name.clone(),
        address: o.address?,
        port: o.port,
        payload_type: o.payload_type,
        encoding: o.encoding,
        sample_rate: 48000,
        channels: 2,
        packet_ms: 1.0,
    })
}

/// Listens and announces, on its own thread, until the program ends
pub fn run(app: Arc<App>) {
    let session = (crate::app::now_ms() / 1000) as u32;
    loop {
        let name = app.settings.lock().unwrap().network.adapter.clone();
        let Some(ip) = crate::net::adapter_ip(&name) else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        let (rx, tx) = match (
            crate::net::multicast_rx(GROUP, PORT, ip),
            crate::net::multicast_tx(ip),
        ) {
            (Ok(r), Ok(t)) => (r, t),
            (Err(e), _) | (_, Err(e)) => {
                app.log("warning", format!("Cannot look for AES67 streams: {e}"));
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
        };
        rx.set_read_timeout(Some(Duration::from_millis(500))).ok();
        let to = SocketAddrV4::new(GROUP, PORT);
        // What we have announced for each station: its description, and whether it is multicast.
        let mut said: BTreeMap<u32, (String, bool)> = BTreeMap::new();
        let mut next = Instant::now();
        let mut checked = Instant::now();
        let mut b = [0u8; 4096];
        loop {
            if let Ok((n, _)) = rx.recv_from(&mut b)
                && let Some((gone, id, sdp)) = parse_sap(&b[..n])
            {
                let mut m = app.streams.lock().unwrap();
                if gone {
                    m.remove(&id);
                } else if let Ok(stream) = parse_sdp(sdp) {
                    let ours = said.values().any(|s| s.0 == sdp);
                    if m.len() < 1000 || m.contains_key(&id) {
                        m.insert(
                            id,
                            Found {
                                stream,
                                ours,
                                seen: Some(Instant::now()),
                            },
                        );
                    }
                }
            }
            // The rest only needs doing twice a second, however much arrives.
            if checked.elapsed() < Duration::from_millis(500) {
                continue;
            }
            checked = Instant::now();
            app.streams.lock().unwrap().retain(|_, f| {
                f.seen
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(600))
            });

            let mut now: BTreeMap<u32, (String, bool)> = BTreeMap::new();
            for u in app.units() {
                let sdp = our_stream(&u).map(|s| {
                    let c = app.clock.info.lock().unwrap();
                    let gm = c
                        .grandmaster
                        .as_deref()
                        .filter(|_| c.locked)
                        .map(|g| (g, c.domain));
                    (
                        build_sdp(&s, ip, session.wrapping_add(u.id), gm),
                        s.address.is_multicast(),
                    )
                });
                *u.our_sdp.lock().unwrap() = sdp.as_ref().map(|s| s.0.clone());
                if let Some(s) = sdp {
                    now.insert(u.id, s);
                }
            }
            // Something is different: say that the old ones have gone, and announce the new ones at once.
            if now != said {
                for (id, old) in &said {
                    if now.get(id) != Some(old) {
                        tx.send_to(&build_sap(true, ip, &old.0), to).ok();
                    }
                }
                said = now;
                next = Instant::now();
            }
            if Instant::now() >= next {
                next = Instant::now() + Duration::from_secs(30);
                for (sdp, _) in said.values().filter(|s| s.1) {
                    tx.send_to(&build_sap(false, ip, sdp), to).ok();
                }
            }
            // The adapter has changed or gone, so start again with new sockets.
            if crate::net::adapter_ip(&app.settings.lock().unwrap().network.adapter.clone())
                != Some(ip)
            {
                app.streams.lock().unwrap().clear();
                break;
            }
        }
    }
}
