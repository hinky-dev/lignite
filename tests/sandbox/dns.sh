#!/usr/bin/env bash
# End-to-end test for the router's own name.
#
# The router has an address on every local network. Services such as file
# sharing listen only on the networks they are switched on for, so a machine
# that looks the router up by name has to be given the address on its own
# network: with any other, it is refused. This builds a router with two local
# networks, runs the real dnsmasq with the settings Lignite generates, and
# asks from a machine on each network. It checks that
#   - dnsmasq accepts the generated settings;
#   - the router's name, short and with the domain, is answered with the
#     address on the asker's own network, and that address leads back to the
#     name;
#   - a service listening on one network only is reached by name from that
#     network;
#   - names given their address in the configuration are unaffected.
# It also has a machine ask that dnsmasq for an address, and checks that
#   - dnsmasq runs the script Lignite gives it for each request, and the
#     script leaves a note of what the machine said about itself (its vendor
#     class and the options it asked for), which is how devices are told apart.
#
#   tests/sandbox/dns.sh [path/to/lignite]
#
# Needs dnsmasq, dig, ip, python3 and the veth kernel module. Run it as root,
# or as an ordinary user where unprivileged user namespaces can create veth
# devices. Exits 77 when the machine cannot run it (or 1 with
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
skip() { echo "skipped: $1"; annotate error "dns sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

if [ "${SANDBOX_STAGE:-}" != "inside" ]; then
  DNSMASQ="${DNSMASQ:-$(command -v dnsmasq || true)}"; [ -n "$DNSMASQ" ] || DNSMASQ="$(ls /usr/sbin/dnsmasq 2>/dev/null | head -n1)"
  [ -n "$DNSMASQ" ] && [ -x "$DNSMASQ" ] || skip "dnsmasq is not installed"
  for tool in dig ip python3 unshare nsenter; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done
  if [ "$(id -u)" -eq 0 ]; then modprobe veth 2>/dev/null || true; enter=(unshare -n); else enter=(unshare -rn); fi
  "${enter[@]}" sh -c 'ip link add probe0 type veth peer name probe1' 2>/dev/null || skip "cannot create veth devices here (as root: modprobe veth)"
  SANDBOX_STAGE=inside DNSMASQ="$DNSMASQ" exec "${enter[@]}" bash "$0" "$LIGNITE"
fi

WORK="$(mktemp -d)"; OUT="$WORK/out"; REPORT="$WORK/report.txt"; PIDS=(); FAILED=0
cleanup() {
  local status=$?
  kill "${PIDS[@]}" 2>/dev/null
  if [ -s "$REPORT" ]; then
    annotate notice "dns sandbox results" "$(cat "$REPORT")"
    [ "$status" -ne 0 ] && annotate error "dns sandbox failures" "$(grep -E 'FAIL|rror' "$REPORT" || echo "exited with status $status before any check failed")"
  else
    annotate error "dns sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
exec > >(tee -a "$REPORT") 2>&1

check() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    ok    %s\n' "$label"; else printf '    FAIL  %s\n' "$label"; FAILED=1; fi; }
refute() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    FAIL  %s\n' "$label"; FAILED=1; else printf '    ok    %s\n' "$label"; fi; }
# expect <label> <actual> <wanted>: exactly this, and nothing else.
expect() { if [ "$2" = "$3" ]; then printf '    ok    %-58s %s\n' "$1" "$2"; else printf '    FAIL  %-58s got "%s", expected "%s"\n' "$1" "$2" "$3"; FAILED=1; fi; }

# ---- the network: a router with two local networks, a machine on each -----------
ip link set lo up
unshare -n sleep 600 & LAN=$!; unshare -n sleep 600 & GUEST=$!
PIDS+=("$LAN" "$GUEST"); sleep 0.3
ip link add lan0 type veth peer name pc0; ip link set pc0 netns "$LAN"
ip link add lan1 type veth peer name pc1; ip link set pc1 netns "$GUEST"
ip link add wan0 type dummy 2>/dev/null || ip link add wan0 type veth peer name wanpeer
ip addr add 192.168.10.1/24 dev lan0; ip link set lan0 up
ip addr add 192.168.20.1/24 dev lan1; ip link set lan1 up
ip addr add 203.0.113.2/24 dev wan0; ip link set wan0 up
nsenter -t "$LAN" -n sh -c 'ip link set lo up; ip addr add 192.168.10.5/24 dev pc0; ip link set pc0 up; ip route add default via 192.168.10.1'
nsenter -t "$GUEST" -n sh -c 'ip link set lo up; ip addr add 192.168.20.50/24 dev pc1; ip link set pc1 up; ip route add default via 192.168.20.1'

# ask <machine: lan|guest|router> <server> <dig arguments…>: the answers, sorted, on one line
ask() {
  local who="$1" server="$2"; shift 2
  local run=()
  case "$who" in lan) run=(nsenter -t "$LAN" -n);; guest) run=(nsenter -t "$GUEST" -n);; esac
  "${run[@]}" dig +short +time=2 +tries=2 +norecurse "@$server" "$@" 2>/dev/null | sort | tr '\n' ' ' | sed 's/ $//'
}
# reach <machine> <address> <port>: whether a TCP connection opens
reach() {
  local run=()
  case "$1" in lan) run=(nsenter -t "$LAN" -n);; guest) run=(nsenter -t "$GUEST" -n);; esac
  "${run[@]}" python3 -I -c 'import socket,sys
s=socket.socket(); s.settimeout(3)
sys.exit(0 if s.connect_ex((sys.argv[1], int(sys.argv[2])))==0 else 1)' "$2" "$3"
}

cat > "$WORK/config.json" <<'JSON'
{"version":1,
 "system":{"hostname":"lignite","domain":"lan"},
 "networks":[
  {"name":"WAN","kind":"wan","interface":"wan0","address":"203.0.113.2/24","gateway":"203.0.113.1"},
  {"name":"LAN","kind":"lan","interface":"lan0","address":"192.168.10.1/24","management":true,"ping":true,
   "dhcp":{"start":"192.168.10.100","end":"192.168.10.150","leaseHours":1}},
  {"name":"Guest","kind":"lan","interface":"lan1","address":"192.168.20.1/24","ping":true}],
 "rules":[],
 "devices":{"identify":true},
 "dns":{"blocking":{"enabled":false,"lists":[]},"records":[{"name":"nas.lan","address":"192.168.10.9"}]}}
JSON

echo "== the settings Lignite generates"
"$LIGNITE" render "$WORK/config.json" --out "$OUT" > "$WORK/render.txt" 2>&1 || { cat "$WORK/render.txt"; echo "    FAIL  could not render"; exit 1; }
CONF="$OUT/etc/dnsmasq.d/lignite.conf"; HOSTS="$OUT/var/lib/lignite/dns/router.hosts"
check "the router's name is listed once for each local address, and not upstream" sh -c "grep -qx '192.168.10.1 lignite' '$HOSTS' && grep -qx '192.168.20.1 lignite' '$HOSTS' && ! grep -q 203.0.113 '$HOSTS'"
check "dnsmasq accepts the settings as generated" "$DNSMASQ" --test --conf-file="$CONF"
EVENT="$OUT/usr/local/lib/lignite/dhcp-event"
check "it is told to report each request for an address, renewals too" sh -c "grep -qx 'dhcp-script=/usr/local/lib/lignite/dhcp-event' '$CONF' && grep -qx 'script-on-renewal' '$CONF'"
check "to a script that only hands over to lignite" sh -c "[ -x '$EVENT' ] && tail -n 1 '$EVENT' | grep -qx 'exec /usr/local/bin/lignite dhcp-event \"\$@\"'"

# The same settings, with the files they name looked for under the scratch
# directory and nothing forwarded: there is no resolver behind this one here.
mkdir -p "$OUT/var/log/lignite"
sed -e "s|/var/lib/lignite|$OUT/var/lib/lignite|g" -e "s|/var/log/lignite|$OUT/var/log/lignite|g" -e '/^server=/d' -e '/^conf-file=/d' -e "s|^dhcp-script=.*|dhcp-script=$WORK/dhcp-event|" "$CONF" > "$WORK/dnsmasq.conf"
# The script as generated, except that the lignite it hands over to is the one under test, keeping its notes under the scratch directory.
printf '#!/bin/sh\nexec "%s" --root "%s" dhcp-event "$@"\n' "$LIGNITE" "$WORK/root" > "$WORK/dhcp-event"; chmod 755 "$WORK/dhcp-event"; mkdir -p "$WORK/root"
"$DNSMASQ" --keep-in-foreground --conf-file="$WORK/dnsmasq.conf" --pid-file= --user=root --dhcp-leasefile="$WORK/leases" > "$WORK/dnsmasq.out" 2>&1 & PIDS+=("$!")
for _ in $(seq 1 50); do [ -n "$(ask router 127.0.0.1 nas.lan A)" ] && break; sleep 0.1; done
expect "it is running and answers a name from the configuration" "$(ask router 127.0.0.1 nas.lan A)" "192.168.10.9"

echo "== asked from the first network"
expect "the router's name with the domain" "$(ask lan 192.168.10.1 lignite.lan A)" "192.168.10.1"
expect "the router's name alone" "$(ask lan 192.168.10.1 lignite A)" "192.168.10.1"
expect "that address leads back to the name" "$(ask lan 192.168.10.1 -x 192.168.10.1)" "lignite.lan."
expect "a name from the configuration" "$(ask lan 192.168.10.1 nas.lan A)" "192.168.10.9"

echo "== asked from the second network"
expect "the router's name with the domain" "$(ask guest 192.168.20.1 lignite.lan A)" "192.168.20.1"
expect "the router's name alone" "$(ask guest 192.168.20.1 lignite A)" "192.168.20.1"
expect "that address leads back to the name" "$(ask guest 192.168.20.1 -x 192.168.20.1)" "lignite.lan."
expect "a name from the configuration, the same for everyone" "$(ask guest 192.168.20.1 nas.lan A)" "192.168.10.9"

echo "== asked on the router itself"
expect "every address it has" "$(ask router 127.0.0.1 lignite.lan A)" "192.168.10.1 192.168.20.1"

echo "== a machine asks for an address, and says who it is as it does"
MACHINE="52:54:00:aa:bb:01"; NOTE="$WORK/root/run/lignite/dhcp-notes/52-54-00-aa-bb-01.json"
GIVEN="$(nsenter -t "$LAN" -n python3 -I "$HERE/dhcp_client.py" pc0 "$MACHINE" android-dhcp-14 pixel 1,3,6,15,26,28,51,58,59,43 2>"$WORK/client.err")"
expect "it is given an address from the network's range" "${GIVEN%.*}" "192.168.10"
for _ in $(seq 1 50); do [ -s "$NOTE" ] && break; sleep 0.1; done
check "the DHCP server runs the script, which leaves lignite a note" test -s "$NOTE"
check "of the vendor class the machine gave" grep -q '"vendorClass":"android-dhcp-14"' "$NOTE"
check "and of the options it asked for, in its own order" grep -q '"options":"1,3,6,15,26,28,51,58,59,43"' "$NOTE"
expect "in a file only root can read" "$(stat -c %a "$NOTE" 2>/dev/null)" "600"
check "the request is on record as a lease too" grep -q "$MACHINE $GIVEN pixel" "$WORK/leases"

echo "== a service that listens on the first network only, as file sharing does"
python3 -I -c 'import socket,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind(("192.168.10.1", 4450)); s.listen(8)
while True: s.accept()[0].close()' & PIDS+=("$!")
sleep 0.5
check "is reached by the router's name from the first network" reach lan "$(ask lan 192.168.10.1 lignite.lan A)" 4450
refute "and would not have been by the other network's address" reach lan 192.168.20.1 4450

echo
if [ "$FAILED" -eq 0 ]; then
  echo "dns sandbox: all checks passed"
else
  echo "dns sandbox: FAILURES above"
  echo "--- the settings:"; cat "$WORK/dnsmasq.conf"
  echo "--- the router's names:"; cat "$HOSTS"
  echo "--- dnsmasq said:"; cat "$WORK/dnsmasq.out"; tail -n 30 "$OUT/var/log/lignite/dnsmasq.log" 2>/dev/null
  echo "--- the machine asking for an address said:"; cat "$WORK/client.err" 2>/dev/null; ls -la "$WORK/root/run/lignite/dhcp-notes" 2>&1; cat "$WORK/leases" 2>&1
  echo "--- addresses:"; ip -br addr
fi
exit "$FAILED"
