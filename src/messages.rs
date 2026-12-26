//! Tells other equipment what is playing, and when there is a problem: a studio clock, a text display, a
//! logging program. Each one has its own queue, so one that is broken never holds up another.
//!
//! `app::monitor` notices what has changed and calls `Post::tell`. That puts it in the queue of each place
//! it should go to, and `look_after` sends it from there on a thread of its own.

use crate::app::Unit;
use crate::settings::{Format, Message, Via};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// How long other equipment has to answer
const WAIT: Duration = Duration::from_secs(3);

/// What a message is about. Each has a text of its own in the settings.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Song,
    Stopped,
    Problem,
    ProblemOver,
}
/// Everything a message can mention.
#[derive(Clone, Default, Debug)]
pub struct Facts {
    pub station: String,
    pub name: String,
    pub artist: String,
    pub title: String,
    pub seconds: f64,
    pub problem: String,
}

/// Makes text safe inside a web address or a form
fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
/// Puts the facts into a template in one go, so a song called "{artist}" cannot confuse it. Every value is
/// made safe for where it is going, so a quote mark in a title can never break the message.
fn fill(template: &str, f: &Facts, safe: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out += &rest[..i];
        rest = &rest[i..];
        let value = rest.find('}').and_then(|e| {
            let v = match &rest[1..e] {
                "station" => f.station.clone(),
                "name" => f.name.clone(),
                "artist" => f.artist.clone(),
                "title" => f.title.clone(),
                "seconds" => format!("{:.0}", f.seconds),
                "problem" => f.problem.clone(),
                "time" => crate::app::iso(crate::app::now_ms()),
                _ => return None,
            };
            Some((v, e + 1))
        });
        match value {
            Some((v, n)) => {
                // A stray new line would look like a second command.
                let v: String = v
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                out += &safe(&v);
                rest = &rest[n..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}
/// One message, ready to send
fn body(m: &Message, template: &str, f: &Facts) -> String {
    match m.format {
        Format::Text => fill(template, f, str::to_string),
        Format::Form => fill(template, f, url_encode),
        Format::Json => fill(template, f, |v| {
            let q = serde_json::to_string(v).unwrap();
            q[1..q.len() - 1].to_string()
        }),
    }
}

/// The computer's name (and port), and the path. Only plain http: there is no certificate to go by.
fn split_url(u: &str) -> Result<(&str, &str), String> {
    let r = u
        .strip_prefix("http://")
        .ok_or("the address must start with http://")?;
    let (host, path) = r.find('/').map_or((r, "/"), |i| (&r[..i], &r[i..]));
    if host.is_empty() || u.contains(char::is_whitespace) || !u.is_ascii() {
        return Err("that is not a valid web address".into());
    }
    Ok((host, path))
}
/// Does it end in a port, such as :3310?
fn has_port(a: &str) -> bool {
    a.rsplit_once(':')
        .is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok_and(|p| p > 0))
}
/// Could messages be sent with these settings? Used before they are saved.
pub fn check(m: &Message) -> Result<(), String> {
    let name = if m.name.trim().is_empty() {
        "Messages"
    } else {
        m.name.trim()
    };
    let e = |t: &str| Err(format!("{name}: {t}"));
    let all = [&m.song, &m.stopped, &m.problem, &m.problem_over];
    if m.name.chars().count() > 40
        || m.address.len() > 500
        || all.iter().any(|t| t.chars().count() > 1000)
    {
        return e("that is too long");
    }
    if m.address.is_empty() {
        return if m.enabled {
            e("the address is empty")
        } else {
            Ok(())
        };
    }
    match m.via {
        Via::Get | Via::Post => {
            if let Err(t) = split_url(&m.address) {
                return e(&t);
            }
            if m.via == Via::Get && !m.address.contains("{message}") {
                return e("put {message} in the web address, where the message should go");
            }
        }
        Via::Tcp | Via::Udp if !has_port(&m.address) => {
            return e("the address should look like 192.168.1.50:3310");
        }
        _ => {}
    }
    Ok(())
}

/// Sends one message, and says what came back.
fn send(m: &Message, text: &str) -> Result<String, String> {
    let e = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
            "no answer after 3 seconds".to_string()
        }
        std::io::ErrorKind::ConnectionRefused => {
            "nothing is listening at that address and port".to_string()
        }
        _ => e.to_string(),
    };
    let connect = |to: &str| -> Result<TcpStream, String> {
        let a = to.to_socket_addrs().map_err(e)?.next();
        let s =
            TcpStream::connect_timeout(&a.ok_or("that address was not found")?, WAIT).map_err(e)?;
        s.set_read_timeout(Some(WAIT)).ok();
        s.set_write_timeout(Some(WAIT)).ok();
        Ok(s)
    };
    match m.via {
        Via::Udp => {
            let s = UdpSocket::bind("0.0.0.0:0").map_err(e)?;
            s.set_broadcast(true).ok();
            s.send_to(text.as_bytes(), &m.address).map_err(e)?;
            Ok("Sent. UDP gives no reply, so check the other end".into())
        }
        Via::Tcp => {
            let mut s = connect(&m.address)?;
            s.write_all(format!("{text}\r\n").as_bytes()).map_err(e)?;
            Ok("Sent".into())
        }
        Via::Get | Via::Post => {
            let (host, path) = split_url(&m.address)?;
            let to = if has_port(host) {
                host.to_string()
            } else {
                format!("{host}:80")
            };
            let mut s = connect(&to)?;
            let head = "Connection: close\r\nUser-Agent: Jackfield-Emergency-Tape";
            let r = if m.via == Via::Get {
                let path = path.replace("{message}", &url_encode(text));
                format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{head}\r\n\r\n")
            } else {
                let kind = match m.format {
                    Format::Json => "application/json",
                    Format::Form => "application/x-www-form-urlencoded",
                    Format::Text => "text/plain; charset=utf-8",
                };
                format!(
                    "POST {path} HTTP/1.1\r\nHost: {host}\r\n{head}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n{text}",
                    text.len()
                )
            };
            s.write_all(r.as_bytes()).map_err(e)?;
            let mut b = [0u8; 512];
            let n = s.read(&mut b).map_err(e)?;
            let first = String::from_utf8_lossy(&b[..n]);
            let first = first.lines().next().unwrap_or("").to_string();
            match first.split(' ').nth(1).and_then(|c| c.parse::<u16>().ok()) {
                Some(200..=399) => Ok(format!("It replied: {first}")),
                _ => Err(format!("it replied: {first}")),
            }
        }
    }
}

/// The text that the settings have for this
fn template(m: &Message, w: What) -> &str {
    match w {
        What::Song => &m.song,
        What::Stopped => &m.stopped,
        What::Problem => &m.problem,
        What::ProblemOver => &m.problem_over,
    }
}
/// Sends a made-up message, for the Test buttons, and says how it went
pub fn test(station: String, m: &Message, w: What) -> Result<String, String> {
    check(&Message {
        enabled: true,
        ..m.clone()
    })?;
    if template(m, w).is_empty() {
        return Err("That message is empty, so there is nothing to send".into());
    }
    let f = Facts {
        station,
        name: "Test Artist - Test Title".into(),
        artist: "Test Artist".into(),
        title: "Test Title".into(),
        seconds: 180.0,
        problem: "This is only a test".into(),
    };
    let text = body(m, template(m, w), &f);
    Ok(format!("{}. Sent: {text}", send(m, &text)?))
}

/// Where to send it, what it is about, and the facts to fill in. The settings go with it, so a change to them
/// never affects a message that is already in the queue.
type Job = (Message, What, Facts);
/// Sends the messages for one place, one at a time, until `Post` lets go of the queue
fn look_after(u: Arc<Unit>, rx: Receiver<Job>) {
    let mut failing = false;
    while let Ok(mut j) = rx.recv() {
        let mut waiting = VecDeque::new();
        loop {
            // After a delay, only the newest song matters. Problems are always sent.
            while let Ok(n) = rx.try_recv() {
                waiting.push_back(n);
            }
            let old = j.1 == What::Song
                && waiting
                    .iter()
                    .any(|n: &Job| matches!(n.1, What::Song | What::Stopped));
            if !old {
                let text = body(&j.0, template(&j.0, j.1), &j.2);
                let mut r = send(&j.0, &text);
                if r.is_err() {
                    std::thread::sleep(Duration::from_millis(500));
                    r = send(&j.0, &text);
                }
                // The address is never logged, because it could hold a password.
                if r.is_err() != failing {
                    failing = r.is_err();
                    let n = &j.0.name;
                    match r {
                        Err(_) => u.log("warning", format!("Could not send a message to \"{n}\"")),
                        Ok(_) => u.log("info", format!("\"{n}\" is answering again")),
                    }
                }
            }
            let Some(next) = waiting.pop_front() else {
                break;
            };
            j = next;
        }
    }
}

/// Sends out what has changed. Dropping this ends its threads once their queues are empty.
#[derive(Default)]
pub struct Post(HashMap<(usize, Via, String), Sender<Job>>);
impl Post {
    /// Puts a message in the queue of every place that wants to know. `f` is what it can mention.
    pub fn tell(&mut self, u: &Arc<Unit>, all: &[Message], w: What, f: &Facts) {
        for (i, m) in all.iter().enumerate() {
            if !m.enabled || template(m, w).is_empty() {
                continue;
            }
            let q = self
                .0
                .entry((i, m.via, m.address.clone()))
                .or_insert_with(|| {
                    let (tx, rx) = channel();
                    let u = u.clone();
                    crate::app::thread("messages", move || look_after(u, rx));
                    tx
                });
            q.send((m.clone(), w, f.clone())).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_song_title_can_never_break_a_message() {
        let f = Facts {
            artist: "A \"B\" & C\r\nSTOP".into(),
            title: "{artist} 100%".into(),
            ..Default::default()
        };
        let m = |format| Message {
            format,
            ..Default::default()
        };
        let j = body(&m(Format::Json), r#"{"a":"{artist}","t":"{title}"}"#, &f);
        let j: serde_json::Value = serde_json::from_str(&j).unwrap();
        assert_eq!(j["a"], "A \"B\" & C  STOP");
        assert_eq!(j["t"], "{artist} 100%");
        assert_eq!(
            body(&m(Format::Form), "title={title}&artist={artist}", &f),
            "title=%7Bartist%7D%20100%25&artist=A%20%22B%22%20%26%20C%20%20STOP"
        );
        assert_eq!(
            body(&m(Format::Text), "{title} {nothing} {", &f),
            "{artist} 100% {nothing} {"
        );
    }
    #[test]
    fn mistakes_are_explained() {
        let m = |via, a: &str| Message {
            name: "Clock".into(),
            enabled: true,
            via,
            address: a.into(),
            ..Default::default()
        };
        assert!(check(&m(Via::Tcp, "10.0.0.1:3310")).is_ok());
        assert!(check(&m(Via::Get, "http://10.0.0.1/a?m={message}")).is_ok());
        for bad in [
            m(Via::Tcp, "10.0.0.1"),
            m(Via::Post, "https://x/"),
            m(Via::Get, "http://x/"),
            m(Via::Udp, ""),
        ] {
            assert!(check(&bad).unwrap_err().starts_with("Clock: "));
        }
    }
}
