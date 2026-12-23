//! Whole logins against a fake Fortinet portal over real local connections.
use fireknock_core::config::{Check, Profile};
use fireknock_core::http::{Client, Cookies, NetError};
use fireknock_core::login::{Online, Outcome, check_online, log_in};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use url::Url;

const PASSWORD: &str = "p&ss=w rd+é";

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Script,
    Redirect,
    /// The form posts to another host.
    Stealing,
    /// The login page redirects to another host.
    SendsAway,
    Saml,
    /// Accepts the login but gives no keepalive link.
    NoKeepalive,
    /// Accepts the login but never opens the internet.
    StaysClosed,
    Garbage,
    Silent,
    Endless,
}

#[derive(Default)]
struct State {
    online: bool,
    requests: Vec<String>,
}

struct Fake {
    url: String,
    state: Arc<Mutex<State>>,
}

impl Fake {
    fn start(mode: Mode) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let (s, u) = (state.clone(), url.clone());
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                let (s, u) = (s.clone(), u.clone());
                std::thread::spawn(move || answer(c, mode, &u, &s));
            }
        });
        Self { url, state }
    }
    fn check(&self) -> Check {
        Check { url: format!("{}/generate_204", self.url), ..Check::default() }
    }
    fn profile(&self) -> Profile {
        Profile { allow_http: true, ..Profile::new("Test", &self.url, "student01") }
    }
    fn posts(&self) -> Vec<String> {
        self.state.lock().unwrap().requests.iter().filter(|r| r.starts_with("POST")).cloned().collect()
    }
    /// Checks, then logs in with whatever link the check found.
    fn run(&self, password: &str) -> Outcome {
        let link = match check_online(&client(), &self.check()) {
            Online::Portal(l) => Some(l),
            _ => None,
        };
        log_in(&client(), &self.check(), &self.profile(), password, link.as_ref())
    }
}

fn client() -> Client {
    Client::new(Duration::from_secs(2))
}

fn read_request(c: &mut impl Read) -> String {
    let (mut raw, mut b) = (Vec::new(), [0u8; 4096]);
    loop {
        let n = c.read(&mut b).unwrap_or(0);
        raw.extend_from_slice(&b[..n]);
        let text = String::from_utf8_lossy(&raw).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let want = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map_or(0, |n| n.parse().unwrap());
            if body.len() >= want {
                return text;
            }
        }
        if n == 0 {
            return text;
        }
    }
}

fn answer(mut c: TcpStream, mode: Mode, url: &str, state: &Mutex<State>) {
    let request = read_request(&mut c);
    let path = request.split(' ').nth(1).unwrap_or("").to_string();
    let online = {
        let mut s = state.lock().unwrap();
        s.requests.push(request.clone());
        s.online
    };
    let page =
        |extra: &str, body: String| format!("HTTP/1.1 200 OK\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len());
    let form = |action: &str| {
        format!(
            r#"<form action="{action}" method="post"><input type="hidden" name="4Tredir" value="http://x/?a=1&amp;b=2"><input type="hidden" name="magic" value="abc123"><input name="username"><input type="password" name="password"></form>"#
        )
    };
    let reply = match (request.starts_with("POST"), path.as_str()) {
        (false, "/generate_204") if online => "HTTP/1.1 204 No Content\r\n\r\n".into(),
        (false, "/generate_204") => match mode {
            Mode::Redirect => {
                format!("HTTP/1.1 302 Found\r\nLocation: {url}/fgtauth?abc123\r\nContent-Length: 0\r\n\r\n")
            }
            Mode::Garbage => page("", "<h1>Hotel Wi-Fi</h1>".into()),
            Mode::Silent => {
                std::thread::sleep(Duration::from_secs(5));
                return;
            }
            Mode::Endless => {
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
                while c.write_all(&[b'a'; 8192]).is_ok() {}
                return;
            }
            // No length: the reply ends when the connection closes.
            _ => format!("HTTP/1.1 200 OK\r\n\r\n<script>window.location=\"{url}/fgtauth?abc123\";</script>"),
        },
        (false, "/fgtauth?abc123" | "/login?") => match mode {
            Mode::Stealing => page("", form("http://localhost:9/")),
            Mode::SendsAway => "HTTP/1.1 302 Found\r\nLocation: http://localhost:9/login\r\n\r\n".into(),
            Mode::Saml => {
                page("", "<form action=/remote/saml/login><input type=hidden name=SAMLRequest></form>".into())
            }
            Mode::Garbage => page("", "<h1>Hotel Wi-Fi</h1>".into()),
            _ => page("Set-Cookie: sid=42; Path=/; HttpOnly\r\n", form("/")),
        },
        (true, "/") => {
            let body = request.split_once("\r\n\r\n").unwrap().1;
            let sent: Vec<_> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
            let field = |k: &str| sent.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
            let ok = field("magic") == Some("abc123")
                && field("username") == Some("student01")
                && field("password") == Some(PASSWORD)
                && field("4Tredir") == Some("http://x/?a=1&b=2")
                && request.contains("Cookie: sid=42\r\n");
            if !ok {
                page("", format!("<h2>Firewall authentication failed. Please try again.</h2>{}", form("/")))
            } else if mode == Mode::NoKeepalive {
                state.lock().unwrap().online = true;
                "HTTP/1.1 303 See Other\r\nLocation: http://x/?a=1\r\nContent-Length: 0\r\n\r\n".into()
            } else {
                let body = format!("<a href=\"/logout?77\">x</a><script>location.href=\"{url}/keepalive?77\"</script>");
                format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n", body.len())
            }
        }
        // Like the real portal, the session starts only when this page is opened.
        (false, "/keepalive?77") => {
            state.lock().unwrap().online = mode != Mode::StaysClosed;
            page("", "ok".into())
        }
        _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".into(),
    };
    let _ = c.write_all(reply.as_bytes());
}

#[test]
fn logs_in_when_the_portal_uses_a_script_or_a_redirect() {
    for mode in [Mode::Script, Mode::Redirect] {
        let fake = Fake::start(mode);
        assert!(matches!(fake.run(PASSWORD), Outcome::LoggedIn(Some(k)) if k.path() == "/keepalive"));
        assert_eq!(check_online(&client(), &fake.check()), Online::Yes);
        assert_eq!(fake.posts().len(), 1);
    }
}

#[test]
fn logs_in_from_the_login_path_alone() {
    let fake = Fake::start(Mode::Script);
    assert!(matches!(log_in(&client(), &fake.check(), &fake.profile(), PASSWORD, None), Outcome::LoggedIn(_)));
}

#[test]
fn logs_in_when_there_is_no_keepalive_page() {
    assert_eq!(Fake::start(Mode::NoKeepalive).run(PASSWORD), Outcome::LoggedIn(None));
}

#[test]
fn a_wrong_password_is_sent_once() {
    let fake = Fake::start(Mode::Script);
    assert_eq!(fake.run("wrong"), Outcome::Rejected);
    assert_eq!(fake.posts().len(), 1);
}

#[test]
fn nothing_is_sent_when_the_login_leads_elsewhere() {
    for mode in [Mode::Stealing, Mode::SendsAway, Mode::Saml] {
        let fake = Fake::start(mode);
        assert!(matches!(fake.run(PASSWORD), Outcome::Unsupported(_)));
        assert!(fake.posts().is_empty());
    }
}

#[test]
fn nothing_is_sent_to_a_portal_the_user_did_not_approve() {
    let (approved, other) = (Fake::start(Mode::Script), Fake::start(Mode::Script));
    let link = Url::parse(&format!("{}/fgtauth?abc123", other.url)).unwrap();
    assert!(matches!(
        log_in(&client(), &approved.check(), &approved.profile(), PASSWORD, Some(&link)),
        Outcome::Unsupported(_)
    ));
    assert!(other.state.lock().unwrap().requests.is_empty());
}

#[test]
fn an_unencrypted_portal_needs_permission() {
    let fake = Fake::start(Mode::Script);
    let profile = Profile { allow_http: false, ..fake.profile() };
    assert!(matches!(log_in(&client(), &fake.check(), &profile, PASSWORD, None), Outcome::Unsupported(_)));
    assert!(fake.state.lock().unwrap().requests.is_empty());
}

#[test]
fn unknown_pages_are_not_treated_as_wrong_passwords() {
    assert!(matches!(Fake::start(Mode::Garbage).run(PASSWORD), Outcome::NoForm(_)));
    assert!(matches!(Fake::start(Mode::StaysClosed).run(PASSWORD), Outcome::Unexpected(_)));
}

#[test]
fn slow_and_endless_replies_end() {
    let start = Instant::now();
    assert_eq!(check_online(&client(), &Fake::start(Mode::Silent).check()), Online::No(NetError::Timeout));
    assert!(matches!(check_online(&client(), &Fake::start(Mode::Endless).check()), Online::No(NetError::Protocol(_))));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[allow(deprecated)] // see `provider` in http.rs
/// An encrypted server with its own certificate, which closes without a proper ending.
fn tls_server() -> (Url, Arc<Mutex<Vec<String>>>) {
    let made = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("https://localhost:{}/", listener.local_addr().unwrap().port())).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for tcp in listener.incoming().flatten() {
            let conn = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut s = rustls::StreamOwned::new(conn, tcp);
            let request = read_request(&mut s);
            if !request.is_empty() {
                log.lock().unwrap().push(request);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\nhello");
            }
        }
    });
    (url, seen)
}

#[test]
fn only_the_approved_certificate_is_trusted() {
    let (url, seen) = tls_server();
    let get = |certificate: Option<String>| Client { certificate, ..client() }.get(&url, &mut Cookies::default());

    let Err(NetError::Certificate { fingerprint, .. }) = get(None) else {
        panic!("an unknown certificate was trusted")
    };
    assert_eq!(fingerprint.len(), 64);
    assert!(matches!(get(Some("0".repeat(64))), Err(NetError::Certificate { .. })));
    assert!(seen.lock().unwrap().is_empty(), "a request was sent before the certificate was checked");

    let r = get(Some(fingerprint.clone())).unwrap();
    assert_eq!((r.status, r.body.as_str()), (200, "hello"));
    assert_eq!(r.tls.unwrap().1, fingerprint);
}

/// A server that answers each path with fixed bytes, then closes.
fn canned(replies: Vec<(&'static str, String)>) -> (Url, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, base) = (seen.clone(), url.origin().ascii_serialization());
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let request = read_request(&mut c);
            let line = request.split(" HTTP").next().unwrap_or("").to_string();
            log.lock().unwrap().push(line.clone());
            if let Some((_, reply)) = replies.iter().find(|(start, _)| line.starts_with(start)) {
                let _ = c.write_all(reply.replace("BASE", &base).as_bytes());
            }
        }
    });
    (url, seen)
}

fn ok(body: &str) -> String {
    format!("HTTP/1.1 200 OK\r\n\r\n{body}")
}

const FORM: &str = "<form action=/><input type=hidden name=magic value=1><input name=username><input type=password name=password></form>";

/// Logs in to a canned portal and returns the outcome and the requests it saw.
fn attempt(replies: Vec<(&'static str, String)>, edit: impl FnOnce(&mut Profile)) -> (Outcome, Vec<String>) {
    let (url, seen) = canned(replies);
    let mut p = Profile { allow_http: true, ..Profile::new("Test", url.as_str().trim_end_matches('/'), "me") };
    edit(&mut p);
    let check = Check { url: format!("{url}204"), ..Check::default() };
    let outcome = log_in(&client(), &check, &p, PASSWORD, None);
    let seen = seen.lock().unwrap().clone();
    (outcome, seen)
}

#[test]
fn connections_that_fail_are_reported() {
    let get = |u: &str| client().get(&Url::parse(u).unwrap(), &mut Cookies::default());
    // Nothing listens there any more.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let start = Instant::now();
    assert!(matches!(get(&format!("http://127.0.0.1:{port}/")), Err(NetError::Connect(_) | NetError::Timeout)));
    assert!(start.elapsed() < Duration::from_secs(4));
    assert!(matches!(get("http://no-such-host.invalid/"), Err(NetError::Dns(_))));
    // Closes at once, answers half a header, or isn't a web server.
    for reply in ["", "HTTP/1.1 200 OK\r\nContent-", "SSH-2.0-OpenSSH_9.6\r\n"] {
        let (url, _) = canned(vec![("GET", reply.into())]);
        assert!(matches!(get(url.as_str()), Err(NetError::Protocol(_) | NetError::Connect(_))), "{reply:?}");
    }
    // An unencrypted server where an encrypted one is expected.
    let (url, _) = canned(vec![("", ok("hi"))]);
    assert!(get(&url.as_str().replace("http:", "https:")).is_err());
}

#[test]
fn works_over_ipv6() {
    let Ok(listener) = TcpListener::bind("[::1]:0") else { return };
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut c, _) = listener.accept().unwrap();
        let request = read_request(&mut c);
        c.write_all(b"HTTP/1.1 200 OK\r\n\r\nsix").unwrap();
        request
    });
    let r = client().get(&Url::parse(&format!("http://[::1]:{port}/a?b")).unwrap(), &mut Cookies::default()).unwrap();
    assert_eq!(r.body, "six");
    let request = server.join().unwrap();
    assert!(
        request.starts_with("GET /a?b HTTP/1.1\r\n") && request.contains(&format!("Host: [::1]:{port}\r\n")),
        "{request}"
    );
}

#[test]
fn a_check_website_with_its_own_rules() {
    let (url, _) = canned(vec![("GET /text", ok("All good")), ("GET /500", "HTTP/1.1 500 No\r\n\r\n".into())]);
    let ask = |path: &str, status, text: Option<&str>| {
        check_online(
            &client(),
            &Check { url: format!("{url}{path}"), status, text: text.map(Into::into), direct: true },
        )
    };
    assert_eq!(ask("text", 200, None), Online::Yes);
    assert_eq!(ask("text", 200, Some("good")), Online::Yes);
    assert!(matches!(ask("text", 200, Some("bad")), Online::Unclear(_)));
    assert!(matches!(ask("text", 204, None), Online::Unclear(_)));
    assert!(matches!(ask("500", 204, None), Online::Unclear(e) if e.contains("500")));
    assert!(matches!(
        check_online(&client(), &Check { url: "nonsense".into(), ..Check::default() }),
        Online::Unclear(_)
    ));
}

#[test]
fn a_portal_that_never_stops_redirecting() {
    let to = |p: &str| format!("HTTP/1.1 302 Found\r\nLocation: {p}\r\n\r\n");
    let (outcome, seen) = attempt(vec![("GET /a", to("/b")), ("GET /b", to("/a")), ("GET /login", to("/a"))], |_| {});
    assert!(matches!(outcome, Outcome::Unexpected(e) if e.contains("redirecting")));
    assert!(seen.len() < 10 && seen.iter().all(|r| r.starts_with("GET")), "{seen:?}");
}

#[test]
fn the_portal_dies_after_the_password() {
    // No answer to the password must not count as a wrong password.
    let (outcome, seen) = attempt(vec![("GET /login", ok(FORM))], |_| {});
    assert!(matches!(outcome, Outcome::Network(_)), "{outcome:?}");
    assert_eq!(seen.iter().filter(|r| r.starts_with("POST")).count(), 1);
    // The keepalive page that starts the session fails.
    let (outcome, _) =
        attempt(vec![("GET /login", ok(FORM)), ("POST", ok("<script>location='BASE/keepalive?1'</script>"))], |_| {});
    assert!(matches!(outcome, Outcome::Network(_)), "{outcome:?}");
}

#[test]
fn a_keepalive_link_elsewhere_is_not_opened() {
    let (outcome, seen) = attempt(
        vec![
            ("GET /login", ok(FORM)),
            ("POST", ok("<script>location='http://localhost:9/keepalive?1'</script>")),
            ("GET /204", ok("no")),
        ],
        |_| {},
    );
    assert!(matches!(outcome, Outcome::Unexpected(_)), "{outcome:?}");
    assert!(!seen.iter().any(|r| r.contains("keepalive")));
}

#[test]
fn a_portal_that_wants_a_code() {
    let (outcome, _) = attempt(vec![("GET /login", ok(FORM)), ("POST", ok("Enter your FortiToken code"))], |_| {});
    assert!(matches!(outcome, Outcome::Unsupported(_)), "{outcome:?}");
}

#[test]
fn chosen_field_names_and_extra_fields_are_sent() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let request = read_request(&mut c);
            if let Some(body) = request.strip_prefix("POST").and_then(|r| r.split("\r\n\r\n").nth(1)) {
                return url::form_urlencoded::parse(body.as_bytes()).into_owned().collect::<Vec<_>>();
            }
            let _ = c.write_all(ok(FORM).as_bytes());
        }
        vec![]
    });
    let mut p = Profile {
        allow_http: true,
        user_field: Some("u ser".into()),
        password_field: Some("code".into()),
        ..Profile::new("Test", &url, "zoë&a=b")
    };
    p.extra_fields = [("zone".into(), "a;b\r\nX: y".into()), ("code".into(), "must lose".into())].into();
    let _ = log_in(&client(), &Check { url: format!("{url}/204"), ..Check::default() }, &p, "", None);
    let sent = server.join().unwrap();
    let has =
        |k: &str, v: &str| sent.iter().filter(|(a, _)| a == k).map(|(_, b)| b.as_str()).collect::<Vec<_>>() == [v];
    assert!(has("u ser", "zoë&a=b") && has("code", "") && has("zone", "a;b\r\nX: y") && has("magic", "1"), "{sent:?}");
}

#[test]
fn a_missing_adapter_is_explained() {
    let (outcome, seen) = attempt(vec![], |p| p.adapter = Some("No such adapter".into()));
    assert!(matches!(outcome, Outcome::Network(NetError::Connect(e)) if e.contains("No such adapter")));
    assert!(seen.is_empty());
}
