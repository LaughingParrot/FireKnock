//! Network adapters, and sending requests through a chosen one.
use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

#[cfg(target_os = "android")]
pub mod phone;

#[derive(Debug, Clone, PartialEq)]
pub struct Adapter {
    pub index: u32,
    pub name: String,
    /// The name people see, such as `Wi-Fi`.
    pub label: String,
    /// All its names and its driver's description in lower case, to recognise VPNs.
    pub about: String,
    /// A real network card, not a VPN or virtual adapter.
    pub physical: bool,
    pub vpn: bool,
    pub gateway: bool,
    /// Identifies the router: its hardware address, or its IP address.
    pub router: Option<String>,
    pub ipv4: Vec<Ipv4Addr>,
    pub dns: Vec<IpAddr>,
    /// Android's name for the network this adapter leads to.
    #[cfg(target_os = "android")]
    pub handle: u64,
}

#[cfg(target_os = "android")]
pub use phone::adapters;

/// Adapters that are connected, leaving out loopback.
#[cfg(not(target_os = "android"))]
pub fn adapters() -> Vec<Adapter> {
    #[allow(unused_mut)]
    let mut all: Vec<Adapter> =
        netdev::get_interfaces()
            .into_iter()
            .filter(|i| connected(i) && !i.is_loopback())
            .map(|i| Adapter {
                index: i.index,
                about: names(&i),
                vpn: is_vpn(&i),
                router: i.gateway.as_ref().filter(|g| !g.ipv4.is_empty()).map(|g| {
                    if g.mac_addr.octets() == [0; 6] { g.ipv4[0].to_string() } else { g.mac_addr.to_string() }
                }),
                physical: i.is_physical() && !i.is_tun(),
                gateway: i.gateway.as_ref().is_some_and(|g| !g.ipv4.is_empty()),
                ipv4: i.ipv4.iter().map(|n| n.addr()).collect(),
                label: i.friendly_name.clone().unwrap_or_else(|| i.name.clone()),
                dns: dns_servers(
                    &i.dns_servers,
                    announced_dns(&i.name),
                    i.gateway.as_ref().map(|g| g.ipv4.as_slice()).unwrap_or_default(),
                ),
                name: i.name,
            })
            .collect();
    // A test with a pretended VPN must not notice the computer's own.
    #[cfg(all(debug_assertions, not(target_os = "android")))]
    if std::env::var_os("FIREKNOCK_TEST_VPN").is_some() {
        all.retain(|a| !a.vpn);
    }
    #[cfg(all(debug_assertions, not(target_os = "android")))]
    if let Some((label, _)) = pretend_vpn() {
        all.push(Adapter {
            index: 0,
            name: label.clone(),
            about: label.to_lowercase(),
            label,
            physical: false,
            vpn: true,
            gateway: false,
            router: None,
            ipv4: vec![],
            dns: vec![],
        });
    }
    all
}

/// Linux doesn't know the state of a tunnel, such as WireGuard's or OpenVPN's, and
/// says so instead of `up`.
#[cfg(not(target_os = "android"))]
fn connected(i: &netdev::Interface) -> bool {
    i.is_oper_up()
        || cfg!(target_os = "linux") && i.is_up() && i.oper_state == netdev::interface::state::OperState::Unknown
}

/// The servers to ask past a VPN. Some VPNs, such as Cloudflare WARP, set every
/// adapter's server to one of their own on this device, which can't be reached
/// through the Wi-Fi. Then the server the network announced is used, or the
/// router, which usually answers too.
#[cfg(not(target_os = "android"))]
fn dns_servers(set: &[IpAddr], announced: Vec<IpAddr>, routers: &[Ipv4Addr]) -> Vec<IpAddr> {
    let mut all: Vec<IpAddr> = Vec::new();
    for ip in set.iter().copied().chain(announced).chain(routers.iter().map(|r| IpAddr::V4(*r))) {
        if !ip.is_loopback() && !ip.is_unspecified() && !all.contains(&ip) {
            all.push(ip);
        }
    }
    all
}

/// The DNS servers a Wi-Fi network gave when the computer joined it.
#[cfg(windows)]
fn announced_dns(adapter: &str) -> Vec<IpAddr> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |t: &str| t.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide(&format!("SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters\\Interfaces\\{adapter}"));
    let mut text = [0u16; 512];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: both names end with a zero, and `size` is the buffer's size in bytes.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            wide("DhcpNameServer").as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if result != 0 {
        return vec![];
    }
    let text = String::from_utf16_lossy(&text[..(size as usize / 2).min(text.len())]);
    text.trim_end_matches('\0').split([' ', ',']).filter_map(|ip| ip.parse().ok()).collect()
}

#[cfg(not(any(windows, target_os = "android")))]
fn announced_dns(_: &str) -> Vec<IpAddr> {
    vec![]
}

/// For tests, and only in debug builds: the file named by `FIREKNOCK_TEST_VPN`
/// holds a VPN's name, then `open` or `blocked`.
#[cfg(all(debug_assertions, not(target_os = "android")))]
pub(crate) fn pretend_vpn() -> Option<(String, bool)> {
    let text = std::fs::read_to_string(std::env::var_os("FIREKNOCK_TEST_VPN")?).ok()?;
    let (name, state) = text.trim().split_once('\n')?;
    Some((name.trim().into(), state.trim() == "open"))
}

#[cfg(not(target_os = "android"))]
fn names(i: &netdev::Interface) -> String {
    [Some(&i.name), i.friendly_name.as_ref(), i.description.as_ref()]
        .into_iter()
        .flatten()
        .map(|n| n.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Recognises a connected VPN by its adapter's type and name.
#[cfg(not(target_os = "android"))]
fn is_vpn(i: &netdev::Interface) -> bool {
    use netdev::interface::types::InterfaceType as T;
    if !i.ipv4.iter().any(|n| !n.addr().is_link_local()) {
        return false; // macOS always has some idle tunnels
    }
    let names = names(i);
    let has = |list: &[&str]| list.iter().any(|w| names.contains(w));
    // Used by virtual machines and containers.
    if has(&["hyper-v", "vethernet", "vmware", "virtualbox", "docker", "wsl", "virbr", "veth"])
        || i.name.starts_with("br-")
    {
        return false;
    }
    let tunnel = i.is_tun() || matches!(i.if_type, T::Tunnel | T::Ppp | T::ProprietaryVirtual);
    tunnel
        || has(&[
            "vpn",
            "warp",
            "wireguard",
            "wintun",
            "tap-windows",
            "nordlynx",
            "mullvad",
            "proton",
            "tailscale",
            "zerotier",
            "anyconnect",
            "fortinet",
            "globalprotect",
            "wg0",
        ])
}

/// The adapter that leads to the portal: the named one, or a physical one with a gateway.
pub fn physical_adapter(name: Option<&str>) -> Option<Adapter> {
    adapters().into_iter().find(|a| match name {
        Some(n) => a.label.eq_ignore_ascii_case(n) || a.name.eq_ignore_ascii_case(n),
        None => a.physical && a.gateway,
    })
}

/// Makes a socket use one adapter, whatever routes a VPN has set.
fn bind_to(socket: &Socket, adapter: &Adapter, v4: bool) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{
            IP_UNICAST_IF, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF, SOCKET_ERROR, setsockopt,
        };
        // IPv4 wants the index in network byte order, IPv6 in host order.
        let (level, option, value) = if v4 {
            (IPPROTO_IP, IP_UNICAST_IF, adapter.index.to_be())
        } else {
            (IPPROTO_IPV6, IPV6_UNICAST_IF, adapter.index)
        };
        // SAFETY: the socket is open, and the pointer and length describe `value`.
        let result = unsafe { setsockopt(socket.as_raw_socket() as _, level, option, (&raw const value).cast(), 4) };
        if result == SOCKET_ERROR { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
    #[cfg(target_os = "android")]
    {
        let _ = v4;
        phone::bind(socket, adapter.handle)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = v4;
        socket.bind_device(Some(adapter.name.as_bytes()))
    }
    #[cfg(target_vendor = "apple")]
    {
        let index = std::num::NonZeroU32::new(adapter.index);
        if v4 { socket.bind_device_by_index_v4(index) } else { socket.bind_device_by_index_v6(index) }
    }
}

pub(crate) fn connect(
    addr: SocketAddr,
    adapter: Option<&Adapter>,
    timeout: Duration,
) -> io::Result<std::net::TcpStream> {
    #[cfg(target_os = "android")]
    let usual = phone::usual_adapter();
    #[cfg(target_os = "android")]
    let adapter = adapter.or(usual.as_ref());
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if let Some(a) = adapter {
        bind_to(&socket, a, addr.is_ipv4())?;
    }
    socket.connect_timeout(&addr.into(), timeout)?;
    Ok(socket.into())
}

/// Finds a host's addresses. With an adapter, asks that adapter's own DNS server,
/// because a VPN's DNS may be unreachable while the firewall blocks it.
pub fn resolve(host: &str, adapter: Option<&Adapter>, timeout: Duration) -> io::Result<Vec<IpAddr>> {
    if let Ok(ip) = host.trim_matches(['[', ']']).parse() {
        return Ok(vec![ip]);
    }
    #[cfg(target_os = "android")]
    if let Some(a) = adapter.cloned().or_else(phone::usual_adapter) {
        return phone::resolve(host, a.handle);
    }
    let Some(adapter) = adapter else {
        return Ok((host, 0).to_socket_addrs()?.map(|a| a.ip()).collect());
    };
    let mut last = io::Error::new(io::ErrorKind::NotFound, "this adapter has no IPv4 DNS server");
    let servers: Vec<_> = adapter.dns.iter().filter(|d| d.is_ipv4()).take(3).collect();
    for server in &servers {
        match query(host, SocketAddr::new(**server, 53), adapter, timeout / servers.len() as u32) {
            Ok(found) if !found.is_empty() => return Ok(found),
            Ok(_) => last = io::Error::new(io::ErrorKind::NotFound, "host name not found"),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn query(host: &str, server: SocketAddr, adapter: &Adapter, timeout: Duration) -> io::Result<Vec<IpAddr>> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    bind_to(&socket, adapter, true)?;
    let socket: UdpSocket = socket.into();
    socket.connect(server)?;
    let id = random_id();
    socket.send(&question(host, id)?)?;
    let until = Instant::now() + timeout;
    let mut buffer = [0u8; 1500];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        socket.set_read_timeout(Some(left))?;
        let size = socket.recv(&mut buffer)?;
        if let Some(found) = answers(&buffer[..size], id) {
            return Ok(found);
        }
    }
}

/// The standard library seeds each `RandomState` from the system's random source.
fn random_id() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    std::hash::RandomState::new().build_hasher().finish() as u16
}

fn question(host: &str, id: u16) -> io::Result<Vec<u8>> {
    let mut out = id.to_be_bytes().to_vec();
    out.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]); // ask for recursion, one question
    for part in host.trim_end_matches('.').split('.') {
        if part.is_empty() || part.len() > 63 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid host name"));
        }
        out.push(part.len() as u8);
        out.extend(part.as_bytes());
    }
    out.extend([0, 0, 1, 0, 1]); // end of name, type A, class IN
    Ok(out)
}

/// IPv4 answers in a DNS reply. `None` if this isn't the reply to our question.
fn answers(p: &[u8], id: u16) -> Option<Vec<IpAddr>> {
    let u16_at = |i: usize| Some(u16::from_be_bytes([*p.get(i)?, *p.get(i + 1)?]));
    if u16_at(0)? != id || p.get(2)? & 0x80 == 0 {
        return None;
    }
    let skip_name = |mut i: usize| loop {
        match *p.get(i)? {
            0 => return Some(i + 1),
            n if n >= 0xC0 => return Some(i + 2),
            n => i += n as usize + 1,
        }
    };
    let mut at = 12;
    for _ in 0..u16_at(4)? {
        at = skip_name(at)? + 4;
    }
    let mut found = Vec::new();
    for _ in 0..u16_at(6)? {
        // A cut-off reply still gives the answers read so far.
        let Some(i) = skip_name(at) else { break };
        let (Some(kind), Some(len)) = (u16_at(i), u16_at(i + 8)) else { break };
        if kind == 1
            && let Some(&[a, b, c, d]) = p.get(i + 10..i + 14)
        {
            found.push(Ipv4Addr::new(a, b, c, d).into());
        }
        at = i + 10 + len as usize;
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "android"))]
    #[test]
    fn a_vpns_own_dns_server_is_not_asked_past_it() {
        let ip = |t: &str| t.parse::<IpAddr>().unwrap();
        let router = [Ipv4Addr::new(192, 168, 29, 1)];
        // As Cloudflare WARP sets it.
        assert_eq!(
            dns_servers(&[ip("127.0.2.2"), ip("::1")], vec![ip("172.24.2.71")], &router),
            [ip("172.24.2.71"), ip("192.168.29.1")]
        );
        assert_eq!(dns_servers(&[ip("192.168.29.1")], vec![ip("192.168.29.1")], &router), [ip("192.168.29.1")]);
        assert!(dns_servers(&[ip("0.0.0.0")], vec![], &[]).is_empty());
    }

    #[test]
    fn reads_dns_replies() {
        let mut reply = question("fw.example.edu", 7).unwrap();
        reply[2] = 0x81;
        reply[7] = 2;
        reply.extend([0xC0, 12, 0, 5, 0, 1, 0, 0, 0, 9, 0, 2, 0xC0, 12]); // an alias first
        reply.extend([0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 172, 24, 3, 254]);
        assert_eq!(answers(&reply, 7), Some(vec![IpAddr::from([172, 24, 3, 254])]));
        assert_eq!(answers(&reply, 8), None, "a reply to someone else's question");
        for cut in 0..reply.len() {
            let _ = answers(&reply[..cut], 7); // must not panic
        }
    }

    #[test]
    fn rejects_invalid_host_names() {
        assert!(question("a..b", 1).is_err());
        assert!(question(&"a".repeat(64), 1).is_err());
    }

    #[test]
    fn damaged_dns_replies_never_panic_or_hang() {
        let mut seed = 3u64;
        for size in 0..300 {
            for _ in 0..50 {
                let mut p: Vec<u8> = (0..size)
                    .map(|_| {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        (seed >> 40) as u8
                    })
                    .collect();
                if size > 2 {
                    (p[0], p[1], p[2]) = (0, 7, 0x80);
                }
                let _ = answers(&p, 7);
            }
        }
        // Names that point at themselves.
        let mut p = question("a", 7).unwrap();
        (p[2], p[6], p[7]) = (0x80, 0xff, 0xff);
        p.extend([0xC0, 12].repeat(200));
        let _ = answers(&p, 7);
    }

    #[test]
    fn addresses_need_no_lookup() {
        for host in ["10.0.0.1", "[::1]", "::1"] {
            assert_eq!(resolve(host, None, Duration::from_secs(1)).unwrap().len(), 1, "{host}");
        }
    }
}
