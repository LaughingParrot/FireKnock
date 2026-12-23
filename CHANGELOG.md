# Changelog

## 0.1.0 (2026-12-24)

A complete rewrite in Rust, now called FireKnock. This is a test version: it hasn't
been tried on a real Fortinet portal yet.

- Logs in with plain web requests, without a browser.
- Runs on Windows, macOS, Linux and Android.
- Made for any standard Fortinet portal, with BITS Pilani as a preset.
- Keeps passwords in the system's own password store.
- Warns when a VPN blocks the login, and says what to change.
- Has a window, a tray icon, a log, health checks and crash reports you can edit
  before sending.
- Installs and uninstalls on Windows in its own window. An install that fails leaves
  everything as it was.
- Can delete everything it has kept, from its settings or while uninstalling on
  Windows.
- Downloads are signed by GitHub, and the Android app with its own key.
- Is under the Apache License 2.0.

## 1.0.1 and earlier

The Python version, "Fortinet Auto WiFi-Login", for Windows and BITS Pilani only.
See the [releases](https://github.com/LaughingParrot/FireKnock/releases).
