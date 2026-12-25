#!/usr/bin/env bash
# End-to-end test for dynamic DNS.
#
# Lets Lignite write ddclient's settings from a configuration and a stored
# password, then runs the real ddclient with them against a stand-in for a
# dynamic DNS service (over TLS, on this machine only). It checks that
#   - the password is stored apart from the configuration, readable by root
#     only, and survives being an awkward one (#, commas, quotes);
#   - ddclient publishes the address that is on the upstream port, for every
#     name of the account, signed in with that password, without asking any
#     outside service what the address is;
#   - an account with no password stored is left out, and said to be;
#   - nothing is sent again while the address is unchanged, and the new
#     address is sent when it changes;
#   - `lignite ddns status` reports what was published and when it was refused.
#
#   tests/sandbox/ddns.sh [path/to/lignite]
#
# Needs ddclient, ip, openssl, python3 and unshare. Runs in private network
# and mount namespaces (the stand-in service gets a name there, in a copy of
# /etc/hosts) and touches nothing outside a scratch directory. Exits 77 when the
# machine cannot run it (or 1 with SANDBOX_REQUIRED=1, for CI).

set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
LIGNITE="$(realpath "${1:-$HERE/../../target/debug/lignite}")"
[ -x "$LIGNITE" ] || { echo "lignite binary not found at $LIGNITE" >&2; exit 2; }

annotate() {  # annotate <level> <title> <text> — readable without signing in to GitHub
  [ "${GITHUB_ACTIONS:-}" = "true" ] || return 0
  local text="${3//'%'/%25}"; text="${text//$'\r'/}"; text="${text//$'\n'/%0A}"
  echo "::$1 title=$2::$text"
}
skip() { echo "skipped: $1"; annotate error "ddns sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

if [ -z "${LIGNITE_DDNS_INSIDE:-}" ]; then
  DDCLIENT="${DDCLIENT:-$(command -v ddclient || true)}"; [ -n "$DDCLIENT" ] || DDCLIENT="$(ls /usr/bin/ddclient /usr/sbin/ddclient 2>/dev/null | head -n1)"
  [ -n "$DDCLIENT" ] && [ -x "$DDCLIENT" ] || skip "ddclient is not installed"
  for tool in ip openssl python3 unshare; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done
  if [ "$(id -u)" -eq 0 ]; then enter=(unshare -n -m); else enter=(unshare -r -n -m); fi
  "${enter[@]}" true 2>/dev/null || skip "cannot make a network and mount namespace here"
  # Everything below runs in a network namespace of its own: the pretend
  # upstream port and the stand-in service exist only there.
  LIGNITE_DDNS_INSIDE=1 DDCLIENT="$DDCLIENT" exec "${enter[@]}" "$0" "$LIGNITE"
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/lignite-ddns.XXXXXX")"; R="$WORK/root"; REPORT="$WORK/report.txt"
SERVICE_NAME=ddns.lignite.test; PORT=18443; WAN=wan0; FIRST=203.0.113.7; SECOND=203.0.113.99; FAILED=0; SERVICE=""
# Awkward on purpose: everything a password may contain that could upset a settings file.
SECRET='p#ss,w=rd"x;$1'
CACHE="$R/var/cache/ddclient/ddclient.cache"; SEEN="$WORK/requests.jsonl"
cleanup() {
  local status=$?
  [ -n "$SERVICE" ] && kill "$SERVICE" 2>/dev/null
  if [ -s "$REPORT" ]; then
    annotate notice "ddns sandbox results" "$(cat "$REPORT")"
    [ "$status" -ne 0 ] && annotate error "ddns sandbox failures" "$(grep -E 'FAIL|rror' "$REPORT" || echo "exited with status $status before any check failed")"
  else
    annotate error "ddns sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
exec > >(tee -a "$REPORT") 2>&1

check() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    ok    %s\n' "$label"; else printf '    FAIL  %s\n' "$label"; FAILED=1; fi; }
refute() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    FAIL  %s\n' "$label"; FAILED=1; else printf '    ok    %s\n' "$label"; fi; }
lignite() { "$LIGNITE" --root "$R" "$@"; }
requests() { [ -f "$SEEN" ] && wc -l < "$SEEN" || echo 0; }
# seen <how many requests to skip> <python expression over the later ones, `rs`>
# ddclient may ask about several names in one request or in one each; the
# checks hold either way.
seen() { python3 -I -c 'import json,os,sys
lines=open(sys.argv[1]).read().splitlines() if os.path.exists(sys.argv[1]) else []
rs=[json.loads(l) for l in lines][int(sys.argv[2]):]
hosts=sorted({h for r in rs for h in r["hosts"]})
sys.exit(0 if rs and eval(sys.argv[3]) else 1)' "$SEEN" "$1" "$2"; }
# One round of the real updater with the settings Lignite wrote. Only the
# places it keeps its own notes, and the certificate to trust, are given here.
update() {
  "$DDCLIENT" -daemon=0 -file "$R/etc/ddclient.conf" -cache "$CACHE" -ssl_ca_file "$WORK/service.pem" -nosyslog -verbose -noquiet "$@" > "$WORK/ddclient.log" 2>&1
}

echo "== an upstream port with a public address, and a stand-in service"
ip link set lo up
ip link add "$WAN" type dummy && ip addr add "$FIRST/24" dev "$WAN" && ip link set "$WAN" up
ip link add lan0 type dummy && ip addr add 192.168.77.1/24 dev lan0 && ip link set lan0 up
check "the upstream port has its address" sh -c "ip -4 -o addr show dev $WAN | grep -q '$FIRST'"
# ddclient only takes a full name for a service, so the stand-in gets one,
# in this namespace's own copy of /etc/hosts.
cp /etc/hosts "$WORK/hosts" && echo "127.0.0.1 $SERVICE_NAME" >> "$WORK/hosts" && mount --bind "$WORK/hosts" /etc/hosts
check "the stand-in service has a name here" sh -c "getent hosts $SERVICE_NAME | grep -q '^127.0.0.1'"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=$SERVICE_NAME" -addext "subjectAltName=DNS:$SERVICE_NAME" -keyout "$WORK/service.key" -out "$WORK/service.pem" >/dev/null 2>&1
python3 -I - "$PORT" "$WORK/service.pem" "$WORK/service.key" "$SEEN" "$WORK/accept" > "$WORK/service.log" 2>&1 <<'PY' &
import base64, http.server, json, ssl, sys, urllib.parse
port, cert, key, seen, accept = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5]

class Service(http.server.BaseHTTPRequestHandler):
    """Answers the way a dyndns2 service does, and writes down what it was asked."""
    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        query = urllib.parse.parse_qs(url.query)
        auth = self.headers.get("Authorization", "")
        login, _, password = (base64.b64decode(auth.split(" ", 1)[1]).decode() if auth.startswith("Basic ") else "").partition(":")
        hosts = [h for value in query.get("hostname", []) for h in value.split(",")]
        ip = (query.get("myip") or [""])[0]
        with open(seen, "a") as f:
            f.write(json.dumps({"path": url.path, "hosts": hosts, "ip": ip, "login": login, "password": password}) + "\n")
        # The password the test expects is in a file, so it can be changed mid-test.
        good = password == open(accept).read()
        body = "".join(f"good {ip}\n" if good else "badauth\n" for _ in hosts or [""])
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body.encode())
    def log_message(self, *args):
        pass

server = http.server.HTTPServer(("127.0.0.1", port), Service)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(cert, key)
server.socket = context.wrap_socket(server.socket, server_side=True)
server.serve_forever()
PY
SERVICE=$!
printf '%s' "$SECRET" > "$WORK/accept"
sleep 1
check "the stand-in service is up" kill -0 "$SERVICE"

echo "== names, an account, and a password kept apart"
lignite --dry-run init --wan "$WAN" --lan lan0 --lan-address 192.168.77.1/24 >/dev/null || { echo "    FAIL  lignite init"; exit 1; }
python3 -I - "$R/etc/lignite/config.json" "$SERVICE_NAME:$PORT" <<'PY'
import json, sys
path, server = sys.argv[1], sys.argv[2]
cfg = json.load(open(path))
cfg["ddns"] = {"enabled": True, "entries": [
    {"id": "home", "provider": "dyndns2", "server": server, "login": "sam", "hostnames": ["home.example.test", "vpn.example.test"], "ipv6": False},
    {"id": "nokey", "provider": "duckdns", "hostnames": ["forgotten"], "ipv6": False},
]}
json.dump(cfg, open(path, "w"))
PY
check "the configuration is valid" lignite check
refute "a service named without a dot is refused, as ddclient would refuse it" sh -c "sed 's/$SERVICE_NAME:$PORT/localhost:$PORT/' '$R/etc/lignite/config.json' > '$WORK/dotless.json' && '$LIGNITE' --root '$R' check '$WORK/dotless.json'"
refute "a password that cannot be written safely is refused" sh -c "printf \"%s\n\" \"it's\" | '$LIGNITE' --root '$R' ddns secret home.example.test --stdin"
refute "so is one for a name nobody keeps up to date" sh -c "printf 'hunter22\n' | '$LIGNITE' --root '$R' ddns secret other.example.test --stdin"
check "the password is stored, given one of the account's names" sh -c "printf '%s\n' '$SECRET' | '$LIGNITE' --root '$R' ddns secret vpn.example.test --stdin"
STORE="$R/etc/lignite/secrets/ddns/home.json"
check "in a file only root can read" test "$(stat -c %a "$STORE")" = 600
check "in a directory only root can enter" test "$(stat -c %a "$(dirname "$STORE")")" = 700
refute "and not in the configuration" grep -rqF 'p#ss' "$R/etc/lignite/config.json"
lignite --dry-run apply --yes > "$WORK/apply.txt" 2>&1
check "apply writes ddclient's settings" test -s "$R/etc/ddclient.conf"
check "readable by root only" test "$(stat -c %a "$R/etc/ddclient.conf")" = 600
check "the address comes from the upstream port, not from an outside service" sh -c "grep -qx 'usev4=ifv4, ifv4=$WAN' '$R/etc/ddclient.conf' && ! grep -q 'web' '$R/etc/ddclient.conf'"
check "the account without a password is left out" sh -c "! grep -q forgotten '$R/etc/ddclient.conf'"
check "and apply says so" grep -q "no password or token is stored for forgotten" "$WORK/apply.txt"
refute "apply does not print the password" grep -qF 'p#ss' "$WORK/apply.txt"
refute "nor does a preview of the configuration" sh -c "'$LIGNITE' --root '$R' render '$R/etc/lignite/config.json' --out '$WORK/preview' >/dev/null 2>&1; grep -rqF 'p#ss' '$WORK/preview'"

echo "== the real updater, with those settings"
mkdir -p "$(dirname "$CACHE")"
update; ROUND=$?
cp "$WORK/ddclient.log" "$WORK/ddclient.first.log"
refute "ddclient finds nothing wrong with the settings" grep -Eqi "invalid|unknown|unrecognized|syntax" "$WORK/ddclient.first.log"
check "ddclient accepts the settings and finishes" test "$ROUND" = 0
BOTH='hosts == ["home.example.test", "vpn.example.test"]'
check "it asked the service about both names" seen 0 "$BOTH"
check "with the address on the upstream port" seen 0 "all(r['ip'] == '$FIRST' for r in rs)"
check "signed in with the account and the password, intact" seen 0 "all(r['login'] == 'sam' and r['password'] == open('$WORK/accept').read() for r in rs)"
check "at the usual place for such updates" seen 0 "all(r['path'] == '/nic/update' for r in rs)"
lignite ddns status > "$WORK/status.txt" 2>&1
check "status shows both names as accepted, with the address" test "$(grep -c "good .*$FIRST" "$WORK/status.txt")" = 2
check "and that the other account has nothing stored" grep -q "forgotten.*no password or token stored" "$WORK/status.txt"
AFTER_FIRST="$(requests)"
update
check "nothing is sent again while the address is the same" test "$(requests)" = "$AFTER_FIRST"

echo "== the provider changes the address"
ip addr del "$FIRST/24" dev "$WAN" && ip addr add "$SECOND/24" dev "$WAN"
sleep 32   # ddclient never updates a name twice within half a minute
update
check "the new address is published for both names" seen "$AFTER_FIRST" "$BOTH and all(r['ip'] == '$SECOND' for r in rs)"
AFTER_SECOND="$(requests)"
lignite ddns status > "$WORK/status.txt" 2>&1
check "status shows the new address" test "$(grep -c "good .*$SECOND" "$WORK/status.txt")" = 2

echo "== the service stops accepting the password"
printf 'changed-at-the-service' > "$WORK/accept"
ip addr del "$SECOND/24" dev "$WAN" && ip addr add "$FIRST/24" dev "$WAN"
sleep 32
update
check "the update is attempted" seen "$AFTER_SECOND" "all(r['ip'] == '$FIRST' for r in rs)"
lignite ddns status > "$WORK/status.txt" 2>&1
refute "and status no longer says it was accepted" grep -q "^home.example.test *good" "$WORK/status.txt"
check "removing the stored password works" lignite ddns secret home.example.test --remove
lignite --dry-run apply --yes > "$WORK/apply.txt" 2>&1
check "after which the account is left out of the settings" sh -c "! grep -q 'home.example.test' '$R/etc/ddclient.conf'"

echo
if [ "$FAILED" -eq 0 ]; then
  echo "ddns sandbox: all checks passed"
else
  echo "ddns sandbox: FAILURES above"
  echo "--- ddclient's settings (passwords hidden):"; sed "s/password='[^']*'/password='(hidden)'/" "$R/etc/ddclient.conf" 2>/dev/null
  echo "--- first ddclient round:"; sed "s/p#ss[^ ]*/(hidden)/g" "$WORK/ddclient.first.log" 2>/dev/null | tail -n 40
  echo "--- last ddclient round:"; sed "s/p#ss[^ ]*/(hidden)/g" "$WORK/ddclient.log" 2>/dev/null | tail -n 25
  echo "--- its notes:"; cat "$CACHE" 2>/dev/null
  echo "--- what the service was asked:"; sed 's/"password": "[^"]*"/"password": "(hidden)"/' "$SEEN" 2>/dev/null
  echo "--- status:"; cat "$WORK/status.txt" 2>/dev/null
fi
exit "$FAILED"
