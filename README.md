# <img src="crates/ui/icons/icon.png" width="48" align="top" alt=""> FireKnock

**Your Fortinet Wi-Fi login, on autopilot.**

FireKnock logs you in to Fortinet captive portals automatically, with your own
account and without a browser. It's built in Rust, for Windows, macOS, Linux and
Android, and made for any standard Fortinet portal. BITS Pilani is a ready-made
preset.

- **Logs you back in** when the portal logs you out, and shows the time left.
- **Keeps your password safe:** it stays in your system's password store and goes
  only to the portal you approved.
- **Works with a VPN on** where the VPN allows it, and tells you what to change
  where it doesn't.
- **Stays small:** no browser, no analytics, and close to no processor use while
  idle.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/demo-dark.gif">
  <img src="docs/images/demo-light.gif" alt="Setting up a network: the app finds the portal, shows its certificate, tests the login and then shows the time left">
</picture>

This is the real app on Windows with a simulated portal. Long waits are shortened.

> **Not yet tested on a real Fortinet portal.** So far, logins have been tested only
> against a simulated portal, on Windows and in an Android emulator. On Ubuntu and
> macOS, it builds and the background part's tests pass, but nobody has tried the
> window or the tray icon there. It hasn't run on a real phone either. See the
> [design](docs/design.md).

## More pictures

**On a phone**

| First start | Sign in | Status | Activity |
|---|---|---|---|
| ![The notice that lists what the app sends](docs/images/phone-welcome.png) | ![The sign-in page, which says the password stays on the device](docs/images/phone-sign-in.png) | ![The Status page on a phone](docs/images/phone-status.png) | ![The Activity page, with the health of each part](docs/images/phone-activity.png) |

**In the system tray**

![The tray icon's menu: status, Open, Log in now, Pause, and Quit](docs/images/tray-menu.png)

## Install

Download the file for your system from the
[releases page](https://github.com/LaughingParrot/FireKnock/releases). FireKnock
versions that start with 0 are test versions. Releases 1.0.0 and 1.0.1 are the old
Python app.

| System | File | To install |
|---|---|---|
| Windows (64-bit) | `.exe` | Open it. It installs for your account only and needs no administrator |
| macOS (Apple silicon) | `.dmg` | Open it and drag FireKnock to Applications |
| Debian, Ubuntu 22.04 or later | `.deb` | `sudo apt install ./<file>` |
| Other Linux (64-bit Intel or AMD) | `.AppImage` | Allow it to run as a program, then open it |
| Android 9 or later | `.apk` | Open it, and allow your browser or file app to install apps |

Windows and macOS may warn that they don't know the developer, because the app has no
paid certificate. [Check the download](#signatures) first. Then choose **More info > Run
anyway** on Windows, or **System Settings > Privacy & Security > Open Anyway** on macOS.

Join the Wi-Fi, then open FireKnock. It finds the portal, tests your login and keeps
you logged in, even after you close the window.

While it's logging you in, the app has an icon in the system tray, or the menu bar
on macOS. The icon shows the status when you point at it, and its menu can log in
now, pause or quit. Windows may put it behind the **^** arrow; drag it out to keep
it in sight. Some Linux desktops, such as GNOME, show tray icons only with an
extension. Without one, open the app again to get the window back.

On Android, a notification shows while automatic login is on. If your phone stops the
app in the background, turn off battery optimisation for it in Android's settings.

To update, install the new version over the old one. Your networks and passwords
stay.

### Uninstall

Your networks and passwords are kept unless you delete them, so you can install the
app again later.

- **Windows:** open **Settings > Apps > Installed apps** and uninstall FireKnock. To
  delete your passwords, networks and logs too, turn on **Also delete my data**.
- **macOS and Linux:** open **Settings > Delete everything** in the app first. It
  deletes your passwords, networks and logs, and stops the app from starting at
  sign-in. Then move the app to the Bin, delete the AppImage, or run
  `sudo apt remove fireknock`.
- **Android:** uninstall it like any app. Android deletes everything with it.

### Signatures

An app you build yourself has none of these, except the macOS seal.

| File | Signed with |
|---|---|
| Every download | GitHub's signature, which proves it was built from this repository |
| Android app | FireKnock's own key, so only its real updates install over it |
| macOS app | A seal without an Apple account. macOS can tell if it was changed, but not who made it |
| Windows installer | No certificate yet. Windows can warn about an unknown publisher |

To check a download, use the [GitHub CLI](https://cli.github.com):

```
gh attestation verify <file> --repo LaughingParrot/FireKnock
```

## Share a network

Open a network's settings and copy its **Share** line. Others can paste it during
setup, where the portal address goes. It has no username or password.

## Without the window

Use `fireknock-watcher`, in the folder where the app is installed or built:

```
./fireknock-watcher add bits <username>
./fireknock-watcher set-password "BITS Pilani"
./fireknock-watcher run
```

For another network:

```
./fireknock-watcher add "My college" https://fw.example.edu:1003 <username>
```

If the portal uses its own certificate, run `trust "My college"` to look at it
and approve it. Run `fireknock-watcher help` for every command.

## Using a VPN

Logins go straight through your Wi-Fi or cable, past the VPN, so you can leave
the VPN on. Some VPNs block this with a kill switch. The app then warns you and
shows the portal's address, so you can add it to the VPN's exceptions (often
called split tunnelling). It carries on by itself once the portal can be
reached. Until then, automatic login doesn't work with that VPN.

For Mullvad, Proton VPN, Tailscale, WireGuard and Cloudflare WARP, the warning
names the setting to change. Often it's the one that allows your local network,
because most portals have a private address.

Cloudflare WARP has been tested on Windows: portals with a private address can be
reached while it's connected, and public ones need an exclusion.

## When something goes wrong

**Help** in the app shows how each part is doing, such as the internet, portal,
passwords and notifications, with the recent log. Without the window, use
`fireknock-watcher health` and `fireknock-watcher log`.

If the app crashed or a login keeps failing, it offers a report the next time you
open it. You can edit the report, send it or dismiss it. Sending opens a filled-in
issue on GitHub in your browser, and nothing is public until you submit it there.
Names, addresses and usernames are taken out first, but read it before you submit.
You can also suggest an idea, report a problem or offer to help from **Help**.

## Report a portal that doesn't work

While connected to the Wi-Fi and logged out, run `fireknock-watcher diagnose`. It
saves a report on the login page without logging in. Usernames and login tokens
are removed, but read it before sharing: it includes portal addresses and the
names of your network adapters.

## Privacy and safety

- Your password goes only to the exact portal address you added, and is kept in
  your system's password store. On Android, it's encrypted with a key held by
  Android Keystore.
- Certificates are always checked. You can approve one specific certificate, but
  you can't turn the check off.
- The app contacts only your portal, DNS and the check website, which you can
  change in the settings. It has no analytics. When you first open it, it lists
  what it sends, and it does nothing until you agree.
- Logs, crash reports and settings stay on your device, in your account's
  own app folder.
- Every build checks the app's libraries for known weaknesses.

## Build it yourself

You need [Rust](https://rustup.rs). On Windows, you also need the Visual Studio C++
build tools.

```
cargo build --release
```

This makes two programs in `target/release`, which must stay in the same folder:

- `fireknock` is the window and the tray icon. Open it to change settings or see
  what happened.
- `fireknock-watcher` runs in the background and does the logging in.

To make an installer for the system you're on, in `target/packages`:

```
cargo install cargo-packager --version 0.11.8 --locked
cargo packager --release -p fireknock
```

For Android, you need a Java development kit (17 or later) and the Android SDK with
`platforms;android-36` and `ndk;30.0.16248370`. Set `ANDROID_HOME` to the SDK's
folder, then:

```
rustup target add aarch64-linux-android x86_64-linux-android
cd android
./gradlew assembleDebug
```

This makes a test build, `android/app/build/outputs/apk/debug/app-debug.apk`. Android
won't update it to a signed version, so uninstall it first.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) to help, the [design](docs/design.md) for how
the app works, the [changelog](CHANGELOG.md) for what's new, and
[SECURITY.md](SECURITY.md) to report a weakness.

## Licence

[Apache License 2.0](LICENSE). Third-party libraries keep their own licences. The
Barlow typeface is under the [SIL Open Font License](crates/ui/ui/fonts/OFL.txt).

This is an independent project. It isn't made by, affiliated with or endorsed by
Fortinet, Inc. Fortinet is a trademark of Fortinet, Inc.
