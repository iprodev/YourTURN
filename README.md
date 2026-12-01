<p align="center">
  <img src="assets/icon-256.png" width="96" alt="YourTURN icon">
</p>

<h1 align="center">YourTURN</h1>

<p align="center">
  A standalone WebRTC <b>TURN/STUN server</b> with a one-click app for Windows, macOS, Linux and Android, plus a CLI.<br>
  No installation, no runtime, no configuration files to write.
</p>

<p align="center">
  <a href="https://github.com/iprodev/YourTURN/actions/workflows/ci.yml"><img src="https://github.com/iprodev/YourTURN/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/iprodev/YourTURN/releases/latest"><img src="https://img.shields.io/github/v/release/iprodev/YourTURN" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

<p align="center">
  <img src="docs/screenshots/desktop.png" width="360" alt="YourTURN desktop app while the server is running">
  &nbsp;&nbsp;
  <img src="docs/screenshots/android.png" width="300" alt="YourTURN Android app while the server is running">
</p>

راهنمای فارسی ساخت، تست و انتشار: **[docs/GUIDE.fa.md](docs/GUIDE.fa.md)**

---

## Features

- **One button.** Press **Turn ON** and the server is online with sensible defaults; press **Turn OFF** and the port is released immediately. Toggle as often as you like — the UI never freezes.
- **Automatic network setup.** Detects your LAN IP, listens on all interfaces, generates a strong password on first run and remembers it.
- **Copy & paste ready.** TURN/STUN URLs, username, password, a ready `iceServers` JSON array and a JavaScript `RTCPeerConnection` snippet — each one click away.
- **Live status.** Uptime, active relay sessions, relayed traffic and a log of every session.
- **Full CLI** for servers, scripts and containers (`yourturn start`), with environment-variable support.
- **Time-limited credentials** (TURN REST API, compatible with coturn's `use-auth-secret`) alongside a static user.
- **Public IP detection** via STUN for servers behind NAT or in the cloud, and an optional **relay port range** for firewalls.
- **One-scan setup for [yourfile.here](https://yourfile.here):** a link and QR code that point yourfile.here at your relay.
- **Cross-platform:** Windows, macOS (Apple Silicon & Intel), Linux (x86_64 & ARM64), a fully static headless Linux build, and **Android** with a background service.
- Pure Rust, built on the [`turn`](https://crates.io/crates/turn) crate from the webrtc-rs project.

## Download

Get the latest build from the **[Releases page](https://github.com/iprodev/YourTURN/releases/latest)**:

| System | File | How to run |
|---|---|---|
| Windows 10/11 (64-bit) | `yourturn-<version>-windows-x86_64.zip` | Unzip, double-click **YourTURN.exe** |
| macOS 11+ (Apple Silicon & Intel) | `yourturn-<version>-macos-universal.zip` | Unzip, move **YourTURN.app** to Applications, open it |
| Linux desktop (x86_64 / ARM64) | `yourturn-<version>-linux-<arch>.tar.gz` | Extract, run `./yourturn` (or `./install.sh` for a menu entry) |
| Linux server, no GUI (static) | `yourturn-<version>-linux-x86_64-headless.tar.gz` | Extract, run `./yourturn start` |
| Android 8.0+, any phone | `yourturn-<version>-android-universal.apk` | Open the file on the phone and install it |
| Android, one architecture | `…-android-arm64-v8a.apk` (most phones), `…-android-armeabi-v7a.apk` (older 32-bit phones), `…-android-x86_64.apk` (emulators, Chromebooks) | Smaller download; pick the universal APK if unsure |

Each release also has a `SHA256SUMS.txt` file.

> **First start notes**
> - **Windows:** SmartScreen may warn about an unknown publisher → *More info* → *Run anyway*. Allow access when Windows Firewall asks.
> - **macOS:** the app is not notarized. Right-click **YourTURN.app** → *Open* → *Open* (only the first time), or run `xattr -dr com.apple.quarantine /Applications/YourTURN.app`.
> - **Linux:** a normal desktop with X11 or Wayland and OpenGL is all that is needed.

## Using the app

1. Open **YourTURN** and press the big round button.
2. Copy the connection details (or the whole `iceServers` JSON) into your WebRTC app.
3. Watch uptime, sessions and traffic; the **Logs** tab shows every relay session. Press the button again to turn the server off.

The **Settings** tab (listen address, port, public IP, username/password, realm, relay port range, shared secret) can be edited while the server is off and is saved automatically. The app follows the system's light/dark theme.

## Android

The Android app runs the same Rust engine as the desktop version.

- **Runs in the background.** While the server is on, a foreground service keeps it running with the screen off or the app closed, and shows a notification with the address, sessions and traffic. **Turn off** is right in the notification.
- **Keeps working on the move.** When the phone's network address changes (for example after Wi-Fi reconnects), the server restarts on the new address automatically, unless you set a fixed Public IP.
- **Optional:** *Start after reboot* turns the server back on after a restart if you left it on. *Allow background use* asks Android to exempt YourTURN from battery optimization so it is never paused.
- Requires Android 8.0 or newer. Allow notifications when asked so you can see the server status.
- Other devices usually reach the phone over **Wi-Fi**. Mobile data networks almost always block incoming connections.

- **Hotspot:** when the phone shares its connection (Wi-Fi hotspot, USB or Bluetooth tethering), the server announces the hotspot address, so devices that joined the hotspot can reach it.

Install: download `yourturn-<version>-android-universal.apk` on the phone (or the smaller APK for its architecture), open it and allow installing from your browser/file manager when Android asks.

## Using the command line

Running `yourturn` without a command opens the desktop app. With a command it works as a normal CLI tool:

```text
yourturn start [options]     Run the server in the terminal until Ctrl+C (alias: run)
yourturn info [--format F]   Print connection info: text | json | js | urls | yourfile
yourturn interfaces          List network addresses (alias: ips)
yourturn public-ip           Detect the public IP via public STUN servers
yourturn config [show|path|reset]
yourturn credentials --secret S [--ttl 24h] [--user ID] [--json]
yourturn gui                 Open the desktop app
```

Server options (for `start` and `info`) override the saved settings for that run:

| Option | Environment variable | Meaning |
|---|---|---|
| `-l, --listen <IP>` | `YOURTURN_LISTEN` | Address to listen on (`0.0.0.0` = all IPv4, `::` = all IPv6) |
| `-p, --port <PORT>` | `YOURTURN_PORT` | UDP port (default `3478`) |
| `--public-ip <IP\|auto\|public>` | `YOURTURN_PUBLIC_IP` | Address announced to clients; `public` detects it via STUN |
| `-u, --username <NAME>` | `YOURTURN_USERNAME` | TURN username |
| `-P, --password <PASS>` | `YOURTURN_PASSWORD` | TURN password |
| `--realm <REALM>` | `YOURTURN_REALM` | Authentication realm |
| `--relay-ports <MIN-MAX\|any>` | `YOURTURN_RELAY_PORTS` | UDP port range for relayed traffic |
| `--secret <SECRET\|none>` | `YOURTURN_SECRET` | Shared secret for time-limited credentials |
| `--save` | | Store the options in the settings file (`start` only) |
| `-v, --verbose` | | Detailed protocol logs (`start` only) |
| `--config <FILE>` | `YOURTURN_CONFIG` | Use another settings file |

Examples:

```sh
yourturn start                                   # saved settings (same as the app)
yourturn start -p 3479 -u alice -P 's3cret' --save
yourturn start --public-ip public --relay-ports 49160-49200
YOURTURN_PASSWORD=s3cret yourturn start          # e.g. in Docker / systemd
yourturn info --format json                      # just the iceServers array
yourturn info --format yourfile --qr             # yourfile.here setup link + QR code
```

**Windows note:** `YourTURN.exe` is a windowed program, so a terminal does not wait for it to finish. For scripts, services and terminals use **`yourturn-cli.exe`** from the same zip — identical features, but a regular console program.

## Use with yourfile.here

[yourfile.here](https://yourfile.here) can send files through your own relay. YourTURN makes a link and QR code that set it up in one step:

1. Turn the server on and press **yourfile.here** on the Home screen (on Android it opens a sheet with a **Share** button too).
2. Choose how yourfile.here should use the relay:
   - **Alongside** — yourfile.here uses this relay or its own when devices can't connect directly.
   - **Instead** — when devices can't connect directly, yourfile.here uses this relay only, never its own.
   - **Always** — everything goes through this relay, even when devices could connect directly. The other device doesn't see this one's address.
3. Scan the QR code with the other device, or copy/share the link. yourfile.here shows the relay, asks *Use this relay on this device?*, saves it on **Use it** and immediately tests it ("It works.").

The choice is remembered. Good to know:

- The link uses the address the server announces (shown in the panel). If it is on the wrong network (VPN, Ethernet instead of Wi-Fi), set the **Public IP** in Settings.
- **Anyone with the link or QR code can use your relay: it includes the password.** Share it only with your own devices. Change the password to revoke old links.
- The link always carries the static username and password. Time-limited credentials from the shared secret are never used, because they would expire.
- If a device can't reach the relay, allow YourTURN through the computer's firewall (on Android: use the same Wi-Fi or hotspot).
- For a self-hosted copy of yourfile.here, set its address in **Settings → yourfile.here → App address**.

On a headless server:

```sh
yourturn info --format yourfile --qr                  # QR code in the terminal + the link
yourturn info --format yourfile --mode always          # just the link (for scripts)
yourturn info --format yourfile --app-url https://files.example.org
```

The QR code is drawn with Unicode half blocks, in black on white when the terminal supports colors. The link is printed to stdout and never written to the log.

## Connecting from WebRTC

```js
const pc = new RTCPeerConnection({
  iceServers: [
    { urls: "stun:192.168.1.10:3478" },
    { urls: "turn:192.168.1.10:3478?transport=udp", username: "yourturn", credential: "<password>" },
  ],
  // iceTransportPolicy: "relay",   // force traffic through the TURN server (handy for testing)
});
```

**Test it:** open the [Trickle ICE](https://webrtc.github.io/samples/src/content/peerconnection/trickle-ice/) page, add the TURN URL with the username and password, and click *Gather candidates*. A `relay` candidate means the server works.

## Reaching the server from the internet

By default the server announces your LAN IP, which is perfect for use inside your network. For clients on the internet:

1. Forward **UDP port 3478** (or your port) on your router to this computer.
2. Forward the **relay ports** as well. Limit them with *Relay ports* (e.g. `49160–49200`) so only a small range needs forwarding.
3. Set **Public IP** to your public address (the **Detect** button / `--public-ip public` finds it).
4. Allow the ports in the computer's firewall.

On a cloud VM (AWS, GCP, Azure, Hetzner …) the same applies: open the UDP ports in the security group/firewall and use `--public-ip public`.

## Time-limited credentials (TURN REST API)

Set a **shared secret** and your backend can hand out short-lived credentials instead of the fixed password. YourTURN accepts both. The scheme is the one used by coturn:

```
username = "<unix-expiry-timestamp>:<any-user-id>"
password = base64(HMAC-SHA1(secret, username))
```

Node.js example:

```js
import crypto from "node:crypto";
function turnCredentials(secret, userId, ttlSeconds = 3600) {
  const username = `${Math.floor(Date.now() / 1000) + ttlSeconds}:${userId}`;
  const credential = crypto.createHmac("sha1", secret).update(username).digest("base64");
  return { username, credential };
}
```

Or from the command line: `yourturn credentials --ttl 12h --user bob`.

## Running as a Linux service

```ini
# /etc/systemd/system/yourturn.service
[Unit]
Description=YourTURN TURN server
After=network-online.target
Wants=network-online.target

[Service]
Environment=YOURTURN_USERNAME=myapp
Environment=YOURTURN_PASSWORD=change-me
Environment=YOURTURN_PUBLIC_IP=public
Environment=YOURTURN_RELAY_PORTS=49160-49200
ExecStart=/usr/local/bin/yourturn start --config /var/lib/yourturn/config.toml
Restart=on-failure
DynamicUser=yes
StateDirectory=yourturn

[Install]
WantedBy=multi-user.target
```

Use the headless build, then `sudo systemctl enable --now yourturn` and `journalctl -u yourturn -f` for the log. The environment variables override the settings file, which the service creates in its own state directory. The service stops cleanly on `SIGTERM`.

## Settings file

Settings are stored as TOML and shared by the app and the CLI (`yourturn config path` prints the location):

| OS | Location |
|---|---|
| Windows | `%APPDATA%\iprodev\YourTURN\config\config.toml` |
| macOS | `~/Library/Application Support/dev.iprodev.YourTURN/config.toml` |
| Linux | `~/.config/yourturn/config.toml` |

## Building from source

### Desktop and CLI

Requirements: [Rust](https://rustup.rs) 1.95 or newer. No other libraries are needed on any platform.

```sh
git clone https://github.com/iprodev/YourTURN.git
cd YourTURN
cargo build --release                         # target/release/yourturn (+ yourturn-cli)
cargo build --release --no-default-features   # headless build without the GUI
```

Run the checks used by CI:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --all-targets          # unit + end-to-end tests with a real TURN client
```

### Android

Requirements: JDK 17+ (21 recommended), the Android SDK with an NDK (Android Studio installs both), Rust with the Android targets, and `cargo-ndk`:

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk
cd android
./gradlew assembleDebug           # builds the Rust engine for all ABIs, then the APK
# -> app/build/outputs/apk/debug/app-debug.apk
```

The project in `android/` opens in Android Studio as well. Gradle builds the Rust library automatically; add `-PskipRust` to skip that step when it is already up to date.

## Releasing

Pushing a version tag builds every platform and attaches the files to a GitHub Release automatically (`.github/workflows/release.yml`):

```sh
# 1. bump `version` in Cargo.toml and update CHANGELOG.md, then:
git commit -am "Release v0.2.0"
git tag v0.2.0
git push origin main v0.2.0
```

The Android APK is signed with your key when these repository secrets exist: `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` (see the Persian guide for creating them). Without them the APK is signed with a temporary key, which installs fine but cannot update an earlier install.

Publishing a release with a new tag from the GitHub web UI works too. A failed or missing build can be re-run from *Actions → Release → Run workflow* with the tag name; running it with no tag makes a test build (downloadable from the run's *Artifacts*) without publishing anything. Step-by-step instructions in Persian: [docs/GUIDE.fa.md](docs/GUIDE.fa.md).

## Project layout

```
src/
  main.rs            desktop-first executable (windowed on Windows)
  bin/yourturn-cli.rs  console executable (same features)
  app.rs             chooses GUI or CLI
  cli.rs             command-line interface (clap)
  gui/               desktop app (egui/eframe): screens, theme, widgets
  controller.rs      runs the server in the background for the GUI
  server.rs          TURN server lifecycle and statistics
  auth.rs            static + time-limited credentials
  config.rs          settings, validation, persistence
  net.rs             interface/LAN IP detection, public IP via STUN
  info.rs            connection URLs, iceServers JSON, JS snippet
  yourfile.rs        yourfile.here setup links and QR codes
  logging.rs         in-memory log for the GUI, stderr for the CLI
tests/server.rs      end-to-end tests (relay data, restarts, auth)
android/
  native/            Rust JNI bridge (libyourturn_android.so)
  app/               Kotlin + Jetpack Compose app, foreground service
assets/              icon (SVG/PNG/ICO/ICNS) and the Inter font
packaging/           macOS Info.plist, Linux .desktop + install script
.github/workflows/   CI and release automation
```

## Limitations

- TURN over **UDP** only (the transport browsers use by default). TURN over TCP/TLS (`turns:`) is not supported yet, so clients on networks that block all UDP cannot use it.
- IPv4 relays are announced by default; IPv6 works when you listen on an IPv6 address.

## License

[MIT](LICENSE) © 2026 Hemin Chawroka Yekshava. The Inter font is used under the [SIL Open Font License](assets/fonts/OFL.txt).
