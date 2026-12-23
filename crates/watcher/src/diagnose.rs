//! A report on the portal and network. Sends no username or password.
use crate::watch::client;
use fireknock_core::config::Config;
use fireknock_core::http::{Client, Cookies, Response};
use fireknock_core::net::{self, Adapter};
use fireknock_core::portal::{find_link, needs_other_sign_in, parse_form, redact};
use std::fmt::Write;
use std::time::Instant;
use url::Url;

pub fn report(config: &Config) -> String {
    let mut out = format!(
        "FireKnock {} diagnose\nSystem: {} {}\n\nAdapters\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    for a in net::adapters() {
        let _ = writeln!(
            out,
            "  {}: physical {}, gateway {}, IPv4 DNS servers {}",
            a.label,
            a.physical,
            a.gateway,
            a.dns.iter().filter(|d| d.is_ipv4()).count()
        );
    }
    let mut names: Vec<_> = config.profiles.iter().map(|p| p.adapter.as_deref()).collect();
    names.push(None);
    let direct = names.into_iter().find_map(net::physical_adapter);
    let mut routes: Vec<(String, Option<Adapter>)> = vec![("Normal route".into(), None)];
    match direct {
        Some(a) => routes.push((format!("Directly through {}", a.label), Some(a))),
        None => out += "\nNo physical adapter with a gateway was found.\n",
    }
    for (name, adapter) in routes {
        let client = Client { adapter, ..client(config) };
        let _ = writeln!(out, "\n{name}");
        fetch(&mut out, &client, "Check website", &config.check.url);
        for p in &config.profiles {
            let client = Client { certificate: p.certificate.clone(), ..client.clone() };
            fetch(
                &mut out,
                &client,
                &format!("{} login page", p.name),
                &format!("{}{}", p.portal.trim_end_matches('/'), p.login_path),
            );
        }
    }
    let secrets: Vec<_> = config.profiles.iter().map(|p| p.username.as_str()).collect();
    redact(&out, &secrets)
}

fn fetch(out: &mut String, client: &Client, name: &str, address: &str) {
    let _ = writeln!(out, "  {name}: {address}");
    let Ok(mut url) = Url::parse(address) else {
        *out += "    invalid address\n";
        return;
    };
    let mut cookies = Cookies::default();
    for _ in 0..3 {
        let start = Instant::now();
        let r = match client.get(&url, &mut cookies) {
            Ok(r) => r,
            Err(e) => {
                let _ = writeln!(out, "    failed after {} ms: {e}", start.elapsed().as_millis());
                if let fireknock_core::http::NetError::Certificate { fingerprint, .. } = e {
                    let _ = writeln!(out, "    certificate fingerprint: {fingerprint}");
                }
                return;
            }
        };
        let _ = writeln!(
            out,
            "    status {} from {} in {} ms, {} bytes",
            r.status,
            r.address,
            start.elapsed().as_millis(),
            r.body.len()
        );
        if let Some((version, fingerprint)) = &r.tls {
            let _ = writeln!(out, "    {version}, certificate {fingerprint}");
        }
        describe(out, &r);
        // Follow the portal's own link once, to describe its login form.
        let found =
            r.header("location").and_then(|l| find_link(l, "fgtauth")).or_else(|| find_link(&r.body, "fgtauth"));
        match found.and_then(|l| url.join(&l).ok()) {
            Some(next) if next != url && parse_form(&r.body).is_none() => {
                let _ = writeln!(out, "    leads to {next}");
                url = next;
            }
            _ => return,
        }
    }
}

fn describe(out: &mut String, r: &Response) {
    if let Some(l) = r.header("location") {
        let _ = writeln!(out, "    redirects to {l}");
    }
    if let Some(f) = parse_form(&r.body) {
        let hidden: Vec<_> = f.hidden.iter().map(|(k, _)| k.as_str()).collect();
        let _ = writeln!(
            out,
            "    Fortinet login form: sends to \"{}\", hidden fields {hidden:?}, username field \"{}\", password field \"{}\"",
            f.action, f.user_field, f.password_field
        );
    } else if !r.body.is_empty() {
        *out += if needs_other_sign_in(&r.body) {
            "    uses another sign-in system\n"
        } else {
            "    no Fortinet login form\n"
        };
    }
    for page in ["keepalive", "logout"] {
        if find_link(&r.body, page).is_some() {
            let _ = writeln!(out, "    contains a {page} link");
        }
    }
}
