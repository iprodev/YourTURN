# Changelog

All notable changes to YourTURN are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/) and the
project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- Releases also carry the Windows programs as plain `.exe` files
  (`yourturn-windows-amd64.exe`, `yourturn-cli-windows-amd64.exe`) and the
  macOS app as a disk image (`yourturn-macos-universal.dmg`), next to the
  zip archives.

- A code signing policy (README) and, in the release workflow, signing of
  the Windows programs through SignPath Foundation. It is not active yet:
  the project still has to be accepted there, and until then the Windows
  programs stay unsigned.

### Changed
- The first-start notes for macOS describe *System Settings → Privacy &
  Security → Open Anyway*: since macOS 15 a right-click no longer opens an
  app that is not notarized.

## [0.4.0] - 2026-12-02

### Fixed
- **TURN over TCP and TLS stopped accepting connections as soon as the first
  TCP or TLS session ended** (0.3.0 and 0.3.1). UDP kept working, so it was
  easy to miss. Update if you use TCP or TLS.
- Anyone could use up the server's connections by opening TCP connections
  and sending nothing: each one was kept for 11 minutes, and about a
  thousand of them stopped the server from relaying at all, over UDP too. A
  connection without a relay session is now closed after 20 seconds without
  a complete message, and after 60 seconds in any case; one address can hold
  16 such connections at a time; connections can use at most half of the
  open files the system allows, and that limit is raised at start. Refused
  connections are reported in the log (once a minute) and counted.
- A relay session lived on for up to ten minutes after its TCP or TLS
  connection had closed, keeping its relay port. It ends with its
  connection now.
- A user name is whatever a client sends, and it was written to the log as
  it came: a line break in it forged log lines, and control codes reached
  the terminal. Such text is escaped now. Rejected logins and the protocol
  library's messages about malformed packets are limited to a few lines a
  minute, with a count of what was left out, so a flood of them can't fill
  the log.
- VPN detection: the adapters of sing-box, Clash/Mihomo, Hiddify, NekoRay,
  v2rayN and similar clients are recognised as tunnels on Windows.

### Added
- **Several users.** Any number of users next to the main one, each with a
  password of their own, so a device can lose access without anybody else
  changing theirs. App: *Settings → Authentication → More users*; CLI:
  `--user NAME:PASSWORD`; settings file: `[[users]]`. The yourfile.here
  panel and `yourturn info --for NAME` make a link per user.
- **Sessions.** The desktop app lists the devices using the relay (user,
  address, transport, duration, traffic) with a *Disconnect* button. For
  servers: `yourturn sessions` and `yourturn disconnect <ID>`.
- **A local API** (`--api 127.0.0.1:3480`, off by default): `/status`,
  `/sessions`, `POST /sessions/<id>/disconnect` and `/metrics` in Prometheus
  format. It needs a token away from 127.0.0.1, never shows passwords and
  refuses requests from web pages.
- **Where a relay may send** (`lan_peers`: `auto`, `allow`, `deny`). By
  default a relay with a public address no longer passes traffic to
  local-network addresses, so the password is not a way into your network;
  a relay on a local address works as before. This computer itself,
  link-local addresses and multicast are never reachable.
- **Several networks at once.** With automatic addresses, a device on two
  networks (Wi-Fi and Ethernet, or a phone's Wi-Fi and its own hotspot)
  announces both, and each client gets a relay on the address of the
  network it is on.
- Two devices that use the same server exchange their packets inside it, so
  a public relay address no longer depends on a router that can send
  packets back in ("hairpin").
- For servers: a log file per day (`--log-dir`, kept for 14 days), a systemd
  service installer (`install-service.sh`), and a container image for
  amd64, arm64 and armv7 (`ghcr.io/iprodev/yourturn`).
- The crate is published on crates.io as `your-turn`
  (`cargo install your-turn`); the programs keep the name `yourturn`.

### Changed
- When the network changes, the running server announces the new address
  without restarting, so sessions on a network that is still there go on.
- Sessions are counted when they open; statistics no longer lag a second
  behind.
- The log calls relay sessions by number and shows how they were connected
  (UDP, TCP, TLS).
- The listening and relay sockets keep going after passing receive errors
  (Windows reports undeliverable replies that way) instead of giving up.

### Upgrade notes
- If your server has a **public address** and a device on the server's own
  network takes part in connections *without* using the relay itself, set
  `lan_peers = "allow"` (*Settings → Network → Reach devices on a local
  network → Always*). Nothing changes for relays on a local network.
- Rust API: the package is now `your-turn` (the library is still
  `yourturn`), `RuntimeConfig` has new fields, and `Controller` detectors
  return an `AddressBook`.

## [0.3.1] - 2026-12-02

### Changed
- Linux servers: the command-line program is now attached to each release as
  a plain static executable for x86_64, ARM64 and 32-bit ARMv7
  (`yourturn-linux-amd64`, `yourturn-linux-arm64`, `yourturn-linux-armv7`).
  Download it with one `curl` and run it; nothing to extract or install.
  These replace the `linux-x86_64-headless` archive.

## [0.3.0] - 2026-12-01

### Added
- TURN over TCP on the main port (on by default), for networks that block
  UDP, and optional TURN over TLS (`turns:`) with your own certificate,
  domain and port. The connection info, `iceServers` JSON and yourfile.here
  links carry every transport that is on. CLI: `--tcp`, `--tls-cert`,
  `--tls-key`, `--tls-port`, `--domain`.
- Desktop: a tray icon (menu bar on macOS) to open the app, turn the server
  on or off, or quit. Closing the window while the server runs keeps it
  running (hidden in the tray on Windows and macOS, minimized on Linux);
  *Settings → This app* turns that off. Starting the app again shows the
  running window instead of opening a second one.
- A warning when the Public IP is not one of this device's addresses (behind
  a router) but the relay ports are not limited, so they can't be forwarded.
- Address lists mark VPN and virtual interfaces.

### Changed
- The server follows network changes by itself on every platform: with an
  auto-detected address, a new Wi-Fi, DHCP lease or hotspot restarts it on
  the new address (desktop and `yourturn start` too, not only Android).
- Android: the app keeps its page and the yourfile.here sheet when the phone
  is turned or the theme changes; logs are updated incrementally, settings
  are saved shortly after typing stops, and work runs off the main thread.

### Fixed
- With a VPN on, the auto-detected address was the VPN's, which other
  devices on the LAN can't reach. The LAN address is used now.
- Android: a network change during a restart could leave the server off
  without a message.
- Small relay port ranges failed to allocate although ports were free.
- `yourturn credentials` with a huge `--ttl` produced credentials that had
  already expired; the TTL is now limited to 10 years.

## [0.2.0] - 2026-12-01

### Added
- yourfile.here setup link and QR code: a **yourfile.here** button on the
  Home screen opens a panel (a bottom sheet on Android) with the mode
  (Alongside, Instead, Always), the QR code, **Copy link** and, on Android,
  **Share**. The chosen mode is remembered; the yourfile.here address can be
  changed in Settings for self-hosted copies.
- `yourturn info --format yourfile [--mode …] [--app-url …] [--qr]` prints
  the link, and with `--qr` the QR code in the terminal.
- Android releases include a universal APK plus one APK each for arm64-v8a,
  armeabi-v7a and x86_64.
- Android: with the hotspot (or USB/Bluetooth tethering) on, the server
  announces the hotspot address so devices on the hotspot can reach it.

### Changed
- Android: the background service also re-checks the address every 10 seconds
  (turning the hotspot on or off does not change the default network).
- Copied passwords and links are marked sensitive on Android 13+.

### Fixed
- Traffic now counts both directions. Before, a session only counted what its
  device sent, so the receiving side of a transfer looked idle. The log shows
  each closed session as "sent …, received …".
- Android: the server no longer restarts on network changes when its address
  is fixed by the listen address.

## [0.1.0] - 2026-11-30

### Added
- Standalone TURN/STUN server (UDP) built on the pure-Rust `turn` crate.
- Desktop app with a big round ON/OFF button, live numbers (uptime, active
  relay sessions, relayed traffic), copyable connection info (TURN/STUN URLs,
  credentials, `iceServers` JSON, JavaScript snippet), grouped settings, a
  live log and a bottom tab bar. Follows the system light/dark theme and uses
  the Inter font.
- Android app (Kotlin + Jetpack Compose) running the same Rust engine through
  JNI, with a foreground service that keeps the server running in the
  background, a status notification with a Turn off action, automatic restart
  when the network address changes, optional start after reboot and a battery
  optimization shortcut.
- New app icon (vector source in `assets/icon.svg`, Android adaptive icon).
- Command-line interface: `start`, `info`, `interfaces`, `public-ip`, `config`,
  `credentials`, with environment-variable support for every server option.
- Automatic LAN IP detection, optional public IP detection via STUN.
- Static username/password plus optional time-limited credentials from a
  shared secret (TURN REST API, coturn-compatible).
- Optional relay port range.
- Settings saved per user; random password generated on first run.
- GitHub Actions: CI on Windows/Linux/macOS plus an Android APK build, and
  automatic release builds for Windows (x86_64), macOS (universal `.app`),
  Linux (x86_64, ARM64), a static headless Linux build and Android (APK,
  signed from repository secrets).
