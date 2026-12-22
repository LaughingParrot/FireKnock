# Fortinet Auto Login

Logs you back in to Wi-Fi that uses a FortiGate login page, without a browser.
Built in Rust, for any standard FortiGate portal. BITS Pilani is a ready-made
preset.

> **In development.** The window and the background watcher work on Windows
> against a simulated portal. They haven't been tested on a real FortiGate, on
> macOS or on Linux yet. VPN handling, installers and the Android app are still
> to come. See the
> [design](docs/superpowers/specs/2026-12-23-rust-fortinet-login-design.md).

## Try it

You need [Rust](https://rustup.rs). On Windows, you also need the Visual Studio
C++ build tools.

```
cargo build --release
```

Join the Wi-Fi, then open `fortinet-ui` in `target/release`. It finds the portal,
tests your login and keeps you logged in, even after you close the window.

The app is two programs, which must stay in the same folder:

- `fortinet-ui` is the window. Open it to change settings or see what happened.
- `fortinet-watcher` runs in the background and does the logging in.

### Without the window

```
cd target/release
./fortinet-watcher add bits <username>
./fortinet-watcher set-password "BITS Pilani"
./fortinet-watcher run
```

For another network:

```
./fortinet-watcher add "My college" https://fw.example.edu:1003 <username>
```

If the portal uses its own certificate, run `trust "My college"` to look at it
and approve it. Run `fortinet-watcher help` for every command.

## Report a portal that doesn't work

While connected to the Wi-Fi and logged out, run `fortinet-watcher diagnose`. It
saves a report on the login page without logging in. Usernames and login tokens
are removed, but read it before sharing: it includes portal addresses and the
names of your network adapters.

## Privacy and safety

- Your password goes only to the exact portal address you added, and is kept in
  your system's password store.
- Certificates are always checked. You can approve one specific certificate, but
  you can't turn the check off.
- The app contacts only your portal, DNS and the check website, which you can
  change in the settings. It has no analytics.

## Development

```
cargo test
cargo clippy --all-targets
```

## Licence

[CC BY 4.0](LICENSE). Third-party libraries keep their own licences.

This project isn't affiliated with or endorsed by Fortinet, Inc. Fortinet and
FortiGate are trademarks of Fortinet, Inc.
