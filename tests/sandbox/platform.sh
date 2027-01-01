#!/usr/bin/env bash
# Checks Lignite against the system it is running on.
#
# Lignite drives the system's own packages, and their names, services,
# accounts and file places differ from one system to the next (Debian,
# Raspberry Pi OS, Arch Linux). Lignite keeps its own table of those
# (lignite-core's platform module). This test asks Lignite what it believes
# about the system it is on, and holds each answer against the system itself:
#   - every service it would start or stop exists here under that name;
#   - every account it names in the firewall exists;
#   - the programs every apply runs are here, and the router's name can be set
#     the way apply sets it;
#   - every package it would install is one the package manager knows, and so
#     is every package the installer lists for this system;
#   - the files it generates for a configuration with most features switched
#     on are accepted by the programs that will read them: dnsmasq, Unbound,
#     Samba, Tor, hostapd and nftables.
#
#   tests/sandbox/platform.sh [path/to/lignite]
#
# Needs the packages themselves installed (the CI job installs the list from
# install/install.sh) and python3. The nftables check needs root with a
# private network namespace. Exits 77 when the machine cannot run it (or 1
# with SANDBOX_REQUIRED=1, for CI).

set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
LIGNITE="$(realpath "${1:-$HERE/../../target/debug/lignite}")"
[ -x "$LIGNITE" ] || { echo "lignite binary not found at $LIGNITE" >&2; exit 2; }

annotate() {  # annotate <level> <title> <text> — readable without signing in to GitHub
  [ "${GITHUB_ACTIONS:-}" = "true" ] || return 0
  local text="${3//'%'/%25}"; text="${text//$'\r'/}"; text="${text//$'\n'/%0A}"
  echo "::$1 title=$2::$text"
}
skip() { echo "skipped: $1"; annotate error "platform sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

for tool in python3 dnsmasq unbound-checkconf testparm tor nft hostapd; do
  command -v "$tool" >/dev/null || [ -x "/usr/sbin/$tool" ] || skip "$tool is not installed"
done
export PATH="$PATH:/usr/sbin:/sbin"

WORK="$(mktemp -d)"; ROOT="$WORK/root"; OUT="$WORK/out"; REPORT="$WORK/report.txt"; FAILED=0
cleanup() {
  local status=$?
  if [ -s "$REPORT" ]; then
    annotate notice "platform sandbox results" "$(cat "$REPORT")"
    # An annotation holds about 4000 characters: the end of a longer report goes in one of its own.
    [ "$(wc -c < "$REPORT")" -gt 3900 ] && annotate notice "platform sandbox results, the end" "$(tail -c 3800 "$REPORT")"
    # A failed check is followed by what the program said, indented; that goes along.
    [ "$status" -ne 0 ] && annotate error "platform sandbox failures" "$(grep -E 'FAIL|rror|^            ' "$REPORT" || echo "exited with status $status before any check failed")"
  else
    annotate error "platform sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
exec > >(tee -a "$REPORT") 2>&1

check() { local label="$1"; shift; if "$@" >"$WORK/last.out" 2>&1; then printf '    ok    %s\n' "$label"; else printf '    FAIL  %s\n' "$label"; sed 's/^/            /' "$WORK/last.out" | tail -n 12; FAILED=1; fi; }
note() { printf '    --    %s\n' "$1"; }

# Lignite looks at a directory standing in for the system; give it this system's own description of itself.
mkdir -p "$ROOT/etc/apt/sources.list.d"
cp /etc/os-release "$ROOT/etc/os-release"
for mark in /etc/rpi-issue /etc/apt/sources.list.d/raspi.list /etc/apt/sources.list.d/raspi.sources; do [ -e "$mark" ] && cp "$mark" "$ROOT$mark"; done
lignite() { "$LIGNITE" --root "$ROOT" --dry-run "$@"; }
lignite platform > "$WORK/platform.json" || { echo "    FAIL  lignite platform did not run"; exit 1; }
value() { python3 -I -c 'import json,sys
v=json.load(open(sys.argv[1]))
for k in sys.argv[2].split("."): v=v[k]
print("" if v is None else v)' "$WORK/platform.json" "$1"; }
pairs() { python3 -I -c 'import json,sys
for k,v in json.load(open(sys.argv[1]))[sys.argv[2]].items(): print(k, "-" if v is None else v)' "$WORK/platform.json" "$1"; }
FAMILY="$(value family)"
echo "== the system, as Lignite sees it: $(value os) on $(value arch), $FAMILY family"
check "it is one Lignite recognises" test "$(value os)" != other

known_package() { if [ "$FAMILY" = arch ]; then pacman -Si "$1"; else apt-cache show "$1"; fi; }
unit_exists() { ls "/usr/lib/systemd/system/$1" "/lib/systemd/system/$1" "/etc/systemd/system/$1" 2>/dev/null | grep -q .; }

echo "== services, by the names Lignite uses here"
while read -r role unit; do
  check "$role is $unit" unit_exists "$unit"
done < <(pairs units)

echo "== accounts Lignite names"
while read -r role account; do
  check "$role runs as $account" getent passwd "$account"
done < <(pairs accounts)
check "the program that announces shares to Windows is $(value programs.wsDiscovery)" command -v "$(value programs.wsDiscovery)"
check "ddclient reads $(value files.ddclient)" sh -c "ddclient --help 2>&1 | grep -q -- '$(value files.ddclient)' || test -e '$(value files.ddclient)'"
check "the list of network-card vendors is where Lignite looks for it" sh -c 'for f in /var/lib/ieee-data/oui.txt /usr/share/ieee-data/oui.txt /usr/share/hwdata/oui.txt /usr/share/misc/oui.txt; do [ -s "$f" ] && exit 0; done; exit 1'

echo "== programs every apply runs, and the wait at start-up it shortens"
# A plain install has to have these: Lignite does not install anything to get them.
for program in sysctl nft ip ethtool; do
  check "$program is here" command -v "$program"
done
check "the wait for the network at start-up is systemd-networkd-wait-online.service" unit_exists systemd-networkd-wait-online.service
if [ "$(id -u)" -eq 0 ] && unshare -u true 2>/dev/null; then
  # The way apply sets the router's name, tried on a name of its own so this machine keeps its.
  check "the name is set through the kernel setting, with no hostname program" unshare -u sh -c 'sysctl -q -w kernel.hostname=lignite-name-test && test "$(cat /proc/sys/kernel/hostname)" = lignite-name-test'
else
  note "setting the name was not tried: it needs root and a private name space"
fi

echo "== packages Lignite may install, by this system's names"
while read -r debian native; do
  if [ "$native" = "-" ]; then
    # Only Suricata is known to be missing anywhere, and only from Arch's own repositories.
    check "no package for $debian here, which is expected only of suricata on Arch" test "$FAMILY/$debian" = arch/suricata
  else
    check "$debian is $native" known_package "$native"
  fi
done < <(pairs packages)

echo "== packages the installer lists for this system"
ARRAY=PACKAGES; [ "$FAMILY" = arch ] && ARRAY=PACKAGES_ARCH
# The installer without its last line, which is the one that runs it.
INSTALLER_LIST="$(bash -c 'source <(sed "\$d" "$1") >/dev/null 2>&1; trap - EXIT; declare -n list="$2"; printf "%s\n" "${list[@]}"' _ "$HERE/../../install/install.sh" "$ARRAY")"
check "the installer has a list for this system" test -n "$INSTALLER_LIST"
for package in $INSTALLER_LIST; do
  check "$package" known_package "$package"
done

echo "== a configuration with most features on"
lignite init --wan eth0 --lan eth1 --lan-address 192.168.10.1/24 >/dev/null 2>&1 || { echo "    FAIL  lignite init"; exit 1; }
python3 -I - "$ROOT/etc/lignite/config.json" <<'PY'
import json, sys
path = sys.argv[1]
c = json.load(open(path))
c["samba"] = {"enabled": True, "workgroup": "HOME", "networks": ["LAN"], "discovery": True,
              "shares": [{"name": "files", "path": "/srv/files", "comment": "", "readOnly": False, "guest": True, "users": []}]}
c["media"] = {"enabled": True, "name": "Lignite", "networks": ["LAN"], "folders": [{"path": "/srv/media", "kind": "all"}]}
c["devices"] = {"identify": True}
c["dns"]["records"] = [{"name": "nas.lan", "address": "192.168.10.9"}]
c["plugins"] = {"tor": {"enabled": True, "settings": {"scope": "all", "networks": [], "routerTraffic": "tor", "directNtp": True}}}
# A second upstream network, over a port this machine does not have, each with its metric.
wan = next(n for n in c["networks"] if n["kind"] == "wan")
wan["metric"] = 100
c["networks"].append({**wan, "name": "WIFI", "interface": "wlan9", "metric": 600})
# Three Wi-Fi access points, on radios this machine does not have: between them every setting Lignite writes.
lan = next(n for n in c["networks"] if n["kind"] == "lan")
def ap(name, port, third, **settings):
    base = {"id": "ap-" + port, "ssid": name + " Wi-Fi", "band": "5", "channel": 36, "width": 80, "country": "US", "security": "wpa2", "hidden": False, "isolate": False}
    return {**lan, "name": name, "interface": port, "address": f"192.168.{third}.1/24", "dhcp": None, "management": False, "accessPoint": {**base, **settings}}
c["networks"].append(ap("Home", "wlan6", 60))
c["networks"].append(ap("Attic", "wlan7", 70, band="2.4", channel=11, width=20, isolate=True))
c["networks"].append(ap("Guests", "wlan8", 80, channel=157, width=40, security="open", hidden=True))
json.dump(c, open(path, "w"))
PY
check "Lignite accepts it" lignite check
check "and generates its files" lignite render --out "$OUT"

echo "== the generated files, read by the programs they are for"
# The settings name files that live under /var on a router: the router's own names, which were
# generated with the rest, and the blocklist, which the service downloads. Both are looked for under
# the scratch directory here, the blocklist empty, as it is before the first download.
mkdir -p "$OUT/var/lib/lignite/dns" "$OUT/var/log/lignite" "$WORK/dnsmasq.d"
: >> "$OUT/var/lib/lignite/dns/blocklist.conf"
DNSMASQ_CONF="$WORK/dnsmasq.d/lignite.conf"
sed -e "s|/var/lib/lignite|$OUT/var/lib/lignite|g" -e "s|/var/log/lignite|$OUT/var/log/lignite|g" "$OUT/etc/dnsmasq.d/lignite.conf" > "$DNSMASQ_CONF"
check "dnsmasq accepts its settings" dnsmasq --test --conf-file="$DNSMASQ_CONF"
if [ "$FAMILY" = arch ]; then
  # Arch's dnsmasq and Unbound read one file each; Lignite's has to lead them to its settings.
  check "Lignite writes the one file Arch's dnsmasq reads" test -s "$OUT/etc/dnsmasq.conf"
  sed "s|conf-dir=/etc/dnsmasq.d/|conf-dir=$WORK/dnsmasq.d/|" "$OUT/etc/dnsmasq.conf" > "$WORK/dnsmasq.conf"
  check "and through it dnsmasq finds and accepts the settings" sh -c "dnsmasq --test --conf-file='$WORK/dnsmasq.conf' && grep -q dhcp-range '$DNSMASQ_CONF'"
  check "Lignite writes the one file Arch's Unbound reads" test -s "$OUT/etc/unbound/unbound.conf"
  sed "s|include: \"/etc/unbound/unbound.conf.d/|include: \"$OUT/etc/unbound/unbound.conf.d/|" "$OUT/etc/unbound/unbound.conf" > "$WORK/unbound.conf"
  check "the trust anchor it names is the one the system keeps" test -s /etc/unbound/trusted-key.key
else
  check "Debian's dnsmasq and Unbound read Lignite's directories by themselves, so their own files are left alone" sh -c "! test -e '$OUT/etc/dnsmasq.conf' && ! test -e '$OUT/etc/unbound/unbound.conf'"
  # Lignite's file as Debian's own unbound.conf would read it. The package's other files in that
  # directory name a trust anchor that only exists once the service has run, so they are left out here.
  check "Debian's Unbound reads the directory Lignite writes into" grep -q 'unbound.conf.d' /etc/unbound/unbound.conf
  printf 'include: "%s"\n' "$OUT/etc/unbound/unbound.conf.d/lignite.conf" > "$WORK/unbound.conf"
fi
check "Unbound accepts its settings" unbound-checkconf "$WORK/unbound.conf"
check "Samba accepts its settings" testparm -s "$OUT/etc/samba/smb.conf"
mkdir -p "$WORK/tor-data"
# As Lignite itself asks before an apply: on Arch the file names Tor's account, and the check stays root.
TOR_AS=(); [ "$FAMILY" = arch ] && TOR_AS=(--User root)
check "Tor accepts its settings" tor --verify-config --hush -f "$OUT/etc/tor/torrc" --DataDirectory "$WORK/tor-data" "${TOR_AS[@]}"
if [ "$FAMILY" = arch ]; then
  check "Tor's file names the account and directory Arch's unit leaves to it" sh -c "grep -qx 'User tor' '$OUT/etc/tor/torrc' && grep -qx 'DataDirectory /var/lib/tor' '$OUT/etc/tor/torrc' && test -d /var/lib/tor"
  check "wsdd takes the arguments Lignite gives it" sh -c ". '$OUT/etc/conf.d/wsdd'; for a in --workgroup --ipv4only --interface; do case \" \$WSDD_PARAMS \" in *\" \$a \"*) wsdd --help 2>&1 | grep -q -- \"\$a\" || exit 1 ;; *) exit 1 ;; esac; done"
fi
check "the firewall rules name Tor's account on this system" grep -q "meta skuid \"$(value accounts.tor)\"" "$OUT/etc/nftables.conf"
check "each upstream network's file carries its metric" sh -c "grep -qx 'RouteMetric=100' '$OUT/etc/systemd/network/10-lignite-eth0.network' && grep -qx 'RouteMetric=600' '$OUT/etc/systemd/network/10-lignite-wlan9.network'"
WAIT_ONLINE="$(sed -n 's/^ExecStart=\(\/[^ ]*\) --any$/\1/p' "$OUT/etc/systemd/system/systemd-networkd-wait-online.service.d/10-lignite.conf")"
check "with two upstream networks, start-up is told that one of them online is enough" test -n "$WAIT_ONLINE"
check "the program that waits is where Lignite says it is, and knows --any" sh -c "'$WAIT_ONLINE' --help 2>&1 | grep -q -- '--any'"
# hostapd has no way of only checking its settings: it is started on each file, against a radio that
# is not there. It reads the whole file first and says what it does not understand ("Line 7: ...",
# "1 errors found in configuration file"); getting as far as not finding the radio is the expected end.
hostapd_reads() {
  local said; said="$(timeout 20 hostapd "$1" 2>&1)"
  printf '%s\n' "$said"
  printf '%s\n' "$said" | grep -Eq 'Could not read interface|driver initialization failed' || return 1
  ! printf '%s\n' "$said" | grep -Eqi 'errors? found in configuration|unknown configuration item|^Line [0-9]+:'
}
for port in wlan6 wlan7 wlan8; do
  check "hostapd understands the settings of the access point on $port" hostapd_reads "$OUT/etc/lignite/hostapd/$port.conf"
done
check "the settings name the file a passphrase is kept in, and hold none themselves" sh -c "grep -qx 'wpa_psk_file=/etc/lignite/secrets/wifi/ap-wlan6.psk' '$OUT/etc/lignite/hostapd/wlan6.conf' && ! grep -rqE '^(wpa_passphrase|wpa_psk)=' '$OUT/etc/lignite/hostapd'"
check "the open one asks for no passphrase" sh -c "grep -qx 'wpa=0' '$OUT/etc/lignite/hostapd/wlan8.conf' && ! grep -q wpa_psk_file '$OUT/etc/lignite/hostapd/wlan8.conf'"
AP_UNIT="$OUT/etc/systemd/system/lignite-ap@.service"
check "the access points' service names programs that are where it says" sh -c "for program in \$(sed -n 's/^ExecStart\(Pre\)\?=-\?\(\/[^ ]*\).*/\2/p' '$AP_UNIT'); do test -x \"\$program\" || { echo \"\$program is missing\"; exit 1; }; done; grep -q '^ExecStart=/' '$AP_UNIT'"
if command -v systemd-analyze >/dev/null; then
  cp "$AP_UNIT" "$WORK/lignite-ap@.service"
  check "systemd finds nothing wrong with that service" sh -c "systemd-analyze verify '$WORK/lignite-ap@wlan6.service' 2>&1 | tee /dev/stderr | { ! grep -Ei 'lignite-ap@.*(unknown|invalid|failed to parse|not absolute|not executable|ignoring)'; }"
fi
if unshare -n true 2>/dev/null; then
  check "the kernel accepts the firewall rules" unshare -n nft -c -f "$OUT/etc/nftables.conf"
  # The lines about where a packet may come from, loaded the way apply loads the file, with one
  # upstream port there and the other (wlan9) missing. Only those lines: the rest of the file
  # is about the whole machine and not for a private name space.
  grep rp_filter "$OUT/etc/sysctl.d/90-lignite.conf" > "$WORK/rp.conf"
  check "the kernel settings load with an upstream port missing, and loosen the check on the one that is there" unshare -n sh -c "ip link add eth0 type dummy && ip link add eth1 type dummy && echo 1 > /proc/sys/net/ipv4/conf/eth0/rp_filter && echo 1 > /proc/sys/net/ipv4/conf/eth1/rp_filter && sysctl -e -q -p '$WORK/rp.conf' && test \"\$(cat /proc/sys/net/ipv4/conf/eth0/rp_filter)\" = 2 && test \"\$(cat /proc/sys/net/ipv4/conf/eth1/rp_filter)\" = 1"
else
  note "the firewall rules were not given to the kernel: no private network namespace here"
fi
echo
if [ "$FAILED" -eq 0 ]; then
  echo "platform sandbox: all checks passed"
else
  echo "platform sandbox: FAILURES above"
fi
exit "$FAILED"
