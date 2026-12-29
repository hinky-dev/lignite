#!/usr/bin/env bash
# End-to-end test for attached drives.
#
# Makes drives out of files (loop devices): a plain ext4 one, a LUKS2 one, a
# FAT one, a blank one, one with a filesystem Lignite does not mount, and two
# that form a software RAID 1 array encrypted with LUKS. Then it has Lignite
# list, unlock, mount and unmount them for real, and checks that
#   - each is described as what it is, and the machine's own disk is left out;
#   - a wrong passphrase, a destination outside /mnt, /media and /srv, a
#     folder with files in it, and a drive with nothing mountable on it are
#     all refused, and a refused encrypted drive is left locked;
#   - a mount made from inside a service confined like the Lignite service
#     (its own view of the file system) is there for the rest of the machine;
#   - drives are mounted so that nothing on them can run as a program;
#   - the passphrase is written nowhere, the destination is remembered, and
#     the next mount needs no destination;
#   - a drive in use is not unmounted, and unmounting locks an encrypted one;
#   - a drive held by a service Lignite runs from it (file sharing) is let go
#     by stopping that service for the moment of the unmount, and the service
#     is running again afterwards;
#   - a RAID array that is not running is said to be, and can be started;
#   - a drive that came unmounted without being asked is told apart from one
#     unmounted on purpose, which is what the console's reminder goes by.
#
#   tests/sandbox/drives.sh [path/to/lignite]
#
# Needs root, systemd, losetup, cryptsetup, mdadm, mkfs.ext4, mkfs.vfat and
# python3. Everything it makes is under one scratch directory in /srv and is
# removed afterwards. Exits 77 when the machine cannot run it (or 1 with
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
skip() { echo "skipped: $1"; annotate error "drives sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

PATH="$PATH:/usr/sbin:/sbin"
[ "$(id -u)" -eq 0 ] || skip "it needs root: loop devices, encryption and mounting are the kernel's"
[ -d /run/systemd/system ] || skip "systemd is not running this machine"
for tool in losetup cryptsetup mdadm mkfs.ext4 mkfs.vfat mkfs.bfs lsblk findmnt systemd-mount systemd-run udevadm python3; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done
modprobe -qa loop dm-crypt raid1 2>/dev/null

# Not under /tmp or /home: the confined service below sees neither.
mkdir -p /srv
WORK="$(mktemp -d /srv/lignite-drives.XXXXXX)"; R="$WORK/root"; REPORT="$WORK/report.txt"; FAILED=0; HOLDER=""
mkdir -p "$R" "$WORK/files"
install -m 0755 "$LIGNITE" "$WORK/lignite"; LIGNITE="$WORK/lignite"
# Awkward on purpose, and different every run.
PASS="$(head -c 9 /dev/urandom | base64) it's \"quoted\" \$1 #\\ é"
LOOPS=()

cleanup() {
  local status=$?
  [ -n "$HOLDER" ] && kill "$HOLDER" 2>/dev/null
  [ -n "${STAND_IN:-}" ] && { systemctl stop smbd.service 2>/dev/null; rm -f /run/systemd/system/smbd.service; systemctl daemon-reload; }
  exec 9<&- 2>/dev/null
  for at in $(findmnt -rn -o TARGET | grep -F "$R/" | sort -r); do systemd-mount --quiet --umount "$at" 2>/dev/null || umount -l "$at" 2>/dev/null; done
  for m in /dev/mapper/lignite-* /dev/mapper/lgt-setup-*; do [ -e "$m" ] && cryptsetup close "$(basename "$m")" 2>/dev/null; done
  for md in /dev/md/lignitetest* ; do [ -e "$md" ] && mdadm --stop "$md" >/dev/null 2>&1; done
  [ -n "${MD:-}" ] && [ -e "$MD" ] && mdadm --stop "$MD" >/dev/null 2>&1
  for l in "${LOOPS[@]}"; do losetup -d "$l" 2>/dev/null; done
  if [ -s "$REPORT" ]; then
    annotate notice "drives sandbox results" "$(sed "s/$(printf '%s' "$PASS" | sed 's/[][\\.*^$/]/\\&/g')/(hidden)/g" "$REPORT")"
    [ "$status" -ne 0 ] && annotate error "drives sandbox failures" "$(grep -E 'FAIL|rror' "$REPORT" || echo "exited with status $status before any check failed")"
    # The results above are long; what explains a failure gets room of its own.
    [ "$status" -ne 0 ] && annotate error "drives sandbox details" "$(sed -n '/FAILURES above/,$p' "$REPORT" | sed "s/$(printf '%s' "$PASS" | sed 's/[][\\.*^$/]/\\&/g')/(hidden)/g" | head -c 3000)"
  else
    annotate error "drives sandbox" "no results were produced (exit status $status)"
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
exec > >(tee -a "$REPORT") 2>&1

check() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    ok    %s\n' "$label"; else printf '    FAIL  %s\n' "$label"; FAILED=1; fi; }
refute() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    FAIL  %s\n' "$label"; FAILED=1; else printf '    ok    %s\n' "$label"; fi; }
lignite() { "$LIGNITE" --root "$R" drives --loops "$@"; }
# The same, from inside a service confined the way the Lignite service is.
confined() { systemd-run --quiet --wait --pipe --collect -p NoNewPrivileges=true -p ProtectHome=true -p PrivateTmp=true "$LIGNITE" --root "$R" drives --loops "$@"; }
# vol <device> <python expression over the volume, `v`>
vol() { lignite list --json 2>/dev/null | python3 -I -c 'import json,sys
v=next((v for v in json.load(sys.stdin) if v["device"]==sys.argv[1]),None)
sys.exit(0 if v is not None and eval(sys.argv[2]) else 1)' "$1" "$2"; }
# says <text> <command…>: the command fails and explains itself with <text>
says() { local text="$1"; shift; local out; out="$("$@" 2>&1)" && return 1; printf '%s' "$out" | grep -qF -- "$text"; }
options() { findmnt -n -o OPTIONS "$R$1"; }
has_option() { options "$1" | tr ',' '\n' | grep -qx "$2"; }
# image <name> <size>: a file attached as a drive; prints the drive's name
image() { truncate -s "$2" "$WORK/$1.img" && losetup --find --show "$WORK/$1.img"; }
unlocked() { ls /dev/mapper/lignite-* >/dev/null 2>&1; }

echo "== making the drives"
printf 'a photograph\n' > "$WORK/files/photo.txt"
printf '#!/bin/sh\necho ran\n' > "$WORK/files/hello.sh"; chmod 0755 "$WORK/files/hello.sh"

PLAIN="$(image plain 96M)"; LOOPS+=("$PLAIN")
mkfs.ext4 -q -L "Holiday Photos" -d "$WORK/files" "$PLAIN"

LUKS="$(image luks 96M)"; LOOPS+=("$LUKS")
printf '%s' "$PASS" | cryptsetup luksFormat --batch-mode --type luks2 --pbkdf pbkdf2 --pbkdf-force-iterations 1000 --label "Tax Papers" --key-file - "$LUKS"
printf '%s' "$PASS" | cryptsetup open --key-file - "$LUKS" lgt-setup-a && mkfs.ext4 -q -L vault -d "$WORK/files" /dev/mapper/lgt-setup-a; cryptsetup close lgt-setup-a
LUKS_UUID="$(cryptsetup luksUUID "$LUKS")"

FAT="$(image fat 64M)"; LOOPS+=("$FAT")
mkfs.vfat -n FATSTICK "$FAT" >/dev/null

BLANK="$(image blank 32M)"; LOOPS+=("$BLANK")
OTHER="$(image other 32M)"; LOOPS+=("$OTHER")
mkfs.bfs "$OTHER" >/dev/null 2>&1

HALF_A="$(image half-a 96M)"; HALF_B="$(image half-b 96M)"; LOOPS+=("$HALF_A" "$HALF_B")
mdadm --create /dev/md/lignitetest --run --quiet --level=1 --raid-devices=2 --metadata=1.2 --assume-clean "$HALF_A" "$HALF_B" </dev/null >"$WORK/mdadm.txt" 2>&1
udevadm settle --timeout=10
MD="$(readlink -f /dev/md/lignitetest 2>/dev/null)"
[ -b "${MD:-}" ] || { echo "the test array could not be made:"; cat "$WORK/mdadm.txt"; MD=""; }
if [ -n "$MD" ]; then
  printf '%s' "$PASS" | cryptsetup luksFormat --batch-mode --type luks2 --pbkdf pbkdf2 --pbkdf-force-iterations 1000 --key-file - "$MD"
  printf '%s' "$PASS" | cryptsetup open --key-file - "$MD" lgt-setup-b && mkfs.ext4 -q -L archive -d "$WORK/files" /dev/mapper/lgt-setup-b; cryptsetup close lgt-setup-b
fi
udevadm trigger --settle "${LOOPS[@]}" ${MD:+"$MD"} 2>/dev/null; udevadm settle --timeout=10
check "the drives to test with were made" test -n "$PLAIN" -a -n "$LUKS" -a -n "$FAT" -a -n "$BLANK" -a -n "$OTHER" -a -n "$MD" -a -n "$LUKS_UUID"

echo "== what is attached"
lignite list > "$WORK/list.txt" 2>&1
check "a plain drive is ready, named by its label" vol "$PLAIN" 'v["state"]=="ready" and v["filesystem"]=="ext4" and v["name"]=="Holiday Photos" and not v["encrypted"] and v["suggested"]=="/mnt/holiday-photos"'
check "an encrypted drive is locked, and its filesystem is not known yet" vol "$LUKS" 'v["state"]=="locked" and v["encrypted"] and not v["unlocked"] and v["encryption"]=="LUKS2" and v["filesystem"] is None and v["name"]=="Tax Papers"'
check "a FAT drive is ready" vol "$FAT" 'v["state"]=="ready" and v["filesystem"]=="vfat"'
check "a drive with nothing on it is said to be blank" vol "$BLANK" 'v["state"]=="blank"'
check "a filesystem Lignite does not mount is named" vol "$OTHER" 'v["state"]=="unsupported" and "bfs" in v["note"]'
check "two drives in a RAID 1 array are one encrypted volume" vol "$MD" 'v["state"]=="locked" and v["raid"]=="raid1" and len(v["disks"])==2 and v["encrypted"]'
refute "the halves of the array are not listed by themselves" vol "$HALF_A" 'True'
check "the machine's own disk is not listed" sh -c "'$LIGNITE' --root '$R' drives --loops list --json | python3 -I -c 'import json,sys; sys.exit(1 if any(v[\"mountpoint\"] in (\"/\", \"/boot\", \"/boot/efi\") for v in json.load(sys.stdin)) else 0)'"
check "disk images are only taken when asked for" sh -c "! '$LIGNITE' --root '$R' drives list --json | grep -qF '\"$PLAIN\"'"
check "the list reads well without JSON" grep -qE "^$PLAIN .*not encrypted .*ext4 .*not mounted" "$WORK/list.txt"

echo "== what is refused"
mkdir -p "$R/mnt/full"; touch "$R/mnt/full/kept.txt"
check "a destination outside /mnt, /media and /srv" says "under /mnt, /media or /srv" lignite mount "$PLAIN" /home/photos
check "a destination that climbs out" says "letters, digits" lignite mount "$PLAIN" /mnt/../etc
check "a folder with files in it" says "would hide them" lignite mount "$PLAIN" /mnt/full
check "a drive with nothing on it" says "does not format" lignite mount "$BLANK" /mnt/blank
check "a filesystem Lignite does not mount" says "bfs" lignite mount "$OTHER" /mnt/other
check "a drive that is not there" says "No drive attached" lignite mount /dev/lignite-nothing /mnt/nothing
check "no destination, for a drive that has never been mounted" says "Say where" lignite mount "$PLAIN"
check "a wrong passphrase" says "does not unlock" sh -c "printf 'not the passphrase\n' | '$LIGNITE' --root '$R' drives --loops mount '$LUKS' /mnt/vault --stdin"
refute "after which the drive is still locked" unlocked
check "a right passphrase with a destination that is refused" says "under /mnt, /media or /srv" sh -c "printf '%s\n' \"\$1\" | '$LIGNITE' --root '$R' drives --loops mount '$LUKS' /etc/vault --stdin" -- "$PASS"
refute "after which the drive is still locked" unlocked
refute "nothing was mounted by any of that" sh -c "findmnt -rn -o TARGET | grep -qF '$R/'"

echo "== a plain drive"
lignite mount "$PLAIN" /mnt/photos > "$WORK/mount-plain.txt" 2>&1
check "it mounts where asked" sh -c "findmnt -n '$R/mnt/photos' && grep -q 'Mounted $PLAIN at /mnt/photos' '$WORK/mount-plain.txt'"
check "its files are there" grep -q "a photograph" "$R/mnt/photos/photo.txt"
check "nothing on it can gain privileges, act as a device, or run" sh -c "o=\$(findmnt -n -o OPTIONS '$R/mnt/photos' | tr ',' ' '); for want in rw nosuid nodev noexec; do echo \" \$o \" | grep -q \" \$want \" || exit 1; done"
refute "a program on it does not start" "$R/mnt/photos/hello.sh"
check "the list says where it is, and how much room is left" vol "$PLAIN" 'v["state"]=="mounted" and v["mountpoint"]=="/mnt/photos" and v["free"]>0 and not v["readOnly"]'
check "mounting it a second time is refused" says "already mounted at /mnt/photos" lignite mount "$PLAIN" /mnt/again
check "another drive cannot take its folder" says "already mounted at /mnt/photos" lignite mount "$FAT" /mnt/photos
check "the folder is remembered" vol "$PLAIN" 'v["remembered"]=={"path":"/mnt/photos","readOnly":False,"mounted":True}'
check "it unmounts" lignite unmount "$PLAIN"
refute "and is gone from the folder" findmnt -n "$R/mnt/photos"
check "unmounting on purpose is nothing to be reminded of" vol "$PLAIN" 'v["remembered"]=={"path":"/mnt/photos","readOnly":False,"mounted":False}'
check "the next mount needs no destination" sh -c "'$LIGNITE' --root '$R' drives --loops mount '$PLAIN' && findmnt -n '$R/mnt/photos'"
check "unmounting something not mounted is refused" says "not mounted" lignite unmount "$FAT"

echo "== an encrypted drive, from a confined service"
printf '%s\n' "$PASS" | confined mount "$LUKS" /mnt/vault --stdin > "$WORK/mount-luks.txt" 2>&1
check "the confined service reports the mount" grep -q "Mounted $LUKS at /mnt/vault" "$WORK/mount-luks.txt"
check "and the rest of the machine sees it" findmnt -n "$R/mnt/vault"
check "its files are there" grep -q "a photograph" "$R/mnt/vault/photo.txt"
check "it was unlocked under Lignite's name for it" test -b "/dev/mapper/lignite-$LUKS_UUID"
check "the list shows it unlocked, with what is inside" vol "$LUKS" 'v["state"]=="mounted" and v["unlocked"] and v["filesystem"]=="ext4" and v["name"]=="vault" and v["mountpoint"]=="/mnt/vault"'
check "it too keeps programs from running" sh -c "findmnt -n -o OPTIONS '$R/mnt/vault' | tr ',' '\n' | grep -qx noexec"
refute "the passphrase is written nowhere" grep -rqF -- "$PASS" "$R/var" "$R/etc" "$WORK/mount-luks.txt"
check "only the folder is remembered" sh -c "grep -q '\"$LUKS_UUID\"' '$R/var/lib/lignite/drives.json' && grep -q '/mnt/vault' '$R/var/lib/lignite/drives.json'"

echo "== a drive in use"
exec 9< "$R/mnt/vault/photo.txt"
check "is not unmounted, and Lignite says why" says "in use" lignite unmount "$LUKS"
check "it stays mounted and unlocked" sh -c "findmnt -n '$R/mnt/vault' && test -b '/dev/mapper/lignite-$LUKS_UUID'"
exec 9<&-
confined unmount "$LUKS" > "$WORK/unmount-luks.txt" 2>&1
check "once free, the confined service unmounts and locks it" grep -q "Unmounted and locked" "$WORK/unmount-luks.txt"
refute "the rest of the machine sees it gone" findmnt -n "$R/mnt/vault"
refute "and locked" test -e "/dev/mapper/lignite-$LUKS_UUID"
check "the list shows it locked, and where it went last" vol "$LUKS" 'v["state"]=="locked" and v["filesystem"] is None and v["remembered"]["path"]=="/mnt/vault"'
check "the next mount asks only for the passphrase" sh -c "printf '%s\n' \"\$1\" | '$LIGNITE' --root '$R' drives --loops mount '$LUKS' --stdin && findmnt -n '$R/mnt/vault'" -- "$PASS"
check "unmounting locks it again" sh -c "'$LIGNITE' --root '$R' drives --loops unmount '$LUKS' && ! test -e '/dev/mapper/lignite-$LUKS_UUID'"

echo "== a drive that a service Lignite runs has files open on"
if systemctl cat smbd.service >/dev/null 2>&1; then
  echo "    note  this machine has a file sharing service of its own; this part is left out so as not to touch it"
else
  # A configuration with a share on the drive, and a stand-in for the file
  # sharing service that sits in the drive's folder, as the real one does
  # while someone is connected.
  "$LIGNITE" --root "$R" init --wan lgt-wan0 --lan lgt-lan0 >/dev/null 2>&1
  python3 -I - "$R/etc/lignite/config.json" <<'PY'
import json, sys
c = json.load(open(sys.argv[1]))
c["samba"] = {"enabled": True, "workgroup": "HOME", "networks": ["LAN"], "discovery": False,
              "shares": [{"name": "vault", "path": "/mnt/vault/shared", "comment": "", "readOnly": False, "guest": True, "users": []}]}
json.dump(c, open(sys.argv[1], "w"))
PY
  printf '%s\n' "$PASS" | "$LIGNITE" --root "$R" drives --loops mount "$LUKS" --stdin >/dev/null 2>&1
  mkdir -p /run/systemd/system
  printf '[Unit]\nDescription=Stand-in for file sharing (Lignite drives test)\n[Service]\nWorkingDirectory=-%s\nExecStart=/bin/sleep 600\n' "$R/mnt/vault" > /run/systemd/system/smbd.service
  STAND_IN=1
  systemctl daemon-reload; systemctl start smbd.service
  check "a service is running from the drive" sh -c "systemctl is-active --quiet smbd.service && findmnt -n '$R/mnt/vault'"
  check "Lignite names it as serving a share on the drive" sh -c "'$LIGNITE' --root '$R' drives --loops list --json >/dev/null && '$LIGNITE' --root '$R' services | grep -q 'File sharing .*running .*smbd.service'"
  "$LIGNITE" --root "$R" drives --loops unmount "$LUKS" > "$WORK/unmount-held.txt" 2>&1
  check "the drive is unmounted all the same, and Lignite says what it stopped to do so" grep -q "File sharing had files open on it and was stopped for a moment" "$WORK/unmount-held.txt"
  refute "the drive is gone" findmnt -n "$R/mnt/vault"
  refute "and locked" test -e "/dev/mapper/lignite-$LUKS_UUID"
  check "and the service is running again" systemctl is-active --quiet smbd.service
  check "restarting it by name works, and nothing else can be named" sh -c "'$LIGNITE' --root '$R' services --restart smbd 2>&1 | grep -q 'File sharing was restarted' && ! '$LIGNITE' --root '$R' services --restart cron >/dev/null 2>&1"
  systemctl stop smbd.service; rm -f /run/systemd/system/smbd.service; systemctl daemon-reload; STAND_IN=
  [ -s "$WORK/unmount-held.txt" ] && [ "$FAILED" = 1 ] && sed 's/^/            /' "$WORK/unmount-held.txt"
fi

echo "== a FAT drive, read-only"
check "it mounts read-only when asked" lignite mount "$FAT" /media/stick --read-only
check "so that nothing on it can be changed" sh -c "findmnt -n -o OPTIONS '$R/media/stick' | tr ',' '\n' | grep -qx ro && ! touch '$R/media/stick/new' 2>/dev/null"
check "every account on the router may read it, and nothing on it runs" sh -c "[ \"\$(stat -c %a '$R/media/stick')\" = 777 ] && findmnt -n -o OPTIONS '$R/media/stick' | tr ',' '\n' | grep -qx noexec"
check "the list says it is read-only" vol "$FAT" 'v["state"]=="mounted" and v["readOnly"]'
check "it unmounts" lignite unmount "$FAT"
check "and read-only is remembered with the folder" vol "$FAT" 'v["remembered"]=={"path":"/media/stick","readOnly":True,"mounted":False}'

echo "== a RAID 1 array, encrypted"
printf '%s\n' "$PASS" | confined mount "$MD" /srv/archive --stdin > "$WORK/mount-md.txt" 2>&1
check "it unlocks and mounts as one drive" sh -c "findmnt -n '$R/srv/archive' && grep -q 'a photograph' '$R/srv/archive/photo.txt'"
check "the list shows it mounted, on both drives" vol "$MD" 'v["state"]=="mounted" and v["raid"]=="raid1" and len(v["disks"])==2 and v["name"]=="archive"'
check "it unmounts and locks" sh -c "'$LIGNITE' --root '$R' drives --loops unmount '$MD' && ! findmnt -n '$R/srv/archive' && ! ls /dev/mapper/lignite-* 2>/dev/null"
mdadm --stop "$MD" >/dev/null 2>&1; udevadm settle --timeout=10
check "with the array stopped, each drive says it is part of one" sh -c "'$LIGNITE' --root '$R' drives --loops list --json | python3 -I -c 'import json,sys; vs={v[\"device\"]: v for v in json.load(sys.stdin)}; sys.exit(0 if all(vs.get(d, {}).get(\"state\")==\"stopped\" for d in sys.argv[1:]) else 1)' '$HALF_A' '$HALF_B'"
check "mounting half an array is refused" says "RAID array that is not running" lignite mount "$HALF_A" /mnt/half
lignite start-arrays > "$WORK/arrays.txt" 2>&1
check "starting arrays brings it back" sh -c "'$LIGNITE' --root '$R' drives --loops list --json | python3 -I -c 'import json,sys; sys.exit(0 if any(v[\"raid\"]==\"raid1\" and v[\"state\"]==\"locked\" and len(v[\"disks\"])==2 for v in json.load(sys.stdin)) else 1)'"
MD="$(lignite list --json | python3 -I -c 'import json,sys; print(next((v["device"] for v in json.load(sys.stdin) if v["raid"]=="raid1"), ""))')"
check "and it mounts where it went before, with only the passphrase" sh -c "printf '%s\n' \"\$1\" | '$LIGNITE' --root '$R' drives --loops mount '$MD' --stdin && findmnt -n '$R/srv/archive'" -- "$PASS"
check "then unmounts and locks" lignite unmount "$MD"

echo "== a drive that comes unmounted without anyone asking"
check "the plain drive is still mounted, untouched by the rest" grep -q "a photograph" "$R/mnt/photos/photo.txt"
# What a restart or unplugging does: the mount goes, and Lignite was not asked.
umount "$R/mnt/photos"
check "is still expected to be mounted, which is what the console's reminder goes by" vol "$PLAIN" 'v["state"]=="ready" and v["remembered"]=={"path":"/mnt/photos","readOnly":False,"mounted":True}'
check "being told to leave it unmounted stops that" lignite leave "$PLAIN"
check "and keeps the folder for next time" vol "$PLAIN" 'v["state"]=="ready" and v["remembered"]=={"path":"/mnt/photos","readOnly":False,"mounted":False}'
# Straight away: the system may not have caught up with the mount having gone.
lignite mount "$PLAIN" > "$WORK/mount-again.txt" 2>&1
check "it mounts there again, and is expected again" sh -c "grep -q 'Mounted $PLAIN at /mnt/photos' '$WORK/mount-again.txt' && findmnt -n '$R/mnt/photos'"
check "which the list shows" vol "$PLAIN" 'v["state"]=="mounted" and v["remembered"]["mounted"]'

echo "== afterwards"
check "it unmounts" lignite unmount "$PLAIN"
refute "nothing is left mounted" sh -c "findmnt -rn -o TARGET | grep -qF '$R/'"
refute "nothing is left unlocked" unlocked
refute "the passphrase is in nothing Lignite wrote or said" grep -rqF -- "$PASS" "$R" "$WORK"/*.txt
check "the folder with files in it was never touched" test -f "$R/mnt/full/kept.txt"

echo
if [ "$FAILED" -eq 0 ]; then
  echo "drives sandbox: all checks passed"
else
  echo "drives sandbox: FAILURES above"
  echo "--- what Lignite lists:"; lignite list 2>&1
  echo "--- what the system lists:"; lsblk -o NAME,TYPE,SIZE,FSTYPE,FSVER,LABEL,MOUNTPOINTS "${LOOPS[@]}" 2>&1
  for f in mount-again list mount-plain mount-luks unmount-luks mount-md arrays mdadm; do echo "--- $f:"; cat "$WORK/$f.txt" 2>/dev/null; done
  echo "--- mounted under the scratch root:"; findmnt -rn -o TARGET,SOURCE,FSTYPE,OPTIONS | grep -F "$R/"
  echo "--- unlocked:"; ls /dev/mapper 2>&1
  echo "--- remembered:"; cat "$R/var/lib/lignite/drives.json" 2>/dev/null
  echo "--- the system's log:"; journalctl --no-pager -q -o cat -n 40 --since=-10min 2>/dev/null | grep -iE "mount|crypt|md[0-9]|raid" | tail -n 25
fi
exit "$FAILED"
