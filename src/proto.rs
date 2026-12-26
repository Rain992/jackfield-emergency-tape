//! AES67 message formats: RTP audio, SDP stream descriptions, SAP announcements and PTP clock messages.
//! No networking in here, so everything can be tested with plain bytes.

use crate::engine::Frame;
use std::net::Ipv4Addr;

// ---------- RTP ----------

/// How each sample is written in a packet: 24 or 16 bits
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize, Default)]
pub enum Encoding {
    #[default]
    L24,
    L16,
}
impl Encoding {
    /// Bytes for one sample
    pub fn bytes(self) -> usize {
        match self {
            Encoding::L24 => 3,
            Encoding::L16 => 2,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Encoding::L24 => "L24",
            Encoding::L16 => "L16",
        }
    }
}

#[cfg(test)]
pub struct Rtp<'a> {
    pub pt: u8,
    pub ts: u32,
    pub ssrc: u32,
    pub payload: &'a [u8],
}

#[cfg(test)]
pub fn parse_rtp(b: &[u8]) -> Option<Rtp<'_>> {
    if b.len() < 12 || b[0] >> 6 != 2 {
        return None;
    }
    let mut start = 12 + 4 * (b[0] & 15) as usize;
    if b[0] & 0x10 != 0 {
        let e = b.get(start..start + 4)?;
        start += 4 + 4 * u16::from_be_bytes([e[2], e[3]]) as usize;
    }
    let mut end = b.len();
    if b[0] & 0x20 != 0 {
        end = end.checked_sub(b[end - 1] as usize)?;
    }
    Some(Rtp {
        pt: b[1] & 0x7f,
        ts: u32::from_be_bytes(b[4..8].try_into().ok()?),
        ssrc: u32::from_be_bytes(b[8..12].try_into().ok()?),
        payload: b.get(start..end)?,
    })
}

#[cfg(test)]
pub fn sample(b: &[u8], enc: Encoding) -> f32 {
    match enc {
        Encoding::L24 => (i32::from_be_bytes([b[0], b[1], b[2], 0]) >> 8) as f32 / 8_388_608.0,
        Encoding::L16 => i16::from_be_bytes([b[0], b[1]]) as f32 / 32768.0,
    }
}

/// Makes one AES67 packet in `out`, which is used again each time so that nothing is allocated. `noise` is
/// where the dither for 16 bits has got to.
#[allow(clippy::too_many_arguments)] // they are the fields of the packet, in order
pub fn build_rtp(
    out: &mut Vec<u8>,
    pt: u8,
    seq: u16,
    ts: u32,
    ssrc: u32,
    enc: Encoding,
    audio: &[Frame],
    noise: &mut u32,
) {
    out.clear();
    out.extend([0x80, pt]);
    out.extend(seq.to_be_bytes());
    out.extend(ts.to_be_bytes());
    out.extend(ssrc.to_be_bytes());
    for f in audio {
        for v in f {
            match enc {
                Encoding::L24 => {
                    let s = (v * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
                    out.extend(&s.to_be_bytes()[1..]);
                }
                Encoding::L16 => {
                    // A tiny bit of noise (TPDF dither) hides the rounding to 16 bits.
                    let mut r = || {
                        *noise = noise.wrapping_mul(1664525).wrapping_add(1013904223);
                        (*noise >> 8) as f32 / (1u32 << 24) as f32
                    };
                    let d = r() - r();
                    let s = (v * 32768.0 + d).round().clamp(-32768.0, 32767.0) as i16;
                    out.extend(s.to_be_bytes());
                }
            }
        }
    }
}

// ---------- SDP ----------

/// What an SDP description says about a stream
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stream {
    pub name: String,
    pub address: Ipv4Addr,
    pub port: u16,
    pub payload_type: u8,
    pub encoding: Encoding,
    pub sample_rate: u32,
    pub channels: u16,
    pub packet_ms: f32,
}

/// Reads a stream's description. Other makers' equipment writes these, so it takes what it can use and
/// says plainly what it cannot.
pub fn parse_sdp(text: &str) -> Result<Stream, String> {
    let (mut name, mut session_ip, mut media_ip) = (String::new(), None, None);
    let (mut port, mut pt, mut map, mut ptime) = (None, None, None, 1.0f32);
    let mut media = 0; // 0 = before any m= line, 1 = in the first audio section, 2 = in a later one
    let ip = |v: &str| {
        v.split_whitespace()
            .nth(2)
            .and_then(|a| a.split('/').next())
            .and_then(|a| a.parse::<Ipv4Addr>().ok())
    };
    for line in text.lines().map(str::trim) {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k {
            "s" => name = v.trim().to_string(),
            "c" if media == 0 => session_ip = ip(v),
            "c" if media == 1 => media_ip = ip(v),
            "m" => {
                let mut p = v.split_whitespace();
                if port.is_none() && p.next() == Some("audio") {
                    port = p
                        .next()
                        .and_then(|x| x.split('/').next())
                        .and_then(|x| x.parse::<u16>().ok());
                    pt = p.nth(1).and_then(|x| x.parse::<u8>().ok());
                    media = 1;
                } else {
                    media = 2;
                }
            }
            "a" if media == 1 => {
                if let Some(r) = v.strip_prefix("rtpmap:") {
                    let mut p = r.split_whitespace();
                    if p.next().and_then(|x| x.parse::<u8>().ok()) == pt {
                        map = p.next().map(str::to_string);
                    }
                } else if let Some(p) = v.strip_prefix("ptime:") {
                    ptime = p.trim().parse().unwrap_or(1.0);
                }
            }
            _ => {}
        }
    }
    let map = map.ok_or("This description has no audio format line (rtpmap)")?;
    let mut m = map.split('/');
    let encoding = match m.next().map(str::to_ascii_uppercase).as_deref() {
        Some("L24") => Encoding::L24,
        Some("L16") => Encoding::L16,
        other => {
            return Err(format!(
                "Audio format {} is not supported (only L24 and L16)",
                other.unwrap_or("?")
            ));
        }
    };
    let sample_rate = m
        .next()
        .and_then(|x| x.parse().ok())
        .ok_or("The sample rate is missing")?;
    if !(32_000..=192_000).contains(&sample_rate) {
        return Err(format!("A sample rate of {sample_rate} is not supported"));
    }
    let channels: u16 = m
        .next()
        .map_or(Ok(1), str::parse)
        .map_err(|_| "The channel count is not a number")?;
    if channels == 0 || channels > 64 {
        return Err(format!("{channels} channels is not supported"));
    }
    Ok(Stream {
        name,
        address: media_ip
            .or(session_ip)
            .ok_or("The stream address is missing")?,
        port: port.filter(|p| *p > 0).ok_or("The port is missing")?,
        payload_type: pt.ok_or("The payload type is missing")?,
        encoding,
        sample_rate,
        channels,
        packet_ms: ptime.clamp(0.05, 20.0),
    })
}

/// `grandmaster` is the PTP clock's ID when locked to one. Without it the stream says it uses its own clock.
pub fn build_sdp(
    s: &Stream,
    from: Ipv4Addr,
    session: u32,
    grandmaster: Option<(&str, u8)>,
) -> String {
    let refclk = match grandmaster {
        Some((id, domain)) => format!("ptp=IEEE1588-2008:{id}:{domain}"),
        None => "local".into(),
    };
    let ttl = if s.address.is_multicast() { "/32" } else { "" };
    format!(
        "v=0\r\no=- {session} {session} IN IP4 {from}\r\ns={}\r\nc=IN IP4 {}{ttl}\r\nt=0 0\r\nm=audio {} RTP/AVP {}\r\na=rtpmap:{} {}/{}/{}\r\na=recvonly\r\na=ptime:{}\r\na=ts-refclk:{refclk}\r\na=mediaclk:direct=0\r\n",
        s.name.replace(['\r', '\n'], " "),
        s.address,
        s.port,
        s.payload_type,
        s.payload_type,
        s.encoding.name(),
        s.sample_rate,
        s.channels,
        s.packet_ms
    )
}

// ---------- SAP ----------

/// Returns (is a deletion, the announcement's ID, the SDP text).
pub fn parse_sap(b: &[u8]) -> Option<(bool, u64, &str)> {
    if b.len() < 8 || b[0] >> 5 != 1 || b[0] & 0b11 != 0 {
        return None; // wrong version, or encrypted/compressed
    }
    let addr = if b[0] & 0x10 != 0 { 16 } else { 4 };
    let id = u16::from_be_bytes([b[2], b[3]]) as u64;
    let origin = b
        .get(4..4 + addr)?
        .iter()
        .fold(0u64, |a, x| a.rotate_left(8) ^ *x as u64);
    let rest = std::str::from_utf8(b.get(4 + addr + 4 * b[1] as usize..)?).ok()?;
    let sdp = if rest.starts_with("v=0") {
        rest
    } else {
        rest.split_once('\0').map_or("", |x| x.1)
    };
    Some((b[0] & 4 != 0, (origin << 16) ^ id, sdp))
}

/// Announces a stream, or says that it has gone
pub fn build_sap(delete: bool, from: Ipv4Addr, sdp: &str) -> Vec<u8> {
    let hash = sdp
        .bytes()
        .fold(0x811cu16, |h, b| (h ^ b as u16).wrapping_mul(0x0193))
        | 1;
    let mut v = vec![0x20 | if delete { 4 } else { 0 }, 0];
    v.extend(hash.to_be_bytes());
    v.extend(from.octets());
    v.extend(b"application/sdp\0");
    v.extend(sdp.as_bytes());
    v
}

// ---------- PTPv2 (IEEE 1588-2008) ----------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PtpBody {
    /// Two-step clocks send the real time in a Follow_Up.
    Sync {
        two_step: bool,
        time: i64,
    },
    FollowUp {
        time: i64,
    },
    DelayResp {
        time: i64,
        to: [u8; 10],
    },
    /// `rank` sorts clocks the way the standard does: the lowest is the best.
    Announce {
        rank: [u8; 14],
        grandmaster: [u8; 8],
    },
}
/// The parts of a PTP message that matter here
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ptp {
    pub domain: u8,
    /// Which clock sent it, and from which of its ports
    pub source: [u8; 10],
    pub seq: u16,
    pub correction: i64, // nanoseconds
    pub body: PtpBody,
}

/// PTP's own way of writing a time, as nanoseconds
fn ptp_time(b: &[u8]) -> i64 {
    let secs = b[..6].iter().fold(0i64, |a, x| a << 8 | *x as i64);
    secs.wrapping_mul(1_000_000_000)
        .wrapping_add(u32::from_be_bytes([b[6], b[7], b[8], b[9]]) as i64)
}

/// Reads a PTP message. None = damaged, or a kind that is not needed here
pub fn parse_ptp(b: &[u8]) -> Option<Ptp> {
    if b.len() < 44 || b[1] & 15 != 2 {
        return None;
    }
    let time = ptp_time(&b[34..44]);
    let body = match b[0] & 15 {
        0 => PtpBody::Sync {
            two_step: b[6] & 2 != 0,
            time,
        },
        8 => PtpBody::FollowUp { time },
        9 => PtpBody::DelayResp {
            time,
            to: b.get(44..54)?.try_into().ok()?,
        },
        11 => {
            let a = b.get(47..61)?; // priority1, quality (4), priority2, grandmaster ID (8)
            PtpBody::Announce {
                rank: a.try_into().ok()?,
                grandmaster: a[6..14].try_into().ok()?,
            }
        }
        _ => return None,
    };
    Some(Ptp {
        domain: b[4],
        source: b[20..30].try_into().ok()?,
        seq: u16::from_be_bytes([b[30], b[31]]),
        correction: i64::from_be_bytes(b[8..16].try_into().ok()?) >> 16,
        body,
    })
}

/// The question "when does this reach you?"
pub fn build_delay_req(domain: u8, me: [u8; 10], seq: u16) -> [u8; 44] {
    let mut b = [0u8; 44];
    b[0] = 1;
    b[1] = 2;
    b[3] = 44;
    b[4] = domain;
    b[20..30].copy_from_slice(&me);
    b[30..32].copy_from_slice(&seq.to_be_bytes());
    b[32] = 1;
    b[33] = 0x7f;
    b
}

/// A clock's ID as it is usually written, such as 00-1D-C1-FF-FE-12-34-56
pub fn clock_id(id: &[u8]) -> String {
    id.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    const SDP: &str = "v=0\r\no=- 1 1 IN IP4 192.168.1.10\r\ns=Studio 1 PGM\r\nc=IN IP4 239.69.10.20/32\r\nt=0 0\r\nm=audio 5004 RTP/AVP 97\r\ni=2 channels: L, R\r\na=recvonly\r\na=rtpmap:97 L24/48000/2\r\na=ptime:1\r\na=ts-refclk:ptp=IEEE1588-2008:00-1D-C1-FF-FE-12-34-56:0\r\na=mediaclk:direct=0\r\n";

    #[test]
    fn sdp_reads_and_writes() {
        let s = parse_sdp(SDP).unwrap();
        assert_eq!(
            (s.name.as_str(), s.port, s.payload_type, s.channels),
            ("Studio 1 PGM", 5004, 97, 2)
        );
        assert_eq!(s.address, Ipv4Addr::new(239, 69, 10, 20));
        assert_eq!(
            parse_sdp(&build_sdp(&s, Ipv4Addr::LOCALHOST, 5, None)).unwrap(),
            s
        );
        assert!(
            build_sdp(&s, Ipv4Addr::LOCALHOST, 5, Some(("AA", 0)))
                .contains("ptp=IEEE1588-2008:AA:0")
        );
    }
    #[test]
    fn sdp_address_can_be_in_the_media_section() {
        let t = SDP
            .replace("c=IN IP4 239.69.10.20/32\r\n", "")
            .replace("a=recvonly", "c=IN IP4 239.1.2.3/15");
        assert_eq!(parse_sdp(&t).unwrap().address, Ipv4Addr::new(239, 1, 2, 3));
    }
    #[test]
    fn bad_sdp_is_an_error_not_a_crash() {
        for t in [
            "",
            "hello",
            "m=audio",
            "v=0\nm=audio 0 RTP/AVP 96\na=rtpmap:96 L24/48000/2",
            &SDP.replace("L24", "opus"),
            &SDP.replace("48000/2", "48000/0"),
            &SDP.replace("48000/2", "0/2"),
        ] {
            assert!(parse_sdp(t).is_err(), "{t}");
        }
    }
    #[test]
    fn sap_round_trip() {
        let p = build_sap(false, Ipv4Addr::new(10, 0, 0, 1), SDP);
        let (del, id, sdp) = parse_sap(&p).unwrap();
        assert!(!del && sdp == SDP);
        let (del, id2, _) = parse_sap(&build_sap(true, Ipv4Addr::new(10, 0, 0, 1), SDP)).unwrap();
        assert!(del && id == id2);
    }
    #[test]
    fn rtp_round_trip() {
        let (mut v, mut n) = (vec![], 1);
        build_rtp(
            &mut v,
            96,
            7,
            1234,
            99,
            Encoding::L24,
            &[[0.5, -0.25], [2.0, -2.0]],
            &mut n,
        );
        let r = parse_rtp(&v).unwrap();
        assert_eq!((r.pt, r.ts, r.ssrc, r.payload.len()), (96, 1234, 99, 12));
        let s: Vec<f32> = r
            .payload
            .chunks(3)
            .map(|c| sample(c, Encoding::L24))
            .collect();
        assert_eq!(&s[..2], &[0.5, -0.25]);
        assert!(s[2] > 0.99 && s[3] == -1.0);
    }
    #[test]
    fn junk_packets_never_crash() {
        let mut x = 9u32;
        for n in 0..20_000 {
            let mut b: Vec<u8> = (0..n % 90)
                .map(|_| {
                    x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                    (x >> 24) as u8
                })
                .collect();
            for first in [0x80, 0xb3, 0x20, 0x00, 0x08, 0x09, 0x0b] {
                if let Some(b) = b.first_mut() {
                    *b = first
                }
                if let Some(b) = b.get_mut(1) {
                    *b = 2
                }
                parse_rtp(&b);
                parse_sap(&b);
                parse_ptp(&b);
            }
        }
    }
}
