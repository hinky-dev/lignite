#!/usr/bin/env bash
# End-to-end test for file shares that act as the owner of their folder.
#
# A drive from another computer carries that computer's owners. This makes a
# folder owned by numbers no account here has, closed to everyone else, and
# runs the real Samba server with the settings Lignite generates. It checks
# that
#   - without the setting, someone who signs in is refused the folder;
#   - with it, the same person reads everything and what they save belongs
#     to the folder's owner, by number, with nothing in the folder changed;
#   - signing in is still required, and a wrong password still refused;
#   - the router gets accounts that cannot log in for owner numbers it had
#     no name for;
#   - when another drive's folder takes the place (another owner), the share
#     follows after a refresh, as happens when a drive is mounted;
#   - while the folder is away the share keeps what it last saw, and a folder
#     owned by root is never acted as.
#
#   tests/sandbox/shares.sh [path/to/lignite]
#
# Needs root, smbd, smbclient, smbpasswd, testparm, ip and python3. It makes
# a few accounts (lgtshare, lignite-u5432x) and removes them again; the
# server runs in a network namespace of its own. Exits 77 when the machine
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
skip() { echo "skipped: $1"; annotate error "shares sandbox" "skipped: $1"; [ "${SANDBOX_REQUIRED:-0}" = 1 ] && exit 1; exit 77; }

PATH="$PATH:/usr/sbin:/sbin"
if [ "${SANDBOX_STAGE:-}" != "inside" ]; then
  [ "$(id -u)" -eq 0 ] || skip "it needs root: Samba changes who it acts as, and accounts are made"
  for tool in smbd smbclient smbpasswd pdbedit testparm smbcontrol useradd userdel groupadd getent ip python3 unshare setsid pkill; do command -v "$tool" >/dev/null || skip "$tool is not installed"; done
  # A network of its own, so the server's port is free whatever runs here.
  SANDBOX_STAGE=inside exec unshare -n bash "$0" "$LIGNITE"
fi

WORK="$(mktemp -d /srv/lignite-shares.XXXXXX 2>/dev/null || mktemp -d)"; chmod 755 "$WORK"
R="$WORK/root"; REPORT="$WORK/report.txt"; FAILED=0; SMBD=""
PERSON=lgtshare
# Someone Lignite makes from nothing, further down.
MADE=lgtmade
# Made up for this run.
SECRET="pw-$(head -c 9 /dev/urandom | base64 | tr -d '/+=')"
SECRET2="pw-$(head -c 9 /dev/urandom | base64 | tr -d '/+=')"
SECRET3="pw-$(head -c 9 /dev/urandom | base64 | tr -d '/+=')"
hide() { sed -e "s/$SECRET/(hidden)/g" -e "s/$SECRET2/(hidden)/g" -e "s/$SECRET3/(hidden)/g"; }
# Owner numbers no account here has: one drive's, then another's.
U1=54321; G1=54322; U2=54400; G2=54401
install -m 0755 "$LIGNITE" "$WORK/lignite"; LIGNITE="$WORK/lignite"

cleanup() {
  local status=$?
  # The report first: stopping the server is the one thing here that has
  # taken the script down with it.
  if [ -s "$REPORT" ]; then
    annotate notice "shares sandbox results" "$(hide < "$REPORT" | head -c 3500)"
    annotate notice "shares sandbox results, the people" "$(sed -n '/^== people/,$p' "$REPORT" | hide | head -c 3500)"
    [ "$status" -ne 0 ] && annotate error "shares sandbox failures" "$(grep -E 'FAIL|rror' "$REPORT" | hide || echo "exited with status $status before any check failed")"
    [ "$status" -ne 0 ] && annotate error "shares sandbox details" "$(sed -n '/FAILURES above/,$p' "$REPORT" | hide | head -c 3500)"
  else
    annotate error "shares sandbox" "no results were produced (exit status $status)"
  fi
  [ -n "$SMBD" ] && { kill "$SMBD" 2>/dev/null; pkill -s "$SMBD" 2>/dev/null; }
  for u in "$PERSON" "$MADE" "lignite-u$U1" "lignite-u$U2"; do getent passwd "$u" >/dev/null && userdel "$u" 2>/dev/null; done
  for g in "lignite-g$G1" "lignite-g$G2"; do getent group "$g" >/dev/null && groupdel "$g" 2>/dev/null; done
  rm -rf "$WORK"
  exit "$status"
}
trap cleanup EXIT
exec > >(tee -a "$REPORT") 2>&1

check() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    ok    %s\n' "$label"; else printf '    FAIL  %s\n' "$label"; FAILED=1; fi; }
refute() { local label="$1"; shift; if "$@" >/dev/null 2>&1; then printf '    FAIL  %s\n' "$label"; FAILED=1; else printf '    ok    %s\n' "$label"; fi; }
lignite() { "$LIGNITE" --root "$R" "$@"; }
# smb <share> <user%password, or empty for nobody> <smbclient commands>
smb() {
  local who=(-U "$2"); [ -n "$2" ] || who=(-N)
  ( cd "$WORK/scratch" && timeout 20 smbclient "//127.0.0.1/$1" "${who[@]}" -s "$CONF" -c "$3" )
}
owner_is() { [ "$(stat -c '%u:%g' "$1")" = "$2" ]; }
# says <python expression over the list of owners, `os`>
# signs_in <user%password>: the server takes the name and password. Its own service, which every
# account may connect to, is asked for nothing more than that.
signs_in() { ( cd "$WORK/scratch" && timeout 20 smbclient '//127.0.0.1/IPC$' -U "$1" -s "$CONF" -c 'quit' ) > "$WORK/signin.txt" 2>&1 && ! grep -q "NT_STATUS_LOGON_FAILURE\|NT_STATUS_ACCESS_DENIED" "$WORK/signin.txt"; }
# people <python expression over Lignite's list of people by name, `ps`>
people() { lignite smb-user list --json --smb-conf "$CONF" 2>/dev/null | python3 -I -c 'import json,sys
ps={p["name"]: p for p in json.load(sys.stdin)}
sys.exit(0 if eval(sys.argv[1]) else 1)' "$1"; }
says() { lignite share-owners --json 2>/dev/null | python3 -I -c 'import json,sys
os={o["share"]: o for o in json.load(sys.stdin)}
sys.exit(0 if eval(sys.argv[1]) else 1)' "$1"; }
reload() { smbcontrol -s "$CONF" smbd reload-config >/dev/null 2>&1; sleep 1; }

ip link set lo up
mkdir -p "$R" "$WORK/scratch" "$WORK/samba" "$WORK/log"

echo "== a drive from another computer"
# Two folders owned by a number nobody here has, closed to everyone else.
for d in backups plain; do
  mkdir -p "$R/mnt/drive/$d/inner"
  printf 'from the other computer\n' > "$R/mnt/drive/$d/inner/old.txt"
  chown -R "$U1:$G1" "$R/mnt/drive/$d"; chmod -R go-rwx "$R/mnt/drive/$d"
done
chmod 755 "$R" "$R/mnt" "$R/mnt/drive"
refute "no account here has the owner's number" getent passwd "$U1"
useradd --no-create-home --shell /usr/sbin/nologin "$PERSON"
check "the person who will sign in is someone else, and cannot open the folder themselves" sh -c "! setpriv --reuid '$PERSON' --regid '$PERSON' --init-groups ls '$R/mnt/drive/backups'"

cat > "$WORK/config.json" <<JSON
{"version":1,
 "networks":[
  {"name":"WAN","kind":"wan","interface":"wan0"},
  {"name":"LAN","kind":"lan","interface":"lan0","address":"192.168.10.1/24","management":true,"ping":true}],
 "rules":[],
 "samba":{"enabled":true,"workgroup":"WORKGROUP","networks":["LAN"],"discovery":false,"shares":[
  {"name":"backups","path":"/mnt/drive/backups","users":["$PERSON"],"asOwner":true},
  {"name":"plain","path":"/mnt/drive/plain","users":["$PERSON"]}]}}
JSON

echo "== what Lignite sets up"
lignite --dry-run apply --yes "$WORK/config.json" > "$WORK/apply.txt" 2>&1
check "the configuration is accepted" grep -q "is active" "$WORK/apply.txt"
check "only the share that asks reads who it acts as from a file of its own" sh -c "[ \"\$(grep -c 'include = /var/lib/lignite/samba/owner-' '$R/etc/samba/smb.conf')\" = 1 ] && grep -q 'include = /var/lib/lignite/samba/owner-backups.conf' '$R/etc/samba/smb.conf'"
sed -i 's/"asOwner":true/"asOwner":true,"guest":true/' "$WORK/config.json"
check "together with access without a password it is refused" sh -c "! '$LIGNITE' --root '$R' check '$WORK/config.json' > '$WORK/check.txt' 2>&1 && grep -q \"would have the owner's rights\" '$WORK/check.txt'"
sed -i 's/,"guest":true//' "$WORK/config.json"

lignite share-owners --refresh > "$WORK/refresh.txt" 2>&1
check "the owner's number gets an account" sh -c "getent passwd $U1 | grep -q '^lignite-u$U1:'"
check "which cannot log in" sh -c "getent passwd $U1 | grep -Eq ':(/usr)?/sbin/nologin\$'"
check "and the group's number a group" sh -c "getent group $G1 | grep -q '^lignite-g$G1:'"
check "the share's file names them" sh -c "grep -qx 'force user = lignite-u$U1' '$R/var/lib/lignite/samba/owner-backups.conf' && grep -qx 'force group = lignite-g$G1' '$R/var/lib/lignite/samba/owner-backups.conf'"
check "Lignite says who the share acts as" says "os['backups']['state']=='acting' and os['backups']['user']=='lignite-u$U1' and os['backups']['group']=='lignite-g$G1' and os['backups']['present'] and 'plain' not in os"

# The same settings with the files they name looked for under the scratch
# directory, and Samba's own state kept there too.
CONF="$WORK/smb.conf"
sed -e "s|/var/lib/lignite|$R/var/lib/lignite|g" -e "s|path = /mnt/|path = $R/mnt/|" -e "s|/var/log/samba|$WORK/log|" \
    -e "s|^\[global\]\$|[global]\n\tprivate dir = $WORK/samba\n\tstate directory = $WORK/samba\n\tlock directory = $WORK/samba\n\tcache directory = $WORK/samba\n\tpid directory = $WORK/samba\n\tncalrpc dir = $WORK/samba/ncalrpc\n\tpassdb backend = tdbsam:$WORK/samba/passdb.tdb|" \
    "$R/etc/samba/smb.conf" > "$CONF"
testparm -s "$CONF" > "$WORK/testparm.txt" 2>&1
check "Samba accepts the settings, and reads the owner from the share's file" sh -c "sed -n '/^\[backups\]/,/^\[plain\]/p' '$WORK/testparm.txt' | grep -q 'force user = lignite-u$U1'"
refute "the other share is given no owner" sh -c "sed -n '/^\[plain\]/,\$p' '$WORK/testparm.txt' | grep -q 'force user'"
# The person gets their password from Lignite, as the console's People page and `lignite smb-user` give it.
printf '%s\n' "$SECRET" | lignite smb-user add "$PERSON" --password-stdin --smb-conf "$CONF" > "$WORK/smbpasswd.txt" 2>&1
check "Lignite gives the person a password for the shares" people "ps['$PERSON']['state']=='ok' and not ps['$PERSON']['made']"
# In a session of its own, made here: when Samba stops it signals its whole
# process group, which would otherwise be this script. Told not to make one
# itself, which it cannot do once it leads a session.
setsid smbd --foreground --no-process-group -s "$CONF" -l "$WORK/log" > "$WORK/smbd.out" 2>&1 & SMBD=$!
for _ in $(seq 1 50); do timeout 1 bash -c 'exec 3<>/dev/tcp/127.0.0.1/445' 2>/dev/null && break; sleep 0.2; done
check "the file server is running" timeout 2 bash -c 'exec 3<>/dev/tcp/127.0.0.1/445'

echo "== without the setting"
refute "someone who signs in is refused a folder that is not theirs" smb plain "$PERSON%$SECRET" 'ls inner\*'

echo "== with the setting"
smb backups "$PERSON%$SECRET" 'ls; cd inner; get old.txt got.txt' > "$WORK/read.txt" 2>&1
check "the same person lists the folder" grep -q "inner" "$WORK/read.txt"
check "and reads a file in it" grep -q "from the other computer" "$WORK/scratch/got.txt"
printf 'saved over the network\n' > "$WORK/scratch/new.txt"
smb backups "$PERSON%$SECRET" 'cd inner; put new.txt new.txt; mkdir made' > "$WORK/write.txt" 2>&1
check "what they save is there" grep -q "saved over the network" "$R/mnt/drive/backups/inner/new.txt"
check "and belongs to the folder's owner, by number" owner_is "$R/mnt/drive/backups/inner/new.txt" "$U1:$G1"
check "a folder they make does too" owner_is "$R/mnt/drive/backups/inner/made" "$U1:$G1"
check "nothing that was there has changed hands" sh -c "[ \"\$(stat -c '%u:%g %a' '$R/mnt/drive/backups/inner/old.txt')\" = \"\$(stat -c '%u:%g %a' '$R/mnt/drive/plain/inner/old.txt')\" ] && [ \"\$(stat -c '%u:%g' '$R/mnt/drive/backups')\" = '$U1:$G1' ]"
refute "a wrong password is still refused" smb backups "$PERSON%not-$SECRET" 'ls'
refute "and so is nobody at all" smb backups "" 'ls'

echo "== another drive takes the folder's place"
chown -R "$U2:$G2" "$R/mnt/drive/backups"
lignite share-owners --refresh > "$WORK/refresh2.txt" 2>&1
check "the share's file follows the new owner" sh -c "grep -qx 'force user = lignite-u$U2' '$R/var/lib/lignite/samba/owner-backups.conf' && getent passwd $U2 | grep -q '^lignite-u$U2:'"
reload
printf 'after the swap\n' > "$WORK/scratch/swap.txt"
smb backups "$PERSON%$SECRET" 'cd inner; put swap.txt swap.txt' > "$WORK/write2.txt" 2>&1
check "and a new connection saves as that owner" owner_is "$R/mnt/drive/backups/inner/swap.txt" "$U2:$G2"

echo "== the drive goes away, and a folder that is root's"
mv "$R/mnt/drive/backups" "$R/mnt/drive/away"
lignite share-owners --refresh > /dev/null 2>&1
check "while the folder is away the share keeps what it last saw" sh -c "grep -qx 'force user = lignite-u$U2' '$R/var/lib/lignite/samba/owner-backups.conf'"
check "and says that is what it is" says "os['backups']['state']=='acting' and os['backups']['user']=='lignite-u$U2' and not os['backups']['present']"
mv "$R/mnt/drive/away" "$R/mnt/drive/backups"; chown 0:0 "$R/mnt/drive/backups"; chmod 755 "$R/mnt/drive/backups"
lignite share-owners --refresh > /dev/null 2>&1
refute "a folder owned by root is never acted as" grep -q "force" "$R/var/lib/lignite/samba/owner-backups.conf"
check "and Lignite says so" says "os['backups']['state']=='root' and os['backups']['user'] is None"
reload
smb backups "$PERSON%$SECRET" 'mkdir asroot' > "$WORK/write3.txt" 2>&1
refute "so the person who signs in cannot write there" test -d "$R/mnt/drive/backups/asroot"

echo "== people: made, given a new password and removed by Lignite"
check "the person from before signs in" signs_in "$PERSON%$SECRET"
refute "and not with a wrong password" signs_in "$PERSON%not-$SECRET"
refute "there is no account for the next person yet" getent passwd "$MADE"
printf '%s\n' "$SECRET2" | lignite smb-user add "$MADE" --password-stdin --smb-conf "$CONF" > "$WORK/made.txt" 2>&1
check "adding someone new makes their account" sh -c "getent passwd '$MADE' | grep -q ':Lignite file sharing:'"
check "which cannot log in to the router" sh -c "getent passwd '$MADE' | grep -Eq ':(/usr)?/sbin/nologin\$'"
check "Lignite lists them, and knows it made the account" people "ps['$MADE']['state']=='ok' and ps['$MADE']['made'] and len(ps)==2"
check "they sign in with the password given" signs_in "$MADE%$SECRET2"
refute "and with no other" signs_in "$MADE%$SECRET"
refute "a second person of the same name is refused" sh -c "printf '%s\n' '$SECRET2' | '$LIGNITE' --root '$R' smb-user add '$MADE' --password-stdin --smb-conf '$CONF'"
refute "so is a password that is too short" sh -c "printf 'short\n' | '$LIGNITE' --root '$R' smb-user add lgtother --password-stdin --smb-conf '$CONF'"
refute "and a name that is no account name" sh -c "printf '%s\n' '$SECRET2' | '$LIGNITE' --root '$R' smb-user add 'Not A Name' --password-stdin --smb-conf '$CONF'"
refute "an account the system uses cannot be made a person" sh -c "printf '%s\n' '$SECRET2' | '$LIGNITE' --root '$R' smb-user add daemon --password-stdin --smb-conf '$CONF'"
refute "none of that left an account behind" getent passwd lgtother
printf '%s\n' "$SECRET3" | lignite smb-user password "$MADE" --password-stdin --smb-conf "$CONF" > "$WORK/changed.txt" 2>&1
check "a new password works" signs_in "$MADE%$SECRET3"
refute "and the old one no longer does" signs_in "$MADE%$SECRET2"
check "Lignite's own file holds no password" sh -c "[ -s '$R/var/lib/lignite/people.json' ] && ! grep -q -e '$SECRET' -e '$SECRET2' -e '$SECRET3' '$R/var/lib/lignite/people.json'"
check "and only root can read it" sh -c "[ \"\$(stat -c '%a' '$R/var/lib/lignite/people.json')\" = 600 ]"
lignite smb-user remove "$MADE" --smb-conf "$CONF" > "$WORK/removed.txt" 2>&1
refute "someone who was removed cannot sign in" signs_in "$MADE%$SECRET3"
refute "the account made for them is gone" getent passwd "$MADE"
lignite smb-user remove "$PERSON" --smb-conf "$CONF" >> "$WORK/removed.txt" 2>&1
refute "the first person can no longer sign in either" signs_in "$PERSON%$SECRET"
check "but their account, which was there before, stays" getent passwd "$PERSON"
check "nobody is left on the list" people "len(ps)==0"

echo
if [ "$FAILED" -eq 0 ]; then
  echo "shares sandbox: all checks passed"
else
  echo "shares sandbox: FAILURES above"
  for f in apply refresh read write write2 write3 smbpasswd made changed removed signin; do echo "--- $f:"; tail -n 8 "$WORK/$f.txt" 2>/dev/null | hide; done
  echo "--- the share's file:"; cat "$R/var/lib/lignite/samba/owner-backups.conf" 2>/dev/null
  echo "--- the settings Samba read:"; sed -n '/^\[backups\]/,$p' "$WORK/testparm.txt" 2>/dev/null | head -n 24
  echo "--- the folders:"; ls -lnR "$R/mnt/drive" 2>/dev/null | head -n 30
  echo "--- the server said:"; tail -n 15 "$WORK/smbd.out" 2>/dev/null; tail -n 15 "$WORK"/log/log.smbd 2>/dev/null
fi
exit "$FAILED"
