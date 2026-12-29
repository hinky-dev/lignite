#!/usr/bin/env bash
# End-to-end test for the history of connections.
#
# Builds a router inside a private network namespace, with a machine on its
# local side and a server on its upstream side, each in a namespace of its
# own, and real address translation between them. The Lignite service then
# records what the kernel's own connection tracking reports (`conntrack`),
# and the test checks that
#   - a connection out is recorded once it ends, from the local machine's
#     side: its hardware address, the name it asked the DNS server for, the
#     country and company of the far end, the port and the bytes;
#   - while it is still open it is shown as open;
#   - a connection let in from outside is recorded as incoming;
#   - what goes to the router itself is not recorded;
#   - the history is written to disk, read back by `lignite traffic`, and
#     gone when it is cleared;
#   - switching recording off stops it.
#
#   tests/sandbox/traffic.sh [path/to/lignite]
#
# Needs python3, iproute2, nftables, conntrack, nsenter and gzip. Runs as
# root, or unprivileged in a user namespace (where the kernel may refuse to
# count bytes; that one check is then left out). Exits 77 when the machine
# cannot run it (or 1 with SANDBOX_REQUIRED=1, for CI).

set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
LIGNITE="$(realpath "${1:-$HERE/../../target/debug/lignite}")"
[ -x "$LIGNITE" ] || { echo "lignite binary not found at $LIGNITE" >&2; exit 2; }

annotate() {  # annotate <level> <title> <text> — readable without signing in to GitHub
  [ "${GITHUB_ACTIONS:-}" = "true" ] || return 0
  local text="${3//'%'/%25}"; text="${text//$'\r'/}"; text="${text//$'\n'/%0A}"
  echo "::$1 title=$2::$text"
}
skip() { echo "skipped: $1"; annotate error "traffic sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

for tool in python3 ip unshare nsenter nft conntrack gzip; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done
if [ "$(id -u)" -eq 0 ]; then ENTER=(unshare -n); else ENTER=(unshare -rn); fi
"${ENTER[@]}" ip link add probe0 type veth peer name probe1 2>/dev/null || skip "cannot create a virtual network port in a private namespace"
"${ENTER[@]}" sh -c 'nft add table ip probe && nft add chain ip probe c "{ type filter hook forward priority 0; ct state new accept; }" && conntrack -L >/dev/null 2>&1' || skip "connection tracking cannot be used in a private namespace here"

WORK="$(mktemp -d)"; REPORT="$WORK/report.txt"
cleanup() {
  local status=$?
  if [ -s "$REPORT" ]; then
    annotate notice "traffic sandbox results" "$(cat "$REPORT")"
    [ "$status" -ne 0 ] && annotate error "traffic sandbox failures" "$(grep -E 'FAIL|rror|^---|^    [^o ]' "$REPORT" | head -60 || echo "exited with status $status before any check failed")"
  else
    annotate error "traffic sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

"${ENTER[@]}" python3 -I "$HERE/traffic.py" "$LIGNITE" "$WORK" 2>&1 | tee -a "$REPORT"
STATUS="${PIPESTATUS[0]}"
sleep 0.2
exit "$STATUS"
