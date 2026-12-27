#!/usr/bin/env bash
# Lignite bootstrap installer for a minimal Debian 13 (trixie) system.
#
#   curl -fsSL https://github.com/hinky-dev/lignite/releases/latest/download/install.sh -o install.sh
#   bash install.sh        (as root)
#
# What it does:
#   1. Installs the services Lignite drives, straight from Debian's own
#      archive (nftables, dnsmasq, unbound, suricata, samba, wireguard-tools, tor…).
#   2. Downloads the Lignite binary from the release host and checks its
#      SHA-256 against the published SHA256SUMS.
#   3. Writes a starter configuration and starts the management daemon.
#
# What it does NOT do: touch your network. Interfaces, firewall, DHCP and DNS
# stay exactly as they are until you run `lignite apply` (or apply from the
# web console), and that step is undone automatically unless you confirm it.
#
# Settings (environment variables):
#   LIGNITE_REPO       GitHub repository, owner/name     (default: hinky-dev/lignite)
#   LIGNITE_BASE_URL   download from this URL instead of GitHub (e.g. CloudFront)
#   LIGNITE_GITHUB_TOKEN  only for a private repository: a token that can read it
#   LIGNITE_VERSION    release tag to install            (default: latest)
#   LIGNITE_BINARY     install this local binary instead of downloading
#   LIGNITE_WAN        internet-facing interface         (default: ask)
#   LIGNITE_LAN        local-network interface           (default: ask)
#   LIGNITE_LAN_ADDR   router address on the LAN         (default: 192.168.10.1/24)
#   LIGNITE_PASSWORD   console password                  (default: ask)
#   LIGNITE_FORCE=1    continue on an unsupported system

set -euo pipefail

# Where releases live. scripts/build-release.sh can rewrite these two lines for
# a fork (RELEASE_REPO) or a plain HTTPS mirror such as CloudFront
# (RELEASE_BASE_URL); a base URL, when set, is used instead of GitHub.
DEFAULT_REPO="hinky-dev/lignite"
DEFAULT_BASE_URL=""

RELEASE_VERSION="${LIGNITE_VERSION:-latest}"
REPO="${LIGNITE_REPO:-$DEFAULT_REPO}"
BASE_URL="${LIGNITE_BASE_URL:-$DEFAULT_BASE_URL}"
BASE_URL="${BASE_URL%/}"
# Remembered for `lignite update`; install_binary may point BASE_URL at GitHub.
SOURCE_BASE_URL="$BASE_URL"
GITHUB_API="${LIGNITE_GITHUB_API:-https://api.github.com}"
ARTIFACT="lignite-x86_64-linux.tar.gz"
BIN=/usr/local/bin/lignite

# Services Lignite configures. All of them come from Debian's archive.
PACKAGES=(
  nftables            # firewall and NAT
  dnsmasq             # DHCP, local DNS, blocklist enforcement
  unbound             # validating recursive resolver behind dnsmasq
  dns-root-data
  suricata            # IDS / IPS
  suricata-update
  samba               # file sharing
  wireguard-tools     # VPN
  tor                 # optional routing through the Tor network
  rclone fuse3        # optional file shares backed by S3
  cryptsetup-bin      # unlocking encrypted (LUKS) drives that are plugged in
  avahi-daemon wsdd2  # optional: announce file shares to Finder and Explorer
  ethtool irqbalance conntrack iproute2 tcpdump   # NIC tuning and diagnostics
  ieee-data                                       # who makes which network cards, for the Devices list
  chrony              # time
  curl ca-certificates logrotate
)
# Units the packages enable on install. Lignite turns on the ones a
# configuration asks for when it is applied.
PACKAGE_UNITS=(dnsmasq.service unbound.service smbd.service nmbd.service samba-ad-dc.service suricata.service tor@default.service tor.service avahi-daemon.service avahi-daemon.socket wsdd2.service)

TMP=""
POLICY=/usr/sbin/policy-rc.d
POLICY_CREATED=0
cleanup() {
  if [ -n "$TMP" ]; then rm -rf "$TMP"; fi
  if [ "$POLICY_CREATED" -eq 1 ]; then rm -f "$POLICY"; fi
}
trap cleanup EXIT

say()  { printf '\033[1m==> %s\033[0m\n' "$*"; }
warn() { printf '\033[33mwarning:\033[0m %s\n' "$*" >&2; }
die()  { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

# When the script is piped into bash, stdin is the script itself; talk to the
# terminal directly instead.
have_tty() { [ -r /dev/tty ] && [ -w /dev/tty ] && (: </dev/tty) 2>/dev/null; }
ask() {  # ask <prompt> <default>
  local reply
  have_tty || die "$1 was not given and there is no terminal to ask on. Set the matching LIGNITE_* variable."
  read -r -p "$1 [$2]: " reply </dev/tty || true
  printf '%s' "${reply:-$2}"
}

preflight() {
  [ "$(id -u)" -eq 0 ] || die "run this installer as root"
  local id version arch
  # Read os-release in a subshell: it defines VERSION, NAME, ID and more, and
  # must not overwrite this script's own variables.
  # shellcheck disable=SC1091
  id="$(. /etc/os-release 2>/dev/null && printf '%s' "${ID:-}")" || id=""
  # shellcheck disable=SC1091
  version="$(. /etc/os-release 2>/dev/null && printf '%s' "${VERSION_ID:-}")" || version=""
  arch="$(uname -m)"
  if [ "$id" != "debian" ] || [ "$version" != "13" ] || [ "$arch" != "x86_64" ]; then
    if [ "${LIGNITE_FORCE:-0}" = "1" ]; then
      warn "unsupported system (${id:-unknown} ${version:-?} on $arch); continuing because LIGNITE_FORCE=1"
    else
      die "Lignite targets Debian 13 on x86_64; this is ${id:-unknown} ${version:-?} on $arch. Set LIGNITE_FORCE=1 to try anyway."
    fi
  fi
  [ -d /run/systemd/system ] || die "systemd is not running; Lignite needs it"
}

install_packages() {
  say "Installing packages from the Debian archive"
  export DEBIAN_FRONTEND=noninteractive
  # Keep the freshly installed daemons from starting with their stock
  # configuration (a default dnsmasq would answer on every interface).
  if [ ! -e "$POLICY" ]; then
    printf '#!/bin/sh\nexit 101\n' >"$POLICY"
    chmod 755 "$POLICY"
    POLICY_CREATED=1
  fi
  apt-get update -q
  apt-get install -y -q --no-install-recommends "${PACKAGES[@]}"
  if [ "$POLICY_CREATED" -eq 1 ]; then
    rm -f "$POLICY"
    POLICY_CREATED=0
  fi
  local unit
  for unit in "${PACKAGE_UNITS[@]}"; do
    systemctl disable --quiet --now "$unit" 2>/dev/null || true
  done
}

# A connection can crawl for its whole life while the next one, to the same
# server, is fine. So the first tries give up on a transfer that stays under
# 100 kB/s for 6 s and start again on a new connection. The last try is the
# patient one, for lines that really are that slow: it only abandons a
# transfer that has all but stopped (under 1 kB/s for 30 s).
curl_https() {
  local try rc
  for try in 1 2 3; do
    rc=0
    curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 15 --speed-limit 100000 --speed-time 6 "$@" || rc=$?
    case "$rc" in
      0) return 0 ;;
      5|6|7|18|28|35|52|55|56|92) ;;   # lookup, connect or transfer trouble: worth a new connection
      *) return "$rc" ;;               # the server said no: final
    esac
  done
  curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 15 --speed-limit 1024 --speed-time 30 --retry 2 "$@"
}

# Downloads $1 from a plain HTTPS location: a public GitHub release, or
# LIGNITE_BASE_URL / CloudFront.
fetch_from_base_url() {
  curl_https -o "$TMP/$1" "$BASE_URL/$1"
}

# A private repository's release files are only reachable through GitHub's
# API, and only with a token. The token is kept in a root-only temporary file
# that curl reads, so it never appears in the process list, and is deleted as
# soon as the download is done.
github_token() {
  local token="$LIGNITE_GITHUB_TOKEN"
  case "$token" in *[![:graph:]]*) die "the GitHub token contains spaces or control characters" ;; esac
  (umask 077 && printf 'Authorization: Bearer %s\n' "$token" >"$TMP/auth")
  command -v jq >/dev/null || apt-get install -y -q --no-install-recommends jq
}

github_release() {
  local path="releases/latest"
  [ "$RELEASE_VERSION" = "latest" ] || path="releases/tags/$RELEASE_VERSION"
  curl_https -H @"$TMP/auth" -H "Accept: application/vnd.github+json" \
    -o "$TMP/release.json" "$GITHUB_API/repos/$REPO/$path" \
    || die "could not read release '$RELEASE_VERSION' of $REPO. Check that the release exists and that the token has 'Contents: Read-only' access to this repository."
}

# Downloads release file $1 through its API URL. GitHub answers with a redirect
# to short-lived storage; curl does not forward the token there.
fetch_from_github() {
  local url
  url="$(jq -r --arg name "$1" '.assets[]? | select(.name == $name) | .url' "$TMP/release.json" | head -n1)"
  [ -n "$url" ] || die "release $(jq -r '.tag_name // "?"' "$TMP/release.json") of $REPO has no file named $1"
  case "$url" in "$GITHUB_API"/*) ;; *) die "unexpected download location for $1" ;; esac
  curl_https -H @"$TMP/auth" -H "Accept: application/octet-stream" -o "$TMP/$1" "$url"
}

install_binary() {
  if [ -n "${LIGNITE_BINARY:-}" ]; then
    say "Installing Lignite from $LIGNITE_BINARY"
    [ -x "$LIGNITE_BINARY" ] || die "$LIGNITE_BINARY is not an executable file"
    install -m 0755 "$LIGNITE_BINARY" "$BIN"
  else
    TMP="$(mktemp -d)"
    local fetch file
    if [ -n "$BASE_URL" ]; then
      fetch=fetch_from_base_url
    elif [ -n "${LIGNITE_GITHUB_TOKEN:-}" ]; then
      github_token
      github_release
      fetch=fetch_from_github
    elif [ "$RELEASE_VERSION" = "latest" ]; then
      BASE_URL="https://github.com/$REPO/releases/latest/download"
      fetch=fetch_from_base_url
    else
      BASE_URL="https://github.com/$REPO/releases/download/$RELEASE_VERSION"
      fetch=fetch_from_base_url
    fi
    say "Downloading Lignite ($RELEASE_VERSION) from ${BASE_URL:-github.com/$REPO (authenticated)}"
    for file in "$ARTIFACT" SHA256SUMS; do
      "$fetch" "$file" || die "could not download $file. Check that release '$RELEASE_VERSION' exists${BASE_URL:+ at $BASE_URL}."
    done
    rm -f "$TMP/auth"
    (cd "$TMP" && grep " $ARTIFACT\$" SHA256SUMS | sha256sum -c --quiet -) \
      || die "checksum mismatch for $ARTIFACT; nothing was installed"
    tar -xzf "$TMP/$ARTIFACT" -C "$TMP" --no-same-owner lignite \
      || die "the release archive does not contain the lignite binary"
    install -m 0755 "$TMP/lignite" "$BIN"
  fi
  "$BIN" --version
}

install_system_files() {
  say "Installing the lignite service"
  install -d -m 0700 /etc/lignite
  install -d -m 0755 /var/lib/lignite /var/log/lignite

  cat >/etc/systemd/system/lignite.service <<'UNIT'
[Unit]
Description=Lignite router management daemon
Documentation=https://github.com/hinky-dev/lignite
After=nftables.service systemd-networkd.service
Wants=nftables.service

[Service]
Type=simple
ExecStart=/usr/local/bin/lignite daemon
Restart=on-failure
RestartSec=2
# The daemon rewrites system configuration and drives nft and systemctl, so it
# runs as root, but it never needs anyone's home directory or new privileges.
NoNewPrivileges=true
ProtectHome=true
PrivateTmp=true

[Install]
WantedBy=multi-user.target
UNIT

  cat >/etc/logrotate.d/lignite <<'ROTATE'
/var/log/lignite/dnsmasq.log {
    daily
    rotate 7
    missingok
    notifempty
    compress
    delaycompress
    copytruncate
}
ROTATE
  systemctl daemon-reload
}

# Physical interfaces as "name driver ..."; ports on the 10 GbE cards sort
# first (ixgbe: X520/X540/X550, i40e: X710/XL710, ice: E810), so they are the
# ones proposed as WAN and LAN.
list_nics() {
  "$BIN" interfaces | awk '{print (($2 == "ixgbe" || $2 == "i40e" || $2 == "ice") ? 0 : 1), $0}' | sort -k1,1n -k2,2 | cut -d' ' -f2-
}

choose_interfaces() {
  WAN="${LIGNITE_WAN:-}"
  LAN="${LIGNITE_LAN:-}"
  LAN_ADDR="${LIGNITE_LAN_ADDR:-}"
  local nics first second
  nics="$(list_nics)"
  [ -n "$nics" ] || die "no physical network interface was found"
  first="$(printf '%s\n' "$nics" | awk 'NR==1{print $1}')"
  second="$(printf '%s\n' "$nics" | awk 'NR==2{print $1}')"

  if [ -z "$WAN" ] || [ -z "$LAN" ]; then
    echo
    echo "Network interfaces on this machine:"
    printf '%s\n' "$nics" | sed 's/^/    /'
    echo
  fi
  [ -n "$WAN" ] || WAN="$(ask "Interface facing the internet (WAN)" "$first")"
  [ -n "$LAN" ] || LAN="$(ask "Interface facing your local network (LAN)" "${second:-$first}")"
  [ -n "$LAN_ADDR" ] || { if have_tty; then LAN_ADDR="$(ask "Router address on the LAN" "192.168.10.1/24")"; else LAN_ADDR="192.168.10.1/24"; fi; }
  [ "$WAN" != "$LAN" ] || die "WAN and LAN must be different interfaces"
  for nic in "$WAN" "$LAN"; do
    [ -e "/sys/class/net/$nic" ] || die "interface $nic does not exist"
  done
}

# Tells `lignite update` where this router's releases come from, when that is
# not the default repository.
record_release_source() {
  local file=/etc/lignite/update.json
  case "$SOURCE_BASE_URL$REPO" in *[\"\\[:space:]]*) die "the release location contains characters that are not allowed" ;; esac
  if [ -n "$SOURCE_BASE_URL" ]; then
    printf '{"baseUrl": "%s"}\n' "$SOURCE_BASE_URL" >"$file"
  elif [ "$REPO" != "hinky-dev/lignite" ]; then
    printf '{"repo": "%s"}\n' "$REPO" >"$file"
  else
    rm -f "$file"
  fi
}

write_configuration() {
  if [ -e /etc/lignite/config.json ]; then
    say "Keeping the existing configuration in /etc/lignite/config.json"
    return
  fi
  choose_interfaces
  say "Writing a starter configuration (WAN=$WAN, LAN=$LAN, $LAN_ADDR)"
  "$BIN" init --wan "$WAN" --lan "$LAN" --lan-address "$LAN_ADDR"
}

set_password() {
  if [ -s /etc/lignite/admin.hash ]; then
    return
  fi
  say "Setting the console password"
  if [ -n "${LIGNITE_PASSWORD:-}" ]; then
    printf '%s\n' "$LIGNITE_PASSWORD" | "$BIN" passwd --stdin
  elif have_tty; then
    "$BIN" passwd </dev/tty
  else
    warn "no console password set; run 'lignite passwd' before using the web console"
  fi
}

finish() {
  systemctl enable --quiet lignite.service
  systemctl restart lignite.service
  local addr
  addr="$(ip -4 -o addr show scope global | awk '{print $4}' | cut -d/ -f1 | head -n1)"
  cat <<EOF

Lignite is installed. Nothing on your network has changed yet.

  Console (staged configuration):  https://${addr:-<this machine>}:8443
      The certificate is self-signed; your browser will ask you to accept it.

  Activate from a root terminal:   lignite apply
      Interfaces, firewall, DHCP and DNS switch to the Lignite configuration.
      Press Enter within 90 seconds to keep it. If you cannot (for example the
      change cut off your SSH session), the previous setup is restored.

  After activation the console and SSH are reachable from the LAN side only:
      https://$(printf '%s' "${LAN_ADDR:-192.168.10.1/24}" | cut -d/ -f1):8443

  Update later with:               lignite update   (or System → Software in the console)

  Useful commands:  lignite status | lignite check | lignite render | lignite rollback
EOF
}

main() {
  preflight
  install_packages
  install_binary
  install_system_files
  record_release_source
  write_configuration
  set_password
  finish
}

main "$@"
