#!/usr/bin/env bash
# End-to-end test for the device list and Wake-on-LAN.
#
# Builds a small network inside a private network namespace: a local port with
# two pretend machines on it and an upstream port. The far ends of both ports
# are held by devices.py, which sees every frame the kernel sends. The test
# then checks, on the wire, that
#   - `lignite wake` and the console's Wake send a correct magic packet, as a
#     broadcast, on the machine's own network;
#   - a scan finds machines that never asked for an address by DHCP;
#   - a machine that stops answering is shown as offline but stays listed,
#     across a restart, so it can be woken;
#   - none of this ever leaves on the upstream (WAN) port.
#
#   tests/sandbox/devices.sh [path/to/lignite]
#
# Needs python3, iproute2 and /dev/net/tun. Runs as root, or unprivileged in a
# user namespace. Exits 77 when the machine cannot run it (or 1 with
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
skip() { echo "skipped: $1"; annotate error "devices sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

for tool in python3 ip unshare; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done
[ -e /dev/net/tun ] || modprobe tun 2>/dev/null
[ -e /dev/net/tun ] || skip "/dev/net/tun is missing"
if [ "$(id -u)" -eq 0 ]; then ENTER=(unshare -n); else ENTER=(unshare -rn); fi
"${ENTER[@]}" ip tuntap add dev probe0 mode tap 2>/dev/null || skip "cannot create a virtual network port in a private namespace"

WORK="$(mktemp -d)"; REPORT="$WORK/report.txt"
cleanup() {
  local status=$?
  if [ -s "$REPORT" ]; then
    annotate notice "devices sandbox results" "$(cat "$REPORT")"
    [ "$status" -ne 0 ] && annotate error "devices sandbox failures" "$(grep -E 'FAIL|rror' "$REPORT" || echo "exited with status $status before any check failed")"
  else
    annotate error "devices sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

"${ENTER[@]}" python3 -I "$HERE/devices.py" "$LIGNITE" "$WORK" 2>&1 | tee -a "$REPORT"
STATUS="${PIPESTATUS[0]}"
sleep 0.2
exit "$STATUS"
