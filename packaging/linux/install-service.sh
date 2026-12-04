#!/bin/sh
# Installs the YourTURN command-line server as a systemd service.
#
#   curl -fsSL https://github.com/iprodev/YourTURN/releases/latest/download/install-service.sh | sudo sh
#
# Without internet access on the server, copy this script and the program
# (yourturn-linux-amd64, -arm64 or -armv7) to it and run:
#
#   sudo sh install-service.sh ./yourturn-linux-amd64
#
# Another version:  sudo YOURTURN_VERSION=v0.5.0 sh install-service.sh
# Remove again:     sudo sh install-service.sh --uninstall
#
# What it sets up:
#   /usr/local/bin/yourturn               the program
#   /etc/systemd/system/yourturn.service  the service (user "yourturn")
#   /etc/default/yourturn                 options, as environment variables
#   /var/lib/yourturn/yourturn.toml       settings, created on the first start
#   /var/log/yourturn/                    one log file per day
set -eu

REPO="iprodev/YourTURN"
BIN=/usr/local/bin/yourturn
UNIT=/etc/systemd/system/yourturn.service
OPTIONS=/etc/default/yourturn
VERSION="${YOURTURN_VERSION:-latest}"

say() { printf '%s\n' "$*"; }
fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" -eq 0 ] || fail "run this as root (sudo sh $0)"
command -v systemctl >/dev/null 2>&1 || fail "this system has no systemd; run the program yourself: yourturn start"

if [ "${1:-}" = "--uninstall" ]; then
    systemctl disable --now yourturn.service >/dev/null 2>&1 || true
    rm -f "$UNIT" "$BIN"
    systemctl daemon-reload
    say "YourTURN removed. Settings and logs are kept in /var/lib/yourturn, /var/log/yourturn and $OPTIONS."
    exit 0
fi

case "$(uname -m)" in
    x86_64 | amd64) ASSET=yourturn-linux-amd64 ;;
    aarch64 | arm64) ASSET=yourturn-linux-arm64 ;;
    armv7l | armv7) ASSET=yourturn-linux-armv7 ;;
    *) fail "no ready-made program for $(uname -m); build it from the source (see the README)" ;;
esac

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

fetch() { # fetch URL FILE
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1"
    else
        fail "curl or wget is needed to download the program"
    fi
}

if [ -n "${1:-}" ]; then
    [ -f "$1" ] || fail "$1 is not a file"
    cp "$1" "$TMP/yourturn"
    say "Using the program in $1"
else
    if [ "$VERSION" = "latest" ]; then
        BASE="https://github.com/$REPO/releases/latest/download"
    else
        BASE="https://github.com/$REPO/releases/download/$VERSION"
    fi
    say "Downloading $ASSET ($VERSION)..."
    fetch "$BASE/$ASSET" "$TMP/yourturn" || fail "could not download $BASE/$ASSET"
    # Compare with the checksum published next to it.
    if command -v sha256sum >/dev/null 2>&1 && fetch "$BASE/SHA256SUMS.txt" "$TMP/sums" 2>/dev/null; then
        WANT="$(awk -v f="$ASSET" '$2 == f || $2 == "*" f { print $1 }' "$TMP/sums")"
        HAVE="$(sha256sum "$TMP/yourturn" | awk '{ print $1 }')"
        [ -n "$WANT" ] || fail "SHA256SUMS.txt does not list $ASSET"
        [ "$WANT" = "$HAVE" ] || fail "the download is damaged (checksum mismatch); try again"
        say "Checksum OK."
    fi
fi
chmod 755 "$TMP/yourturn"
"$TMP/yourturn" --version >/dev/null 2>&1 || fail "the program does not run on this system ($(uname -m))"

if ! id yourturn >/dev/null 2>&1; then
    NOLOGIN="$(command -v nologin || echo /usr/sbin/nologin)"
    useradd --system --user-group --no-create-home --home-dir /var/lib/yourturn --shell "$NOLOGIN" yourturn
fi

# Stop a running copy before replacing its program.
systemctl stop yourturn.service >/dev/null 2>&1 || true
install -m 755 "$TMP/yourturn" "$BIN"

if [ ! -e "$OPTIONS" ]; then
    cat > "$OPTIONS" <<'OPTIONS_EOF'
# Options of the YourTURN service. After a change: systemctl restart yourturn
# Every option of "yourturn start --help" has a variable like these.

# The address clients connect to. "public" asks a STUN server for this
# server's public address at each start; or write the address itself.
#YOURTURN_PUBLIC_IP=public

# Limit the UDP ports used for relaying, to open only these in a firewall.
#YOURTURN_RELAY_PORTS=49152-65535

# TURN over TLS.
#YOURTURN_TLS_CERT=/etc/yourturn/fullchain.pem
#YOURTURN_TLS_KEY=/etc/yourturn/privkey.pem
#YOURTURN_DOMAIN=turn.example.com

# The local API: "yourturn sessions", "yourturn disconnect", Prometheus /metrics.
#YOURTURN_API=127.0.0.1:3480
OPTIONS_EOF
    chmod 640 "$OPTIONS"
    chgrp yourturn "$OPTIONS"
fi

cat > "$UNIT" <<'UNIT_EOF'
[Unit]
Description=YourTURN TURN/STUN server
Documentation=https://github.com/iprodev/YourTURN
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/yourturn start
Environment=YOURTURN_CONFIG=/var/lib/yourturn/yourturn.toml
Environment=YOURTURN_LOG_DIR=/var/log/yourturn
EnvironmentFile=-/etc/default/yourturn
User=yourturn
Group=yourturn
StateDirectory=yourturn
StateDirectoryMode=0750
LogsDirectory=yourturn
LogsDirectoryMode=0750
Restart=on-failure
RestartSec=3
# Every connection and every relay session is an open file.
LimitNOFILE=65536

# Ports below 1024 (TLS on 443) without being root, and nothing else.
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
PrivateDevices=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectControlGroups=true
RestrictAddressFamilies=AF_INET AF_INET6 AF_NETLINK AF_UNIX
RestrictNamespaces=true
RestrictRealtime=true
LockPersonality=true
MemoryDenyWriteExecute=true
SystemCallArchitectures=native

[Install]
WantedBy=multi-user.target
UNIT_EOF

systemctl daemon-reload
systemctl enable --now yourturn.service

say ""
say "YourTURN $("$BIN" --version | awk '{ print $2 }') is installed and running."
say ""
say "  Address and password:  sudo -u yourturn YOURTURN_CONFIG=/var/lib/yourturn/yourturn.toml $BIN info"
say "  Status and log:        systemctl status yourturn    journalctl -u yourturn -f"
say "  Options:               $OPTIONS   (then: systemctl restart yourturn)"
say ""
say "Open these in your firewall: UDP and TCP 3478, and the relay ports (UDP)."
say "On a server behind a router or a cloud address, set YOURTURN_PUBLIC_IP in $OPTIONS."
