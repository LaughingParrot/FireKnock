//! Networks on Android, which only lets apps see and choose them its own way.
use super::Adapter;
use socket2::Socket;
use std::ffi::{CString, c_char, c_int};
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::os::fd::AsRawFd;
use std::sync::Mutex;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Networks {
    /// Android's handle for the connected Wi-Fi or cable network.
    pub wifi: Option<u64>,
    /// Android found a login page there.
    pub captive: bool,
    /// Identifies that network.
    pub place: Option<String>,
    /// The adapter of the VPN this app has to use, if any.
    pub vpn: Option<String>,
}

static NOW: Mutex<Networks> = Mutex::new(Networks { wifi: None, captive: false, place: None, vpn: None });

/// Called by the app when Android reports a change.
pub fn set(networks: Networks) {
    let mut now = NOW.lock().unwrap();
    if *now != networks {
        *now = networks;
        drop(now);
        crate::wake::wake_here();
    }
}

pub fn adapters() -> Vec<Adapter> {
    let n = NOW.lock().unwrap().clone();
    let base = Adapter {
        index: 0,
        name: String::new(),
        label: String::new(),
        about: String::new(),
        physical: false,
        vpn: false,
        gateway: false,
        router: None,
        ipv4: vec![],
        dns: vec![],
        handle: 0,
    };
    let wifi = n.wifi.map(|handle| Adapter {
        // A new login page changes the name, so the watcher looks at once.
        name: format!("{handle}{}", if n.captive { " login page" } else { "" }),
        label: "Wi-Fi".into(),
        physical: true,
        gateway: true,
        router: n.place,
        handle,
        ..base.clone()
    });
    let vpn = n.vpn.map(|label| Adapter { name: label.clone(), label, vpn: true, ..base });
    wifi.into_iter().chain(vpn).collect()
}

/// Without a VPN, everything goes through the Wi-Fi. Otherwise Android could use
/// mobile data, which knows nothing about the login page.
pub fn usual_adapter() -> Option<Adapter> {
    let all = adapters();
    if all.iter().any(|a| a.vpn) { None } else { all.into_iter().find(|a| a.physical) }
}

#[link(name = "android")]
unsafe extern "C" {
    fn android_setsocknetwork(network: u64, fd: c_int) -> c_int;
    fn android_getaddrinfofornetwork(
        network: u64,
        node: *const c_char,
        service: *const c_char,
        hints: *const libc::addrinfo,
        res: *mut *mut libc::addrinfo,
    ) -> c_int;
}

pub fn bind(socket: &Socket, handle: u64) -> io::Result<()> {
    // SAFETY: the socket is open for the whole call.
    if unsafe { android_setsocknetwork(handle, socket.as_raw_fd()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// IPv4 addresses of a host, asked through one network.
pub fn resolve(host: &str, handle: u64) -> io::Result<Vec<IpAddr>> {
    let host = CString::new(host).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut list = std::ptr::null_mut();
    // SAFETY: a zeroed addrinfo is valid as hints. The list is read only when the
    // call succeeds, and freed once.
    unsafe {
        let hints = libc::addrinfo { ai_family: libc::AF_INET, ai_socktype: libc::SOCK_STREAM, ..std::mem::zeroed() };
        let code = android_getaddrinfofornetwork(handle, host.as_ptr(), std::ptr::null(), &hints, &mut list);
        if code != 0 {
            let error = io::Error::last_os_error();
            // A VPN that refuses must look refused, not like a missing host.
            return Err(if error.kind() == io::ErrorKind::PermissionDenied {
                error
            } else {
                io::Error::new(io::ErrorKind::NotFound, "host name not found")
            });
        }
        let mut found = Vec::new();
        let mut at = list;
        while let Some(entry) = at.as_ref() {
            if entry.ai_family == libc::AF_INET && !entry.ai_addr.is_null() {
                let a = &*entry.ai_addr.cast::<libc::sockaddr_in>();
                found.push(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)).into());
            }
            at = entry.ai_next;
        }
        libc::freeaddrinfo(list);
        Ok(found)
    }
}
