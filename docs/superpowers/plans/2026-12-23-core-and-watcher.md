# Login core and watcher: implementation plan

**Goal:** A tested command-line watcher that logs in to a FortiGate portal, plus
the `diagnose` tool to run on campus.

**Spec:** [design](../specs/2026-12-23-rust-fortinet-login-design.md), build
order steps 1 and 2. Later plans cover VPN states, the Slint window, packaging
and Android.

**Architecture:** `crates/core` is a library with no window code, so desktop and
Android can share it. `crates/watcher` is the background program and its
commands. Tests use a fake portal over real local connections.

**Changes to the spec:** the owner asked for the old project to be removed, so
the workspace is at the repository root instead of `rust/`, and git history is
the only copy of the Python version. The licence is CC BY 4.0.

## Decisions

- **TLS:** `rustls` with the operating system's certificate verifier. A public Go
  client already reaches the BITS portal with Go's defaults, which are similarly
  strict, so this should work there. `diagnose` confirms it.
- **HTTP:** a small HTTP/1.1 client on `socket2` and `httparse`, because requests
  need a chosen adapter, a fixed address and approval of one certificate.
- **Password key:** passwords are stored under username plus portal origin.
  Changing the scheme, host or port therefore finds no password.
- No async runtime.

## Global constraints

- A password is sent only to the exact approved scheme, host and port.
- No option ignores every certificate error.
- Passwords, usernames, tokens and cookies never reach logs or reports.
- Check every 60 s; every 5 s from 1 minute before to 2 minutes after expected
  expiry. Timeout 10 s. Retry waits 2, 4, 8, 16, then 30 s.
- Stop after 1 rejected login, or 5 unexpected pages.

## Review focus

- A form that posts to another host: nothing is sent.
- A portal that closes without a proper TLS ending: the reply is still read.
- `&amp;` and `\/` inside links and hidden fields: decoded correctly.
- An edited config with a mistake: the previous settings stay in use.
- A huge or endless reply: reading stops at a limit.

## Tasks

- [x] **1. Page parsing** (`core/src/portal.rs`): `find_link(text, "fgtauth")`,
  `parse_form(html) -> Option<Form>`, `redact(text, secrets)`.
- [x] **2. Settings** (`core/src/config.rs`): `Config`, `Profile`, defaults,
  `parse`, `validate`, BITS preset in `presets/`.
- [x] **3. HTTP client** (`core/src/http.rs`, `core/src/net.rs`): `Client::send`,
  adapter binding, DNS through an adapter, certificate approval by fingerprint.
- [x] **4. Login flow** (`core/src/login.rs`): `check_online`, `log_in`,
  `Outcome`. Tested against the fake portal in `core/tests/login.rs`.
- [x] **5. Timing** (`core/src/schedule.rs`): a pure state machine that takes
  the time as input and returns the next action.
- [x] **6. Watcher** (`watcher/src/main.rs`): `run`, `login`, `status`,
  `set-password`, `add`, `diagnose`; single copy, `state.json`, notifications.
- [x] **7. Check:** all tests, `clippy`, release size, and a run on this PC.

The tests pass and `diagnose` works on the development PC. **Still open: a real
login on campus.**
