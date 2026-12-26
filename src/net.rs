//! Small helpers for network sockets and adapters.
use socket2::{Domain, Protocol, Socket, Type};
use std::io::Result;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};

/// A network adapter with an IPv4 address
#[derive(serde::Serialize, Clone)]
pub struct Adapter {
    pub name: String,
    pub address: Ipv4Addr,
    /// Size of the adapter's own network, such as 24 for 192.168.1.x
    pub prefix: u8,
}

/// Every adapter that can be chosen, by name
pub fn adapters() -> Vec<Adapter> {
    let mut v: Vec<Adapter> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) if !a.ip.is_loopback() || cfg!(target_os = "linux") => {
                Some(Adapter {
                    name: i.name,
                    address: a.ip,
                    prefix: a.prefixlen,
                })
            }
            _ => None,
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// One address, or a range such as 192.168.1.0/24.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Range(u32, u8);
impl Range {
    /// Reads one, or gives None if it is not an address
    pub fn parse(s: &str) -> Option<Range> {
        let (a, n) = s.trim().split_once('/').unwrap_or((s.trim(), "32"));
        let n: u8 = n.parse().ok().filter(|n| (1..=32).contains(n))?;
        Some(Range(a.parse::<Ipv4Addr>().ok()?.into(), n))
    }
    /// Is this address in it?
    pub fn has(&self, ip: Ipv4Addr) -> bool {
        (self.0 ^ u32::from(ip)) >> (32 - self.1 as u32) == 0
    }
}

/// Who may connect: the listed addresses, or if there are none, the adapter's own network.
pub fn allowed(list: &[String], adapter: &str, ip: Ipv4Addr) -> Vec<Range> {
    if !list.is_empty() {
        return list.iter().filter_map(|r| Range::parse(r)).collect();
    }
    let n = adapters()
        .into_iter()
        .find(|a| a.name == adapter || a.address == ip)
        .map_or(24, |a| a.prefix.clamp(8, 32));
    vec![Range(ip.into(), n)]
}

/// The address of the adapter with this name. None = not connected
pub fn adapter_ip(name: &str) -> Option<Ipv4Addr> {
    if name.is_empty() {
        return None;
    }
    // An IP address works too, for the rare PC that does not list its adapters.
    if let Ok(ip) = name.parse() {
        return Some(ip);
    }
    adapters()
        .into_iter()
        .find(|a| a.name == name)
        .map(|a| a.address)
}

/// Is the cable in? Windows takes the address away when it is pulled out, so `adapter_ip` is enough there.
/// Linux keeps the address, and has to be asked.
pub fn cable_in(ip: Ipv4Addr) -> bool {
    if !cfg!(target_os = "linux") {
        return true;
    }
    let name = adapters().into_iter().find(|a| a.address == ip);
    name.and_then(|a| std::fs::read_to_string(format!("/sys/class/net/{}/carrier", a.name)).ok())
        .is_none_or(|c| c.trim() == "1")
}

/// A socket that receives `group` (or plain unicast, if it is not a multicast address) on one adapter.
pub fn multicast_rx(group: Ipv4Addr, port: u16, iface: Ipv4Addr) -> Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    s.set_recv_buffer_size(1 << 20).ok();
    #[cfg(target_os = "linux")]
    s.set_multicast_all_v4(false)?;
    s.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
    if group.is_multicast() {
        s.join_multicast_v4(&group, &iface)?;
    }
    set_tx(&s, iface)?;
    Ok(s.into())
}

/// A socket that sends out of one adapter
pub fn multicast_tx(iface: Ipv4Addr) -> Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.bind(&SocketAddrV4::new(iface, 0).into())?;
    set_tx(&s, iface)?;
    Ok(s.into())
}

/// How our packets leave: by which adapter, through how many routers, and marked as how urgent
fn set_tx(s: &Socket, iface: Ipv4Addr) -> Result<()> {
    s.set_multicast_if_v4(&iface)?;
    s.set_multicast_ttl_v4(32)?;
    s.set_tos_v4(34 << 2).ok(); // AES67's "expedited" marking for audio (AF41)
    Ok(())
}

#[cfg(test)]
#[test]
fn ranges() {
    let r = Range::parse("192.168.1.0/24").unwrap();
    assert!(r.has("192.168.1.77".parse().unwrap()) && !r.has("192.168.2.1".parse().unwrap()));
    let r = Range::parse("10.0.0.5").unwrap();
    assert!(r.has("10.0.0.5".parse().unwrap()) && !r.has("10.0.0.4".parse().unwrap()));
    for bad in ["", "x", "10.0.0.1/0", "10.0.0.1/33", "10.0.0/24", "::1"] {
        assert_eq!(Range::parse(bad), None, "{bad}");
    }
}
