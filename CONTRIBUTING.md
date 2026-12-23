# Contributing

Ideas, problem reports and code are welcome. The most useful help right now is
trying FireKnock on a real Fortinet portal and
[reporting what happens](README.md#report-a-portal-that-doesnt-work).

## Where things are

| Folder | Holds |
|---|---|
| `crates/core` | Portal reading, login, VPN handling, settings, logs and reports. No window code |
| `crates/watcher` | `fireknock-watcher`, the background program and its commands |
| `crates/ui` | `fireknock`, the window and tray icon, in [Slint](https://slint.dev) |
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
cargo run -p fireknock --example screens -- <folder>
```

## Making a release

1. Change the version in `Cargo.toml`, and "Unreleased" in the changelog.
2. Push a tag such as `v0.1.0`. GitHub builds, tests and signs the files, and makes a
   draft release.
3. Try the files, then publish the draft.

The Android app is signed only if the repository has the secrets
`ANDROID_KEYSTORE_BASE64` and `ANDROID_KEYSTORE_PASSWORD`. The key's name must be
`fireknock`. To sign on your own computer, set `ANDROID_KEYSTORE` (the file),
`ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEY_ALIAS`, then run
`./gradlew assembleRelease`.

## Rules

- A password goes only to the portal its owner approved. Never log one.
- Don't add a way to turn certificate checks off.
- Keep the background program small: it runs all day.

Contributions are published under the project's [licence](LICENSE).
