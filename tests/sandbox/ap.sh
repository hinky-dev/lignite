#!/usr/bin/env bash
# End-to-end test for a Wi-Fi access point, on simulated radios.
#
# The kernel can make up radios that hear each other (mac80211_hwsim). This
# test has Lignite generate an access point for one of them, stores its
# passphrase the way the console and `lignite wifi passphrase` do, starts it
# under the service Lignite writes, and has the other radio join it as a
# phone or laptop would. It checks that
#   - hostapd takes the generated settings and the radio goes on the air
#     under the name that was configured;
#   - a device that knows the passphrase joins, and one that does not is
#     turned away;
#   - the passphrase is in a file only root can read, and in none of the
#     generated files;
#   - the service stops when its radio is taken away and starts again by
#     itself when the radio comes back, as for a USB adapter.
#
#   tests/sandbox/ap.sh [path/to/lignite]
#
# It writes under /etc/lignite and /etc/systemd/system and loads a kernel
# module, so it only runs as root on a machine that has neither Lignite nor
# a radio of its own: a CI runner. Needs hostapd, wpa_supplicant, iw,
# wireless-regdb, systemd and python3. Exits 77 when the machine cannot run
# it (or 1 with SANDBOX_REQUIRED=1).

set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
LIGNITE="$(realpath "${1:-$HERE/../../target/debug/lignite}")"
[ -x "$LIGNITE" ] || { echo "lignite binary not found at $LIGNITE" >&2; exit 2; }

annotate() {  # annotate <level> <title> <text> — readable without signing in to GitHub
  [ "${GITHUB_ACTIONS:-}" = "true" ] || return 0
  local text="${3//'%'/%25}"; text="${text//$'\r'/}"; text="${text//$'\n'/%0A}"
  echo "::$1 title=$2::$text"
}
skip() { echo "skipped: $1"; annotate warning "ap sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

export PATH="$PATH:/usr/sbin:/sbin"
[ "$(id -u)" -eq 0 ] || skip "it needs root: it loads a kernel module and starts a service"
for tool in hostapd wpa_supplicant iw systemctl modprobe python3; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done
[ -d /run/systemd/system ] || skip "systemd is not running this machine"
[ ! -e /etc/lignite ] || skip "this machine has Lignite's own files in /etc/lignite; the test writes there and will not touch a real router"
[ ! -e /etc/systemd/system/lignite-ap@.service ] || skip "this machine has Lignite's access point service installed"
if ls -d /sys/class/net/*/phy80211 >/dev/null 2>&1; then skip "this machine has a radio of its own; the test only runs where the simulated radios are the only ones"; fi
lsmod | grep -q '^mac80211_hwsim' && skip "simulated radios are already loaded here, by something else"
modprobe mac80211_hwsim radios=2 2>/dev/null || skip "the kernel's simulated radios (mac80211_hwsim) cannot be loaded here"

WORK="$(mktemp -d)"; ROOT="$WORK/root"; OUT="$WORK/out"; REPORT="$WORK/report.txt"; FAILED=0
UNIT_FILE=/etc/systemd/system/lignite-ap@.service
cleanup() {
  local status=$?
  if [ -s "$REPORT" ]; then
    annotate notice "ap sandbox results" "$(cat "$REPORT")"
    # An annotation holds about 4000 characters: the end of a longer report goes in one of its own.
    [ "$(wc -c < "$REPORT")" -gt 3900 ] && annotate notice "ap sandbox results, the end" "$(tail -c 3800 "$REPORT")"
    [ "$status" -ne 0 ] && annotate error "ap sandbox failures" "$(grep -E 'FAIL|rror|^            ' "$REPORT" || echo "exited with status $status before any check failed")"
  else
    annotate error "ap sandbox" "no results were produced (exit status $status)"
  fi
  [ -f "$WORK/sta.pid" ] && kill "$(cat "$WORK/sta.pid")" 2>/dev/null
  if [ -n "${AP:-}" ]; then systemctl disable --quiet --now "lignite-ap@$AP.service" 2>/dev/null; fi
  rm -f "$UNIT_FILE"; rm -rf /etc/lignite
  systemctl daemon-reload 2>/dev/null
  modprobe -r mac80211_hwsim 2>/dev/null
  rm -rf "$WORK"
}
trap cleanup EXIT
exec > >(tee -a "$REPORT") 2>&1

check() { local label="$1"; shift; if "$@" >"$WORK/last.out" 2>&1; then printf '    ok    %s\n' "$label"; else printf '    FAIL  %s\n' "$label"; sed 's/^/            /' "$WORK/last.out" | tail -n 14; FAILED=1; fi; }
# until <seconds> <command...>: the command succeeds within that time.
until_ok() { local n=$(( $1 * 4 )); shift; while [ "$n" -gt 0 ]; do "$@" >/dev/null 2>&1 && return 0; sleep 0.25; n=$((n - 1)); done; "$@"; }
lignite() { "$LIGNITE" --root "$ROOT" "$@"; }
radios() { for d in /sys/class/net/*/phy80211; do [ -e "$d" ] && basename "$(dirname "$d")"; done | sort; }

until_ok 10 sh -c '[ "$(ls -d /sys/class/net/*/phy80211 2>/dev/null | wc -l)" -ge 2 ]' || { echo "    FAIL  two simulated radios appear"; exit 1; }
AP="$(radios | sed -n 1p)"; STA="$(radios | sed -n 2p)"
NAME="Lignite test $$"
# Throwaway passphrases, made up for this run.
PASS="$(head -c 18 /dev/urandom | base64 | tr -d '/+=')-ok"
WRONG="$(head -c 18 /dev/urandom | base64 | tr -d '/+=')-no"

echo "== an access point on $AP, as Lignite generates it"
mkdir -p "$ROOT/etc"; printf 'ID=debian\nVERSION_ID="13"\n' > "$ROOT/etc/os-release"
lignite --dry-run init --wan eth9 --lan "$AP" --lan-address 192.168.77.1/24 >/dev/null 2>&1 || { echo "    FAIL  lignite init"; exit 1; }
python3 -I - "$ROOT/etc/lignite/config.json" "$NAME" <<'PY'
import json, sys
path, name = sys.argv[1], sys.argv[2]
c = json.load(open(path))
lan = next(n for n in c["networks"] if n["kind"] == "lan")
lan["accessPoint"] = {"id": "ap-test", "ssid": name, "band": "2.4", "channel": 1, "width": 20, "country": "US", "security": "wpa2", "hidden": False, "isolate": False}
json.dump(c, open(path, "w"))
PY
check "Lignite accepts it" lignite --dry-run check
check "and generates its files" lignite --dry-run render --out "$OUT"
check "before a passphrase is stored, Lignite says the access point has none" sh -c "'$LIGNITE' --root '$ROOT' wifi status | grep -q 'no passphrase stored\|radio not plugged in'"
check "the passphrase is stored from standard input" sh -c "printf '%s\n' '$PASS' | '$LIGNITE' --root '$ROOT' wifi passphrase LAN --stdin"
SECRET="$ROOT/etc/lignite/secrets/wifi/ap-test.psk"
check "in a file only root can read" sh -c "test \"\$(stat -c %a '$SECRET')\" = 600 && test \"\$(stat -c %a '$ROOT/etc/lignite/secrets/wifi')\" = 700"
check "and in none of the generated files or the configuration" sh -c "! grep -rqF -- '$PASS' '$OUT' '$ROOT/etc/lignite/config.json'"
check "a passphrase that is too short is turned away, and the stored one stays" sh -c "! printf 'short\n' | '$LIGNITE' --root '$ROOT' wifi passphrase LAN --stdin 2>/dev/null && grep -qF -- '$PASS' '$SECRET'"

echo "== on the air"
# Put where the generated files say they are, as an apply on a router does.
mkdir -p /etc/lignite/hostapd /etc/lignite/secrets/wifi
chmod 700 /etc/lignite/secrets /etc/lignite/secrets/wifi
cp "$OUT/etc/lignite/hostapd/$AP.conf" /etc/lignite/hostapd/
cp -p "$SECRET" /etc/lignite/secrets/wifi/
cp "$OUT/etc/systemd/system/lignite-ap@.service" "$UNIT_FILE"
systemctl daemon-reload
check "the service starts" systemctl enable --quiet --now "lignite-ap@$AP.service"
on_air() { iw dev "$AP" info | grep -q 'type AP' && systemctl is-active --quiet "lignite-ap@$AP.service"; }
check "and the radio becomes an access point" until_ok 20 on_air
# The radio is an access point a moment before it is on the air: the country's rules are taken up first.
named() { iw dev "$AP" info | grep -qF "ssid $NAME"; }
on_channel() { iw dev "$AP" info | grep -q 'channel 1 (2412 MHz)'; }
check "under the name that was configured" until_ok 20 named
check "on the channel that was configured" until_ok 20 on_channel
[ "$FAILED" -eq 0 ] || { echo "            what the radio and the service said:"; iw dev "$AP" info 2>&1 | sed 's/^/            /'; journalctl -u "lignite-ap@$AP.service" --no-pager -n 25 2>&1 | sed 's/^/            /'; }

join() {  # join <passphrase>: a device tries to join with it
  [ -f "$WORK/sta.pid" ] && { kill "$(cat "$WORK/sta.pid")" 2>/dev/null; rm -f "$WORK/sta.pid"; sleep 1; }
  printf 'network={\n  ssid="%s"\n  psk="%s"\n  key_mgmt=WPA-PSK\n  scan_freq=2412\n}\n' "$NAME" "$1" > "$WORK/sta.conf"
  wpa_supplicant -B -i "$STA" -c "$WORK/sta.conf" -P "$WORK/sta.pid" -f "$WORK/sta.log" >/dev/null 2>&1
}
joined() { iw dev "$STA" link | grep -q '^Connected to'; }

echo "== a device joins"
join "$WRONG"
check "one that does not know the passphrase is turned away" sh -c "sleep 12; ! iw dev '$STA' link | grep -q '^Connected to'"
check "and the access point has nobody joined" sh -c "test \"\$(iw dev '$AP' station dump | grep -c '^Station ')\" = 0"
join "$PASS"
BEFORE="$FAILED"; FAILED=0
check "one that knows it joins" until_ok 30 joined
[ "$FAILED" -eq 0 ] || { echo "            what the device said:"; tail -n 20 "$WORK/sta.log" 2>/dev/null | sed 's/^/            /'; }
[ "$BEFORE" -eq 0 ] || FAILED=1
check "and the access point counts it" sh -c "test \"\$(iw dev '$AP' station dump | grep -c '^Station ')\" = 1"
kill "$(cat "$WORK/sta.pid")" 2>/dev/null; rm -f "$WORK/sta.pid"

echo "== the radio is taken away and comes back, as a USB adapter would"
modprobe -r mac80211_hwsim
stopped() { ! systemctl is-active --quiet "lignite-ap@$AP.service"; }
check "the service stops with its radio" until_ok 15 stopped
modprobe mac80211_hwsim radios=2
check "the radio comes back under the same name" until_ok 10 test -e "/sys/class/net/$AP/phy80211"
check "and the access point starts again by itself" until_ok 30 on_air

echo
if [ "$FAILED" -eq 0 ]; then
  echo "ap sandbox: all checks passed"
else
  echo "ap sandbox: FAILURES above"
fi
exit "$FAILED"
