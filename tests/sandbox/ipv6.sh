#!/usr/bin/env bash
# End-to-end test for IPv6: what Lignite's generated firewall lets through.
#
# With IPv6 there is no address translation: every device behind the router
# has a public address, and the firewall is all that stands in front of it.
# This test builds a router inside a private network namespace (an upstream
# port and three local ones, their far ends held by ipv6.py), loads the
# ruleset Lignite generates, and sends real packets through it. It checks that
#   - a device on a network with IPv6 can reach out, and gets its answers;
#   - nothing from the internet can start a conversation with that device;
#   - networks that do not take part in IPv6, and the guest-portal network,
#     route none of it;
#   - the router's own services are closed to the internet over IPv6;
#   - IPv4 behaves as before, and with IPv6 switched off none of it is routed.
#
#   tests/sandbox/ipv6.sh [path/to/lignite]
#
# Needs python3, iproute2, nftables and /dev/net/tun. Runs as root, or
# unprivileged in a user namespace. Exits 77 when the machine cannot run it
# (or 1 with SANDBOX_REQUIRED=1, for CI).

set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
LIGNITE="$(realpath "${1:-$HERE/../../target/debug/lignite}")"
[ -x "$LIGNITE" ] || { echo "lignite binary not found at $LIGNITE" >&2; exit 2; }

annotate() {  # annotate <level> <title> <text> — readable without signing in to GitHub
  [ "${GITHUB_ACTIONS:-}" = "true" ] || return 0
  local text="${3//'%'/%25}"; text="${text//$'\r'/}"; text="${text//$'\n'/%0A}"
  echo "::$1 title=$2::$text"
}
skip() { echo "skipped: $1"; annotate error "ipv6 sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

for tool in python3 ip unshare nft; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done
[ -e /dev/net/tun ] || modprobe tun 2>/dev/null
[ -e /dev/net/tun ] || skip "/dev/net/tun is missing"
if [ "$(id -u)" -eq 0 ]; then ENTER=(unshare -n); else ENTER=(unshare -rn); fi
"${ENTER[@]}" ip tuntap add dev probe0 mode tap 2>/dev/null || skip "cannot create a virtual network port in a private namespace"

WORK="$(mktemp -d)"; REPORT="$WORK/report.txt"
cleanup() {
  local status=$?
  if [ -s "$REPORT" ]; then
    annotate notice "ipv6 sandbox results" "$(cat "$REPORT")"
    [ "$status" -ne 0 ] && annotate error "ipv6 sandbox failures" "$(grep -E 'FAIL|rror' "$REPORT" || echo "exited with status $status before any check failed")"
  else
    annotate error "ipv6 sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

"${ENTER[@]}" python3 -I "$HERE/ipv6.py" "$LIGNITE" "$WORK" 2>&1 | tee -a "$REPORT"
STATUS="${PIPESTATUS[0]}"
sleep 0.2
exit "$STATUS"
