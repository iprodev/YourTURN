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
- **Automatic network setup.** Detects your LAN IP (also with a VPN on), listens on all interfaces, generates a strong password on first run and remembers it. When the network changes (another Wi-Fi, a new DHCP address, the phone's hotspot) the running server follows by itself, without a restart.
- **Several networks at once.** A device on two networks (Wi-Fi and Ethernet, or a phone's Wi-Fi and its own hotspot) serves both: every client gets a relay on the address of the network it is on.
- **UDP, TCP and TLS.** TURN over UDP, plus TCP on the same port for networks that block UDP, and optional TURN over TLS (`turns:`) with your own certificate for networks that only let HTTPS through.
- **Copy & paste ready.** TURN/STUN URLs, username, password, a ready `iceServers` JSON array and a JavaScript `RTCPeerConnection` snippet — each one click away.
- **Live status.** Uptime, traffic in both directions, a log of every session, and the list of devices using the relay right now, each with a **Disconnect** button.
- **A password for each device.** Any number of users next to the main one; removing one takes the relay away from that device only.
- **Careful by default.** A relay with a public address does not pass traffic into your local network or to the computer it runs on, addresses that keep guessing passwords are paused, sessions are limited per address, connections that do nothing are closed after 20 seconds, and nothing a stranger sends can slow the server down or fill or forge its log. See [Protection and limits](#protection-and-limits).
- **Runs in the background.** Closing the window keeps the server running; a tray icon (menu bar on macOS) opens the app, turns the server on or off, or quits.
- **Full CLI** for servers, scripts and containers (`yourturn start`), with environment-variable support.
- **Made for servers too:** a [service installer](#running-as-a-linux-service), a [container image](#running-in-docker), a small [local API](#sessions-and-the-local-api) with Prometheus metrics, and a log file per day.
- **Time-limited credentials** (TURN REST API, compatible with coturn's `use-auth-secret`) alongside a static user.
- **Public IP detection** via STUN for servers behind NAT or in the cloud, and an optional **relay port range** for firewalls.
- **One-scan setup for [yourfile.here](https://yourfile.here):** a link and QR code that point yourfile.here at your relay.
- **Cross-platform:** Windows, macOS (Apple Silicon & Intel), Linux (x86_64 & ARM64), static command-line executables for Linux servers (x86_64, ARM64, ARMv7), and **Android** with a background service.
- Pure Rust. The TURN protocol engine comes from the [`turn`](https://crates.io/crates/turn) crate of the webrtc-rs project and is kept in this repository (`src/engine`), so the server itself decides how sessions are admitted, limited and ended.

## Download

Get the latest build from the **[Releases page](https://github.com/iprodev/YourTURN/releases/latest)**:

| System | File | How to run |
|---|---|---|
| Windows 10/11 (64-bit) | [`yourturn-windows-amd64.exe`](https://github.com/iprodev/YourTURN/releases/latest/download/yourturn-windows-amd64.exe) | Download and double-click; nothing to install |
| Windows, command line | `yourturn-cli-windows-amd64.exe` | The same program for terminals, scripts and services |
| Windows, both in a zip | `yourturn-<version>-windows-x86_64.zip` | Unzip, double-click **YourTURN.exe** |
| Windows 11 on ARM (Snapdragon, Surface Pro X) | [`yourturn-windows-arm64.exe`](https://github.com/iprodev/YourTURN/releases/latest/download/yourturn-windows-arm64.exe), `yourturn-cli-windows-arm64.exe`, `yourturn-<version>-windows-arm64.zip` | The same, built for ARM processors |
| macOS 11+ (Apple Silicon & Intel) | [`yourturn-macos-universal.dmg`](https://github.com/iprodev/YourTURN/releases/latest/download/yourturn-macos-universal.dmg) | Open it, drag **YourTURN** to Applications |
| macOS, as a zip | `yourturn-<version>-macos-universal.zip` | Unzip, move **YourTURN.app** to Applications, open it |
| Linux desktop (x86_64 / ARM64) | `yourturn-<version>-linux-<arch>.tar.gz` | Extract, run `./yourturn` (or `./install.sh` for a menu entry) |
| Linux server, command line only | `yourturn-linux-amd64` (x86_64), `yourturn-linux-arm64` (ARM64), `yourturn-linux-armv7` (32-bit ARM) | One static executable, nothing to extract or install: see [below](#linux-servers) |
| Linux server, as a service | `install-service.sh` | `curl … \| sudo sh`: see [Running as a Linux service](#running-as-a-linux-service) |
| Docker (amd64, arm64, armv7) | `ghcr.io/iprodev/yourturn` | See [Running in Docker](#running-in-docker) |
| With Rust installed | crate [`your-turn`](https://crates.io/crates/your-turn) | `cargo install your-turn` (the program is still called `yourturn`) |
| Android 8.0+, any phone | `yourturn-<version>-android-universal.apk` | Open the file on the phone and install it |
| Android, one architecture | `…-android-arm64-v8a.apk` (most phones), `…-android-armeabi-v7a.apk` (older 32-bit phones), `…-android-x86_64.apk` (emulators, Chromebooks) | Smaller download; pick the universal APK if unsure |

Each release also has a `SHA256SUMS.txt` file.

> **First start notes**
> - **Windows:** the program is not signed with a publisher certificate. The browser may ask whether to keep the download (*Keep*), and SmartScreen may warn about an unknown publisher → *More info* → *Run anyway*. Allow access when Windows Firewall asks.
> - **macOS:** the app is not notarized, so the first start is blocked. Try to open it once, then go to *System Settings → Privacy & Security* and click **Open Anyway** next to YourTURN. On macOS 14 and earlier, right-click **YourTURN.app** → *Open* → *Open* does the same. Or, in Terminal: `xattr -dr com.apple.quarantine /Applications/YourTURN.app`.
> - **Linux:** a normal desktop with X11 or Wayland and OpenGL is all that is needed.

### Linux servers

The command-line program is a single static file that runs on any Linux distribution (no GUI, no libraries needed). Download the one for your CPU and run it:

```sh
# x86_64: yourturn-linux-amd64 · ARM64: yourturn-linux-arm64 · 32-bit ARM: yourturn-linux-armv7
curl -Lo yourturn https://github.com/iprodev/YourTURN/releases/latest/download/yourturn-linux-amd64
chmod +x yourturn
./yourturn start --public-ip public
```

`uname -m` tells you the CPU: `x86_64` → amd64, `aarch64` → arm64, `armv7l` → armv7. To install it for every user: `sudo install yourturn /usr/local/bin/`. See [Using the command line](#using-the-command-line) and [Running as a Linux service](#running-as-a-linux-service).

## Using the app

1. Open **YourTURN** and press the big round button.
2. Copy the connection details (or the whole `iceServers` JSON) into your WebRTC app.
3. Watch uptime, sessions and traffic; the **Logs** tab shows every relay session. Press the button again to turn the server off.

The **Settings** tab (listen address, port, TCP, public IP, relay port range, username/password, realm, shared secret, TURN over TLS) can be edited while the server is off and is saved automatically. The app follows the system's light/dark theme.

**Closing the window** while the server is on keeps it running:

- On **Windows** and **macOS** the window goes to the tray (menu bar). Click the tray icon to open it again; its menu also has *Turn on/off* and *Quit YourTURN*.
- On **Linux** the window is minimized, because not every desktop shows tray icons. Where it does (KDE, most others; GNOME with the AppIndicator extension), the same tray menu is there.
- Starting YourTURN again brings up the running window instead of opening a second one.
- Turn this off in *Settings → This app* to have the close button quit as before. With the server off, closing always quits.

## Android

The Android app runs the same Rust engine as the desktop version.

- **Runs in the background.** While the server is on, a foreground service keeps it running with the screen off or the app closed, and shows a notification with the address, sessions and traffic. **Turn off** is right in the notification.
- **Keeps working on the move.** When the phone's network address changes (for example after Wi-Fi reconnects, or the hotspot is turned on), the running server announces the new address automatically, unless you set a fixed Public IP. With Wi-Fi and the phone's own hotspot on together, devices on both are served.
- **Optional:** *Start after reboot* turns the server back on after a restart if you left it on. *Allow background use* asks Android to exempt YourTURN from battery optimization so it is never paused.
- Requires Android 8.0 or newer. Allow notifications when asked so you can see the server status.
- Other devices usually reach the phone over **Wi-Fi**. Mobile data networks almost always block incoming connections.

- **Hotspot:** when the phone shares its connection (Wi-Fi hotspot, USB or Bluetooth tethering), the server announces the hotspot address, so devices that joined the hotspot can reach it.
- **VPN:** with a VPN app on, the server still announces the Wi-Fi address, not the VPN's.
- **TCP:** *Also over TCP* (on by default) serves clients whose network blocks UDP. TURN over TLS is a desktop/server feature.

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
yourturn sessions [--json]   List the relay sessions of the running server
yourturn disconnect <ID>     End one of them
yourturn gui                 Open the desktop app
```

Server options (for `start` and `info`) override the saved settings for that run:

| Option | Environment variable | Meaning |
|---|---|---|
| `-l, --listen <IP>` | `YOURTURN_LISTEN` | Address to listen on (`0.0.0.0` = all IPv4, `::` = all IPv6) |
| `-p, --port <PORT>` | `YOURTURN_PORT` | UDP (and TCP) port (default `3478`) |
| `--tcp <on\|off>` | `YOURTURN_TCP` | TURN over TCP on the same port (default `on`) |
| `--public-ip <IP\|auto\|public>` | `YOURTURN_PUBLIC_IP` | Address announced to clients; `public` detects it via STUN |
| `-u, --username <NAME>` | `YOURTURN_USERNAME` | TURN username |
| `-P, --password <PASS>` | `YOURTURN_PASSWORD` | TURN password |
| `--realm <REALM>` | `YOURTURN_REALM` | Authentication realm |
| `--relay-ports <MIN-MAX\|any>` | `YOURTURN_RELAY_PORTS` | UDP port range for relayed traffic |
| `--secret <SECRET\|none>` | `YOURTURN_SECRET` | Shared secret for time-limited credentials |
| `--tls-cert <FILE\|none>` | `YOURTURN_TLS_CERT` | Certificate chain (PEM); turns on TURN over TLS |
| `--tls-key <FILE>` | `YOURTURN_TLS_KEY` | Private key (PEM) for TLS |
| `--tls-port <PORT>` | `YOURTURN_TLS_PORT` | TCP port for TLS (default `5349`) |
| `--domain <NAME\|none>` | `YOURTURN_DOMAIN` | Host name in `turns:` URLs; must match the certificate |
| `--user <NAME:PASSWORD>` | `YOURTURN_USERS` (comma-separated) | One more user; repeat for several. Replaces the saved list (`none` empties it) |
| `--lan-peers <auto\|allow\|deny>` | `YOURTURN_LAN_PEERS` | May sessions reach local-network addresses? See [What the relay may reach](#what-the-relay-may-reach) |
| `--api <IP:PORT\|off>` | `YOURTURN_API` | Turns on the [local API](#sessions-and-the-local-api) |
| `--api-token <TOKEN>` | `YOURTURN_API_TOKEN` | Token for the API; required unless it listens on `127.0.0.1` |
| `--log-dir <DIR\|none>` | `YOURTURN_LOG_DIR` | Also write the log to `yourturn-YYYY-MM-DD.log` in this directory (kept for 14 days) |
| `--allow-peer <RANGE>` | `YOURTURN_ALLOWED_PEERS` (comma-separated) | Addresses sessions may always reach; repeat for several. See [What the relay may reach](#what-the-relay-may-reach) |
| `--deny-peer <RANGE>` | `YOURTURN_DENIED_PEERS` (comma-separated) | Addresses sessions may never reach |
| `--max-sessions <N>` | `YOURTURN_MAX_SESSIONS` | Most sessions at a time (`0` = automatic). See [Protection and limits](#protection-and-limits) |
| `--max-sessions-per-ip <N>` | `YOURTURN_MAX_SESSIONS_PER_IP` | Most sessions of one client address (default `256`, `0` = no limit) |
| `--max-sessions-per-user <N>` | `YOURTURN_MAX_SESSIONS_PER_USER` | Most sessions of one user (default `0` = no limit) |
| `--max-failed-logins <N>` | `YOURTURN_MAX_FAILED_LOGINS` | Failed logins per minute after which an address is paused (default `30`, `0` = never) |
| `--save` | | Store the options in the settings file (`start` only) |
| `-v, --verbose` | | Detailed protocol logs (`start` only) |
| `--show-password` | | Print the password even when the output is not a terminal (`start` only) |
| `--config <FILE>` | `YOURTURN_CONFIG` | Use another settings file |

Examples:

```sh
yourturn start                                   # saved settings (same as the app)
yourturn start -p 3479 -u alice -P 's3cret' --save
yourturn start --public-ip public --relay-ports 49160-49200
YOURTURN_PASSWORD=s3cret yourturn start          # e.g. in Docker / systemd
yourturn info --format json                      # just the iceServers array
yourturn info --format yourfile --qr             # yourfile.here setup link + QR code
yourturn start --tls-cert fullchain.pem --tls-key privkey.pem --domain turn.example.com
yourturn start --user phone:pw1 --user laptop:pw2   # a password for each device
yourturn start --api 127.0.0.1:3480              # then: yourturn sessions
```

With an auto-detected address, `yourturn start` follows network changes like the app: it keeps running, announces the new address and prints the new connection details. With `--public-ip public` it asks for the public address again every five minutes.

`yourturn start` prints the password and the ready-made `iceServers` only on a terminal. When its output is collected (a service journal, `docker logs`, a file), it leaves them out and says so: what is printed there is kept, and a password should not be. `yourturn info` shows them at any time; `--show-password` prints them all the same.

**Windows note:** `YourTURN.exe` is a windowed program, so a terminal does not wait for it to finish. For scripts, services and terminals use **`yourturn-cli-windows-amd64.exe`** (or `-arm64`; `yourturn-cli.exe` in the zip) — identical features, but a regular console program.

## Use with yourfile.here

[yourfile.here](https://yourfile.here) can send files through your own relay. YourTURN makes a link and QR code that set it up in one step:

1. Turn the server on and press **yourfile.here** on the Home screen (on Android it opens a sheet with a **Share** button too).
2. Choose how yourfile.here should use the relay:
   - **Alongside** — yourfile.here uses this relay or its own when devices can't connect directly.
   - **Instead** — when devices can't connect directly, yourfile.here uses this relay only, never its own.
   - **Always** — everything goes through this relay, even when devices could connect directly. The other device doesn't see this one's address.
3. Scan the QR code with the other device, or copy/share the link. yourfile.here shows the relay, asks *Use this relay on this device?*, saves it on **Use it** and immediately tests it ("It works.").

The choice is remembered. Good to know:

- The link uses the address the server announces (shown in the panel), with every transport that is on: UDP, TCP and TLS. If the address is on the wrong network (for example Ethernet instead of Wi-Fi), set the **Public IP** in Settings.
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
    {
      urls: ["turn:192.168.1.10:3478?transport=udp", "turn:192.168.1.10:3478?transport=tcp"],
      username: "yourturn",
      credential: "<password>",
    },
  ],
  // iceTransportPolicy: "relay",   // force traffic through the TURN server (handy for testing)
});
```

**Test it:** open the [Trickle ICE](https://webrtc.github.io/samples/src/content/peerconnection/trickle-ice/) page, add the TURN URL with the username and password, and click *Gather candidates*. A `relay` candidate means the server works.

## Reaching the server from the internet

By default the server announces your LAN IP, which is perfect for use inside your network. For clients on the internet:

1. Forward **UDP port 3478** (or your port) on your router to this computer, and **TCP 3478** for TURN over TCP (plus the TLS port if you use it).
2. Forward the **relay ports** as well. Limit them with *Relay ports* (e.g. `49160–49200`) so only a small range needs forwarding; without a range they are random. The app and `yourturn start` warn about this when the Public IP is not one of this computer's addresses.
3. Set **Public IP** to your public address (the **Detect** button / `--public-ip public` finds it).
4. Allow the ports in the computer's firewall.

On a cloud VM (AWS, GCP, Azure, Hetzner …) the same applies: open the UDP ports in the security group/firewall and use `--public-ip public`.

## TURN over TLS

Some networks only let HTTPS through. TURN over TLS (`turns:`) looks like HTTPS traffic and gets through them, especially on port 443. Browsers check the certificate, so you need a domain name that points to the server and a real certificate for it, for example from [Let's Encrypt](https://letsencrypt.org) (`certbot certonly --standalone -d turn.example.com`). Self-signed certificates are refused.

In the app: *Settings → TURN over TLS*, set the certificate file (`fullchain.pem`), the private key file (`privkey.pem`), the domain and the port. From the command line:

```sh
yourturn start --tls-cert /etc/letsencrypt/live/turn.example.com/fullchain.pem \
               --tls-key  /etc/letsencrypt/live/turn.example.com/privkey.pem \
               --domain turn.example.com --tls-port 443
```

The connection info then includes `turns:turn.example.com:443?transport=tcp`. Ports below 1024 need administrator/root rights on Linux and macOS (or `sudo setcap cap_net_bind_service=+ep ./yourturn`). Restart the server after renewing the certificate.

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

A session opened with such credentials ends when they expire, however often it is refreshed: give them the lifetime of the longest call you expect. Use a long random secret (16 characters or more); whoever knows it can make credentials at will.

## Several users

Besides the main username and password you can add any number of users, so that every device or person has a password of their own. In the app: *Settings → Authentication → More users*. On the command line: `--user NAME:PASSWORD` (repeatable). In the settings file:

```toml
[[users]]
name = "phone"
password = "…"

[[users]]
name = "laptop"
password = "…"
```

Removing a user (and restarting the server) takes the relay away from that device only; everybody else keeps their password. The session list shows who is who, and the yourfile.here panel (`yourturn info --format yourfile --for NAME`) makes a link for each user.

## Sessions and the local API

The app lists the devices using the relay on its home screen, with their user, address, duration and traffic, and a **Disconnect** button. A disconnected device can connect again; to keep it out, remove its user or change the password.

On a server the same is available from the command line once the API is on:

```sh
yourturn start --api 127.0.0.1:3480     # or api_listen = "127.0.0.1:3480" in the settings file
yourturn sessions                        # who is connected
yourturn disconnect 3                    # end session number 3
```

The API is plain HTTP and never shows a password:

| Request | Answer |
|---|---|
| `GET /status` | version, uptime, addresses, counters (JSON) |
| `GET /sessions` | the open sessions (JSON) |
| `POST /sessions/<id>/disconnect` | ends one |
| `GET /metrics` | the counters in Prometheus text format (`yourturn_sessions`, `yourturn_relayed_bytes_total`, `yourturn_tcp_connections`, `yourturn_refused_sessions_total`, `yourturn_failed_logins_total`, …) |

It is off by default. On `127.0.0.1` it needs no token; on any other address it requires one of at least 16 characters (`--api-token`, sent as `Authorization: Bearer <token>`). Requests from web pages are refused.

The API speaks plain HTTP: away from `127.0.0.1` its token travels unencrypted. Keep it on `127.0.0.1` and reach it through an SSH tunnel or a reverse proxy with TLS, unless the network in between is yours.

## What the relay may reach

Whoever has the password can send UDP packets through the relay. So that this is never a way into your own network, sessions are limited in where they can send (`lan_peers` in the settings file, *Settings → Network* in the app, `--lan-peers`):

- **auto** (default): a relay announced on a local address (your LAN) reaches local devices, as it must. A relay announced on a public address reaches the internet only, not `192.168.x.x`, `10.x.x.x` and the like.
- **allow**: local addresses are reachable from a public relay too. Needed when a device on the server's own network takes part in a connection without using the relay itself.
- **deny**: never.

Some addresses are not reachable whatever `lan_peers` says:

- **This computer itself**: `127.0.0.1`, and from a relay with a public address also the computer's own addresses on every network it is on. Packets that never leave the computer pass no firewall, so anything listening there would be open to everybody with the password.
- Link-local addresses (which include cloud metadata services), multicast and broadcast.

Two devices that both use the same server always reach each other: their packets are handed over inside the server, so a public relay address does not depend on the router sending packets back to where they came from.

### Allowed and denied peers

Two lists refine all of this, like coturn's `allowed-peer-ip` and `denied-peer-ip`. In the settings file:

```toml
allowed_peers = ["192.168.7.0/24", "203.0.113.9:10000-20000"]
denied_peers  = ["198.51.100.0/24", "[2001:db8:bad::/48]"]
```

On the command line: `--allow-peer` and `--deny-peer` (repeatable). In the app: *Settings → Network → Always reachable / Never reachable*.

An entry is one address or a network, optionally with a port or a port range: `192.0.2.7`, `10.0.0.0/8`, `192.0.2.7:5000`, `192.0.2.0/24:10000-20000`, `[2001:db8::1]:443`, `[2001:db8::/32]`.

- What is **allowed** is reachable whatever the other rules say: the local network, this computer's own addresses, even `127.0.0.1`. This is how a media server on the same machine as the relay stays reachable: list its address with its media ports, not the whole machine.
- What is **denied** is never reachable, unless it is also allowed.
- Everything else follows the rules above.

Both lists apply in both directions, and packets they stop are counted (`blocked_packets`).

## Protection and limits

A TURN server is reachable by everybody, and whoever has a password can open relays. These limits keep both from getting out of hand. All of them have working defaults; the settings are for servers that need other numbers.

| Setting | Default | What it limits |
|---|---|---|
| `max_sessions` | `0` = automatic | Relay sessions at a time. Automatic means 5000, or fewer where the system allows the server fewer open files (each session and each TCP connection is one). The server raises that limit at start as far as it may. |
| `max_sessions_per_ip` | `256` | Sessions of one client address (an IPv6 /64 counts as one). A browser opens a few per call, so this is on the order of 50 people calling from behind one address. `0` = no limit. |
| `max_sessions_per_user` | `0` = no limit | Sessions of one user. Useful when every user is one device. |
| `max_failed_logins` | `30` | Failed logins one address may make within a minute. After that, logins from it are ignored for a minute; the next time for two, then four, up to 15. Sessions that are open carry on. `0` = never. |

A session that is refused gets a proper answer (*486 Allocation Quota Reached* or *508 Insufficient Capacity*), a line in the log (not more than two a minute) and a place in the counters.

Without any setting:

- Requests without a password cost the server nothing it keeps, and one address gets at most 200 answers to them per second, so the server is of no use for flooding somebody else.
- A wrong password is logged with its address, and counted (`failed_logins`).
- One session holds at most 256 permissions and 256 channels.
- A connection over TCP or TLS that does nothing is closed after 20 seconds; one address can hold 16 of them.
- At start the log names passwords shorter than 8 characters and a shared secret shorter than 16.

Use a password that is hard to guess: the pause slows guessing down to a few hundred tries a day per address, which a short or common password does not survive for long. The generated one (20 random characters) does.

## Running as a Linux service

One command installs the [command-line program](#linux-servers) for your CPU as a systemd service that starts with the system:

```sh
curl -fsSL https://github.com/iprodev/YourTURN/releases/latest/download/install-service.sh | sudo sh
```

It creates the service user `yourturn`, keeps the settings in `/var/lib/yourturn/yourturn.toml` (made on the first start, with a random password) and a log file per day in `/var/log/yourturn/`. Options go into `/etc/default/yourturn` as environment variables, for example `YOURTURN_PUBLIC_IP=public` on a cloud server, followed by `sudo systemctl restart yourturn`.

```sh
sudo -u yourturn YOURTURN_CONFIG=/var/lib/yourturn/yourturn.toml yourturn info   # address and password
journalctl -u yourturn -f                                                      # the log
sudo sh install-service.sh --uninstall                                         # remove (settings are kept)
```

Without internet access on the server, copy `install-service.sh` and the program to it and run `sudo sh install-service.sh ./yourturn-linux-amd64`. The service stops cleanly on `SIGTERM`.

## Running in Docker

The image holds nothing but the static program (amd64, arm64, armv7):

```sh
docker run -d --name yourturn --restart unless-stopped --network host \
  -v yourturn:/data -e YOURTURN_PUBLIC_IP=public ghcr.io/iprodev/yourturn
docker exec yourturn /yourturn info    # address, username and password
docker logs yourturn                   # the log (the password is not printed there)
```

`--network host` is the simplest way to run a TURN server in a container, because relaying uses many UDP ports. Without it, publish the ports yourself and tell the server its outside address:

```sh
docker run -d --name yourturn --restart unless-stopped \
  -p 3478:3478/udp -p 3478:3478/tcp -p 49160-49200:49160-49200/udp \
  -e YOURTURN_PUBLIC_IP=203.0.113.10 -e YOURTURN_RELAY_PORTS=49160-49200 \
  -v yourturn:/data ghcr.io/iprodev/yourturn
```

The settings file is `/data/yourturn.toml`; every option of `yourturn start` also has an [environment variable](#using-the-command-line). The program runs as an unprivileged user.

## Settings file

Settings are stored as TOML and shared by the app and the CLI (`yourturn config path` prints the location):

| OS | Location |
|---|---|
| Windows | `%APPDATA%\iprodev\YourTURN\config\config.toml` |
| macOS | `~/Library/Application Support/dev.iprodev.YourTURN/config.toml` |
| Linux | `~/.config/yourturn/config.toml` |

The command line reads the file strictly: a setting it does not know (usually a known one misspelled) or a value that makes no sense is an error that names the line, and the server does not start. The file is never replaced. The apps, where nobody can fix a file first, keep every setting they can use, say in the log what they could not, and leave a copy of the file as it was next to it (`config.toml.bak`). The desktop app saves a moment after each change.

## Building from source

### Desktop and CLI

Requirements: [Rust](https://rustup.rs) 1.95 or newer. No other libraries are needed on any platform.

```sh
git clone https://github.com/iprodev/YourTURN.git
cd YourTURN
cargo build --release                         # target/release/yourturn (+ yourturn-cli)
cargo build --release --no-default-features   # headless build without the GUI
```

Or straight from [crates.io](https://crates.io/crates/your-turn): `cargo install your-turn` (add `--no-default-features` for the headless build). The crate is called `your-turn` because `yourturn` was taken; the programs are `yourturn` and `yourturn-cli` either way.

The static Linux executables of the releases are built with [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild), which cross-compiles from any machine:

```sh
pip install cargo-zigbuild ziglang
rustup target add aarch64-unknown-linux-musl          # or x86_64-unknown-linux-musl, armv7-unknown-linux-musleabihf
cargo zigbuild --release --no-default-features --target aarch64-unknown-linux-musl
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

Pushing a version tag builds every platform and attaches the files to a GitHub Release automatically (`.github/workflows/release.yml`). The same run pushes the container image to `ghcr.io` and, when the `CARGO_REGISTRY_TOKEN` secret holds a crates.io token, publishes the crate:

```sh
# 1. bump `version` in Cargo.toml and update CHANGELOG.md, then:
git commit -am "Release v0.5.0"
git tag v0.5.0
git push origin main v0.5.0
```

The Android APK is signed with your key when these repository secrets exist: `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` (see the Persian guide for creating them). Without them the APK is signed with a temporary key, which installs fine but cannot update an earlier install. The crate is only published when the tag and the `version` in `Cargo.toml` agree (a version on crates.io can never be replaced); the first push of the container image creates a private package, which you make public once under *Packages* on GitHub.

Publishing a release with a new tag from the GitHub web UI works too. A failed or missing build can be re-run from *Actions → Release → Run workflow* with the tag name; running it with no tag makes a test build (downloadable from the run's *Artifacts*) without publishing anything. Step-by-step instructions in Persian: [docs/GUIDE.fa.md](docs/GUIDE.fa.md).

## Project layout

```
src/
  main.rs            desktop-first executable (windowed on Windows)
  bin/yourturn-cli.rs  console executable (same features)
  app.rs             chooses GUI or CLI
  cli.rs             command-line interface (clap)
  gui/               desktop app (egui/eframe): screens, theme, widgets, tray
  controller.rs      runs the server for the GUI and Android, follows network changes
  server.rs          TURN server lifecycle: listeners, start, stop
  engine/            the TURN protocol engine (from the `turn` crate of webrtc-rs, MIT): requests,
                     allocations, signed nonces, login pauses, answer limits
  relay.rs           relay sockets and sessions: quotas, counters, where they may send, disconnecting
  stream.rs          TURN over TCP and TLS, connection limits
  api.rs             local API: sessions, disconnect, Prometheus metrics
  auth.rs            static + time-limited credentials
  config.rs          settings, validation, persistence
  net.rs             interface/LAN IP detection, public IP via STUN
  info.rs            connection URLs, iceServers JSON, JS snippet
  yourfile.rs        yourfile.here setup links and QR codes
  logging.rs         in-memory log for the GUI, stderr for the CLI, a file per day for servers
tests/server.rs      end-to-end tests (UDP/TCP/TLS relaying, sessions, users, peer lists, API, restarts, network changes)
tests/protection.rs  the server under pressure: floods, password guessing, quotas, expiring credentials
android/
  native/            Rust JNI bridge (libyourturn_android.so)
  app/               Kotlin + Jetpack Compose app, foreground service
assets/              icon (SVG/PNG/ICO/ICNS) and the Inter font
packaging/           macOS Info.plist, Linux .desktop + install script, service installer
Dockerfile           container image of the command-line server
.github/workflows/   CI and release automation
```

## Limitations

- Relaying to peers is UDP, as with every TURN server; RFC 6062 TCP relaying to peers is not supported (WebRTC doesn't use it).
- IPv4 relays are announced by default; IPv6 works when you listen on an IPv6 address.
- Serving several networks at once works with automatic addresses. With a Public IP set (a server behind a router), everybody gets that one address, because a router in between hides which network a client is on. A device on the server's own network then reaches the server only if the router can send packets back in ("hairpin").
- **Disconnect** ends a session; it does not keep the device out. Users are changed in the settings, with the server off.
- The local API has no TLS of its own (see [Sessions and the local API](#sessions-and-the-local-api)).
- Limits and pauses count per client address. Many people behind one address (a company, a mobile carrier) share them; raise `max_sessions_per_ip` for such users. Where the server sees *every* client under one address (some proxy and container network setups), also set `max_failed_logins = 0`, or one device with a wrong password pauses everybody.
- A device that shares its address with a flood of requests may need a few tries over UDP before it is answered (the server sends one address at most 200 answers per second to requests without a password). TCP and TLS, and sessions that are open, are not affected.

## License

[MIT](LICENSE) © 2026 Hemin Chawroka Yekshava. The TURN protocol engine in `src/engine` is derived from the [`turn`](https://crates.io/crates/turn) crate, © 2021 WebRTC.rs, under the [MIT license](src/engine/LICENSE-MIT). The Inter font is used under the [SIL Open Font License](assets/fonts/OFL.txt).
