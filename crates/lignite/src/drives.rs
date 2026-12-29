//! Drives attached to the router: what is on them, unlocking the encrypted
//! ones, and mounting them where file shares and the media server can use them.
//!
//! Nothing here formats or repairs anything. `lsblk` says what is attached,
//! `cryptsetup` unlocks LUKS, `mdadm` starts software RAID arrays, and
//! `systemd-mount` does the mounting. The last one matters: the Lignite
//! service has its own view of the file system (`ProtectHome`, `PrivateTmp`),
//! and a plain `mount` run from inside it would be seen by nothing else.
//! `systemd-mount` asks the system to do it, and ties the mount to the drive,
//! so pulling the drive out unmounts it.
//!
//! A passphrase is handed to `cryptsetup` on its standard input and kept
//! nowhere. The destination chosen for a drive is remembered, keyed by the
//! drive's own identifier, so the next mount only asks for the passphrase.

use crate::sys::Sys;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const MEMORY_PATH: &str = "/var/lib/lignite/drives.json";
/// Where drives may be mounted: strictly below one of these.
pub const ROOTS: [&str; 3] = ["/mnt", "/media", "/srv"];
/// Unlocked drives appear as `/dev/mapper/lignite-<LUKS identifier>`. Only
/// ones named like this are locked again by Lignite.
const MAPPER_PREFIX: &str = "lignite-";
const MAX_PASSPHRASE: usize = 512;
const COLUMNS: &str = "NAME,PATH,TYPE,SIZE,FSTYPE,FSVER,LABEL,UUID,MOUNTPOINTS,FSAVAIL,TRAN,VENDOR,MODEL,RM,HOTPLUG,RO";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Mounted,
    /// A filesystem Lignite can mount, not mounted.
    Ready,
    /// Encrypted, and not unlocked.
    Locked,
    /// Part of a software RAID array that is not running.
    Stopped,
    /// Something Lignite recognises and does not mount.
    Unsupported,
    /// Nothing recognisable on it.
    Blank,
}

/// A physical drive a volume sits on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Disk {
    pub name: String,
    pub model: String,
    pub size: u64,
    /// `usb`, `sata`, `nvme`, as the kernel reports it.
    pub transport: Option<String>,
    pub removable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Remembered {
    pub path: String,
    #[serde(default)]
    pub read_only: bool,
    /// It was mounted when Lignite last had to do with it. A drive like that
    /// which is attached and not mounted came unmounted by a restart or by
    /// being unplugged, not because someone asked: the console says so.
    /// Entries written before this was kept count as mounted.
    #[serde(default = "yes")]
    pub mounted: bool,
}

fn yes() -> bool {
    true
}

/// One thing that can be mounted: a partition, a whole drive, or a RAID array.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Volume {
    /// What to name when asking for it to be mounted or unmounted.
    pub device: String,
    /// Its label, or the kernel's name for it.
    pub name: String,
    pub size: u64,
    pub disks: Vec<Disk>,
    pub encrypted: bool,
    /// `LUKS1` or `LUKS2`.
    pub encryption: Option<String>,
    pub unlocked: bool,
    /// `raid1` and the like, when it is a software RAID array.
    pub raid: Option<String>,
    /// Unknown while an encrypted volume is locked.
    pub filesystem: Option<String>,
    pub label: Option<String>,
    pub uuid: Option<String>,
    pub mountpoint: Option<String>,
    pub read_only: bool,
    /// Free space in bytes, while mounted.
    pub free: Option<u64>,
    pub state: State,
    /// Why it cannot be mounted, when it cannot.
    pub note: Option<String>,
    /// Where it was mounted last time.
    pub remembered: Option<Remembered>,
    /// A destination to offer when nothing is remembered.
    pub suggested: String,
    /// The device that holds the filesystem: the unlocked device for an
    /// encrypted volume, otherwise the volume itself.
    #[serde(skip)]
    source: String,
    /// Every place it is mounted, as the system names them.
    #[serde(skip)]
    mountpoints: Vec<String>,
    /// It was unlocked by Lignite, so Lignite locks it again.
    #[serde(skip)]
    ours: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    /// No such drive is attached.
    NotFound(String),
    /// The request cannot be carried out as asked.
    Refused(String),
    /// A passphrase is needed, or the one given is wrong.
    Passphrase(String),
    /// It was tried, and the system said no.
    Failed(String),
}

impl Problem {
    /// The drive could not be unmounted because something has files open on it.
    pub fn in_use(&self) -> bool {
        matches!(self, Problem::Failed(m) if m.contains("in use"))
    }

    pub fn message(&self) -> &str {
        match self {
            Problem::NotFound(m) | Problem::Refused(m) | Problem::Passphrase(m) | Problem::Failed(m) => m,
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for Problem {}

pub struct MountRequest<'a> {
    pub device: &'a str,
    /// The remembered destination is used when absent.
    pub destination: Option<&'a str>,
    pub passphrase: Option<&'a str>,
    /// As remembered when absent.
    pub read_only: Option<bool>,
}

// ---- reading what lsblk says ---------------------------------------------------

fn text(node: &Value, key: &str) -> Option<String> {
    node.get(key)?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Sizes are numbers in current versions of lsblk and strings in older ones.
fn number(node: &Value, key: &str) -> Option<u64> {
    match node.get(key)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn flag(node: &Value, key: &str) -> bool {
    match node.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "1" || s == "true",
        Some(Value::Number(n)) => n.as_u64() == Some(1),
        _ => false,
    }
}

fn children(node: &Value) -> &[Value] {
    node.get("children").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn mounts(node: &Value) -> Vec<String> {
    let listed = node.get("mountpoints").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>());
    listed.unwrap_or_else(|| text(node, "mountpoint").into_iter().collect()).into_iter().filter(|m| !m.is_empty()).collect()
}

/// Mounted somewhere the router itself runs from. A drive with any such mount
/// is the router's own disk and is left out altogether.
fn system_mount(at: &str) -> bool {
    at == "/" || at == "[SWAP]" || ["/boot", "/usr", "/var", "/etc", "/home", "/opt", "/root"].iter().any(|d| at == *d || at.starts_with(&format!("{d}/")))
}

fn holds_system(node: &Value) -> bool {
    mounts(node).iter().any(|m| system_mount(m)) || children(node).iter().any(holds_system)
}

/// The filesystem type to mount as, for the ones Lignite mounts.
fn mount_type(filesystem: &str) -> Option<&'static str> {
    Some(match filesystem {
        "ext2" => "ext2",
        "ext3" => "ext3",
        "ext4" => "ext4",
        "xfs" => "xfs",
        "btrfs" => "btrfs",
        "f2fs" => "f2fs",
        "vfat" => "vfat",
        "exfat" => "exfat",
        // The kernel's own NTFS driver.
        "ntfs" => "ntfs3",
        _ => return None,
    })
}

/// Options every drive is mounted with. Nothing on an attached drive may run
/// as a program, gain privileges, or act as a device on the router. FAT, exFAT
/// and NTFS keep no Unix permissions, so their files are open to every account
/// on the router; who may reach them over the network is the file share's
/// decision.
pub fn mount_options(filesystem: &str, read_only: bool) -> String {
    let mut options = vec![if read_only { "ro" } else { "rw" }, "nosuid", "nodev", "noexec"];
    match filesystem {
        "vfat" => options.extend(["umask=0000", "utf8"]),
        "exfat" | "ntfs" => options.push("umask=0000"),
        _ => {}
    }
    options.join(",")
}

fn skeleton(node: &Value, raid: Option<&str>) -> Volume {
    let path = text(node, "path").unwrap_or_else(|| format!("/dev/{}", text(node, "name").unwrap_or_default()));
    // A LUKS2 header can carry a label, which names the drive while it is locked.
    let label = text(node, "label");
    Volume {
        name: label.clone().or_else(|| text(node, "name")).unwrap_or_else(|| path.clone()),
        source: path.clone(),
        device: path,
        size: number(node, "size").unwrap_or(0),
        disks: vec![],
        encrypted: false,
        encryption: None,
        unlocked: false,
        raid: raid.map(String::from),
        filesystem: None,
        label,
        uuid: text(node, "uuid"),
        mountpoint: None,
        read_only: flag(node, "ro"),
        free: None,
        state: State::Blank,
        note: None,
        remembered: None,
        suggested: String::new(),
        mountpoints: vec![],
        ours: false,
    }
}

/// Describes the filesystem on `node` in `v`. For an encrypted volume `node`
/// is the unlocked device and `v` the encrypted one.
fn fill(v: &mut Volume, node: &Value) {
    v.source = text(node, "path").unwrap_or_else(|| v.device.clone());
    v.filesystem = text(node, "fstype");
    if let Some(label) = text(node, "label") {
        v.name = label.clone();
        v.label = Some(label);
    }
    v.mountpoints = mounts(node);
    v.mountpoint = v.mountpoints.first().cloned();
    v.free = number(node, "fsavail").filter(|_| !v.mountpoints.is_empty());
    v.read_only |= flag(node, "ro");
    (v.state, v.note) = match (&v.filesystem, v.mountpoints.is_empty()) {
        (_, false) => (State::Mounted, None),
        (Some(fs), true) if mount_type(fs).is_some() => (State::Ready, None),
        (Some(fs), true) => (State::Unsupported, Some(format!("It holds a {fs} filesystem, which Lignite does not mount."))),
        (None, true) => (State::Blank, Some("There is no filesystem on it. Lignite does not format drives.".into())),
    };
}

fn walk(node: &Value, raid: Option<&str>, out: &mut Vec<Volume>) {
    let kids = children(node);
    match text(node, "fstype").as_deref() {
        Some("crypto_LUKS") => {
            let mut v = skeleton(node, raid);
            v.encrypted = true;
            v.encryption = Some(format!("LUKS{}", text(node, "fsver").unwrap_or_default()));
            let Some(open) = kids.iter().find(|k| text(k, "type").as_deref() == Some("crypt")) else {
                v.state = State::Locked;
                return out.push(v);
            };
            v.unlocked = true;
            let layered = matches!(text(open, "fstype").as_deref(), Some("LVM2_member" | "linux_raid_member" | "crypto_LUKS"));
            if children(open).is_empty() && !layered {
                v.ours = text(open, "name").is_some_and(|n| n.starts_with(MAPPER_PREFIX));
                fill(&mut v, open);
                return out.push(v);
            }
            // Something layered inside, such as LVM: each piece is its own volume.
            let before = out.len();
            walk(open, raid, out);
            for inner in &mut out[before..] {
                inner.encrypted = true;
                inner.unlocked = true;
                inner.encryption = v.encryption.clone();
            }
            if out.len() == before {
                v.state = State::Unsupported;
                v.note = Some("It is unlocked, and what is inside is not a filesystem Lignite can mount.".into());
                out.push(v);
            }
        }
        Some("linux_raid_member") if kids.is_empty() => {
            let mut v = skeleton(node, Some("member"));
            v.state = State::Stopped;
            v.note = Some("It is part of a software RAID array that is not running.".into());
            out.push(v);
        }
        Some("linux_raid_member") => {
            for k in kids {
                walk(k, text(k, "type").as_deref(), out);
            }
        }
        Some("LVM2_member") if kids.is_empty() => {
            let mut v = skeleton(node, raid);
            v.state = State::Unsupported;
            v.note = Some("It holds LVM volumes that are not active. Lignite does not activate LVM.".into());
            out.push(v);
        }
        Some("swap") => {}
        Some(_) if kids.is_empty() => {
            let mut v = skeleton(node, raid);
            fill(&mut v, node);
            out.push(v);
        }
        // A partition table, active LVM, or anything else with pieces below it.
        _ => {
            for k in kids {
                walk(k, raid, out);
            }
        }
    }
}

fn disk(node: &Value) -> Disk {
    let vendor = text(node, "vendor").unwrap_or_default();
    let model = text(node, "model").unwrap_or_default();
    Disk {
        name: text(node, "name").unwrap_or_default(),
        // Many drives repeat the maker's name in the model.
        model: if model.to_lowercase().starts_with(&vendor.to_lowercase()) { model } else { format!("{vendor} {model}").trim().to_string() },
        size: number(node, "size").unwrap_or(0),
        transport: text(node, "tran"),
        removable: flag(node, "rm") || flag(node, "hotplug"),
    }
}

/// A folder name made from a label: `/mnt/<this>` is offered as the destination.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches(['-', '.']).to_string();
    if out.is_empty() { "drive".into() } else { out }
}

/// Turns `lsblk --json` into the volumes on every drive that is not the
/// router's own. `loops` also takes disk images attached as loop devices.
pub fn parse(lsblk: &str, loops: bool) -> Result<Vec<Volume>, String> {
    let doc: Value = serde_json::from_str(lsblk).map_err(|e| format!("lsblk gave something unreadable: {e}"))?;
    let mut out: Vec<Volume> = vec![];
    for top in doc.get("blockdevices").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        let kind = text(top, "type").unwrap_or_default();
        let name = text(top, "name").unwrap_or_default();
        let wanted = kind == "disk" || (loops && kind == "loop");
        if !wanted || name.starts_with("zram") || number(top, "size").unwrap_or(0) == 0 || holds_system(top) {
            continue;
        }
        let on = disk(top);
        let mut found = vec![];
        walk(top, None, &mut found);
        if found.is_empty() {
            let mut v = skeleton(top, None);
            v.note = Some("There is no filesystem on it. Lignite does not format drives.".into());
            found.push(v);
        }
        for mut v in found {
            // A RAID array is found once under each of its drives.
            match out.iter_mut().find(|seen| seen.device == v.device) {
                Some(seen) => seen.disks.push(on.clone()),
                None => {
                    v.disks = vec![on.clone()];
                    v.suggested = format!("/mnt/{}", slug(&v.name));
                    out.push(v);
                }
            }
        }
    }
    Ok(out)
}

// ---- where drives may go ---------------------------------------------------------

/// Whether `path` is somewhere a drive may be mounted, going by the path alone.
pub fn valid_destination(path: &str) -> Result<(), String> {
    const HELP: &str = "Choose a folder under /mnt, /media or /srv, such as /mnt/archive.";
    let Some(root) = ROOTS.iter().find(|r| path.starts_with(&format!("{r}/"))) else {
        return Err(HELP.into());
    };
    let rest = &path[root.len() + 1..];
    if path.len() > 200 || rest.is_empty() {
        return Err(HELP.into());
    }
    for part in rest.split('/') {
        let plain = part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '));
        if part.is_empty() || part == "." || part == ".." || !plain || part.starts_with(' ') || part.ends_with(' ') {
            return Err(format!("Use letters, digits, spaces, dots, dashes and underscores in the folder's name, without a trailing slash. {HELP}"));
        }
    }
    if path == "/srv/lignite" || path.starts_with("/srv/lignite/") {
        return Err("/srv/lignite is where Lignite keeps its own mounts. Choose another folder.".into());
    }
    Ok(())
}

fn valid_passphrase(passphrase: &str) -> Result<(), Problem> {
    if passphrase.is_empty() {
        return Err(Problem::Passphrase("This drive is encrypted. Enter its passphrase.".into()));
    }
    if passphrase.len() > MAX_PASSPHRASE || passphrase.chars().any(|c| c == '\n' || c == '\r' || c == '\0') {
        return Err(Problem::Passphrase("That is not a passphrase a drive can have: it is too long or has a line break in it.".into()));
    }
    Ok(())
}

/// Checks a destination against what is on the router now. It may not exist
/// yet; it may not be in use as a mount point or have anything in it, because
/// mounting over files hides them.
fn check_destination(sys: &Sys, path: &str) -> Result<(), Problem> {
    valid_destination(path).map_err(Problem::Refused)?;
    let real = sys.path(path);
    if mounted_now().iter().any(|(at, _)| *at == real.to_string_lossy()) {
        return Err(Problem::Refused(format!("Something is already mounted at {path}. Unmount it first, or choose another folder.")));
    }
    match std::fs::read_dir(&real) {
        Ok(mut entries) => match entries.next() {
            Some(_) => Err(Problem::Refused(format!("{path} has files in it, and mounting a drive there would hide them. Choose an empty or new folder."))),
            None => Ok(()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) if real.exists() => Err(Problem::Refused(format!("{path} is not a folder. Choose another name."))),
        Err(e) => Err(Problem::Refused(format!("{path} cannot be used: {e}."))),
    }
}

/// `/proc/mounts` writes a space in a path as `\040`.
fn unescape(path: &str) -> String {
    path.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\")
}

/// Where things are mounted now, and with which options.
fn mount_table(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut fields = l.split(' ');
            Some((unescape(fields.nth(1)?), fields.nth(1)?.to_string()))
        })
        .collect()
}

fn mounted_now() -> Vec<(String, String)> {
    mount_table(&std::fs::read_to_string("/proc/self/mounts").unwrap_or_default())
}

// ---- what is remembered ----------------------------------------------------------

#[derive(Default, Serialize, Deserialize)]
struct Memory {
    #[serde(default)]
    destinations: BTreeMap<String, Remembered>,
}

fn memory(sys: &Sys) -> Memory {
    sys.read(MEMORY_PATH).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn remember(sys: &Sys, v: &Volume, path: &str, read_only: bool) {
    let Some(uuid) = &v.uuid else { return };
    let mut m = memory(sys);
    m.destinations.insert(uuid.clone(), Remembered { path: path.into(), read_only, mounted: true });
    save(sys, &m);
}

fn save(sys: &Sys, memory: &Memory) {
    let _ = sys.mkdir("/var/lib/lignite", 0o755);
    if let Ok(text) = serde_json::to_string_pretty(memory) {
        let _ = sys.write(MEMORY_PATH, &format!("{text}\n"), 0o644);
    }
}

/// Notes that a drive is unmounted on purpose, so nobody is reminded of it.
/// Where it goes stays remembered.
fn stop_expecting(sys: &Sys, v: &Volume) {
    let Some(uuid) = &v.uuid else { return };
    let mut m = memory(sys);
    if let Some(entry) = m.destinations.get_mut(uuid).filter(|e| e.mounted) {
        entry.mounted = false;
        save(sys, &m);
    }
}

// ---- doing it ----------------------------------------------------------------------

pub fn list(sys: &Sys, loops: bool) -> Result<Vec<Volume>, Problem> {
    if !sys.exec {
        return Ok(vec![]);
    }
    let out = sys.run("lsblk", &["--json", "--bytes", "--output", COLUMNS]);
    if !out.ok {
        return Err(Problem::Failed(format!("The router could not list its drives: {}", out.reason())));
    }
    let mut volumes = parse(&out.stdout, loops).map_err(Problem::Failed)?;
    let remembered = memory(sys).destinations;
    let root = sys.root.to_string_lossy().trim_end_matches('/').to_string();
    let table = mounted_now();
    for v in &mut volumes {
        v.remembered = v.uuid.as_ref().and_then(|u| remembered.get(u)).cloned();
        // A drive that can be written to may still be mounted read-only.
        v.read_only |= v.mountpoints.first().is_some_and(|at| table.iter().any(|(place, options)| place == at && options.split(',').any(|o| o == "ro")));
        // Under a scratch root, show the path as it was asked for.
        v.mountpoint = v.mountpoint.take().map(|m| match m.strip_prefix(&root) {
            Some(rest) if !root.is_empty() && rest.starts_with('/') => rest.to_string(),
            _ => m,
        });
    }
    Ok(volumes)
}

fn find(sys: &Sys, loops: bool, device: &str) -> Result<Volume, Problem> {
    list(sys, loops)?.into_iter().find(|v| v.device == device).ok_or_else(|| Problem::NotFound(format!("No drive attached to the router is called {device}. It may have been unplugged.")))
}

fn settle(sys: &Sys) {
    let _ = sys.run("udevadm", &["settle", "--timeout=10"]);
}

fn install(sys: &Sys, program: &str, package: &str) -> Result<(), Problem> {
    crate::apply::ensure_packages(sys, &crate::plugins::platform(sys), program, &[package]).map_err(|e| Problem::Failed(format!("{e:#}")))
}

/// The name systemd gives the mount at a folder.
fn unit_for(sys: &Sys, at: &str) -> Option<String> {
    let unit = sys.run("systemd-escape", &["--path", "--suffix=mount", at]);
    (unit.ok && !unit.skipped).then(|| unit.stdout.trim().to_string()).filter(|u| !u.is_empty())
}

/// What the system logged about a mount or unmount that did not happen: the
/// one line from `mount` or `umount`, which says why. None when there is no
/// such line to be found.
fn why(sys: &Sys, at: &str) -> Option<String> {
    let unit = unit_for(sys, at)?;
    let _ = sys.run("journalctl", &["--sync"]);
    let log = sys.run("journalctl", &["--no-pager", "--quiet", "--output=cat", "--lines=8", "--since=-2min", "--unit", &unit]);
    let line = log.stdout.lines().rev().find(|l| l.starts_with("mount: ") || l.starts_with("umount: "))?;
    Some(line.rsplit(": ").next().unwrap_or(line).trim_end_matches('.').to_string())
}

fn unlock(sys: &Sys, v: &Volume, passphrase: &str, read_only: bool) -> Result<String, Problem> {
    let uuid = v.uuid.as_deref().filter(|u| !u.is_empty() && u.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    let uuid = uuid.ok_or_else(|| Problem::Failed("The drive's encryption header has no identifier, so it cannot be unlocked from here.".into()))?;
    install(sys, "cryptsetup", "cryptsetup-bin")?;
    let name = format!("{MAPPER_PREFIX}{uuid}");
    // Left behind when a drive was pulled out while unlocked.
    if std::path::Path::new("/dev/mapper").join(&name).exists() {
        let _ = sys.run("cryptsetup", &["close", &name]);
    }
    let mut args = vec!["open", "--type", "luks", "--batch-mode", "--key-file", "-"];
    if read_only {
        args.push("--readonly");
    }
    args.extend([v.device.as_str(), name.as_str()]);
    let out = sys.run_input("cryptsetup", &args, Some(passphrase));
    if out.code == Some(2) {
        return Err(Problem::Passphrase("That passphrase does not unlock this drive.".into()));
    }
    if !out.ok {
        return Err(Problem::Failed(format!("The drive could not be unlocked: {}", out.reason())));
    }
    settle(sys);
    Ok(name)
}

fn lock(sys: &Sys, name: &str) -> Result<(), String> {
    let out = sys.run("cryptsetup", &["close", name]);
    if out.ok { Ok(()) } else { Err(out.reason()) }
}

/// Unlocks if needed, mounts, and remembers where. Whatever this call
/// unlocked is locked again when the mount does not happen.
pub fn mount(sys: &Sys, loops: bool, req: &MountRequest) -> Result<Volume, Problem> {
    let mut v = find(sys, loops, req.device)?;
    match v.state {
        State::Mounted => return Err(Problem::Refused(format!("It is already mounted at {}.", v.mountpoint.as_deref().unwrap_or("another folder")))),
        State::Stopped | State::Unsupported | State::Blank => return Err(Problem::Refused(v.note.clone().unwrap_or_else(|| "It cannot be mounted.".into()))),
        State::Ready | State::Locked => {}
    }
    let destination = req.destination.map(str::trim).filter(|d| !d.is_empty()).map(String::from).or_else(|| v.remembered.as_ref().map(|r| r.path.clone()));
    let destination = destination.ok_or_else(|| Problem::Refused("Say where to mount it, such as /mnt/archive.".into()))?;
    let read_only = req.read_only.unwrap_or(v.remembered.as_ref().is_some_and(|r| r.read_only)) || v.read_only;
    check_destination(sys, &destination)?;

    let mut opened = None;
    if v.state == State::Locked {
        let passphrase = req.passphrase.unwrap_or_default();
        valid_passphrase(passphrase)?;
        let name = unlock(sys, &v, passphrase, read_only)?;
        match find(sys, loops, req.device) {
            Ok(inside) if inside.state == State::Ready => v = inside,
            other => {
                let _ = lock(sys, &name);
                let what = other.ok().and_then(|o| o.note).unwrap_or_else(|| "What is inside could not be read.".into());
                return Err(Problem::Refused(format!("The passphrase is right, but the drive cannot be mounted. {what}")));
            }
        }
        opened = Some(name);
    }

    let filesystem = v.filesystem.clone().unwrap_or_default();
    let kind = mount_type(&filesystem).ok_or_else(|| Problem::Refused(format!("Lignite does not mount {filesystem} filesystems.")))?;
    let at = sys.path(&destination).to_string_lossy().into_owned();
    let options = mount_options(&filesystem, read_only);
    let attach = || sys.run("systemd-mount", &["--no-ask-password", "--quiet", "--collect", "--automount=no", "--fsck=no", "-t", kind, "-o", &options, &v.source, &at]);
    let there = || mounted_now().iter().any(|(place, _)| *place == at);
    let mut out = attach();
    if !(out.ok && there()) {
        // A mount there that went away behind systemd's back (an `umount`
        // typed on the router) can still be on systemd's books for a moment:
        // it then refuses a new one of the same name, or takes the old one
        // for it. Have it catch up, and ask once more.
        if let Some(unit) = unit_for(sys, &at) {
            let _ = sys.run("systemctl", &["stop", &unit]);
            let _ = sys.run("systemctl", &["reset-failed", &unit]);
        }
        if !there() {
            out = attach();
        }
    }
    if !(out.ok && there()) {
        let reason = if out.ok { "the system took it and nothing is mounted there".to_string() } else { why(sys, &at).unwrap_or_else(|| out.reason()) };
        if let Some(name) = opened {
            let _ = lock(sys, &name);
        }
        return Err(Problem::Failed(format!("The drive did not mount: {reason}.")));
    }
    remember(sys, &v, &destination, read_only);
    find(sys, loops, req.device)
}

/// Unmounts, and locks again what Lignite unlocked. Also locks a volume that
/// is unlocked and not mounted.
pub fn unmount(sys: &Sys, loops: bool, device: &str) -> Result<Volume, Problem> {
    let v = find(sys, loops, device)?;
    let lockable = v.unlocked && v.ours;
    if v.state != State::Mounted && !(v.state == State::Ready && lockable) {
        return Err(Problem::Refused("It is not mounted.".into()));
    }
    for at in &v.mountpoints {
        let out = sys.run("systemd-mount", &["--no-ask-password", "--quiet", "--umount", at]);
        if !out.ok {
            const HOLDERS: &str = "Something on the router has files open on it: a file share someone is connected to, or the media server. Close those and try again.";
            return Err(Problem::Failed(match why(sys, at) {
                Some(reason) if reason.contains("busy") => format!("It is in use, so it was left mounted. {HOLDERS}"),
                Some(reason) => format!("It could not be unmounted: {reason}."),
                None => format!("It could not be unmounted, most likely because it is in use. {HOLDERS}"),
            }));
        }
    }
    if lockable {
        let name = v.source.rsplit('/').next().unwrap_or_default().to_string();
        lock(sys, &name).map_err(|e| Problem::Failed(format!("It is unmounted, but could not be locked again: {e}.")))?;
        settle(sys);
    }
    stop_expecting(sys, &v);
    find(sys, loops, device)
}

/// Leaves a drive unmounted without a reminder: for one that a restart or
/// unplugging unmounted and that is not wanted mounted now.
pub fn leave(sys: &Sys, loops: bool, device: &str) -> Result<Volume, Problem> {
    let v = find(sys, loops, device)?;
    stop_expecting(sys, &v);
    find(sys, loops, device)
}

/// Starts software RAID arrays whose drives are attached and that are not
/// running. With `mdadm` installed this happens by itself when a drive is
/// plugged in, so the first use installs it.
pub fn start_arrays(sys: &Sys) -> Result<(), Problem> {
    install(sys, "mdadm", "mdadm")?;
    let out = sys.run("mdadm", &["--assemble", "--scan"]);
    settle(sys);
    // mdadm ends with 1 when some arrays were already running; what matters
    // is what is there afterwards, which the caller lists.
    if out.ok || out.code == Some(1) {
        Ok(())
    } else {
        Err(Problem::Failed(format!("The array did not start: {}", out.reason())))
    }
}

// ---- demo --------------------------------------------------------------------------

/// The invented drives of demo mode, and what has been done to them.
#[derive(Default)]
pub struct Demo {
    unlocked: bool,
    mounted: BTreeMap<String, String>,
    read_only: std::collections::BTreeSet<String>,
    remembered: BTreeMap<String, Remembered>,
}

const DEMO_ARRAY: &str = "/dev/md127";
const DEMO_ARRAY_UUID: &str = "5f0c2a4e-9b1d-4c7a-8e63-2d7f1a90b3c4";

impl Demo {
    /// The demo router has just restarted: its encrypted array was mounted
    /// before, and is attached and locked now.
    pub fn after_restart() -> Self {
        let mut demo = Self::default();
        demo.remembered.insert(DEMO_ARRAY_UUID.into(), Remembered { path: "/mnt/archive".into(), read_only: false, mounted: true });
        demo
    }

    fn lsblk(&self) -> String {
        let at = |device: &str| json!([self.mounted.get(device)]);
        let inside = if self.unlocked {
            json!([{ "name": format!("{MAPPER_PREFIX}{DEMO_ARRAY_UUID}"), "path": format!("/dev/mapper/{MAPPER_PREFIX}{DEMO_ARRAY_UUID}"), "type": "crypt", "size": 4000650887168u64, "fstype": "ext4", "label": "archive", "uuid": "0d1c7e52-3f6b-4a08-9c21-7b5e8d4f6a10", "mountpoints": at(DEMO_ARRAY), "fsavail": 1313477525504u64, "ro": self.read_only.contains(DEMO_ARRAY) }])
        } else {
            json!([])
        };
        let array = json!([{ "name": "md127", "path": DEMO_ARRAY, "type": "raid1", "size": 4000652984320u64, "fstype": "crypto_LUKS", "fsver": "2", "uuid": DEMO_ARRAY_UUID, "mountpoints": [null], "children": inside }]);
        let member = |name: &str| json!({ "name": name, "path": format!("/dev/{name}"), "type": "disk", "size": 4000787030016u64, "fstype": "linux_raid_member", "tran": "usb", "vendor": "WDC", "model": "WD40EFAX-68JH4N1", "hotplug": true, "children": array });
        json!({ "blockdevices": [
            { "name": "nvme0n1", "path": "/dev/nvme0n1", "type": "disk", "size": 256060514304u64, "tran": "nvme", "model": "Router system disk", "children": [{ "name": "nvme0n1p2", "path": "/dev/nvme0n1p2", "type": "part", "fstype": "ext4", "mountpoints": ["/"] }] },
            member("sdb"),
            member("sdc"),
            { "name": "sdd", "path": "/dev/sdd", "type": "disk", "size": 1000204886016u64, "tran": "usb", "vendor": "Samsung", "model": "Portable SSD T7", "rm": false, "hotplug": true, "children": [
                { "name": "sdd1", "path": "/dev/sdd1", "type": "part", "size": 1000203091968u64, "fstype": "exfat", "label": "Films", "uuid": "64A1-9C3E", "mountpoints": at("/dev/sdd1"), "fsavail": 402125979648u64, "ro": self.read_only.contains("/dev/sdd1") }
            ] },
            { "name": "sde", "path": "/dev/sde", "type": "disk", "size": 62008590336u64, "tran": "usb", "vendor": "Kingston", "model": "DataTraveler 3.0", "rm": true, "hotplug": true }
        ] })
        .to_string()
    }

    pub fn list(&self) -> Vec<Volume> {
        let mut volumes = parse(&self.lsblk(), false).unwrap_or_default();
        for v in &mut volumes {
            v.remembered = v.uuid.as_ref().and_then(|u| self.remembered.get(u)).cloned();
        }
        volumes
    }

    fn find(&self, device: &str) -> Result<Volume, Problem> {
        self.list().into_iter().find(|v| v.device == device).ok_or_else(|| Problem::NotFound(format!("No drive attached to the router is called {device}.")))
    }

    /// Any passphrase but the word `wrong` unlocks the demo's encrypted array.
    pub fn mount(&mut self, req: &MountRequest) -> Result<Volume, Problem> {
        let v = self.find(req.device)?;
        if !matches!(v.state, State::Ready | State::Locked) {
            return Err(Problem::Refused(v.note.unwrap_or_else(|| "It is already mounted.".into())));
        }
        let destination = req.destination.map(str::trim).filter(|d| !d.is_empty()).map(String::from).or_else(|| v.remembered.as_ref().map(|r| r.path.clone()));
        let destination = destination.ok_or_else(|| Problem::Refused("Say where to mount it, such as /mnt/archive.".into()))?;
        valid_destination(&destination).map_err(Problem::Refused)?;
        if self.mounted.values().any(|at| *at == destination) {
            return Err(Problem::Refused(format!("Something is already mounted at {destination}. Unmount it first, or choose another folder.")));
        }
        if v.state == State::Locked {
            let passphrase = req.passphrase.unwrap_or_default();
            valid_passphrase(passphrase)?;
            if passphrase == "wrong" {
                return Err(Problem::Passphrase("That passphrase does not unlock this drive.".into()));
            }
            self.unlocked = true;
        }
        let read_only = req.read_only.unwrap_or(v.remembered.as_ref().is_some_and(|r| r.read_only));
        self.mounted.insert(v.device.clone(), destination.clone());
        if read_only {
            self.read_only.insert(v.device.clone());
        }
        if let Some(uuid) = v.uuid {
            self.remembered.insert(uuid, Remembered { path: destination, read_only, mounted: true });
        }
        self.find(req.device)
    }

    pub fn unmount(&mut self, device: &str) -> Result<Volume, Problem> {
        let v = self.find(device)?;
        if v.state != State::Mounted && !(v.state == State::Ready && v.unlocked) {
            return Err(Problem::Refused("It is not mounted.".into()));
        }
        self.mounted.remove(device);
        self.read_only.remove(device);
        if device == DEMO_ARRAY {
            self.unlocked = false;
        }
        self.leave(device)
    }

    pub fn leave(&mut self, device: &str) -> Result<Volume, Problem> {
        let v = self.find(device)?;
        if let Some(entry) = v.uuid.as_ref().and_then(|u| self.remembered.get_mut(u)) {
            entry.mounted = false;
        }
        self.find(device)
    }

    /// What a restart of the router does to the demo's drives: everything
    /// comes unmounted and locked, and nobody asked for it.
    #[cfg(test)]
    fn restart(&mut self) {
        self.mounted.clear();
        self.read_only.clear();
        self.unlocked = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `lsblk --json --bytes` prints on a router with its own disk, a
    /// USB drive holding an EFI partition, an ext4 one and a locked LUKS one,
    /// an unlocked and mounted LUKS drive, and a card reader with no card.
    const SAMPLE: &str = r#"{ "blockdevices": [
      {"name":"sda","path":"/dev/sda","type":"disk","size":256060514304,"fstype":null,"mountpoints":[null],"tran":"sata","vendor":"ATA     ","model":"SAMSUNG MZ7LN256","rm":false,"hotplug":false,"ro":false,"children":[
        {"name":"sda1","path":"/dev/sda1","type":"part","size":536870912,"fstype":"vfat","uuid":"1A2B-3C4D","mountpoints":["/boot/efi"]},
        {"name":"sda2","path":"/dev/sda2","type":"part","size":254000000000,"fstype":"ext4","uuid":"aaaa","mountpoints":["/", "/tmp"]},
        {"name":"sda3","path":"/dev/sda3","type":"part","size":1000000000,"fstype":"swap","mountpoints":["[SWAP]"]}]},
      {"name":"sdb","path":"/dev/sdb","type":"disk","size":2000398934016,"fstype":null,"mountpoints":[null],"tran":"usb","vendor":"Seagate ","model":"Expansion HDD","rm":false,"hotplug":true,"ro":false,"children":[
        {"name":"sdb1","path":"/dev/sdb1","type":"part","size":16777216,"fstype":null,"mountpoints":[null]},
        {"name":"sdb2","path":"/dev/sdb2","type":"part","size":1000000000000,"fstype":"ext4","label":"Backups 2026","uuid":"b2b2","mountpoints":[null],"ro":false},
        {"name":"sdb3","path":"/dev/sdb3","type":"part","size":900000000000,"fstype":"crypto_LUKS","fsver":"2","label":"Tax Papers","uuid":"c3c3","mountpoints":[null]},
        {"name":"sdb4","path":"/dev/sdb4","type":"part","size":100000000000,"fstype":"zfs_member","uuid":"d4d4","mountpoints":[null]}]},
      {"name":"sdc","path":"/dev/sdc","type":"disk","size":"500107862016","fstype":"crypto_LUKS","fsver":"1","uuid":"e5e5","mountpoints":[null],"tran":"usb","vendor":"SanDisk","model":"SanDisk Extreme","rm":"1","hotplug":"1","ro":"0","children":[
        {"name":"lignite-e5e5","path":"/dev/mapper/lignite-e5e5","type":"crypt","size":"500091084800","fstype":"xfs","label":"vault","uuid":"f6f6","mountpoints":["/mnt/vault"],"fsavail":"123456789"}]},
      {"name":"sdd","path":"/dev/sdd","type":"disk","size":0,"fstype":null,"mountpoints":[null],"tran":"usb","model":"Card Reader","rm":true},
      {"name":"sr0","path":"/dev/sr0","type":"rom","size":1073741312,"fstype":"iso9660","mountpoints":[null]},
      {"name":"zram0","path":"/dev/zram0","type":"disk","size":8589934592,"fstype":"swap","mountpoints":["[SWAP]"]},
      {"name":"loop3","path":"/dev/loop3","type":"loop","size":67108864,"fstype":"ext4","uuid":"1001","mountpoints":[null]}
    ] }"#;

    fn by<'a>(volumes: &'a [Volume], device: &str) -> &'a Volume {
        volumes.iter().find(|v| v.device == device).unwrap_or_else(|| panic!("no {device} in {:?}", volumes.iter().map(|v| &v.device).collect::<Vec<_>>()))
    }

    #[test]
    fn lists_what_is_attached_and_leaves_the_router_s_own_disk_out() {
        let volumes = parse(SAMPLE, false).unwrap();
        // Not the system disk, the empty card reader, the DVD drive, compressed memory, or (unasked) a disk image.
        assert_eq!(volumes.iter().map(|v| v.device.as_str()).collect::<Vec<_>>(), ["/dev/sdb2", "/dev/sdb3", "/dev/sdb4", "/dev/sdc"]);

        let plain = by(&volumes, "/dev/sdb2");
        assert_eq!((plain.state, plain.encrypted, plain.filesystem.as_deref()), (State::Ready, false, Some("ext4")));
        assert_eq!((plain.name.as_str(), plain.suggested.as_str()), ("Backups 2026", "/mnt/backups-2026"));
        assert_eq!(plain.disks, [Disk { name: "sdb".into(), model: "Seagate Expansion HDD".into(), size: 2000398934016, transport: Some("usb".into()), removable: true }]);

        let locked = by(&volumes, "/dev/sdb3");
        assert_eq!((locked.state, locked.encrypted, locked.unlocked, locked.encryption.as_deref(), locked.filesystem.as_deref()), (State::Locked, true, false, Some("LUKS2"), None));
        // The label in a LUKS2 header names it while it is locked.
        assert_eq!((locked.uuid.as_deref(), locked.name.as_str(), locked.suggested.as_str()), (Some("c3c3"), "Tax Papers", "/mnt/tax-papers"));
        assert_eq!(plain.free, None);

        let odd = by(&volumes, "/dev/sdb4");
        assert_eq!(odd.state, State::Unsupported);
        assert!(odd.note.as_deref().unwrap().contains("zfs_member"));

        // An unlocked drive is one row: named by the encrypted device, described by what is inside.
        let open = by(&volumes, "/dev/sdc");
        assert_eq!((open.state, open.encrypted, open.unlocked, open.ours), (State::Mounted, true, true, true));
        assert_eq!((open.encryption.as_deref(), open.filesystem.as_deref(), open.name.as_str()), (Some("LUKS1"), Some("xfs"), "vault"));
        assert_eq!((open.mountpoint.as_deref(), open.free, open.source.as_str()), (Some("/mnt/vault"), Some(123456789), "/dev/mapper/lignite-e5e5"));
        // Remembered by the encrypted device's identifier, which is there before it is unlocked.
        assert_eq!(open.uuid.as_deref(), Some("e5e5"));
        // Older lsblk writes numbers and flags as strings; the maker's name is not said twice.
        assert_eq!(open.disks[0], Disk { name: "sdc".into(), model: "SanDisk Extreme".into(), size: 500107862016, transport: Some("usb".into()), removable: true });

        let images = parse(SAMPLE, true).unwrap();
        assert_eq!(by(&images, "/dev/loop3").state, State::Ready);
    }

    #[test]
    fn a_raid_array_is_one_volume_on_two_drives() {
        let array = |inside: &str| format!(r#"[{{"name":"md127","path":"/dev/md127","type":"raid1","size":4000652984320,"fstype":"crypto_LUKS","fsver":"2","uuid":"abcd-01","mountpoints":[null]{inside}}}]"#);
        let drives = |array: &str| {
            format!(
                r#"{{"blockdevices":[
                  {{"name":"sdb","path":"/dev/sdb","type":"disk","size":4000787030016,"fstype":"linux_raid_member","tran":"usb","model":"WD40EFAX","children":{array}}},
                  {{"name":"sdc","path":"/dev/sdc","type":"disk","size":4000787030016,"fstype":"linux_raid_member","tran":"usb","model":"WD40EFAX","children":{array}}}]}}"#
            )
        };
        let locked = parse(&drives(&array("")), false).unwrap();
        assert_eq!(locked.len(), 1);
        assert_eq!((locked[0].device.as_str(), locked[0].state, locked[0].raid.as_deref()), ("/dev/md127", State::Locked, Some("raid1")));
        assert_eq!(locked[0].disks.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["sdb", "sdc"]);

        let inside = r#","children":[{"name":"lignite-abcd-01","path":"/dev/mapper/lignite-abcd-01","type":"crypt","size":4000650887168,"fstype":"ext4","label":"archive","mountpoints":[null]}]"#;
        let open = parse(&drives(&array(inside)), false).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!((open[0].state, open[0].unlocked, open[0].filesystem.as_deref(), open[0].suggested.as_str()), (State::Ready, true, Some("ext4"), "/mnt/archive"));

        // The same two drives with the array not running: each says so.
        let stopped = parse(&drives("[]"), false).unwrap();
        assert_eq!(stopped.iter().map(|v| (v.device.as_str(), v.state)).collect::<Vec<_>>(), [("/dev/sdb", State::Stopped), ("/dev/sdc", State::Stopped)]);
    }

    #[test]
    fn says_what_cannot_be_mounted() {
        let one = |body: &str| parse(&format!(r#"{{"blockdevices":[{{"name":"sdb","path":"/dev/sdb","type":"disk","size":1000{body}}}]}}"#), false).unwrap();
        let blank = one("");
        assert_eq!((blank[0].device.as_str(), blank[0].state), ("/dev/sdb", State::Blank));
        assert!(blank[0].note.as_deref().unwrap().contains("does not format"));

        // LVM inside an unlocked LUKS partition: the logical volumes are the volumes, and are never locked from here.
        let lvm = one(r#","children":[{"name":"sdb1","path":"/dev/sdb1","type":"part","size":900,"fstype":"crypto_LUKS","fsver":"2","uuid":"aa","children":[
            {"name":"cr","path":"/dev/mapper/cr","type":"crypt","size":890,"fstype":"LVM2_member","children":[
              {"name":"vg-data","path":"/dev/mapper/vg-data","type":"lvm","size":800,"fstype":"ext4","label":"data","uuid":"bb","mountpoints":[null]}]}]}]"#);
        assert_eq!(lvm.len(), 1);
        assert_eq!((lvm[0].device.as_str(), lvm[0].state, lvm[0].encrypted, lvm[0].unlocked, lvm[0].ours), ("/dev/mapper/vg-data", State::Ready, true, true, false));

        let asleep = one(r#","fstype":"crypto_LUKS","fsver":"2","uuid":"aa","children":[{"name":"cr","path":"/dev/mapper/cr","type":"crypt","size":890,"fstype":"LVM2_member"}]"#);
        assert_eq!((asleep[0].device.as_str(), asleep[0].state, asleep[0].encrypted), ("/dev/mapper/cr", State::Unsupported, true));
        assert!(asleep[0].note.as_deref().unwrap().contains("LVM"));

        // A drive someone unlocked by hand is mountable, and is not Lignite's to lock.
        let by_hand = one(r#","fstype":"crypto_LUKS","fsver":"2","uuid":"aa","children":[{"name":"mine","path":"/dev/mapper/mine","type":"crypt","size":890,"fstype":"btrfs"}]"#);
        assert_eq!((by_hand[0].state, by_hand[0].ours), (State::Ready, false));

        assert!(parse("lsblk: not found", false).is_err());
        assert_eq!(parse("{}", false).unwrap().len(), 0);
    }

    #[test]
    fn a_drive_holding_part_of_the_system_is_left_alone() {
        for at in ["/", "/boot/efi", "/var/lib/docker", "/home", "[SWAP]"] {
            let text = format!(r#"{{"blockdevices":[{{"name":"sdb","path":"/dev/sdb","type":"disk","size":1000,"children":[
                {{"name":"sdb1","path":"/dev/sdb1","type":"part","size":500,"fstype":"ext4","mountpoints":[null]}},
                {{"name":"sdb2","path":"/dev/sdb2","type":"part","size":500,"fstype":"ext4","mountpoints":["{at}"]}}]}}]}}"#);
            assert!(parse(&text, false).unwrap().is_empty(), "{at}");
        }
        assert!(!system_mount("/mnt/archive") && !system_mount("/srv/films") && !system_mount("/varnish") && !system_mount("/media/usb"));
    }

    #[test]
    fn destinations_stay_where_drives_belong() {
        for good in ["/mnt/archive", "/media/usb/films", "/srv/shared drive", "/mnt/a.b_c-d/2026"] {
            assert_eq!(valid_destination(good), Ok(()), "{good}");
        }
        for bad in [
            "", "/", "/mnt", "/mnt/", "/srv", "mnt/archive", "/home/sam/drive", "/etc", "/mnt/../etc", "/mnt/./a", "/mnt//a", "/mnt/a/", "/mnt/a\nb", "/mnt/a'b", "/mnt/a;b", "/mnt/ a", "/mnt/a ", "/mnt/é",
            "/mntx/a", "/srv/lignite", "/srv/lignite/s3/photos", "/var/lib/lignite",
        ] {
            assert!(valid_destination(bad).is_err(), "{bad:?}");
        }
        assert!(valid_destination(&format!("/mnt/{}", "a".repeat(200))).is_err());
        assert!(valid_destination("/srv/lignite/s3").unwrap_err().contains("its own mounts"));
    }

    #[test]
    fn mounts_keep_programs_and_devices_out() {
        assert_eq!(mount_options("ext4", false), "rw,nosuid,nodev,noexec");
        assert_eq!(mount_options("xfs", true), "ro,nosuid,nodev,noexec");
        assert_eq!(mount_options("vfat", false), "rw,nosuid,nodev,noexec,umask=0000,utf8");
        assert_eq!(mount_options("exfat", false), "rw,nosuid,nodev,noexec,umask=0000");
        assert_eq!((mount_type("ntfs"), mount_type("ext4"), mount_type("zfs_member"), mount_type("swap")), (Some("ntfs3"), Some("ext4"), None, None));
    }

    #[test]
    fn reads_the_mount_table() {
        let table = mount_table("/dev/sda2 / ext4 rw,relatime 0 0\n/dev/mapper/lignite-ab /mnt/my\\040drive ext4 ro,nosuid,nodev,noexec,relatime 0 0\nbroken\n");
        assert_eq!(table, [("/".to_string(), "rw,relatime".to_string()), ("/mnt/my drive".to_string(), "ro,nosuid,nodev,noexec,relatime".to_string())]);
    }

    #[test]
    fn passphrases_are_checked_before_anything_is_tried() {
        assert!(matches!(valid_passphrase(""), Err(Problem::Passphrase(_))));
        assert!(matches!(valid_passphrase("two\nlines"), Err(Problem::Passphrase(_))));
        assert!(matches!(valid_passphrase(&"x".repeat(MAX_PASSPHRASE + 1)), Err(Problem::Passphrase(_))));
        assert_eq!(valid_passphrase("correct horse battery staple ' \" \\ é"), Ok(()));
    }

    #[test]
    fn remembers_where_a_drive_went() {
        let dir = std::env::temp_dir().join(format!("lignite-drives-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("mnt/full")).unwrap();
        std::fs::write(dir.join("mnt/full/file"), "x").unwrap();
        std::fs::write(dir.join("mnt/notes.txt"), "x").unwrap();
        std::fs::create_dir_all(dir.join("mnt/empty")).unwrap();
        let sys = Sys { root: dir.clone(), exec: false };

        assert_eq!(check_destination(&sys, "/mnt/new"), Ok(()));
        assert_eq!(check_destination(&sys, "/mnt/empty"), Ok(()));
        assert!(check_destination(&sys, "/mnt/full").unwrap_err().message().contains("would hide them"));
        assert!(check_destination(&sys, "/mnt/notes.txt").unwrap_err().message().contains("not a folder"));
        assert!(matches!(check_destination(&sys, "/etc/x"), Err(Problem::Refused(_))));

        let mut v = parse(SAMPLE, false).unwrap().remove(1);
        remember(&sys, &v, "/mnt/vault", true);
        assert_eq!(memory(&sys).destinations.get("c3c3"), Some(&Remembered { path: "/mnt/vault".into(), read_only: true, mounted: true }));
        // The passphrase is not what is remembered.
        assert_eq!(sys.read(MEMORY_PATH).unwrap().trim(), "{\n  \"destinations\": {\n    \"c3c3\": {\n      \"path\": \"/mnt/vault\",\n      \"readOnly\": true,\n      \"mounted\": true\n    }\n  }\n}");
        // Unmounting on purpose keeps the folder and drops the expectation; so does being told to leave it.
        stop_expecting(&sys, &v);
        assert_eq!(memory(&sys).destinations.get("c3c3"), Some(&Remembered { path: "/mnt/vault".into(), read_only: true, mounted: false }));
        // What a version before this one wrote counts as having been mounted.
        sys.write(MEMORY_PATH, r#"{"destinations":{"old":{"path":"/mnt/old"}}}"#, 0o644).unwrap();
        assert_eq!(memory(&sys).destinations.get("old"), Some(&Remembered { path: "/mnt/old".into(), read_only: false, mounted: true }));
        // A volume with no identifier has nothing to be remembered by.
        v.uuid = None;
        remember(&sys, &v, "/mnt/other", false);
        stop_expecting(&sys, &v);
        assert_eq!(memory(&sys).destinations.len(), 1);
        // With commands off there is nothing to list, and nothing is run.
        assert!(list(&sys, false).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_demo_drives_behave_like_real_ones() {
        let mut demo = Demo::default();
        let listed = demo.list();
        assert_eq!(listed.iter().map(|v| (v.device.as_str(), v.state)).collect::<Vec<_>>(), [(DEMO_ARRAY, State::Locked), ("/dev/sdd1", State::Ready), ("/dev/sde", State::Blank)]);
        assert_eq!(listed[0].disks.len(), 2);

        let ask = |passphrase: Option<&'static str>, destination: Option<&'static str>| MountRequest { device: DEMO_ARRAY, destination, passphrase, read_only: None };
        assert!(matches!(demo.mount(&ask(None, Some("/mnt/archive"))), Err(Problem::Passphrase(_))));
        assert!(matches!(demo.mount(&ask(Some("wrong"), Some("/mnt/archive"))), Err(Problem::Passphrase(_))));
        assert!(matches!(demo.mount(&ask(Some("right"), Some("/home/archive"))), Err(Problem::Refused(_))));
        assert!(matches!(demo.mount(&ask(Some("right"), None)), Err(Problem::Refused(_))));
        assert_eq!(demo.list()[0].state, State::Locked);

        let mounted = demo.mount(&ask(Some("right"), Some("/mnt/archive"))).unwrap();
        assert_eq!((mounted.state, mounted.mountpoint.as_deref(), mounted.filesystem.as_deref(), mounted.name.as_str()), (State::Mounted, Some("/mnt/archive"), Some("ext4"), "archive"));
        assert!(matches!(demo.mount(&MountRequest { device: "/dev/sdd1", destination: Some("/mnt/archive"), passphrase: None, read_only: None }), Err(Problem::Refused(_))));
        assert!(matches!(demo.mount(&MountRequest { device: "/dev/sde", destination: Some("/mnt/stick"), passphrase: None, read_only: None }), Err(Problem::Refused(_))));
        assert!(matches!(demo.unmount("/dev/sdd1"), Err(Problem::Refused(_))));
        assert!(matches!(demo.unmount("/dev/nvme0n1p2"), Err(Problem::NotFound(_))));

        let films = demo.mount(&MountRequest { device: "/dev/sdd1", destination: Some("/media/films"), passphrase: None, read_only: Some(true) }).unwrap();
        assert_eq!((films.state, films.read_only, films.free), (State::Mounted, true, Some(402125979648)));
        assert_eq!((demo.unmount("/dev/sdd1").unwrap().read_only, demo.list()[1].remembered.as_ref().map(|r| (r.read_only, r.mounted))), (false, Some((true, false))));

        // Unmounting locks it again, and the destination is remembered for next time.
        let locked = demo.unmount(DEMO_ARRAY).unwrap();
        assert_eq!((locked.state, locked.remembered.as_ref().map(|r| (r.path.as_str(), r.mounted))), (State::Locked, Some(("/mnt/archive", false))));
        let again = demo.mount(&ask(Some("right"), None)).unwrap();
        assert_eq!((again.mountpoint.as_deref(), again.remembered.as_ref().map(|r| r.mounted)), (Some("/mnt/archive"), Some(true)));

        // A restart unmounts it without anyone asking: it is still expected, until told otherwise.
        demo.restart();
        let waiting = demo.list().remove(0);
        assert_eq!((waiting.state, waiting.remembered.as_ref().map(|r| r.mounted)), (State::Locked, Some(true)));
        assert_eq!(demo.leave(DEMO_ARRAY).unwrap().remembered.map(|r| (r.path, r.mounted)), Some(("/mnt/archive".to_string(), false)));
        assert!(matches!(demo.leave("/dev/nope"), Err(Problem::NotFound(_))));

        // The demo the console shows starts in that state, so the reminder can be seen.
        let shown = Demo::after_restart().list().remove(0);
        assert_eq!((shown.state, shown.remembered), (State::Locked, Some(Remembered { path: "/mnt/archive".into(), read_only: false, mounted: true })));
    }
}
