# Changelog

All notable changes to YourTURN are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/) and the
project uses [Semantic Versioning](https://semver.org/).

## [0.1.0] - 2026-11-30

### Added
- Standalone TURN/STUN server (UDP) built on the pure-Rust `turn` crate.
- Desktop app with a one-click **Turn ON / Turn OFF** button, live status
  (uptime, active relay sessions, relayed traffic), copyable connection info
  (TURN/STUN URLs, credentials, `iceServers` JSON, JavaScript snippet),
  editable settings and a live log.
- Command-line interface: `start`, `info`, `interfaces`, `public-ip`, `config`,
  `credentials`, with environment-variable support for every server option.
- Automatic LAN IP detection, optional public IP detection via STUN.
- Static username/password plus optional time-limited credentials from a
  shared secret (TURN REST API, coturn-compatible).
- Optional relay port range.
- Settings saved per user; random password generated on first run.
- GitHub Actions: CI on Windows/Linux/macOS and automatic release builds for
  Windows (x86_64), macOS (universal `.app`), Linux (x86_64, ARM64) and a
  static headless Linux build.
