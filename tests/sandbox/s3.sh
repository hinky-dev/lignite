#!/usr/bin/env bash
# End-to-end test for S3-backed shares.
#
# Lets Lignite generate everything for an S3 share (the mount unit, the rclone
# configuration with a stored key, the Samba share), then runs the unit's own
# mount command with the real rclone against a local S3 stand-in and uses the
# mounted folder the way a file-sharing client would: save, rename, change in
# place, delete. It checks that the files really arrive in the bucket, that
# `lignite status` reports the share, and that the access key stays out of the
# configuration.
#
#   tests/sandbox/s3.sh [path/to/lignite]
#
# Needs rclone, fuse3, python3 and an S3 stand-in: `moto_server` on the PATH, or
# its path in S3_STANDIN (pip install 'moto[server]'). FUSE mounts with
# --allow-other need root. Exits 77 when the machine cannot run it (or 1 with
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
skip() { echo "skipped: $1"; annotate error "s3 sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

STANDIN="${S3_STANDIN:-$(command -v moto_server || true)}"
for tool in rclone fusermount3 python3 mountpoint; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done
[ -n "$STANDIN" ] && [ -x "$STANDIN" ] || skip "no S3 stand-in (moto_server) found"
[ -e /dev/fuse ] || skip "/dev/fuse is missing"
[ "$(id -u)" -eq 0 ] || skip "must run as root to mount with --allow-other"

WORK="$(mktemp -d)"; R="$WORK/root"; REPORT="$WORK/report.txt"
PORT=5557; ENDPOINT="http://127.0.0.1:$PORT"
KEY_ID="AKIAIOSFODNN7EXAMPLE"; SECRET="wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
PIDS=(); FAILED=0; MNT=""
cleanup() {
  local status=$?
  [ -n "$MNT" ] && fusermount3 -u -z "$MNT" 2>/dev/null
  kill "${PIDS[@]}" 2>/dev/null
  if [ -s "$REPORT" ]; then
    annotate notice "s3 sandbox results" "$(cat "$REPORT")"
    [ "$status" -ne 0 ] && annotate error "s3 sandbox failures" "$(grep -E 'FAIL|rror' "$REPORT" || echo "exited with status $status before any check failed")"
  else
    annotate error "s3 sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
exec > >(tee -a "$REPORT") 2>&1

check() {  # check <label> <command...>: passes when the command succeeds
  local label="$1"; shift
  if "$@" >/dev/null 2>&1; then printf '    ok    %s\n' "$label"; else printf '    FAIL  %s\n' "$label"; FAILED=1; fi
}
refute() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    FAIL  %s\n' "$label"; FAILED=1; else printf '    ok    %s\n' "$label"; fi; }
wait_for() {  # wait_for <seconds> <command...>
  local n="$1"; shift
  for _ in $(seq "$((n * 2))"); do "$@" >/dev/null 2>&1 && return 0; sleep 0.5; done; return 1
}

echo "== stand-in S3 and a bucket"
"$STANDIN" -H 127.0.0.1 -p "$PORT" >"$WORK/standin.log" 2>&1 & PIDS+=("$!")
wait_for 30 python3 -c "import urllib.request; urllib.request.urlopen('$ENDPOINT')" || { echo "    FAIL  the S3 stand-in did not start"; cat "$WORK/standin.log"; exit 1; }
# A separate rclone configuration, used only by this script to look at the
# bucket directly, behind the mount's back.
cat >"$WORK/direct.conf" <<CONF
[direct]
type = s3
provider = Other
env_auth = false
access_key_id = $KEY_ID
secret_access_key = $SECRET
region = us-east-1
endpoint = $ENDPOINT
CONF
direct() { rclone --config "$WORK/direct.conf" --retries 1 --low-level-retries 1 "$@"; }
check "bucket created" direct mkdir direct:my-team-files

echo "== lignite generates the share"
"$LIGNITE" --root "$R" --dry-run init --wan eth0 --lan eth1 >/dev/null
python3 - "$R/etc/lignite/config.json" <<'PY'
import json, sys
path = sys.argv[1]
c = json.load(open(path))
c["samba"] = {"enabled": True, "workgroup": "WORKGROUP", "networks": ["LAN"], "discovery": True, "shares": [
    {"name": "team", "comment": "Shared files", "users": ["alice"],
     "s3": {"bucket": "my-team-files", "prefix": "shared/office", "region": "us-east-1",
            "endpoint": "https://s3.test.invalid", "cacheGb": 1, "uploadDelaySecs": 2}},
    {"name": "media", "path": "/srv/media"}]}
json.dump(c, open(path, "w"))
PY
check "configuration is valid" "$LIGNITE" --root "$R" check
printf '%s\n%s\n' "$KEY_ID" "$SECRET" | "$LIGNITE" --root "$R" --dry-run s3-key set team --stdin >/dev/null
check "apply writes the files" "$LIGNITE" --root "$R" --dry-run apply --yes
UNIT="$R/etc/systemd/system/lignite-s3-team.service"; CONF="$R/etc/lignite/rclone.conf"
check "mount unit exists" test -f "$UNIT"
check "no unit for the local share" test ! -e "$R/etc/systemd/system/lignite-s3-media.service"
check "rclone config is root-only" test "$(stat -c %a "$CONF")" = 600
check "stored key is root-only" test "$(stat -c %a "$R/etc/lignite/secrets/s3/team.json")" = 600
check "rclone config holds the key" grep -q "secret_access_key = $SECRET" "$CONF"
refute "key is not in the configuration" grep -rq "$SECRET" "$R/etc/lignite/config.json" "$R/var/lib/lignite/generations"
refute "key is not in the unit or samba config" grep -q "$SECRET" "$UNIT" "$R/etc/samba/smb.conf"
check "samba refuses the share when unmounted" grep -q "root preexec = /usr/bin/mountpoint -q /srv/lignite/s3/team" "$R/etc/samba/smb.conf"
if command -v testparm >/dev/null; then check "samba accepts its configuration" testparm -s "$R/etc/samba/smb.conf"; fi

echo "== the unit's own mount command, with the real rclone"
# Same command and flags as on a router; only the paths are moved under the
# scratch root and the endpoint points at the stand-in.
sed -i "s#^endpoint = .*#endpoint = $ENDPOINT#" "$CONF"
MNT="$R/srv/lignite/s3/team"; CACHE="$R/var/cache/lignite/s3/team"
mkdir -p "$MNT" "$CACHE"
CMD="$(sed -n 's/^ExecStart=//p' "$UNIT" | sed "s#/srv/lignite/s3/#$R/srv/lignite/s3/#g; s#/etc/lignite/rclone.conf#$CONF#g; s#/var/cache/lignite/s3/#$R/var/cache/lignite/s3/#g")"
echo "    $CMD" | sed "s#$R##g"
# shellcheck disable=SC2086
$CMD >"$WORK/mount.log" 2>&1 & PIDS+=("$!")
wait_for 30 mountpoint -q "$MNT" || { echo "    FAIL  the bucket did not mount"; sed 's/^/      /' "$WORK/mount.log"; exit 1; }
echo "    ok    bucket mounted"
check "lignite status reports it connected" sh -c "'$LIGNITE' --root '$R' status | grep -q 'S3 share team.*  connected, '"

echo "== used like a network folder"
echo "first draft" >"$MNT/~temp.docx"
mkdir -p "$MNT/reports"
mv "$MNT/~temp.docx" "$MNT/reports/report.docx"          # save-then-rename, as office programs do
head -c 3000000 /dev/urandom >"$WORK/big.bin"; cp "$WORK/big.bin" "$MNT/big.bin"
printf 'PATCHED' | dd of="$MNT/big.bin" bs=1 seek=1500000 conv=notrunc status=none   # change in place
printf 'PATCHED' | dd of="$WORK/big.bin" bs=1 seek=1500000 conv=notrunc status=none
arrived() { direct lsf -R direct:my-team-files/shared/office | grep -qx "$1"; }
check "renamed file reaches the bucket" wait_for 60 arrived reports/report.docx
check "large file reaches the bucket" wait_for 60 arrived big.bin
refute "the temporary name is not left behind" arrived '~temp.docx'
check "content is intact" sh -c "[ \"\$(rclone --config '$WORK/direct.conf' cat direct:my-team-files/shared/office/reports/report.docx)\" = 'first draft' ]"
same_big() { direct cat direct:my-team-files/shared/office/big.bin | cmp -s - "$WORK/big.bin"; }
check "in-place change is uploaded" wait_for 60 same_big
refute "nothing is written outside the share's folder" sh -c "rclone --config '$WORK/direct.conf' lsf direct:my-team-files | grep -v '^shared/\$' | grep -q ."
check "nothing left waiting to upload" wait_for 30 sh -c "'$LIGNITE' --root '$R' status | grep -q 'S3 share team.*  connected, 0 waiting'"
rm "$MNT/big.bin"
gone() { ! arrived big.bin; }
check "deleting removes it from the bucket" wait_for 30 gone
# A file put in the bucket by someone else shows up in the folder.
echo "from elsewhere" | direct rcat direct:my-team-files/shared/office/inbox.txt
check "files added to the bucket appear" wait_for 60 test -f "$MNT/inbox.txt"

echo "== disconnecting"
fusermount3 -u "$MNT"; sleep 1
refute "samba's mount check fails once unmounted" mountpoint -q "$MNT"
MNT=""

echo
if [ "$FAILED" -eq 0 ]; then echo "s3 sandbox: all checks passed"; else echo "s3 sandbox: FAILURES above"; echo "--- mount log:"; tail -20 "$WORK/mount.log"; fi
sleep 0.2
exit "$FAILED"
