#!/usr/bin/env bash
# End-to-end test for the media server.
#
# Lets Lignite generate MiniDLNA's settings and the firewall from a
# configuration, then runs the real MiniDLNA with those settings on a private
# network, behind that firewall, and plays the part of a television on it. It
# checks that
#   - the server comes up under the name the configuration gives it;
#   - it finds the music and the picture in its folders, and nothing in a
#     folder it was told to look in for something else;
#   - a player's "who is there?" (SSDP, a multicast question) gets an answer
#     that points at the server, through the firewall as generated;
#   - a file copied in afterwards appears by itself;
#   - from the upstream side, neither the question nor the server gets through.
#
#   tests/sandbox/media.sh [path/to/lignite]
#
# Needs root (it makes network namespaces), minidlnad, nft, ip, curl and
# python3. It touches nothing outside a scratch directory and namespaces of
# its own. Exits 77 when the machine cannot run it (or 1 with
# SANDBOX_REQUIRED=1, for CI).

set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
LIGNITE="$(realpath "${1:-$HERE/../../target/debug/lignite}")"
[ -x "$LIGNITE" ] || { echo "lignite binary not found at $LIGNITE" >&2; exit 2; }

annotate() {  # annotate <level> <title> <text> — readable without signing in to GitHub
  [ "${GITHUB_ACTIONS:-}" = "true" ] || return 0
  local text="${3//'%'/%25}"; text="${text//$'\r'/}"; text="${text//$'\n'/%0A}"
  echo "::$1 title=$2::$text"
}
skip() { echo "skipped: $1"; annotate error "media sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

MINIDLNAD="$(command -v minidlnad || true)"; [ -n "$MINIDLNAD" ] || MINIDLNAD="$(ls /usr/sbin/minidlnad /usr/bin/minidlnad 2>/dev/null | head -n1)"
[ -n "$MINIDLNAD" ] && [ -x "$MINIDLNAD" ] || skip "minidlnad is not installed"
for tool in nft ip curl python3; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done
[ "$(id -u)" -eq 0 ] || skip "needs root, to make network namespaces"

# Not /tmp or /run: the folders served have to be ones the configuration accepts.
WORK="$(mktemp -d /var/tmp/lignite-media.XXXXXX)"; R="$WORK/root"; REPORT="$WORK/report.txt"
TAG="lgm$$"; ROUTER="$TAG-r"; TV="$TAG-tv"; OUTSIDE="$TAG-out"
LAN_IF=lan0; WAN_IF=wan0; ROUTER_IP=192.168.77.1; TV_IP=192.168.77.20; WAN_IP=203.0.113.2; OUTSIDE_IP=203.0.113.9
FAILED=0; SERVER=""
cleanup() {
  local status=$?
  [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null
  for ns in "$ROUTER" "$TV" "$OUTSIDE"; do ip netns del "$ns" 2>/dev/null; done
  if [ -s "$REPORT" ]; then
    annotate notice "media sandbox results" "$(cat "$REPORT")"
    [ "$status" -ne 0 ] && annotate error "media sandbox failures" "$(grep -E 'FAIL|rror' "$REPORT" || echo "exited with status $status before any check failed")"
  else
    annotate error "media sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
exec > >(tee -a "$REPORT") 2>&1

check() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    ok    %s\n' "$label"; else printf '    FAIL  %s\n' "$label"; FAILED=1; fi; }
refute() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    FAIL  %s\n' "$label"; FAILED=1; else printf '    ok    %s\n' "$label"; fi; }
lignite() { "$LIGNITE" --root "$R" "$@"; }
router() { ip netns exec "$ROUTER" "$@"; }
tv() { ip netns exec "$TV" "$@"; }
outside() { ip netns exec "$OUTSIDE" "$@"; }
wait_for() {  # wait_for <seconds> <command...>
  local n="$1"; shift
  for _ in $(seq 1 "$n"); do "$@" >/dev/null 2>&1 && return 0; sleep 1; done
  return 1
}

echo "== a router with a local network and an upstream side"
for ns in "$ROUTER" "$TV" "$OUTSIDE"; do ip netns add "$ns" && ip -n "$ns" link set lo up; done
ip -n "$ROUTER" link add "$LAN_IF" type veth peer name tv0 netns "$TV"
ip -n "$ROUTER" link add "$WAN_IF" type veth peer name out0 netns "$OUTSIDE"
ip -n "$ROUTER" addr add "$ROUTER_IP/24" dev "$LAN_IF"; ip -n "$TV" addr add "$TV_IP/24" dev tv0
ip -n "$ROUTER" addr add "$WAN_IP/24" dev "$WAN_IF"; ip -n "$OUTSIDE" addr add "$OUTSIDE_IP/24" dev out0
ip -n "$ROUTER" link set "$LAN_IF" up; ip -n "$ROUTER" link set "$WAN_IF" up; ip -n "$TV" link set tv0 up; ip -n "$OUTSIDE" link set out0 up
check "the television reaches the router" wait_for 10 tv ping -c1 -W1 "$ROUTER_IP"

echo "== music, a picture, and a configuration that serves them"
mkdir -p "$WORK/media/music" "$WORK/media/pictures" "$WORK/media/films" "$WORK/db" "$WORK/log"
python3 -I - "$WORK/media" <<'PY'
import base64, os, sys, wave
base = sys.argv[1]
def tone(path):
    with wave.open(path, "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(8000); w.writeframes(b"\x00\x00" * 8000)
tone(os.path.join(base, "music", "first song.wav"))
# A picture in the films folder, which is only looked in for video: it must not be listed.
jpeg = base64.b64decode("/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAA0JCgsKCA0LCgsODg0PEyAVExISEyccHhcgLikxMC4pLSwzOko+MzZGNywtQFdBRkxOUlNSMj5aYVpQYEpRUk//2wBDAQ4ODhMREyYVFSZPNS01T09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT0//wAARCAAQABADASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwDJooorM8o//9k=")
for where in ("pictures", "films"):
    open(os.path.join(base, where, "garden.jpg"), "wb").write(jpeg)
PY
chmod -R a+rX "$WORK"
lignite --dry-run init --wan "$WAN_IF" --lan "$LAN_IF" --lan-address "$ROUTER_IP/24" >/dev/null || { echo "    FAIL  lignite init"; exit 1; }
python3 -I - "$R/etc/lignite/config.json" "$WORK/media" <<'PY'
import json, sys
path, media = sys.argv[1], sys.argv[2]
cfg = json.load(open(path))
cfg["media"] = {"enabled": True, "name": "Test House", "networks": ["LAN"], "folders": [
    {"path": f"{media}/music", "kind": "audio"}, {"path": f"{media}/pictures", "kind": "pictures"}, {"path": f"{media}/films", "kind": "video"}]}
json.dump(cfg, open(path, "w"))
PY
check "the configuration is valid" lignite check
check "apply writes the settings" lignite --dry-run apply --yes
CONF="$R/etc/minidlna.conf"
check "MiniDLNA's settings name the local network's port and no other" grep -qx "network_interface=$LAN_IF" "$CONF"
check "and the three folders, each with what to look for" test "$(grep -c '^media_dir=[AVP],' "$CONF")" = 3
# The one change made for the test: the library and the log go to the scratch
# directory instead of the system's. Everything else is as Lignite wrote it.
sed -e "s|^db_dir=.*|db_dir=$WORK/db|" -e "s|^log_dir=.*|log_dir=$WORK/log|" "$CONF" > "$WORK/minidlna.conf"
check "only those two lines differ from what Lignite wrote" test "$(diff "$CONF" "$WORK/minidlna.conf" | grep -c '^[<>]')" = 4

echo "== the firewall as generated, and the real server behind it"
router nft -f "$R/etc/nftables.conf" || { echo "    FAIL  the kernel rejected the generated ruleset"; FAILED=1; }
check "the generated firewall is loaded" sh -c "ip netns exec '$ROUTER' nft list table inet lignite | grep -q 8200"
# The server announces itself when it starts, and again when asked. A listener
# on the upstream side runs from before it starts: none of that may arrive there.
outside python3 -I - > "$WORK/heard.txt" 2>&1 <<'PY' &
import socket, struct, time
s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(0x0800))
s.bind(("out0", 0))
s.settimeout(1)
heard = 0
end = time.time() + 25
while time.time() < end:
    try:
        frame = s.recv(4096)
    except socket.timeout:
        continue
    header = 14 + (frame[14] & 0x0F) * 4
    if frame[23] == 17 and 1900 in struct.unpack("!HH", frame[header:header + 4]) and frame[26:30] == socket.inet_aton("203.0.113.2"):
        heard += 1
print(f"heard {heard}")
PY
LISTENER=$!
sleep 1
router "$MINIDLNAD" -d -R -f "$WORK/minidlna.conf" -P "$WORK/minidlna.pid" > "$WORK/server.log" 2>&1 &
SERVER=$!
status_page() { tv curl -fsS -m 5 "http://$ROUTER_IP:8200/"; }
check "the server answers on the local network" wait_for 30 status_page
check "under the name from the configuration" sh -c "ip netns exec '$TV' curl -fsS -m 5 'http://$ROUTER_IP:8200/rootDesc.xml' | grep -q '<friendlyName>Test House</friendlyName>'"
counted() {  # counted <kind> <number>: the status page lists that many files of the kind
  status_page | tr -d '\n' | grep -Eq "$1 files[^0-9]*$2([^0-9]|\$)"
}
check "it finds the song" wait_for 40 counted Audio 1
check "and the picture, once: not the copy in the folder for films" wait_for 20 counted Image 1
check "no film is listed" counted Video 0

echo "== a player asks who is there"
tv python3 -I - "$TV_IP" > "$WORK/ssdp.txt" 2>&1 <<'PY'
import socket, sys
me = sys.argv[1]
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
s.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(me))
s.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 2)
s.bind((me, 0))
s.settimeout(3)
ask = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: urn:schemas-upnp-org:device:MediaServer:1\r\n\r\n".encode()
for attempt in range(5):
    s.sendto(ask, ("239.255.255.250", 1900))
    try:
        while True:
            data, sender = s.recvfrom(4096)
            print(f"from {sender[0]}:\n{data.decode(errors='replace')}")
            sys.exit(0)
    except socket.timeout:
        pass
print("no answer")
sys.exit(1)
PY
check "the server answers, through the firewall" grep -q "^from $ROUTER_IP:" "$WORK/ssdp.txt"
check "and says where it is" grep -qi "^LOCATION: *http://$ROUTER_IP:8200/rootDesc.xml" "$WORK/ssdp.txt"

echo "== a file copied in later"
cp "$WORK/media/music/first song.wav" "$WORK/media/music/second song.wav"
check "appears by itself" wait_for 40 counted Audio 2

echo "== the upstream side"
refute "the server cannot be reached from it" outside curl -fsS -m 4 "http://$WAN_IP:8200/"
outside python3 -I - "$OUTSIDE_IP" > "$WORK/ssdp-outside.txt" 2>&1 <<'PY'
import socket, sys
me = sys.argv[1]
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
s.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(me))
s.bind((me, 0))
s.settimeout(2)
ask = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: ssdp:all\r\n\r\n".encode()
for attempt in range(2):
    s.sendto(ask, ("239.255.255.250", 1900))
    try:
        data, sender = s.recvfrom(4096)
        print(f"ANSWERED from {sender[0]}")
        sys.exit(0)
    except socket.timeout:
        pass
print("silence")
PY
check "a question from it gets no answer" grep -qx silence "$WORK/ssdp-outside.txt"
wait "$LISTENER" 2>/dev/null
check "no announcement was heard on it while the server started and ran" grep -qx "heard 0" "$WORK/heard.txt"

echo
if [ "$FAILED" -eq 0 ]; then
  echo "media sandbox: all checks passed"
else
  echo "media sandbox: FAILURES above"
  echo "--- server log:"; tail -n 30 "$WORK/server.log" 2>/dev/null
  echo "--- status page:"; status_page 2>&1 | head -c 1500
  echo "--- what the player heard:"; cat "$WORK/ssdp.txt" 2>/dev/null | head -n 20
  echo "--- firewall input chain:"; router nft list chain inet lignite input 2>&1 | head -n 40
fi
exit "$FAILED"
