#!/usr/bin/env bash
# Leak test for Tor routing.
#
# Builds a small network out of namespaces: a router running the firewall
# Lignite generates, a "Guest" network, a "LAN" network, and an "internet"
# that answers on every address. A fake Tor listens exactly where the generated
# torrc says. Probes from each place then show who actually answered:
#
#   TOR / TORDNS   the connection went into Tor
#   INTERNET       it went out directly
#   DNSMASQ        the router's own resolver answered
#   LOCAL          a host on another local network answered
#   blocked / refused / timeout   it went nowhere
#
# For every mode the script checks that traffic meant for Tor reaches Tor and,
# above all, that it never reaches INTERNET.
#
#   tests/sandbox/tor.sh [path/to/lignite]
#
# Needs nft, ip, python3 and the veth kernel module. Run it as root, or as an
# ordinary user where unprivileged user namespaces can create veth devices.
# Exits 77 when the machine cannot run it (or 1 with SANDBOX_REQUIRED=1, for CI).

set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
LIGNITE="$(realpath "${1:-$HERE/../../target/debug/lignite}")"
[ -x "$LIGNITE" ] || { echo "lignite binary not found at $LIGNITE" >&2; exit 2; }

# GitHub only shows a job's log to signed-in users with access, so in CI the
# results are also published as annotations, which anyone can read.
annotate() {  # annotate <level> <title> <text>
  [ "${GITHUB_ACTIONS:-}" = "true" ] || return 0
  local text="${3//'%'/%25}"; text="${text//$'\r'/}"; text="${text//$'\n'/%0A}"
  echo "::$1 title=$2::$text"
}

if [ "${SANDBOX_STAGE:-}" != "inside" ]; then
  for tool in nft ip python3 unshare nsenter; do
    command -v "$tool" >/dev/null || { echo "skipped: $tool is not installed"; annotate error "tor sandbox" "skipped: $tool is not installed"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }
  done
  if [ "$(id -u)" -eq 0 ]; then
    modprobe veth 2>/dev/null || true
    enter=(unshare -n)
  else
    enter=(unshare -rn)
  fi
  "${enter[@]}" sh -c 'ip link add probe0 type veth peer name probe1' 2>/dev/null \
    || { echo "skipped: cannot create veth devices here (as root: modprobe veth)"; annotate error "tor sandbox" "skipped: cannot create veth devices"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }
  SANDBOX_STAGE=inside exec "${enter[@]}" bash "$0" "$LIGNITE"
fi

WORK="$(mktemp -d)"
REPORT="$WORK/report.txt"
PIDS=()
cleanup() {
  local status=$?
  kill "${PIDS[@]}" 2>/dev/null
  if [ -s "$REPORT" ]; then
    annotate notice "tor sandbox results" "$(cat "$REPORT")"
    if [ "$status" -ne 0 ]; then annotate error "tor sandbox failures" "$(grep -E 'FAIL|rror' "$REPORT" || echo "exited with status $status before any check failed")"; fi
  else
    annotate error "tor sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
FAILED=0
# What this system calls the account Tor runs as, as Lignite has it.
TOR_ACCOUNT="$("$LIGNITE" platform 2>/dev/null | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["accounts"]["tor"])' 2>/dev/null)"
TOR_ACCOUNT="${TOR_ACCOUNT:-debian-tor}"
# Everything printed from here on, errors included, is also kept for the report.
exec > >(tee -a "$REPORT") 2>&1

# ---- the network -------------------------------------------------------------
ip link set lo up
unshare -n sleep 600 & GUEST=$!; unshare -n sleep 600 & LAN=$!; unshare -n sleep 600 & NET=$!
PIDS+=("$GUEST" "$LAN" "$NET"); sleep 0.3
ip link add wan0 type veth peer name inet0; ip link set inet0 netns "$NET"
ip link add lan0 type veth peer name pc0;   ip link set pc0 netns "$GUEST"
ip link add lan1 type veth peer name pc1;   ip link set pc1 netns "$LAN"
ip addr add 203.0.113.2/24 dev wan0; ip link set wan0 up; ip route add default via 203.0.113.1
ip addr add 192.168.20.1/24 dev lan0; ip link set lan0 up
ip addr add 192.168.10.1/24 dev lan1; ip link set lan1 up
sysctl -qw net.ipv4.ip_forward=1
nsenter -t "$GUEST" -n sh -c 'ip link set lo up; ip addr add 192.168.20.50/24 dev pc0; ip link set pc0 up; ip route add default via 192.168.20.1'
nsenter -t "$LAN" -n sh -c 'ip link set lo up; ip addr add 192.168.10.5/24 dev pc1; ip link set pc1 up; ip route add default via 192.168.10.1'
# The "internet" owns every address the probes aim at, including ones that
# must never get there, so anything that leaks out is answered and shows up.
OUTSIDE="93.184.216.34 8.8.8.8 1.2.3.4 9.9.9.9 129.6.15.28 10.200.1.1 192.168.99.1"
nsenter -t "$NET" -n sh -c "ip link set lo up; ip addr add 203.0.113.1/24 dev inet0; ip link set inet0 up
  for a in $OUTSIDE; do ip addr add \$a/32 dev lo; done"
# shellcheck disable=SC2086
nsenter -t "$NET" -n python3 "$HERE/fake.py" internet $OUTSIDE & PIDS+=("$!")
nsenter -t "$LAN" -n python3 "$HERE/fake.py" lanhost 192.168.10.5 & PIDS+=("$!")

config() {  # config <tor section as JSON>
  cat <<JSON
{"version":1,
 "networks":[
  {"name":"WAN","kind":"wan","interface":"wan0","address":"203.0.113.2/24","gateway":"203.0.113.1"},
  {"name":"LAN","kind":"lan","interface":"lan1","address":"192.168.10.1/24","management":true,"ping":true},
  {"name":"Guest","kind":"lan","interface":"lan0","address":"192.168.20.1/24","ping":true}],
 "rules":[
  {"id":"lan-out","name":"LAN out","source":"LAN","destination":"WAN","protocol":"Any","port":"Any","action":"Allow"},
  {"id":"guest-out","name":"Guest out","source":"Guest","destination":"WAN","protocol":"Any","port":"Any","action":"Allow"},
  {"id":"guest-lan","name":"Guest to LAN web","source":"Guest","destination":"LAN","protocol":"TCP","port":"80","action":"Allow"}],
 "dns":{"blocking":{"enabled":false,"lists":[]}},
 "tor":$1}
JSON
}

guest()  { nsenter -t "$GUEST" -n python3 "$HERE/probe.py" "$@"; }
lan()    { nsenter -t "$LAN" -n python3 "$HERE/probe.py" "$@"; }
router() { python3 "$HERE/probe.py" "$@"; }

# expect <label> <actual> <pattern>: the result must match the (extended regex) pattern.
expect() {
  if printf '%s' "$2" | grep -Eqx "$3"; then printf '    ok    %-34s %s\n' "$1" "$2"
  else printf '    FAIL  %-34s got %s, expected %s\n' "$1" "$2" "$3"; FAILED=1; fi
}
NOWHERE='blocked|refused|timeout'

# run <name> <tor json> <account the firewall treats as Tor> — loads that mode.
run() {
  local name="$1" out="$WORK/$1"
  echo "== $name"
  config "$2" >"$WORK/$name.json"
  "$LIGNITE" render "$WORK/$name.json" --out "$out" >/dev/null 2>"$WORK/render.err" || { cat "$WORK/render.err"; echo "    FAIL  could not render"; FAILED=1; return 1; }
  # The generated rules name Debian's accounts; use ones that exist here.
  # The rules name Tor's account as this system calls it (debian-tor, or tor on Arch); the test has its own stand-in.
  sed "s/\"$TOR_ACCOUNT\"/\"$3\"/; s/\"unbound\"/\"nobody\"/" "$out/etc/nftables.conf" >"$WORK/$name.nft"
  nft -f "$WORK/$name.nft" || { echo "    FAIL  the kernel rejected the ruleset"; FAILED=1; return 1; }
  [ -n "${FAKE:-}" ] && kill "$FAKE" 2>/dev/null && wait "$FAKE" 2>/dev/null
  local torrc="$out/etc/tor/torrc"; [ -f "$torrc" ] || torrc=/dev/null
  python3 "$HERE/fake.py" tor "$torrc" 127.0.0.1 192.168.20.1 192.168.10.1 & FAKE=$!; PIDS+=("$FAKE")
  RESOLVER="$(awk '/^nameserver/{print $2}' "$out/etc/resolv.conf")"
  sleep 0.7
}

run off '{"scope":"off"}' nobody && {
  expect "guest: web"                 "$(guest tcp 93.184.216.34 443)" INTERNET
  expect "guest: dns via router"      "$(guest udp 192.168.20.1 53)"   DNSMASQ
  expect "lan: web"                   "$(lan tcp 93.184.216.34 443)"   INTERNET
  expect "lan: udp"                   "$(lan udp 1.2.3.4 4000)"        INTERNET
  expect "router: web"                "$(router tcp 93.184.216.34 443)" INTERNET
  expect "router: udp"                "$(router udp 9.9.9.9 4000)"     INTERNET
}

run networks '{"scope":"networks","networks":["Guest"]}' nobody && {
  expect "guest: web goes to tor"         "$(guest tcp 93.184.216.34 443)" TOR
  expect "guest: onion address"           "$(guest tcp 10.200.1.1 80)"     TOR
  expect "guest: dns to a public server"  "$(guest udp 8.8.8.8 53)"        TORDNS
  expect "guest: dns to the router"       "$(guest udp 192.168.20.1 53)"   TORDNS
  expect "guest: other udp never leaves"  "$(guest udp 1.2.3.4 4000)"      "$NOWHERE"
  expect "guest: host on the LAN, direct" "$(guest tcp 192.168.10.5 80)"   LOCAL
  expect "guest: unknown private address" "$(guest tcp 192.168.99.1 80)"   "$NOWHERE"
  expect "lan: web stays direct"          "$(lan tcp 93.184.216.34 443)"   INTERNET
  expect "lan: udp stays direct"          "$(lan udp 1.2.3.4 4000)"        INTERNET
  expect "lan: dns via router"            "$(lan udp 192.168.10.1 53)"     DNSMASQ
  expect "lan: cannot use tor's listener" "$(lan tcp 192.168.10.1 9040)"   "$NOWHERE"
  expect "router: web stays direct"       "$(router tcp 93.184.216.34 443)" INTERNET
}

run whole-router '{"scope":"all"}' nobody && {
  expect "guest: web goes to tor"         "$(guest tcp 93.184.216.34 443)" TOR
  expect "lan: web goes to tor"           "$(lan tcp 93.184.216.34 443)"   TOR
  expect "lan: onion address"             "$(lan tcp 10.200.1.1 80)"       TOR
  expect "guest: dns to a public server"  "$(guest udp 8.8.8.8 53)"        DNSMASQ
  expect "lan: dns via router"            "$(lan udp 192.168.10.1 53)"     DNSMASQ
  expect "guest: other udp never leaves"  "$(guest udp 1.2.3.4 4000)"      "$NOWHERE"
  expect "lan: other udp never leaves"    "$(lan udp 1.2.3.4 4000)"        "$NOWHERE"
  expect "guest: host on the LAN, direct" "$(guest tcp 192.168.10.5 80)"   LOCAL
  expect "router: web stays direct"       "$(router tcp 93.184.216.34 443)" INTERNET
}

run paranoid '{"scope":"all","routerTraffic":"tor"}' nobody && {
  expect "guest: web goes to tor"          "$(guest tcp 93.184.216.34 443)" TOR
  expect "lan: web goes to tor"            "$(lan tcp 93.184.216.34 443)"   TOR
  expect "lan: other udp never leaves"     "$(lan udp 1.2.3.4 4000)"        "$NOWHERE"
  expect "router: web goes to tor"         "$(router tcp 93.184.216.34 443)" TOR
  expect "router: onion address"           "$(router tcp 10.200.1.1 80)"    TOR
  expect "router: its resolver is tor"     "$(router udp "$RESOLVER" 53)"   TORDNS
  expect "router: other udp never leaves"  "$(router udp 9.9.9.9 4000)"     "$NOWHERE"
  expect "router: time sync allowed out"   "$(router udp 129.6.15.28 123)"  INTERNET
  expect "router: local network reachable" "$(router tcp 192.168.10.5 80)"  LOCAL
}

run paranoid-no-ntp '{"scope":"all","routerTraffic":"tor","directNtp":false}' nobody && {
  expect "router: time sync blocked too"   "$(router udp 129.6.15.28 123)"  "$NOWHERE"
}

# Tor itself must still get out, or it could never connect. Here the probing
# process runs as the account the firewall treats as Tor.
run paranoid-as-tor '{"scope":"all","routerTraffic":"tor"}' root && {
  expect "tor's own account goes direct"   "$(router tcp 93.184.216.34 443)" INTERNET
}

run router-traffic-only '{"scope":"off","routerTraffic":"tor"}' nobody && {
  expect "router: web goes to tor"         "$(router tcp 93.184.216.34 443)" TOR
  expect "router: other udp never leaves"  "$(router udp 9.9.9.9 4000)"     "$NOWHERE"
  expect "guest: web stays direct"         "$(guest tcp 93.184.216.34 443)" INTERNET
  expect "lan: web stays direct"           "$(lan tcp 93.184.216.34 443)"   INTERNET
}

echo
if [ "$FAILED" -eq 0 ]; then echo "tor sandbox: all checks passed"; else echo "tor sandbox: FAILURES above"; fi
sleep 0.2   # let the report writer catch up before it is read
exit "$FAILED"
