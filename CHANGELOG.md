# Changelog

All notable changes to YourTURN are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/) and the
project uses [Semantic Versioning](https://semver.org/).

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
