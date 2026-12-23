//! Checks whether the connected VPN lets this app talk straight to your Wi-Fi:
//! `cargo run -p fireknock-core --example past_vpn`
//!
//! After `--`, add `router:port` to try your router too, and an adapter's name if
//! it isn't found by itself.
//!
//! Sends a few small requests to public test pages and one connection to your
//! router. They hold nothing about you, and your IP address isn't shown.
use fireknock_core::config::Check;
use fireknock_core::http::{Client, Cookies};
use fireknock_core::login::check_online;
use fireknock_core::{net, vpn};
use std::time::{Duration, Instant};
use url::Url;

/// Cloudflare's page that says which way a request came.
const TRACE: &str = "http://www.cloudflare.com/cdn-cgi/trace";

fn main() {
    let adapters = net::adapters();
    println!("VPN: {}", vpn::connected(&adapters).unwrap_or("none".into()));
    let plain = Client::new(Duration::from_secs(5));
    let Some(wifi) = net::physical_adapter(std::env::args().nth(2).as_deref()) else {
        return println!("No Wi-Fi or cable with a router was found.");
    };
    let direct = Client { adapter: Some(wifi.clone()), ..plain.clone() };
    let mut seen = Vec::new();
    for (name, client) in [("Normal way", &plain), ("Past the VPN", &direct)] {
        let start = Instant::now();
        let online = check_online(client, &Check::default());
        println!("{name}: check website {online:?} in {} ms", start.elapsed().as_millis());
        match client.get(&Url::parse(TRACE).unwrap(), &mut Cookies::default()) {
            Ok(r) => {
                let line = |key: &str| r.body.lines().find_map(|l| l.strip_prefix(key)).unwrap_or("?").to_string();
                println!("{name}: Cloudflare sees warp={}", line("warp="));
                seen.push(line("ip="));
            }
            Err(e) => println!("{name}: {e}"),
        }
    }
    if let [a, b] = &seen[..] {
        println!("Seen under {} public address both ways", if a == b { "the same" } else { "a different" });
    }
    let host = std::env::args().nth(1);
    if let Some(host) = host {
        let (host, port) = host.rsplit_once(':').map_or((host.as_str(), 80), |(h, p)| (h, p.parse().unwrap_or(80)));
        for (name, client) in [("Normal way", &plain), ("Past the VPN", &direct)] {
            println!(
                "{name}: {} your router",
                if client.reach(host, port).is_ok() { "reached" } else { "couldn't reach" }
            );
        }
    }
}
