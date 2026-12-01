# Changelog

All notable changes to YourTURN are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/) and the
project uses [Semantic Versioning](https://semver.org/).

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
