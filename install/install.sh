#!/usr/bin/env bash
# Lignite bootstrap installer for a minimal Debian 13 (trixie), Raspberry Pi OS
# or Arch Linux system, on x86-64 or 64-bit ARM.
#
#   curl -fsSL https://github.com/hinky-dev/lignite/releases/latest/download/install.sh -o install.sh
#   bash install.sh        (as root)
#
# What it does:
#   1. Installs the services Lignite drives, straight from the system's own
#      repositories (nftables, dnsmasq, unbound, suricata, samba, wireguard-tools,
#      tor…), with apt on Debian and Raspberry Pi OS and with pacman on Arch.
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
#   LIGNITE_MANAGE_FROM  other interfaces that may reach SSH and the console, e.g. the
#                      Wi-Fi link this machine is set up over (default: ask, else none)
#   LIGNITE_WAN_MANAGEMENT=1  let SSH and the console in from the WAN side too, for a
#                      machine that is set up from there (default: ask if you are
#                      connected through it, else no)
#   When the LAN interface is a Wi-Fi radio, the local network is a Wi-Fi network
#   this machine offers (an access point):
#   LIGNITE_WIFI_NAME        its name                    (default: ask)
#   LIGNITE_WIFI_COUNTRY     two-letter country code     (default: ask)
#   LIGNITE_WIFI_PASSPHRASE  its passphrase, 8 to 63 characters (default: ask; it is
#                      stored where only root can read it, not in the configuration)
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
# Set by preflight: the release file for this machine's processor, and whose
# ways the system follows for packages ("debian", which is also Raspberry Pi
# OS, or "arch").
ARTIFACT=""
FAMILY=""
BIN=/usr/local/bin/lignite

# Services Lignite configures. All of them come from the system's own
# repositories. First by Debian's names, then by Arch's.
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
  procps                                          # sysctl: kernel settings and the router's name
  ieee-data                                       # who makes which network cards, for the Devices list
  chrony              # time
  curl ca-certificates logrotate
)
# Arch's own repositories have no Suricata, so intrusion detection is left
# out there; Windows finds file shares through wsdd in place of wsdd2.
PACKAGES_ARCH=(
  nftables dnsmasq unbound dnssec-anchors
  samba wireguard-tools tor
  rclone fuse3 cryptsetup
  avahi wsdd
  ethtool irqbalance conntrack-tools iproute2 tcpdump
  procps-ng
  hwdata
  chrony
  curl ca-certificates logrotate
)
# Units the packages enable on install. Lignite turns on the ones a
# configuration asks for when it is applied.
PACKAGE_UNITS=(dnsmasq.service unbound.service smbd.service nmbd.service samba-ad-dc.service suricata.service tor@default.service tor.service avahi-daemon.service avahi-daemon.socket wsdd2.service)
# Arch starts nothing by itself; these are only switched off in case they were on.
PACKAGE_UNITS_ARCH=(dnsmasq.service unbound.service smb.service nmb.service tor.service avahi-daemon.service avahi-daemon.socket wsdd.service)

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

# Which system this is, from os-release. Raspberry Pi OS calls itself Debian
# (or, the 32-bit one, Raspbian); its own package source gives it away.
detect_system() {
  local id like
  # Read os-release in a subshell: it defines VERSION, NAME, ID and more, and
  # must not overwrite this script's own variables.
  # shellcheck disable=SC1091
  id="$(. /etc/os-release 2>/dev/null && printf '%s' "${ID:-}")" || id=""
  # shellcheck disable=SC1091
  like="$(. /etc/os-release 2>/dev/null && printf '%s' "${ID_LIKE:-}")" || like=""
  # shellcheck disable=SC1091
  OS_VERSION="$(. /etc/os-release 2>/dev/null && printf '%s' "${VERSION_ID:-}")" || OS_VERSION=""
  OS_ID="${id:-unknown}"
  case "$id" in
    raspbian) FAMILY=debian; OS_NAME="Raspberry Pi OS" ;;
    debian)
      FAMILY=debian; OS_NAME="Debian"
      if [ -e /etc/rpi-issue ] || [ -e /etc/apt/sources.list.d/raspi.list ] || [ -e /etc/apt/sources.list.d/raspi.sources ]; then OS_NAME="Raspberry Pi OS"; fi ;;
    arch|archarm) FAMILY=arch; OS_NAME="Arch Linux" ;;
    *)
      OS_NAME=""
      case " $like " in
        *" debian "*|*" ubuntu "*) FAMILY=debian ;;
        *" arch "*) FAMILY=arch ;;
        *) FAMILY="" ;;
      esac ;;
  esac
}

preflight() {
  [ "$(id -u)" -eq 0 ] || die "run this installer as root"
  local arch problem=""
  arch="$(uname -m)"
  case "$arch" in
    x86_64) ARTIFACT="lignite-x86_64-linux.tar.gz" ;;
    aarch64|arm64) ARTIFACT="lignite-aarch64-linux.tar.gz" ;;
    *) [ -n "${LIGNITE_BINARY:-}" ] || die "there is no Lignite build for this processor ($arch); builds exist for x86-64 and 64-bit ARM. A Raspberry Pi needs the 64-bit Raspberry Pi OS." ;;
  esac
  detect_system
  case "$OS_NAME" in
    Debian) [ "$OS_VERSION" = "13" ] || problem="Lignite is built for Debian 13; this is Debian ${OS_VERSION:-?}" ;;
    "Raspberry Pi OS") case "$OS_VERSION" in 12|13) ;; *) problem="Lignite is built for Raspberry Pi OS based on Debian 12 or 13; this one is based on ${OS_VERSION:-?}" ;; esac ;;
    "Arch Linux") ;;
    *) problem="Lignite is built for Debian 13, Raspberry Pi OS and Arch Linux; this is $OS_ID ${OS_VERSION:-}" ;;
  esac
  if [ -n "$problem" ]; then
    if [ "${LIGNITE_FORCE:-0}" = "1" ] && [ -n "$FAMILY" ]; then
      warn "unsupported system ($problem); continuing because LIGNITE_FORCE=1"
    elif [ "${LIGNITE_FORCE:-0}" = "1" ]; then
      die "$problem, and it uses neither apt nor pacman as far as its os-release says, so there is nothing to install the services with."
    else
      die "$problem. Set LIGNITE_FORCE=1 to try anyway."
    fi
  fi
  [ -d /run/systemd/system ] || die "systemd is not running; Lignite needs it"
  say "This is ${OS_NAME:-$OS_ID}${OS_VERSION:+ $OS_VERSION} on $arch"
}

install_packages_debian() {
  say "Installing packages from the ${OS_NAME:-Debian} archive"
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

install_packages_arch() {
  say "Installing packages from Arch's repositories"
  # Not `pacman -Sy`: fresh lists with old packages leave a system half-updated.
  # Arch starts no service on install, so nothing answers with stock settings.
  pacman -S --needed --noconfirm --noprogressbar "${PACKAGES_ARCH[@]}" \
    || die "pacman could not install the packages. If its package lists are out of date, bring the system up to date with 'pacman -Syu' and run this installer again."
  local unit
  for unit in "${PACKAGE_UNITS_ARCH[@]}"; do
    systemctl disable --quiet --now "$unit" 2>/dev/null || true
  done
  warn "Arch's repositories have no Suricata. Intrusion detection stays unavailable until you install suricata yourself (it is in the AUR)."
}

install_packages() {
  if [ "$FAMILY" = "arch" ]; then install_packages_arch; else install_packages_debian; fi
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
    # curl has just said why it gave up; say that this is not the end.
    echo "    That try did not get through; trying again on a new connection." >&2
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
  command -v jq >/dev/null && return 0
  if [ "$FAMILY" = "arch" ]; then pacman -S --needed --noconfirm --noprogressbar jq; else apt-get install -y -q --no-install-recommends jq; fi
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

is_radio() { [ -e "/sys/class/net/$1/wireless" ] || [ -e "/sys/class/net/$1/phy80211" ]; }
# Whether a passphrase is one WPA2 takes: 8 to 63 characters of plain ASCII, no space at either end.
good_passphrase() {
  local LC_ALL=C
  [ "${#1}" -ge 8 ] && [ "${#1}" -le 63 ] && [[ "$1" != *[![:print:]]* ]] && [[ "$1" != " "* ]] && [[ "$1" != *" " ]]
}

# A LAN interface that is a Wi-Fi radio: the local network is a Wi-Fi network
# this machine offers. It needs a name, the country the radio is in, and a
# passphrase, which is stored apart from the configuration.
WIFI_NAME=""; WIFI_COUNTRY=""; WIFI_PASSPHRASE=""
choose_wifi() {
  is_radio "$LAN" || return 0
  WIFI_NAME="${LIGNITE_WIFI_NAME:-}"
  WIFI_COUNTRY="${LIGNITE_WIFI_COUNTRY:-}"
  WIFI_PASSPHRASE="${LIGNITE_WIFI_PASSPHRASE:-}"
  local now again
  if [ -z "$WIFI_NAME" ] || [ -z "$WIFI_COUNTRY" ]; then
    echo
    echo "$LAN is a Wi-Fi interface: your local network will be a Wi-Fi network"
    echo "this machine offers (an access point)."
  fi
  [ -n "$WIFI_NAME" ] || WIFI_NAME="$(ask "Name of the Wi-Fi network" "$(hostname 2>/dev/null || cat /etc/hostname 2>/dev/null || echo Lignite)")"
  if [ -z "$WIFI_COUNTRY" ]; then
    # The country whose radio rules are in force now, if one is set.
    now="$(iw reg get 2>/dev/null | sed -n 's/^country \([A-Z][A-Z]\):.*/\1/p' | head -n1)"
    have_tty || die "the country for the Wi-Fi network on $LAN was not given and there is no terminal to ask on. Set LIGNITE_WIFI_COUNTRY to its two-letter code."
    while :; do
      read -r -p "Country this machine is in, as its two-letter code, such as US or GB${now:+ [$now]}: " WIFI_COUNTRY </dev/tty || true
      WIFI_COUNTRY="$(printf '%s' "${WIFI_COUNTRY:-$now}" | tr '[:lower:]' '[:upper:]')"
      [[ "$WIFI_COUNTRY" =~ ^[A-Z][A-Z]$ ]] && break
      echo "That is not a two-letter country code. It decides which channels the radio may use."
    done
  fi
  WIFI_COUNTRY="$(printf '%s' "$WIFI_COUNTRY" | tr '[:lower:]' '[:upper:]')"
  if [ -n "$WIFI_PASSPHRASE" ]; then
    good_passphrase "$WIFI_PASSPHRASE" || die "LIGNITE_WIFI_PASSPHRASE is not a passphrase Wi-Fi takes: 8 to 63 characters, without accents, and with no space at either end"
  elif have_tty; then
    while :; do
      read -r -s -p "Passphrase for the Wi-Fi network $WIFI_NAME (8 to 63 characters): " WIFI_PASSPHRASE </dev/tty || true; echo >/dev/tty
      if ! good_passphrase "$WIFI_PASSPHRASE"; then echo "A Wi-Fi passphrase is 8 to 63 characters, without accents, and with no space at either end."; continue; fi
      read -r -s -p "Repeat: " again </dev/tty || true; echo >/dev/tty
      [ "$WIFI_PASSPHRASE" = "$again" ] && break
      echo "The two are not the same."
    done
  else
    warn "no passphrase was given for the Wi-Fi network $WIFI_NAME; it is not started until one is stored with 'lignite wifi passphrase LAN'"
  fi
}

# This machine's address in each SSH session open right now.
ssh_session_addresses() {
  ss -Htnp state established 2>/dev/null | awk '/"sshd/ { a = $3; sub(/:[0-9]+$/, "", a); gsub(/^\[::ffff:|^\[|\]$/, "", a); print a }' || true
}

# Someone who is setting the machine up through what will be its WAN side
# (a Pi whose one cable goes to the network it will sit behind) is cut off at
# the next connection: the starter configuration lets SSH and the console in
# from the LAN side only. Lignite can be told to let them in from the WAN
# side as well.
WAN_MANAGEMENT=""
choose_wan_management() {
  WAN_MANAGEMENT="${LIGNITE_WAN_MANAGEMENT:-}"
  [ -z "$WAN_MANAGEMENT" ] || { [ "$WAN_MANAGEMENT" = 1 ] || WAN_MANAGEMENT=""; return 0; }
  local address via="" sessions reply
  sessions="$(ssh_session_addresses)"
  while read -r address; do
    [ -n "$address" ] || continue
    if printf '%s\n' "$sessions" | grep -qxF "$address"; then via="$address"; fi
  done < <(ip -o -4 addr show dev "$WAN" scope global 2>/dev/null | awk '{ sub(/\/.*/, "", $4); print $4 }' || true)
  [ -n "$via" ] || return 0
  if ! have_tty; then
    warn "an SSH session comes in through $WAN ($via), which will be the WAN side: once the firewall is up, new connections through it are refused. Set LIGNITE_WAN_MANAGEMENT=1 to keep SSH and the console reachable there."
    return 0
  fi
  echo
  echo "You are connected through $WAN ($via), which will be the WAN side."
  echo "Once the firewall is up, new connections from there are refused, unless"
  echo "Lignite is told to let SSH and the console in from the WAN side. Whoever"
  echo "is on that side can then try to sign in: say yes when it is your own"
  echo "network, not when it is the internet."
  reply="$(ask "Keep SSH and the console reachable through $WAN? (yes/no)" "yes")"
  case "$reply" in [Yy]|[Yy][Ee][Ss]) WAN_MANAGEMENT=1 ;; esac
}

# Interfaces that have an address but will be neither WAN nor LAN. Once the
# firewall is up nothing reaches the router through them, which cuts off
# whoever is setting the machine up over one (Wi-Fi, usually) at the next
# connection. Lignite can be told to let SSH and the console in there.
MANAGE_FROM=""
choose_management() {
  MANAGE_FROM="${LIGNITE_MANAGE_FROM:-}"
  [ -z "$MANAGE_FROM" ] || return 0
  local others sessions nic address via reply
  # "name address" of every other interface that has an address.
  others="$(ip -o -4 addr show scope global 2>/dev/null | awk -v wan="$WAN" -v lan="$LAN" '$2 != wan && $2 != lan && $2 != "lo" { sub(/\/.*/, "", $4); print $2, $4 }' || true)"
  [ -n "$others" ] || return 0
  sessions="$(ssh_session_addresses)"
  while read -r nic address; do
    [ -n "$nic" ] || continue
    via=no
    if printf '%s\n' "$sessions" | grep -qxF "$address"; then via=yes; fi
    if ! have_tty; then
      if [ "$via" = yes ]; then
        warn "an SSH session comes in through $nic ($address), which will be neither WAN nor LAN: once the firewall is up, new connections through it are refused. Set LIGNITE_MANAGE_FROM=$nic to keep SSH and the console reachable there."
      fi
      continue
    fi
    echo
    if [ "$via" = yes ]; then
      echo "You are connected through $nic ($address), which will be neither WAN nor LAN."
      echo "Once the firewall is up, new connections through it are refused, unless"
      echo "Lignite is told to let SSH and the console in there."
      reply="$(ask "Keep SSH and the console reachable through $nic? (yes/no)" "yes")"
    else
      echo "$nic ($address) has an address but will be neither WAN nor LAN, so nothing"
      echo "will reach this machine through it once the firewall is up."
      reply="$(ask "Keep SSH and the console reachable through $nic? (yes/no)" "no")"
    fi
    case "$reply" in [Yy]|[Yy][Ee][Ss]) MANAGE_FROM="${MANAGE_FROM:+$MANAGE_FROM }$nic" ;; esac
  done <<<"$others"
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
  choose_wifi
  choose_wan_management
  choose_management
  local nic extra=() also="$MANAGE_FROM"
  for nic in $MANAGE_FROM; do extra+=(--manage-from "$nic"); done
  if [ -n "$WAN_MANAGEMENT" ]; then extra+=(--wan-management); also="${also:+$also and }the WAN side"; fi
  if [ -n "$WIFI_NAME" ]; then extra+=(--wifi-name "$WIFI_NAME" --wifi-country "$WIFI_COUNTRY"); fi
  say "Writing a starter configuration (WAN=$WAN, LAN=$LAN, $LAN_ADDR${WIFI_NAME:+, as the Wi-Fi network $WIFI_NAME}${also:+, SSH and the console also from $also})"
  if [ -n "$WIFI_PASSPHRASE" ] && "$BIN" init --help 2>/dev/null | grep -q -- --wifi-passphrase-stdin; then
    # Straight to the router's own store, where only root can read it; never
    # on a command line. It goes in with the configuration, so that nothing
    # reports it missing in between.
    printf '%s\n' "$WIFI_PASSPHRASE" | "$BIN" init --wan "$WAN" --lan "$LAN" --lan-address "$LAN_ADDR" "${extra[@]}" --wifi-passphrase-stdin
    WIFI_PASSPHRASE=""
    say "Stored the passphrase of the Wi-Fi network $WIFI_NAME"
  elif [ -n "$WIFI_PASSPHRASE" ]; then
    # A release from before init took the passphrase itself.
    "$BIN" init --wan "$WAN" --lan "$LAN" --lan-address "$LAN_ADDR" "${extra[@]}"
    printf '%s\n' "$WIFI_PASSPHRASE" | "$BIN" wifi passphrase LAN --stdin >/dev/null
    WIFI_PASSPHRASE=""
    say "Stored the passphrase of the Wi-Fi network $WIFI_NAME"
  else
    "$BIN" init --wan "$WAN" --lan "$LAN" --lan-address "$LAN_ADDR" "${extra[@]}"
  fi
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

# How to activate. Someone who set this machine up from its WAN side may lose
# the session at that moment and has to find the machine again first, so they
# get a longer wait and the command that works from a new session.
activation_help() {
  if [ -n "$WAN_MANAGEMENT" ]; then
    cat <<HELP
  Activate from a root terminal:   lignite apply --confirm 600
      Interfaces, firewall, DHCP and DNS switch to the Lignite configuration.
      Press Enter within 10 minutes to keep it. $WAN may come back with another
      address than it has now, and this session then stops answering: look the
      machine up on the router it gets its address from, sign in again at the
      new address and run 'lignite confirm' there. If nobody confirms in time,
      the previous setup is restored.
HELP
  else
    cat <<HELP
  Activate from a root terminal:   lignite apply
      Interfaces, firewall, DHCP and DNS switch to the Lignite configuration.
      Press Enter within 90 seconds to keep it. If you cannot (for example the
      change cut off your SSH session), the previous setup is restored.
HELP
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

$(activation_help)

  After activation the console and SSH are reachable only from the LAN side${MANAGE_FROM:+ and through $MANAGE_FROM}${WAN_MANAGEMENT:+ and from the WAN side}:
      https://$(printf '%s' "${LAN_ADDR:-192.168.10.1/24}" | cut -d/ -f1):8443${WAN_MANAGEMENT:+
      From the WAN side: at the address $WAN has then.}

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
