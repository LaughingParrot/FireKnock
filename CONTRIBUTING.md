# Contributing

Ideas, problem reports and code are welcome. The most useful help right now is
trying FireKnock on a real Fortinet portal and
[reporting what happens](README.md#report-a-portal-that-doesnt-work).

## Where things are

| Folder | Holds |
|---|---|
| `crates/core` | Portal reading, login, VPN handling, settings, logs and reports. No window code |
| `crates/watcher` | `fortinet-watcher`, the background program and its commands |
| `crates/ui` | `fortinet-ui`, the window and tray icon, in [Slint](https://slint.dev) |
| `crates/android` | Connects the Rust code to Android |
| `android` | The Android app's own part, in Kotlin |
| `presets` | Ready-made networks |
| `docs` | The [design](docs/design.md) and the README's pictures |

## Before you send a change

```
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

GitHub runs the same checks on Windows, macOS and Linux, and builds the Android
app. The tests use a fake portal, so they need neither a Fortinet network nor a
password.

To see every screen without clicking through the app:

```
cargo run -p fortinet-ui --example screens -- <folder>
```

## Rules

- A password goes only to the portal its owner approved. Never log one.
- Don't add a way to turn certificate checks off.
- Keep the background program small: it runs all day.

Contributions are published under the project's [licence](LICENSE).
