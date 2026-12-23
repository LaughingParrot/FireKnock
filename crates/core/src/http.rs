//! A small HTTP/1.1 client. It can use a chosen adapter and trust one approved
//! certificate, and it never follows redirects by itself.
use crate::net::{self, Adapter};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use sha2::{Digest, Sha256};
use std::fmt;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use url::Url;

const MAX_BODY: usize = 1 << 20;
const MAX_HEAD: usize = 64 << 10;

#[derive(Debug, Clone, PartialEq)]
pub enum NetError {
    Dns(String),
    /// The system refused the connection, which usually means a firewall or VPN rule.
    Blocked,
    Timeout,
    Connect(String),
    /// The certificate isn't trusted. Holds its fingerprint so a user can approve it.
    Certificate {
        fingerprint: String,
        reason: String,
    },
    Protocol(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Dns(e) => write!(f, "couldn't look up the address: {e}"),
            Self::Blocked => write!(f, "a VPN or firewall on this device blocked the connection"),
            Self::Timeout => write!(f, "no answer in time"),
            Self::Connect(e) => write!(f, "couldn't connect: {e}"),
            Self::Certificate { reason, .. } => write!(f, "the certificate isn't trusted: {reason}"),
            Self::Protocol(e) => write!(f, "couldn't read the reply: {e}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Client {
    pub timeout: Duration,
    /// Send through this adapter instead of the system's choice.
    pub adapter: Option<Adapter>,
    /// Connect here instead of looking up the host. The certificate is still
    /// checked against the host name.
    pub address: Option<IpAddr>,
    /// Trust exactly this certificate instead of checking it normally.
    pub certificate: Option<String>,
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub address: IpAddr,
    /// TLS version and certificate fingerprint, if encrypted.
    pub tls: Option<(String, String)>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Name and value pairs for one login.
#[derive(Debug, Default)]
pub struct Cookies(Vec<(String, String)>);

impl Cookies {
    fn keep(&mut self, response: &Response) {
        for (_, v) in response.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")) {
            if let Some((name, value)) = v.split(';').next().and_then(|c| c.split_once('=')) {
                let name = name.trim().to_string();
                self.0.retain(|(n, _)| *n != name);
                self.0.push((name, value.trim().to_string()));
            }
        }
    }
}

impl Client {
    pub fn new(timeout: Duration) -> Self {
        Self { timeout, adapter: None, address: None, certificate: None }
    }

    pub fn get(&self, url: &Url, cookies: &mut Cookies) -> Result<Response, NetError> {
        self.send("GET", url, None, cookies)
    }

    pub fn post(&self, url: &Url, form: &str, cookies: &mut Cookies) -> Result<Response, NetError> {
        self.send("POST", url, Some(form), cookies)
    }

    /// Opens and closes a connection, sending nothing. Returns the address used.
    pub fn reach(&self, host: &str, port: u16) -> Result<IpAddr, NetError> {
        self.connect(host, port, Instant::now() + self.timeout).map(|(_, ip)| ip)
    }

    fn send(&self, method: &str, url: &Url, form: Option<&str>, cookies: &mut Cookies) -> Result<Response, NetError> {
        let start = Instant::now();
        crate::crash::beat(&format!("asking {}", url.origin().ascii_serialization()));
        let result = self.send_once(method, url, form, cookies);
        crate::log::debug(crate::log::Part::Internet, || {
            let how = self.adapter.as_ref().map_or(String::new(), |a| format!(" through {}", a.label));
            let result = match &result {
                Ok(r) => format!("status {} from {}, {} bytes", r.status, r.address, r.body.len()),
                Err(e) => e.to_string(),
            };
            format!("{method} {url}{how}: {result}, {} ms", start.elapsed().as_millis())
        });
        result
    }

    fn send_once(
        &self,
        method: &str,
        url: &Url,
        form: Option<&str>,
        cookies: &mut Cookies,
    ) -> Result<Response, NetError> {
        let until = Instant::now() + self.timeout;
        let host = url.host_str().ok_or_else(|| NetError::Protocol("address has no host".into()))?;
        let port = url.port_or_known_default().unwrap_or(80);
        let (tcp, address) = self.connect(host, port, until)?;
        let mut stream = Timed { tcp, until };

        let mut head = format!("{method} {}", url.path());
        // Keep a bare `?`: Fortinet's own login path is `/login?`.
        if let Some(q) = url.query() {
            head += &format!("?{q}");
        }
        head += &format!(" HTTP/1.1\r\nHost: {host}");
        if let Some(p) = url.port() {
            head += &format!(":{p}");
        }
        head += "\r\nUser-Agent: Mozilla/5.0 (compatible; fortinet-auto-login)\r\nAccept: text/html,*/*\r\nAccept-Encoding: identity\r\nConnection: close\r\n";
        if !cookies.0.is_empty() {
            let list: Vec<_> = cookies.0.iter().map(|(k, v)| format!("{k}={v}")).collect();
            head += &format!("Cookie: {}\r\n", list.join("; "));
        }
        if let Some(f) = form {
            head += &format!("Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n", f.len());
        }
        let request = head + "\r\n" + form.unwrap_or("");

        let (raw, tls) = if url.scheme() == "https" {
            let verifier = Arc::new(Verifier::new(self.certificate.clone())?);
            let mut conn = tls_connection(host, verifier.clone())?;
            while conn.is_handshaking() {
                conn.complete_io(&mut stream).map_err(|e| match verifier.failure() {
                    Some(error) => error,
                    None => io_error(e),
                })?;
            }
            let version = conn.protocol_version().map_or("unknown".into(), |v| format!("{v:?}"));
            let mut secure = StreamOwned::new(conn, stream);
            (exchange(&mut secure, &request)?, Some((version, verifier.seen())))
        } else {
            (exchange(&mut stream, &request)?, None)
        };
        let response = parse(&raw, address, tls)?;
        cookies.keep(&response);
        Ok(response)
    }

    fn connect(&self, host: &str, port: u16, until: Instant) -> Result<(TcpStream, IpAddr), NetError> {
        let found = match self.address {
            Some(a) => vec![a],
            None => {
                net::resolve(host, self.adapter.as_ref(), self.timeout).map_err(|e| NetError::Dns(e.to_string()))?
            }
        };
        let mut last = NetError::Dns("host name not found".into());
        for ip in found.iter().copied().take(4) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(NetError::Timeout);
            }
            // Leave time to try another address if this one is dead.
            let wait = if found.len() > 1 { left.min(self.timeout / 2) } else { left };
            match net::connect(SocketAddr::new(ip, port), self.adapter.as_ref(), wait) {
                Ok(tcp) => return Ok((tcp, ip)),
                Err(e) => last = io_error(e),
            }
        }
        Err(last)
    }
}

fn io_error(e: io::Error) -> NetError {
    match e.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => NetError::Timeout,
        ErrorKind::PermissionDenied => NetError::Blocked,
        _ => NetError::Connect(e.to_string()),
    }
}

/// A connection with one deadline for everything, so a slow reply can't run forever.
struct Timed {
    tcp: TcpStream,
    until: Instant,
}
impl Timed {
    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(ErrorKind::TimedOut.into()) } else { Ok(Some(left)) }
    }
}
impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(self.left()?)?;
        self.tcp.read(buf)
    }
}
impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(self.left()?)?;
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// Sends the request and reads until the reply is complete.
fn exchange(stream: &mut (impl Read + Write), request: &str) -> Result<Vec<u8>, NetError> {
    stream.write_all(request.as_bytes()).and_then(|()| stream.flush()).map_err(io_error)?;
    let (mut raw, mut chunk) = (Vec::new(), [0u8; 8192]);
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(raw),
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            // Some portals drop the connection without ending it properly.
            Err(e)
                if !raw.is_empty()
                    && matches!(
                        e.kind(),
                        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                    ) =>
            {
                return Ok(raw);
            }
            Err(e) => return Err(io_error(e)),
        }
        if raw.len() > MAX_HEAD + MAX_BODY {
            return Err(NetError::Protocol("reply is too large".into()));
        }
        if complete(&raw)? {
            return Ok(raw);
        }
    }
}

struct Head {
    status: u16,
    headers: Vec<(String, String)>,
    length: usize,
}

impl Head {
    fn value(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    fn chunked(&self) -> bool {
        self.value("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    }
    fn content_length(&self) -> Option<usize> {
        self.value("content-length").and_then(|v| v.trim().parse().ok())
    }
    fn no_body(&self) -> bool {
        matches!(self.status, 204 | 304)
    }
}

/// `None` until all the headers have arrived. Skips interim replies, such as
/// `100 Continue`, which come before the real one.
fn read_head(raw: &[u8]) -> Result<Option<Head>, NetError> {
    let mut skipped = 0;
    loop {
        match read_one_head(&raw[skipped..])? {
            Some(h) if (100..200).contains(&h.status) => skipped += h.length,
            head => return Ok(head.map(|h| Head { length: skipped + h.length, ..h })),
        }
    }
}

fn read_one_head(raw: &[u8]) -> Result<Option<Head>, NetError> {
    let mut space = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Response::new(&mut space);
    match r.parse(raw).map_err(|e| NetError::Protocol(e.to_string()))? {
        httparse::Status::Partial if raw.len() > MAX_HEAD => Err(NetError::Protocol("headers are too large".into())),
        httparse::Status::Partial => Ok(None),
        httparse::Status::Complete(length) => Ok(Some(Head {
            status: r.code.unwrap_or(0),
            headers: r
                .headers
                .iter()
                .map(|h| (h.name.to_string(), String::from_utf8_lossy(h.value).into_owned()))
                .collect(),
            length,
        })),
    }
}

fn complete(raw: &[u8]) -> Result<bool, NetError> {
    let Some(head) = read_head(raw)? else { return Ok(false) };
    let body = &raw[head.length..];
    Ok(if head.no_body() {
        true
    } else if head.chunked() {
        unchunk(body).1
    } else {
        head.content_length().is_some_and(|n| body.len() >= n)
    })
}

fn parse(raw: &[u8], address: IpAddr, tls: Option<(String, String)>) -> Result<Response, NetError> {
    if raw.is_empty() {
        return Err(NetError::Protocol("the reply was empty".into()));
    }
    let head = read_head(raw)?.ok_or_else(|| NetError::Protocol("the reply was cut off".into()))?;
    let mut body = &raw[head.length..];
    let joined;
    if head.no_body() {
        body = &[];
    } else if head.chunked() {
        joined = unchunk(body).0;
        body = &joined;
    } else if let Some(n) = head.content_length() {
        body = &body[..n.min(body.len())];
    }
    Ok(Response {
        status: head.status,
        body: String::from_utf8_lossy(body).into_owned(),
        headers: head.headers,
        address,
        tls,
    })
}

/// Joins a chunked body. The flag is true once the final chunk has arrived.
fn unchunk(mut body: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    while let Ok(httparse::Status::Complete((at, size))) = httparse::parse_chunk_size(body) {
        if size == 0 {
            return (out, true);
        }
        let rest = &body[at..];
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        out.extend_from_slice(&rest[..size.min(rest.len())]);
        match size.checked_add(2).and_then(|n| rest.get(n..)) {
            Some(next) => body = next,
            None => break,
        }
    }
    (out, false)
}

fn tls_connection(host: &str, verifier: Arc<Verifier>) -> Result<ClientConnection, NetError> {
    let tls = |e: rustls::Error| NetError::Protocol(e.to_string());
    let config = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(tls)?
        .dangerous() // the name covers every custom verifier; ours is stricter, not looser
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    let name = ServerName::try_from(host.trim_matches(['[', ']']).to_string())
        .map_err(|e| NetError::Protocol(e.to_string()))?;
    ClientConnection::new(Arc::new(config), name).map_err(tls)
}

// `ring` is marked deprecated only for lacking post-quantum key exchange, which
// Fortinet portals don't offer. It keeps the program small and easy to build.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Checks certificates with the operating system, or accepts exactly the one
/// certificate the user approved. Remembers what it saw.
#[derive(Debug)]
struct Verifier {
    system: rustls_platform_verifier::Verifier,
    approved: Option<String>,
    seen: Mutex<(String, Option<String>)>,
}

impl Verifier {
    fn new(approved: Option<String>) -> Result<Self, NetError> {
        let system =
            rustls_platform_verifier::Verifier::new(provider()).map_err(|e| NetError::Protocol(e.to_string()))?;
        Ok(Self { system, approved, seen: Mutex::default() })
    }
    fn seen(&self) -> String {
        self.seen.lock().unwrap().0.clone()
    }
    fn failure(&self) -> Option<NetError> {
        let (fingerprint, reason) = self.seen.lock().unwrap().clone();
        reason.map(|reason| NetError::Certificate { fingerprint, reason })
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer,
        chain: &[CertificateDer],
        name: &ServerName,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fingerprint: String = Sha256::digest(cert).iter().map(|b| format!("{b:02x}")).collect();
        let result = match &self.approved {
            Some(a) if a.eq_ignore_ascii_case(&fingerprint) => Ok(ServerCertVerified::assertion()),
            Some(_) => Err(rustls::Error::General("it is not the certificate you approved".into())),
            None => self.system.verify_server_cert(cert, chain, name, ocsp, now),
        };
        *self.seen.lock().unwrap() = (fingerprint, result.as_ref().err().map(ToString::to_string));
        result
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.system.verify_tls12_signature(m, c, d)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.system.verify_tls13_signature(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.system.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_chunks_and_knows_when_they_end() {
        assert_eq!(unchunk(b"3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n"), (b"abcde".to_vec(), true));
        assert_eq!(unchunk(b"3\r\nabc\r\n5\r\nde"), (b"abcde".to_vec(), false));
        assert!(!unchunk(b"FFFFFFFFFFFFFFFF\r\nab").1);
        assert_eq!(unchunk(b"zz"), (vec![], false));
    }

    #[test]
    fn knows_when_a_reply_is_complete() {
        assert!(!complete(b"HTTP/1.1 200 OK\r\nContent-Le").unwrap());
        assert!(!complete(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nab").unwrap());
        assert!(complete(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc").unwrap());
        assert!(complete(b"HTTP/1.1 204 No Content\r\n\r\n").unwrap());
        assert!(!complete(b"HTTP/1.1 200 OK\r\n\r\nabc").unwrap(), "must wait for the connection to close");
    }

    fn read(raw: &[u8]) -> Result<Response, NetError> {
        parse(raw, [127, 0, 0, 1].into(), None)
    }

    #[test]
    fn skips_an_interim_reply() {
        let raw = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi";
        assert!(!complete(&raw[..25]).unwrap(), "the real reply is still to come");
        let r = read(raw).unwrap();
        assert_eq!((r.status, r.body.as_str()), (200, "hi"));
    }

    #[test]
    fn reads_odd_replies() {
        for (raw, status, body) in [
            ("HTTP/1.0 200 OK\r\n\r\nhi", 200, "hi"),
            ("HTTP/1.1 200\r\nContent-Length: 2\r\n\r\nhi and more", 200, "hi"),
            ("HTTP/1.1 200 OK\r\ncontent-length: 99\r\n\r\nshort", 200, "short"),
            ("HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\nhi", 200, "hi"),
            ("HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999999\r\n\r\nhi", 200, "hi"),
            ("HTTP/1.1 204 No Content\r\nContent-Length: 5\r\n\r\nhello", 204, ""),
            (
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: Chunked\r\nContent-Length: 1\r\n\r\n2;x=y\r\nhi\r\n0\r\n\r\n",
                200,
                "hi",
            ),
        ] {
            let r = read(raw.as_bytes()).unwrap();
            assert_eq!((r.status, r.body.as_str()), (status, body), "{raw}");
        }
        assert_eq!(read(b"HTTP/1.1 200 OK\r\n\r\n\xff\xfe").unwrap().body, "\u{fffd}\u{fffd}");
        for bad in ["", "HTTP/1.1 200 OK\r\nA: b", "SSH-2.0-OpenSSH_9\r\n", "\0\0\0\0", "HTTP/1.1 abc OK\r\n\r\n"] {
            assert!(read(bad.as_bytes()).is_err(), "{bad:?}");
        }
        let many = format!("HTTP/1.1 200 OK\r\n{}\r\n", "A: b\r\n".repeat(65));
        assert!(read(many.as_bytes()).is_err());
        let endless = format!("HTTP/1.1 200 OK\r\nA: {}", "b".repeat(MAX_HEAD));
        assert!(complete(endless.as_bytes()).is_err(), "endless headers");
    }

    #[test]
    fn damaged_replies_never_panic() {
        let whole =
            b"HTTP/1.1 200 OK\r\nSet-Cookie: a=b; Path=/\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        for i in 0..whole.len() {
            for flip in 1..=255u8 {
                let mut raw = whole.to_vec();
                raw[i] ^= flip;
                let _ = (complete(&raw), read(&raw), complete(&whole[..i]));
            }
        }
    }

    #[test]
    fn cookies_are_replaced_and_kept_apart() {
        let mut c = Cookies::default();
        c.keep(&read(b"HTTP/1.1 200 OK\r\nSet-Cookie: a=1; Path=/\r\nset-cookie: b = 2\r\nSet-Cookie: broken\r\nSet-Cookie:\r\n\r\n").unwrap());
        c.keep(&read(b"HTTP/1.1 200 OK\r\nSet-Cookie: a=x=y\r\n\r\n").unwrap());
        assert_eq!(c.0, [("b".into(), "2".into()), ("a".into(), "x=y".into())]);
    }
}
