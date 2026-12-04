# Changelog

All notable changes to YourTURN are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/) and the
project uses [Semantic Versioning](https://semver.org/).

## [0.5.0] - 2026-12-04

Hardening. The TURN protocol engine now lives in this repository
(`src/engine`, taken from the `turn` crate of the WebRTC.rs project), so that
the server itself decides how sessions are admitted, limited and ended.

### Before you update
- **Services and containers no longer print the password.** `yourturn start`
  shows it only on a terminal; in a service journal or `docker logs` it says
  where to find it: `yourturn info` (in Docker: `docker exec yourturn
  /yourturn info`). `--show-password` brings the old behaviour back.
- **The command line refuses a settings file with a mistake in it** (a
  misspelled setting, a value that makes no sense) and says what is wrong,
  instead of starting with other settings than the ones you wrote.
- **A relay with a public address no longer reaches the computer it runs
  on.** If a media server or another service on the same machine has to be
  reachable through the relay, list it under `allowed_peers`.
- **One client address gets 256 sessions at a time** and the server 5000 in
  all, unless you set other numbers (`max_sessions_per_ip`, `max_sessions`).
- An API that other computers can reach needs a token of at least 16
  characters.

### Security
- **A flood of requests without a password could stop the server.** Every
  such request left an entry behind for an hour, and every other request
  walked through all of them: a few hundred kilobits per second of junk were
  enough to make logins fail and to keep one processor core busy. Nothing is
  stored any more: the server signs what it hands out and checks the
  signature.
- **A session could reach other programs on the server computer** through
  the server's own public address, past any firewall in front of it. A relay
  with a public address now refuses this computer's own addresses, on every
  network it is on.
- **Sessions were unlimited.** One user could open sessions until the server
  ran out of memory or of open files, at which point the API and TCP stopped
  working without a word in the log. There are limits now: per client
  address, per user if wanted, and for the server as a whole, which also
  leaves room for everything else that needs open files. A refused session
  is answered properly (486 or 508), counted, and reported in the log.
- **Passwords could be guessed without limit and without a trace**, thousands
  of times per second. Failed logins are now logged and counted, and an
  address that fails 30 times within a minute is ignored for a minute, then
  two, four… up to 15 (`max_failed_logins`). Sessions that are open carry
  on. A request has to carry something the server sent to its address before
  its password is looked at, so nobody can get somebody else's address
  paused.
- **A session opened with time-limited credentials outlived them**: it could
  be refreshed for as long as its device liked. It now ends when the
  credentials do.
- **The password ended up in service logs** (journald, `docker logs`),
  because `yourturn start` printed it. See above.
- The server could be used to send unrequested traffic to somebody else:
  an answer to a request without a password is almost four times as large as
  the request, and UDP senders can be made up. One address now gets at most
  200 such answers per second.
- The API stopped answering when 16 connections were opened and left idle.
  It now serves 32 at a time and makes room for a new one by closing the
  oldest; a request has 5 seconds to arrive, and a wrong token is answered
  with a delay.
- Weak secrets are pointed out at start: passwords shorter than 8
  characters, a shared secret shorter than 16, and an API that listens
  beyond 127.0.0.1 (its token travels unencrypted).
- The settings file was readable by other users of the computer for a
  moment each time it was written.
- One session can hold 256 permissions and 256 channels. A slow device on
  TCP or TLS can have at most 1 MB of relayed data waiting for it.
- A TCP or TLS client limit that counted per address counts an IPv6 /64 as
  one address, as the new limits do.

### Fixed
- **A typing mistake in the settings file reset everything.** A value like
  `port = 70000` made the server start with fresh defaults: a new password,
  no users, listening on every address. The command line now stops with an
  explanation and leaves the file alone. The apps keep every setting that is
  usable, say what they could not use, and keep a copy of the file
  (`config.toml.bak`).
- Misspelled settings (`lan_peer`, `api_tokn`, `[[user]]`) were silently
  ignored. They are errors now, with the setting that was probably meant.
- `yourturn info | head` and similar ended with a crash report.
- The desktop app saved settings only when the server was turned on or the
  app closed properly. It now saves a moment after each change.
- Over TCP and TLS, an answer of the server could be lost when its device
  was slow to read relayed data, leaving the device waiting for good.
  Answers have a queue of their own now and are written first.
- A renewed TLS certificate was only read at the next start. The files are
  checked twice a minute and loaded again when they changed.
- `--public-ip public` asked for the public address once. It is asked for
  again every five minutes, and a new address is announced without a
  restart.
- A session that was disconnected could be answered with "allocation
  mismatch" when its device asked for a new one right away.

### Added
- **Lists of peers that are always or never reachable**, like coturn's
  `allowed-peer-ip` and `denied-peer-ip`: `allowed_peers` and `denied_peers`
  in the settings file, `--allow-peer` and `--deny-peer` on the command
  line, two fields under *Settings → Network* in the desktop app. An entry
  is an address or a network, with ports if you like: `192.168.7.0/24`,
  `203.0.113.9:10000-20000`, `[2001:db8::/32]`. What is allowed wins over
  every other rule.
- Limits: `max_sessions` (0 = automatic), `max_sessions_per_ip`,
  `max_sessions_per_user`, `max_failed_logins`, each also as a command-line
  option and an environment variable.
- `/status` and `/metrics` report refused sessions and failed logins
  (`yourturn_refused_sessions_total`, `yourturn_failed_logins_total`).
- `yourturn start --show-password`.

### Changed
- A session is listed with its user from its first moment, and the log says
  why each one ended (released, expired, its connection closed,
  disconnected).
- A request with an outdated nonce is answered with 438 before its password
  is checked, as RFC 5389 and coturn do.
- Dates and times come from `jiff` instead of `chrono`; dependencies are
  updated.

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
- Windows on ARM: releases carry `yourturn-windows-arm64.exe`,
  `yourturn-cli-windows-arm64.exe` and `yourturn-<version>-windows-arm64.zip`,
  built and tested on an ARM machine. CI runs the tests there too.
- Releases also carry the Windows programs as plain `.exe` files
  (`yourturn-windows-amd64.exe`, `yourturn-cli-windows-amd64.exe`) and the
  macOS app as a disk image (`yourturn-macos-universal.dmg`), next to the
  zip archives.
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
- The first-start notes for macOS describe *System Settings → Privacy &
  Security → Open Anyway*: since macOS 15 a right-click no longer opens an
  app that is not notarized.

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
