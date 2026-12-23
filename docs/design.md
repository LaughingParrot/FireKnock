# FireKnock: design

How the app works and why. The [README](../README.md) says how to use it.

## Intent

Fortinet captive portals log people out every few hours. This app logs them
back in automatically, without a browser.

The first version, in Python, drove hidden Edge through Selenium, ran only on
Windows and was written around BITS Pilani. This one is small, runs on Windows,
macOS, Linux and Android, and is made for any standard Fortinet portal.

## Goals

- Log in with plain HTTP(S) requests. No browser, WebView or web driver.
- Let the user change every setting. No site is hardcoded in the login logic.
- Keep the always-running part small.
- Work alongside a VPN where the VPN permits it, and say so clearly where it
  doesn't.
- Protect the password, even on hostile or misconfigured networks.

## Non-goals

- Portals that aren't Fortinet's.
- Fortinet logins that hand over to another system: SAML/SSO, multi-factor
  prompts, social login, or an external portal server. Detect and report these.
- iPhone and iPad.
- Joining Wi-Fi networks. The operating system does that.
- Bypassing a VPN kill switch, or pausing a VPN automatically.

It has failed, even if login works, if it sends a password to a portal the user
didn't approve, locks an account through repeated attempts, or uses noticeable
data or memory.

## Approaches

| Approach | Trade-off |
|---|---|
| **Small background watcher + separate window (chosen)** | Same behaviour on every system and quick reconnects; one small process always runs |
| Scheduled runs that exit | Nothing stays running, but needs three different schedulers and reacts slowly on macOS and Linux |
| One app containing both watcher and window | Simpler to package, but keeps GUI code loaded all the time |

## Programs

| Program | Runs | Does |
|---|---|---|
| `fireknock-watcher` | From sign-in, one copy per user | Checks, login, notifications, password storage. No Slint |
| `fireknock` | From sign-in or when opened, one copy per user | Tray icon, setup, settings, status |

They share a library crate holding settings, portal parsing and the login flow.
The Python version remains in git history.

The two programs communicate through files in the per-user app folder:

- `config.toml`: written by the window, reloaded by the watcher when it changes.
- `state.json`: written by the watcher and shown by the window.
- A command file for "Log in now" and "Pause".

Files are replaced atomically. Only the watcher program touches the credential
store. The window passes it a new password through standard input, never as a
command-line argument.

## Profiles

A profile describes one Fortinet network. Users can have several, and can
import or export them without passwords. BITS Pilani ships as a preset file,
not as code.

### Settings per profile

| Setting | Default |
|---|---|
| Name, enabled | none, on |
| Portal address (scheme, host, port) | Detected or typed |
| Direct login path | `/login?` |
| Username | none |
| Username and password field names | Read from the form |
| Extra form fields | none |
| Certificate rule | Verify normally |
| Allow unencrypted HTTP portal | off |
| Expected session length | 240 minutes |
| Send keepalives while online, and how often | off, 5 minutes |
| Limit to Wi-Fi names | none (not built yet) |
| Network adapter | Automatic |

### General settings

| Setting | Default |
|---|---|
| Check website | `http://connectivitycheck.gstatic.com/generate_204` |
| Expected status and optional expected text | `204`, none |
| Check interval | 60 seconds |
| Interval near expected expiry | 5 seconds, from 1 minute before to 2 minutes after |
| Direct access check interval, while a VPN is connected | 5 minutes |
| Allow the check website to be contacted directly, outside a VPN | on |
| Request timeout | 10 seconds |
| Retry waits | 2, 4, 8, 16, then 30 seconds |
| Rejected logins before stopping | 1 |
| Notifications | on |
| Start at sign-in | Asked during setup |
| Log level | Normal (not built yet) |

The window shows common settings first and the rest under "Advanced". Each has
a reset button. Invalid values are explained and never replace a working
configuration. The check website must use `http://`, because a firewall can't
redirect an HTTPS check cleanly.

## Reading the portal

1. Request the check website without following redirects. The expected answer
   means the user is online.
2. Otherwise, search the `Location` header and page body for a link containing
   `/fgtauth?<token>`.
3. Match the link's scheme, host and port to an enabled profile. **If none
   match, send nothing.** Offer to create a profile instead.
4. Open the link and keep its cookies. Read the form: destination, hidden
   fields (including `magic` and `4Tredir`), and the username and password
   field names. Profile settings override what was read.
5. Submit the form. Its destination must be the same approved portal.
6. A `keepalive?<token>` link in the reply means success. Open it, because this
   may be what activates the session.
7. Repeat the online check to confirm.

If step 1 gives no useful answer, open the profile's direct login path and
continue from step 4. A page without a `magic` field and a password field is
not treated as a Fortinet login.

### Results

| Result | How it's recognised | Action |
|---|---|---|
| Success | Keepalive link, then online | Record the time and notify |
| Rejected | Login form or failure text returned | Stop, notify and open the window. Resume when the password is changed or the user presses "Log in now" |
| Unsupported | Hands over to another system | Stop and explain |
| Unexpected page | Anything else | Retry with waits; after 5 failures, stop until the network changes |
| Network error | Timeout or connection failure | Retry with waits. Never ask for the password |

## Setup

1. "Detect my portal" runs steps 1 and 2, or the user picks a preset or types
   an address.
2. The window shows the exact address and certificate details to approve.
3. The user enters a username and password, then "Test login".
4. The user chooses whether to start at sign-in.

## Window

Pages: Status, Networks (with VPNs), Activity, Settings and Help, plus setup. The
window can be closed at any time without stopping the watcher.

- **Tray icon.** Shown while the app runs, once the user has agreed to it. Closing
  the window leaves the icon if the watcher runs, and ends the program if it
  doesn't. The window is dropped when it closes, to free its memory. The menu says
  the status and has Open, Log in now, Pause or Resume, and Quit, which also stops
  the watcher. The icon turns grey while automatic login is off or paused. On
  Android, the notification does this job.
- **Icon.** An F whose upright is a ball that falls and knocks on a door. Its arms
  are two waves.
- **First start.** A notice lists what the app sends and why. Nothing is sent and
  no login starts until the user agrees. Declining quits the app.
- **Look.** Minimal and flat: no gradients, shadows, cards or decoration. Type, space
  and thin lines give the structure. A side bar holds the pages, or a bar at the
  bottom on a phone. The largest thing on the Status page is the time left. A
  problem is said in words, with a red dot, so colour is never the only sign.
  Nothing moves while idle.
- **Colours.** Black, white and grey, with one accent colour for the time left and
  what is switched on. Light, dark or matching the system. The accent is orange, or
  comes from the system's own colour, as in Material You, if the user turns that
  on. Tests check that text stays readable with any colour.
- **Passwords.** Wherever one is entered, a note says it stays on the device and is
  sent only to the portal.

## Security and privacy

- A password belongs to one portal address. Changing the scheme, host or port
  requires entering it again, so an edited or imported profile can't redirect it.
- Certificates are verified by default. Many Fortinet portals use self-signed ones,
  so the user can approve one specific certificate by fingerprint. If it later
  changes, login stops until they approve the new one. There is no "ignore all
  certificate errors" option.
- HTTP portals need explicit opt-in, with a warning that others on the network
  can read the password.
- Passwords go in Windows Credential Manager, macOS Keychain or Linux Secret
  Service. If none is available, explain it and offer a user-only file as an
  explicit choice. Never fall back silently.
- Logs and diagnostics remove passwords, usernames, tokens and cookies.
- No analytics. Requests go only to the check website, the approved portal and
  DNS.

## VPN behaviour

Portal requests are attached to the physical network adapter, which overrides
VPN routes. This is done through `IP_UNICAST_IF` on Windows, `IP_BOUND_IF` on
macOS and `SO_BINDTODEVICE` on Linux. Only the app's own requests are affected.

- Look up the portal through that adapter's DNS server. If that fails, use the
  address saved from the last successful login. The certificate is still
  checked against the portal's host name.
- While a VPN is connected, periodically open and close a connection to the
  portal, sending no page request.
- Report direct access as Available, Blocked or Unknown. Blocked needs evidence:
  the internet works normally but direct access fails, or the system returns
  "access denied". The message says "your VPN or firewall appears to be
  blocking this", since the cause can't be proven.
- When a session has expired, try the direct login path first. Contact the
  check website directly only if that fails and the setting allows it.

### When a kill switch is detected

Warn, ask for an exception, continue if it is
added, otherwise stop for that VPN and say so.

A portal that can't be reached proves nothing on another network, such as at
home. So a silent failure counts only where a login has worked before, which the
app recognises by the router. A connection refused by the device itself also
counts while the internet is down.

1. **Confirm.** Repeat the check twice, a few seconds apart, so one lost
   connection doesn't raise a warning.
2. **Warn and ask.** Notify the user and open the window once, showing the VPN's
   name, the portal's host, IP address and port to copy, and two buttons:
   "I've added it, check again" and "Don't use with this VPN".
3. **Exception works.** When the portal becomes reachable, mark this VPN as
   Allowed, notify the user and carry on. Accept either the direct or the normal
   route, because VPNs implement exceptions differently.
4. **No exception.** If the user declines, or the session has expired and 2 minutes
   have passed since asking, mark this VPN as Not supported, stop login attempts and notify once:
   "Automatic login won't work while <VPN> is connected."

| VPN state | Login attempts | Portal check |
|---|---|---|
| Allowed | Yes | Every 5 minutes |
| Waiting for exception | No | Every 60 seconds for 10 minutes, then every 5 minutes |
| Not supported | No | Every 5 minutes, silently |

- Not supported is not permanent. If a later check succeeds, the app returns to
  Allowed and notifies the user, with no need to press anything.
- If an Allowed VPN becomes blocked again, start again from step 1.
- The state is saved per VPN and profile, so other VPNs aren't affected and the
  same warning isn't repeated on each connection. The window lists known VPNs
  and can reset them.
- Disconnecting the VPN resumes normal operation immediately.
- VPNs are recognised by adapter name and type. If one can't be identified, show
  "Unknown VPN" and keep its state only until it disconnects.
- Reaching the portal shows the exception works for the portal, not that login
  will succeed. If the login page doesn't provide the token directly, ask the
  user to add the check website to the exception too.

### What VPNs are built on

The clients differ, but they share two layers:

- **The tunnel.** WireGuard (Mullvad, Proton VPN, Tailscale, NordLynx), OpenVPN or
  MASQUE (Cloudflare WARP), over a virtual adapter. On Windows, that adapter is
  often Wintun or WireGuard's own driver. Traffic enters it because of routes, and attaching a connection
  to the Wi-Fi adapter goes past any route.
- **The kill switch.** The system's own firewall: Windows Filtering Platform on
  Windows, nftables on Linux and pf on macOS. It sees every connection, whichever
  adapter it's attached to, and changing its rules needs administrator rights.

So the first layer can be passed by this app alone, and the second can't. This
was checked at both layers:

| Test | Private portal | Public portal |
|---|---|---|
| WireGuard on Linux, taking all traffic | Reached | Reached |
| The same with an nftables kill switch | Blocked | Blocked |
| The kill switch allows private addresses | Reached | Blocked |
| The kill switch allows the portal | Reached | Reached |
| Cloudflare WARP on Windows, consumer version | Reached | Blocked by its firewall |

The Linux tests ran in separate network namespaces, with the portal's side
recording where each connection came from. The WARP test used a private router
address and public test pages. To repeat it with any VPN, run
`cargo run -p fireknock-core --example past_vpn`.

WARP also points every adapter's DNS setting at itself. The app then asks the DNS
server the Wi-Fi announced, or the router.

### Known VPNs

Attaching a connection to the Wi-Fi adapter already keeps it out of the VPN's
tunnel. A kill switch is separate: firewall rules that drop whatever leaves by
another adapter. What their public source code allows:

| VPN | Kill switch | What lets the portal through |
|---|---|---|
| Mullvad | Always on | "Local network sharing" allows all private addresses, such as `172.16.0.0/12`. Split tunneling allows one app |
| Proton VPN | Optional | "Allow LAN connections" allows private addresses. Split tunneling allows one app |
| WireGuard for Windows | On if a tunnel with one peer takes all traffic | Nothing, except clearing "Block untunneled traffic" |
| Tailscale | Only with an exit node | Local network access for the exit node |
| OpenVPN | Only if the server asks for it (`block-local`) | Nothing. If only DNS is blocked, the saved address is used |
| Cloudflare WARP | On in the tested version. Not open source | Its list of excluded addresses. Private addresses are on it by default |

Most portals have a private address, so a local network setting is often enough.
When the VPN is recognised, the warning names its setting. The app never changes
a VPN's rules itself: that needs administrator rights, and would open a hole in
protection the user chose.

## Resource use

- One main thread and no async runtime.
- Look at local adapter information every 2 seconds, which sends no traffic, to
  notice network, VPN and command changes.
- Send no checks when there is no network. Where no enabled profile's portal is
  reachable, don't check again until the network changes. If a VPN makes this
  unclear, use the normal interval.
- Estimated data at default settings: about 1.4 MB a day for normal checks, plus
  0.3 MB for direct checks while a VPN is connected. Measure both.
- Measure memory, CPU and file size on release builds, and compare them with
  Kawaii-Wify.

## Start at sign-in

Per user, without administrator rights: the `Run` registry key on Windows, a
LaunchAgent on macOS, and a systemd user service on Linux, with XDG autostart
where systemd is unavailable. Turning the setting off removes the entry.

If the old "Fortinet Auto Login" scheduled task exists, tell the user that both
versions would run, and explain how to remove it. Don't remove it for them.

## Install, update and remove

- On Windows, the app installs and uninstalls itself (`crates/ui/src/installer.rs`), so
  those windows look like the rest of it. The downloaded file only unpacks the
  programs and starts `fireknock --install`. It's for one account, without
  administrator rights.
- An install finishes completely or changes nothing. New files are written to the disk
  first, the old ones are kept until the end, and any failure brings them back. If the
  power goes out, the next setup repairs it. Only one setup can run at a time.
- Setup ends both programs before it replaces or removes them. An update keeps
  networks, passwords and settings.
- `fireknock --uninstall` runs from a temporary copy, because a program can't delete
  its own file. With `/S`, both work without a window.
- `fireknock-watcher erase` stops the watcher, then deletes every saved password, the
  networks, settings, logs and crash files. It deletes only files the app made, since
  the folder can be changed. If a password can't be deleted, it says so.
- **Settings > Delete everything** and the Windows uninstaller's **Also delete my
  data** both run that command. macOS and Linux run nothing when an app is
  deleted, so there the button comes first.
- Removing the app without that choice keeps the data, for a later install.
- GitHub signs every download from the main branch or a version tag, in a separate job
  that runs no library's build code. The Android key is only available there.

## Android

The settings, portal and login code is shared. Slint draws the screens. A small
Kotlin part connects to Android's own services.

- **Background:** a foreground service with a visible notification. Avoid the
  `dataSync` type, which Android 15 limits to 6 hours a day and won't start after
  a restart. Choose and test a suitable type before building the rest.
- **Noticing expiry:** rely mainly on Android's captive portal alerts, plus one
  check near the expected expiry, instead of checking every 60 seconds.
- **Wi-Fi requests:** attach them to the Wi-Fi network, because Android may switch
  to mobile data while the portal is waiting.
- **VPN:** apps normally can't step outside a VPN unless it permits that. Ask the
  user to leave this app out of the VPN, and accept that as the exception. The
  "Block connections without VPN" setting may still prevent login.
- **Password:** encrypted with a key from Android Keystore.
- **Permissions:** notifications, and local network access when targeting Android
  17 or later. Explain each one before asking.
- **Battery savers:** some phones close background apps. Detect this where
  possible and explain which setting to change.

The two-program split applies to desktop only. On Android, the service and the
screens are parts of one app.

## Logs, health and reports

- **Log.** `app.log` in the app's folder, shared by both programs, with three older
  files of 256 KB each. Every line has a time, level, program and part. Passwords,
  tokens and usernames are left out.
- **Health.** Each part reports Good, Not in use, Needs attention or Not working,
  with the reason and since when.
- **Crashes.** A crash, a freeze or a lasting problem leaves a file with its
  version, system, trace and last log lines. At most 20 are kept.
- **Reports.** The next start mentions what happened and offers a report. The user
  can edit, send or dismiss it. Sending opens a filled-in GitHub issue, which the
  user submits with their own account. The app doesn't submit by itself, because
  that would need a secret key inside every copy of it.
- **Feedback.** Ideas, problems and offers to help go the same way.

## Diagnostics

`fireknock-watcher diagnose` saves a cleaned report: adapters, DNS results, TLS
version, certificate, redirects and page structure. It doesn't log in unless
asked.

## Testing

- Parser tests with Fortinet pages, including variations in fields and links.
- A fake portal covering redirect and script-based interception, success,
  rejection, already online, timeouts, a changed certificate, an unapproved host
  and a form pointing elsewhere.
- Kill-switch state tests: warning, exception added at once, exception added
  later, declined, blocked again, VPN disconnected and a second VPN.
- Tests that no password leaves for an unapproved address and none reaches logs.
- Automated builds and tests on Windows, macOS and Linux.
- Manual tests: WARP connected, with and without its exceptions, and a real
  expired session at BITS. Other Fortinet sites need volunteers; until then,
  the README must say only BITS has been tested.

## Risks

- **Old TLS.** The Python `requests` attempt failed for an unknown reason. Some
  Fortinet portals may need TLS options that `rustls` doesn't support. Build
  `diagnose` first and run it on campus before settling on the TLS library.
- **Custom pages.** Administrators can redesign the portal page. Reading the
  form and allowing overrides should cover most of them, but not all.
- **Licences.** The project uses CC BY 4.0, chosen by the owner. Creative Commons
  advises against its licences for software. Check that Slint's royalty-free
  terms and attribution suit it, on desktop and Android, before the first release.
