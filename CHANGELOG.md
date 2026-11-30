# Changelog

All notable changes to YourTURN are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/) and the
project uses [Semantic Versioning](https://semver.org/).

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
