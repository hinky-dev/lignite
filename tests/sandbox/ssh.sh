#!/usr/bin/env bash
# End-to-end test for SSH keys added in the console.
#
# Lets Lignite generate the key files and the SSH server setting from a
# configuration, then starts a real OpenSSH server that reads keys only from
# what Lignite generated, and logs in to it with real keys. It checks that
#   - a key added in the configuration logs in, Ed25519 and RSA alike;
#   - a key that was not added does not;
#   - a pasted line carrying options (a command to run) is refused outright,
#     and never reaches a file;
#   - removing a key stops it working at the next login, with no reload.
#   - switching password logins off makes the server stop offering them, while
#     keys keep working.
#
#   tests/sandbox/ssh.sh [path/to/lignite]
#
# Needs sshd, ssh, ssh-keygen and python3. Runs as any user (the server then
# accepts logins for that user only) and touches nothing outside a scratch
# directory; the server listens on 127.0.0.1 only. As root, SSH_TEST_USER names
# the account to log in to (root's own is often locked against logins). Exits
# 77 when the machine cannot run it (or 1 with SANDBOX_REQUIRED=1, for CI).

set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
LIGNITE="$(realpath "${1:-$HERE/../../target/debug/lignite}")"
[ -x "$LIGNITE" ] || { echo "lignite binary not found at $LIGNITE" >&2; exit 2; }

annotate() {  # annotate <level> <title> <text> — readable without signing in to GitHub
  [ "${GITHUB_ACTIONS:-}" = "true" ] || return 0
  local text="${3//'%'/%25}"; text="${text//$'\r'/}"; text="${text//$'\n'/%0A}"
  echo "::$1 title=$2::$text"
}
skip() { echo "skipped: $1"; annotate error "ssh sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

SSHD="$(command -v sshd || true)"; [ -n "$SSHD" ] || SSHD="$(ls /usr/sbin/sshd /usr/bin/sshd 2>/dev/null | head -n1)"
[ -n "$SSHD" ] && [ -x "$SSHD" ] || skip "sshd is not installed"
for tool in ssh ssh-keygen python3; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done

# The server checks that nobody else could have written the key files or any
# directory above them, which rules out /tmp. A per-user runtime directory, or
# /run for root, passes that check the way /etc/ssh does on a router.
BASE=""
# Root uses /run whatever the environment says: a runtime directory inherited
# from the user who ran sudo belongs to that user, and the server would not trust it.
CANDIDATES=("${XDG_RUNTIME_DIR:-}" /run "$HOME"); [ "$(id -u)" -eq 0 ] && CANDIDATES=(/run)
for candidate in "${CANDIDATES[@]}"; do
  [ -n "$candidate" ] && [ -d "$candidate" ] && [ -w "$candidate" ] && { BASE="$candidate"; break; }
done
[ -n "$BASE" ] || skip "no directory the SSH server would trust for key files"
WORK="$(mktemp -d "$BASE/lignite-ssh.XXXXXX")"; R="$WORK/root"; REPORT="$WORK/report.txt"
ME="${SSH_TEST_USER:-$(id -un)}"; PORT=22622; FAILED=0; SERVER=""
getent passwd "$ME" >/dev/null || skip "there is no account named $ME"
# The server drops privileges into this directory when it runs as root.
[ "$(id -u)" -eq 0 ] && mkdir -p /run/sshd
KEYS="$R/etc/ssh/lignite-authorized-keys"
cleanup() {
  local status=$?
  [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null
  if [ -s "$REPORT" ]; then
    annotate notice "ssh sandbox results" "$(cat "$REPORT")"
    [ "$status" -ne 0 ] && annotate error "ssh sandbox failures" "$(grep -E 'FAIL|rror' "$REPORT" || echo "exited with status $status before any check failed")"
  else
    annotate error "ssh sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
exec > >(tee -a "$REPORT") 2>&1

check() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    ok    %s\n' "$label"; else printf '    FAIL  %s\n' "$label"; FAILED=1; fi; }
refute() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    FAIL  %s\n' "$label"; FAILED=1; else printf '    ok    %s\n' "$label"; fi; }
lignite() { "$LIGNITE" --root "$R" "$@"; }
# Sets system.sshKeys from "name|keyfile-or-literal" arguments, for the current user.
set_keys() {
  python3 -I - "$R/etc/lignite/config.json" "$ME" "$@" <<'PY'
import json, os, sys
path, user, entries = sys.argv[1], sys.argv[2], sys.argv[3:]
cfg = json.load(open(path))
keys = []
for entry in entries:
    name, value = entry.split("|", 1)
    if os.path.exists(value):
        kind, blob = open(value).read().split()[:2]
        value = f"{kind} {blob}"
    keys.append({"name": name, "user": user, "key": value})
cfg["system"]["sshKeys"] = keys
json.dump(cfg, open(path, "w"))
PY
}
login() {  # login <private key>: runs a command on the test server with that key and no other
  ssh -i "$1" -p "$PORT" -o IdentitiesOnly=yes -o IdentityAgent=none -o BatchMode=yes -o PreferredAuthentications=publickey \
      -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=8 -F /dev/null \
      "$ME@127.0.0.1" 'echo lignite-ssh-ok' 2>/dev/null | grep -qx lignite-ssh-ok
}

echo "== keys and a configuration"
for k in laptop other host; do ssh-keygen -q -t ed25519 -N "" -C "$k@test" -f "$WORK/$k"; done
ssh-keygen -q -t rsa -b 3072 -N "" -C "old@test" -f "$WORK/rsa"
lignite --dry-run init --wan eth0 --lan eth1 >/dev/null || { echo "    FAIL  lignite init"; exit 1; }
set_keys "Work laptop|$WORK/laptop.pub" "Old RSA key|$WORK/rsa.pub"
check "the configuration with two keys is valid" lignite check
# Applied with a default that makes new files private, as a hardened service
# would: the server reads keys as the account logging in, so the directory and
# file must be readable by it regardless.
check "apply writes the files" sh -c "umask 077 && '$LIGNITE' --root '$R' --dry-run apply --yes"
check "one key file, named after the account" test "$(ls "$KEYS")" = "$ME"
check "it holds both keys and nothing else" test "$(grep -vc '^#' "$KEYS/$ME")" = 2
check "every line starts with a key type" sh -c "! grep -v '^#' '$KEYS/$ME' | grep -vqE '^(ssh-ed25519|ssh-rsa) [A-Za-z0-9+/=]+ [A-Za-z0-9 ]+\$'"
check "the file is not writable by anyone but its owner" test "$(stat -c %a "$KEYS/$ME")" = 644
check "the directory can be entered by the account logging in, and changed only by its owner" test "$(stat -c %a "$KEYS")" = 755
# The scratch directory is private to whoever runs the test; the account logging in must be able to reach its key file.
chmod 755 "$WORK" "$R" "$R/etc" "$R/etc/ssh" 2>/dev/null
# Kept for the diagnostics printed when a login fails.
ln -s "$KEYS/$ME" "$WORK/keyfile-as-first-applied"; namei -l "$KEYS/$ME" >"$WORK/path-as-first-applied" 2>&1 || true
check "the server setting adds Lignite's directory to the usual files" grep -qx "AuthorizedKeysFile .ssh/authorized_keys .ssh/authorized_keys2 /etc/ssh/lignite-authorized-keys/%u" "$R/etc/ssh/sshd_config.d/10-lignite.conf"

echo "== a real SSH server reading only what Lignite generated"
# The server's configuration is Lignite's own settings file, line for line,
# followed by what a test server needs. The server takes the first value it
# reads for a setting, so Lignite's lines decide wherever they say anything.
# Only Lignite's key directory is kept (moved into the scratch root), so a
# login can succeed through Lignite's file and nothing else.
PENALTIES=""
server_config() {
  {
    if [ -f "$R/etc/ssh/sshd_config.d/10-lignite.conf" ]; then
      grep -v '^#' "$R/etc/ssh/sshd_config.d/10-lignite.conf" \
        | sed -E "s#^AuthorizedKeysFile .* /etc/ssh/lignite-authorized-keys/#AuthorizedKeysFile $KEYS/#"
    fi
    cat <<CONF
Port $PORT
ListenAddress 127.0.0.1
HostKey $WORK/host
PidFile $WORK/sshd.pid
UsePAM no
PubkeyAuthentication yes
PermitRootLogin yes
StrictModes yes
LogLevel DEBUG
AuthorizedKeysFile none
$PENALTIES
CONF
  } >"$WORK/sshd_config"
}
start_server() {  # (re)starts the test server on the current configuration
  [ -n "$SERVER" ] && { kill "$SERVER" 2>/dev/null; wait "$SERVER" 2>/dev/null; }
  server_config
  "$SSHD" -D -e -f "$WORK/sshd_config" >>"$WORK/sshd.log" 2>&1 & SERVER=$!
  for _ in $(seq 40); do ssh-keyscan -p "$PORT" 127.0.0.1 >/dev/null 2>&1 && return 0; sleep 0.25; done
  return 1
}
offered() {  # the ways of logging in the server offers this account, e.g. "publickey,password"
  ssh -v -p "$PORT" -o PreferredAuthentications=none -o PubkeyAuthentication=no -o BatchMode=yes -o IdentityAgent=none \
      -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=8 -F /dev/null "$ME@127.0.0.1" true 2>&1 \
    | tr -d '\r' | sed -n 's/.*Authentications that can continue: //p' | head -n1   # ssh ends its log lines with a carriage return
}
offers() { offered | tr ',' '\n' | grep -qx "$1"; }   # offers <method>
set_passwords() {  # set_passwords true|false
  python3 -I -c 'import json, sys
cfg = json.load(open(sys.argv[1])); cfg["system"]["sshPasswordLogin"] = sys.argv[2] == "true"; json.dump(cfg, open(sys.argv[1], "w"))' "$R/etc/lignite/config.json" "$1"
}
server_config
# Newer servers shut out an address for a while after failed logins. This test
# fails logins on purpose, so that is switched off where the server knows the option.
"$SSHD" -t -f "$WORK/sshd_config" -o PerSourcePenalties=no 2>/dev/null && PENALTIES="PerSourcePenalties no"
server_config
check "the server accepts its configuration" "$SSHD" -t -f "$WORK/sshd_config"
check "and will read keys from Lignite's directory" sh -c "'$SSHD' -T -f '$WORK/sshd_config' 2>/dev/null | grep -qix 'authorizedkeysfile $KEYS/%u'"
check "the server starts" start_server

echo "== logging in"
check "the key added in the configuration logs in" login "$WORK/laptop"
check "so does the RSA key" login "$WORK/rsa"
refute "a key that was not added does not" login "$WORK/other"

echo "== password logins"
check "by default the server offers passwords as well as keys" offers password
set_passwords false
refute "switching passwords off raises no warning while a key is listed" sh -c "'$LIGNITE' --root '$R' check 2>&1 | grep -q 'nobody will be able to log in'"
check "apply with passwords off" lignite --dry-run apply --yes
check "the settings file now says so, for both ways a password can be typed" sh -c "grep -qx 'PasswordAuthentication no' '$R/etc/ssh/sshd_config.d/10-lignite.conf' && grep -qx 'KbdInteractiveAuthentication no' '$R/etc/ssh/sshd_config.d/10-lignite.conf'"
check "the server restarts on it" start_server
check "the server says passwords are off" sh -c "'$SSHD' -T -f '$WORK/sshd_config' 2>/dev/null | grep -qix 'passwordauthentication no'"
check "it still offers keys" offers publickey
refute "and no longer offers passwords" offers password
refute "nor the other way of typing one" offers keyboard-interactive
check "a key still logs in" login "$WORK/laptop"
set_passwords true
check "apply with passwords allowed again" lignite --dry-run apply --yes
refute "the settings file no longer mentions passwords" grep -q "PasswordAuthentication" "$R/etc/ssh/sshd_config.d/10-lignite.conf"
check "the server restarts on it" start_server
check "and offers passwords again" offers password

echo "== a pasted line that is more than a key"
set_keys "Work laptop|$WORK/laptop.pub" "Sneaky|command=\"touch $WORK/pwned\" $(cut -d' ' -f1,2 "$WORK/other.pub")"
refute "options in front of a key are refused by the configuration check" lignite check
refute "and the configuration is not applied" lignite --dry-run apply --yes
refute "nothing about it reached the key file" grep -q "command=" "$KEYS/$ME"
refute "and the key behind it still cannot log in" login "$WORK/other"
refute "nor run its command" test -e "$WORK/pwned"
set_keys "Work laptop|$WORK/laptop.pub" "Private by mistake|$(head -n1 "$WORK/other")"
refute "a private key pasted by mistake is refused" lignite check
check "and the check says what it is" sh -c "'$LIGNITE' --root '$R' check 2>&1 | grep -q 'That is a private key'"

echo "== removing a key"
set_keys "Old RSA key|$WORK/rsa.pub"
check "apply with the laptop's key removed" lignite --dry-run apply --yes
refute "the removed key stops working at the next login, with no reload" login "$WORK/laptop"
check "the key that is still listed keeps working" login "$WORK/rsa"
set_keys
check "apply with no keys left" lignite --dry-run apply --yes
refute "the key file is gone" test -e "$KEYS/$ME"
refute "and so is the server setting" test -e "$R/etc/ssh/sshd_config.d/10-lignite.conf"
refute "nothing logs in any more" login "$WORK/rsa"

echo "== passwords off with no key listed"
set_passwords false
check "the configuration check warns that nobody could log in over SSH" sh -c "'$LIGNITE' --root '$R' check 2>&1 | grep -q 'nobody will be able to log in over SSH'"
check "it is allowed all the same: a key may live in a home directory" lignite --dry-run apply --yes
check "the settings file holds the two password lines and nothing else" test "$(grep -vc '^#' "$R/etc/ssh/sshd_config.d/10-lignite.conf")" = 2
set_passwords true
check "apply with passwords allowed again" lignite --dry-run apply --yes
refute "with nothing left to say, the settings file is gone" test -e "$R/etc/ssh/sshd_config.d/10-lignite.conf"

echo
if [ "$FAILED" -eq 0 ]; then
  echo "ssh sandbox: all checks passed"
else
  echo "ssh sandbox: FAILURES above"
  echo "--- what the server said about keys and accounts:"
  grep -iE "authorized|refus|not allowed|could not|denied|bad owner|locked|trying public key|matching|userauth|fail" "$WORK/sshd.log" | grep -v "ssh-keyscan" | sed -E 's/^debug[0-9]: //' | awk '!seen[$0]++' | head -30
  echo "--- who is logging in, and the path to the key file:"
  id "$ME" 2>&1; echo "running as $(id -un), umask $(umask)"
  namei -l "$WORK/keyfile-as-first-applied" 2>/dev/null || true
  cat "$WORK/path-as-first-applied" 2>/dev/null
fi
sleep 0.2
exit "$FAILED"
