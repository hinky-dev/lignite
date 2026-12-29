//! The operating system under Lignite, as a plugin: what it is, what it runs
//! on, and keeping its packages up to date.
//!
//! Like Tor it ships inside the `lignite` program and is reached as a separate
//! process. It takes no part in a configuration: its plan is always empty. It
//! has a page of its own, fed by `status`, and two buttons: look for package
//! updates, and install them.
//!
//! Both buttons can take minutes, far longer than a plugin may take to answer,
//! so pressing one only starts a job (`lignite os-job`, as a transient systemd
//! unit of its own, so that neither a restart of Lignite nor an update of
//! Lignite itself cuts it short). The job writes what it finds to a state
//! file and what the package manager says to a log, and `status` reads both.
//!
//! Three systems are recognised: Debian, Raspberry Pi OS (Debian with the
//! Raspberry Pi additions) and Arch Linux, on x86-64 and ARM. Anything else
//! is reported as it describes itself, and its packages are still looked
//! after when it uses apt or pacman.

use crate::sys::{now, Sys};
use lignite_core::plugin::{ActionInfo, Answer, Call, Heading, Manifest, Nav, Request, PROTOCOL};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const ID: &str = "os";
pub const CHECK: &str = "check";
pub const UPGRADE: &str = "upgrade";
const DIR: &str = "/var/lib/lignite/os";
const STATE: &str = "/var/lib/lignite/os/state.json";
const JOB: &str = "/run/lignite/os-job.json";
pub const LOG: &str = "/var/log/lignite/os-packages.log";
const UNIT: &str = "lignite-os-packages";
/// A job that has not finished after this long is taken for dead.
const JOB_LIMIT_SECS: u64 = 3600;
/// How much of the package manager's output the page is given.
const LOG_LINES: usize = 60;
const MAX_UPDATES: usize = 2000;

pub fn manifest() -> Manifest {
    Manifest {
        id: ID.into(),
        name: "Operating system".into(),
        summary: "Shows which system and hardware the router runs on, and keeps the system's packages up to date.".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        protocol: PROTOCOL,
        program: None,
        nav: Nav { label: "Operating system".into(), icon: "cpu".into(), parent: None, after: Some("system".into()) },
        heading: Heading { title: "What it all runs on.".into(), tagline: "The system under Lignite, and its package updates.".into() },
        settings: json!({}),
        zone_lists: vec![],
        status_secs: 5,
        actions: vec![ActionInfo { id: CHECK.into(), label: "Check for updates".into() }, ActionInfo { id: UPGRADE.into(), label: "Install updates".into() }],
    }
}

// ---- which system -------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Debian,
    RaspberryPiOs,
    Arch,
    Other,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Debian => "debian",
            Kind::RaspberryPiOs => "raspberry-pi-os",
            Kind::Arch => "arch",
            Kind::Other => "other",
        }
    }
}

/// The two package managers Lignite knows how to drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Packager {
    Apt,
    Pacman,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Os {
    pub kind: Kind,
    /// As the system names itself, e.g. `Debian GNU/Linux 13 (trixie)`.
    pub name: String,
    /// `ID` from os-release.
    pub id: String,
    pub version: Option<String>,
    pub codename: Option<String>,
    pub packager: Option<Packager>,
    /// One of the systems Lignite recognises.
    pub recognised: bool,
    /// What to expect of Lignite on it, when that needs saying.
    pub note: Option<String>,
}

/// Reads an os-release file: `KEY=value` lines, values possibly quoted.
pub fn parse_os_release(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (key, value) = line.split_once('=')?;
            if line.starts_with('#') || key.is_empty() {
                return None;
            }
            let value = value.trim();
            let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\''))).unwrap_or(value);
            Some((key.trim().to_string(), value.replace("\\\"", "\"").replace("\\$", "$")))
        })
        .collect()
}

/// Works out which system this is. Raspberry Pi OS calls itself Debian
/// (the 64-bit one) or Raspbian (the 32-bit one); what gives it away is
/// `raspberry_pi_additions`: its own package source or its image stamp.
pub fn classify(release: &BTreeMap<String, String>, raspberry_pi_additions: bool) -> Os {
    let get = |key: &str| release.get(key).map(String::as_str).filter(|v| !v.is_empty());
    let id = get("ID").unwrap_or("linux").to_ascii_lowercase();
    let like: Vec<String> = get("ID_LIKE").unwrap_or("").split_whitespace().map(str::to_ascii_lowercase).collect();
    let described = get("PRETTY_NAME").or(get("NAME")).unwrap_or("An unnamed Linux system").to_string();
    let version = get("VERSION_ID").map(String::from);
    let (kind, name, packager) = match id.as_str() {
        "raspbian" => (Kind::RaspberryPiOs, format!("Raspberry Pi OS ({described})"), Some(Packager::Apt)),
        "debian" if raspberry_pi_additions => (Kind::RaspberryPiOs, format!("Raspberry Pi OS ({described})"), Some(Packager::Apt)),
        "debian" => (Kind::Debian, described, Some(Packager::Apt)),
        "arch" | "archarm" => (Kind::Arch, described, Some(Packager::Pacman)),
        _ if like.iter().any(|l| l == "debian" || l == "ubuntu") => (Kind::Other, described, Some(Packager::Apt)),
        _ if like.iter().any(|l| l == "arch") => (Kind::Other, described, Some(Packager::Pacman)),
        _ => (Kind::Other, described, None),
    };
    let tested = kind == Kind::Debian && version.as_deref() == Some("13");
    let note = match (kind, tested) {
        (_, true) => None,
        (Kind::Other, _) => Some("Lignite does not recognise this system. It is built and tested on Debian 13, and much of it expects Debian's packages and service names.".to_string()),
        (Kind::Arch, _) => Some("Lignite was first built for Debian 13 and has been ported to Arch Linux: it names services, accounts and packages as Arch does. It has been tested here far less than on Debian. Arch's repositories have no Suricata, so intrusion detection needs Suricata installed some other way.".to_string()),
        _ => Some("Lignite was first built for Debian 13 and has been ported to this system: it names services, accounts and packages as this system does. It has been tested here far less than on Debian 13.".to_string()),
    };
    Os { kind, name, id, version, codename: get("VERSION_CODENAME").map(String::from), packager, recognised: kind != Kind::Other, note }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Arch {
    /// As the kernel names it: `x86_64`, `aarch64`, `armv7l`.
    pub machine: String,
    /// As people name it: `x86-64`, `ARM 64-bit`.
    pub name: String,
    /// `x86`, `arm` or `other`.
    pub family: &'static str,
    pub bits: u8,
}

impl Arch {
    /// One word for other programs: `x86-64`, `arm64`, `arm`, or the kernel's own name.
    pub fn short(&self) -> String {
        match (self.family, self.bits) {
            ("x86", 64) => "x86-64".into(),
            ("arm", 64) => "arm64".into(),
            ("arm", _) => "arm".into(),
            _ => self.machine.clone(),
        }
    }
}

pub fn classify_arch(machine: &str) -> Arch {
    let m = machine.trim().to_ascii_lowercase();
    let (name, family, bits): (&str, &'static str, u8) = match m.as_str() {
        "x86_64" | "amd64" => ("x86-64", "x86", 64),
        "i386" | "i486" | "i586" | "i686" | "x86" => ("x86 32-bit", "x86", 32),
        "aarch64" | "arm64" | "armv8l" => ("ARM 64-bit", "arm", 64),
        _ if m.starts_with("arm") => ("ARM 32-bit", "arm", 32),
        _ if m.ends_with("64") || m.ends_with("64le") || m.ends_with("64el") => ("", "other", 64),
        _ => ("", "other", 32),
    };
    Arch { machine: m.clone(), name: if name.is_empty() { m } else { name.to_string() }, family, bits }
}

/// Everything about the machine that does not change while it runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub os: Os,
    pub arch: Arch,
    pub kernel: Option<String>,
    /// The computer itself, when it says: `Raspberry Pi 4 Model B Rev 1.4`, `Dell Inc. OptiPlex 5060`.
    pub hardware: Option<String>,
}

/// Looks at the system. Everything is read from files, so it also works on
/// a directory standing in for the system (`--root`).
pub fn detect(sys: &Sys) -> Machine {
    let release = sys.read("/etc/os-release").or_else(|| sys.read("/usr/lib/os-release")).unwrap_or_default();
    let additions = ["/etc/rpi-issue", "/etc/apt/sources.list.d/raspi.list", "/etc/apt/sources.list.d/raspi.sources"].iter().any(|p| sys.exists(p));
    let clean = |text: String| text.trim_matches(|c: char| c.is_whitespace() || c == '\0').to_string();
    let read = |path: &str| sys.read(path).map(clean).filter(|t| !t.is_empty());
    // A board says what it is in its device tree; a PC in its firmware's tables,
    // where builders who never filled them in left placeholders.
    let placeholder = |t: &String| ["to be filled", "default string", "system product name", "system manufacturer", "not specified", "o.e.m."].iter().any(|p| t.to_ascii_lowercase().contains(p));
    let dmi = |name: &str| read(&format!("/sys/class/dmi/id/{name}")).filter(|t| !placeholder(t));
    let hardware = read("/proc/device-tree/model").or_else(|| match (dmi("sys_vendor"), dmi("product_name")) {
        (Some(v), Some(p)) if !p.starts_with(&v) => Some(format!("{v} {p}")),
        (_, Some(p)) => Some(p),
        (Some(v), None) => Some(v),
        (None, None) => None,
    });
    Machine {
        os: classify(&parse_os_release(&release), additions),
        arch: classify_arch(&read("/proc/sys/kernel/arch").unwrap_or_else(|| std::env::consts::ARCH.to_string())),
        kernel: read("/proc/sys/kernel/osrelease"),
        hardware,
    }
}

// ---- packages -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Update {
    pub name: String,
    /// The installed version. None: the update brings the package in new.
    pub from: Option<String>,
    pub to: String,
}

/// Reads what `apt-get -s upgrade` says it would install:
/// `Inst libssl3 [3.0.11-1] (3.0.13-1 Debian-Security:12/stable-security [amd64])`.
pub fn parse_apt(simulated: &str) -> Vec<Update> {
    simulated
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("Inst ")?;
            let (name, rest) = rest.split_once(' ')?;
            let (from, rest) = match rest.trim_start().strip_prefix('[') {
                Some(r) => {
                    let (from, after) = r.split_once(']')?;
                    (Some(from.to_string()), after)
                }
                None => (None, rest),
            };
            let to = rest.trim_start().strip_prefix('(')?.split_whitespace().next()?.trim_end_matches(')');
            (!name.is_empty() && !to.is_empty()).then(|| Update { name: name.to_string(), from, to: to.to_string() })
        })
        .take(MAX_UPDATES)
        .collect()
}

/// Reads `pacman -Qu`: `linux 6.6.8.arch1-1 -> 6.6.9.arch1-1`. Packages the
/// administrator told pacman to hold back (`[ignored]`) are not updates.
pub fn parse_pacman(listed: &str) -> Vec<Update> {
    listed
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            match fields.as_slice() {
                [name, from, "->", to] => Some(Update { name: name.to_string(), from: Some(from.to_string()), to: to.to_string() }),
                _ => None,
            }
        })
        .take(MAX_UPDATES)
        .collect()
}

/// How the last job went.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Last {
    pub kind: String,
    pub time: u64,
    pub ok: bool,
    pub summary: String,
}

/// What is known about the system's packages, as the last job left it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    /// When updates were last looked for.
    pub checked: Option<u64>,
    pub updates: Vec<Update>,
    /// How many packages are installed.
    pub installed: Option<u64>,
    pub last: Option<Last>,
}

/// A job under way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub kind: String,
    pub started: u64,
    pub pid: u32,
}

fn state(sys: &Sys) -> State {
    sys.read(STATE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// The job that is running now, if one is. A note of a job whose process is
/// gone, or that is older than any job may take, is not one.
fn job(sys: &Sys, time: u64) -> Option<Job> {
    let job: Job = serde_json::from_str(&sys.read(JOB)?).ok()?;
    let alive = sys.root != std::path::Path::new("/") || std::path::Path::new(&format!("/proc/{}", job.pid)).exists();
    (alive && time.saturating_sub(job.started) <= JOB_LIMIT_SECS).then_some(job)
}

/// Runs one shell line with everything it prints added to the log.
fn logged(sys: &Sys, line: &str) -> bool {
    let log = sys.path(LOG);
    let out = sys.run("sh", &["-c", &format!("{{ echo; echo '$ {line}'; {line}; }} >> '{}' 2>&1", log.display())]);
    out.ok
}

const APT_UPGRADE: &str = "env DEBIAN_FRONTEND=noninteractive apt-get -y -q -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold upgrade --with-new-pkgs";
const PACMAN_UPGRADE: &str = "pacman -Syu --noconfirm --noprogressbar";

/// Looks for updates without changing the system. On Arch that means a copy
/// of the package lists of its own: refreshing the real ones without then
/// upgrading would leave the system half-updated the next time anything is
/// installed.
fn look(sys: &Sys, packager: Packager) -> Result<(Vec<Update>, Option<u64>), String> {
    let count = |out: crate::sys::Output| (out.ok && !out.skipped).then(|| out.stdout.lines().filter(|l| !l.trim().is_empty()).count() as u64);
    match packager {
        Packager::Apt => {
            if !logged(sys, "apt-get update -q") {
                return Err("The package lists could not be refreshed.".into());
            }
            let simulated = sys.run("apt-get", &["-s", "-q", "upgrade", "--with-new-pkgs"]);
            if !simulated.ok {
                return Err(format!("apt could not work out what there is to update: {}", simulated.reason()));
            }
            Ok((parse_apt(&simulated.stdout), count(sys.run("dpkg-query", &["-f", "${binary:Package}\\n", "-W"]))))
        }
        Packager::Pacman => {
            let copy = format!("{DIR}/pacman");
            let _ = sys.mkdir(&copy, 0o755);
            let link = sys.path(&format!("{copy}/local"));
            if sys.exec && !link.exists() {
                let _ = std::os::unix::fs::symlink("/var/lib/pacman/local", &link);
            }
            let path = sys.path(&copy).display().to_string();
            if !logged(sys, &format!("pacman -Sy --dbpath '{path}' --logfile /dev/null --noprogressbar")) {
                return Err("The package lists could not be refreshed.".into());
            }
            // Exits with 1 when there is nothing to update, which is not a failure.
            let listed = sys.run("pacman", &["-Qu", "--dbpath", &path]);
            if !listed.ok && listed.code != Some(1) {
                return Err(format!("pacman could not work out what there is to update: {}", listed.reason()));
            }
            Ok((parse_pacman(&listed.stdout), count(sys.run("pacman", &["-Qq"]))))
        }
    }
}

/// Does the work of one button: `check` or `upgrade`. This is what the
/// transient unit runs; it may take minutes. Returns whether it went well.
pub fn run_job(sys: &Sys, kind: &str) -> bool {
    let started = now();
    let _ = sys.mkdir(DIR, 0o755);
    let _ = sys.mkdir("/run/lignite", 0o755);
    let _ = sys.mkdir("/var/log/lignite", 0o755);
    let _ = sys.write(JOB, &serde_json::to_string(&Job { kind: kind.to_string(), started, pid: std::process::id() }).unwrap_or_default(), 0o644);
    let what = if kind == UPGRADE { "Installing updates" } else { "Looking for updates" };
    let _ = sys.write(LOG, &format!("{what}, started {}.\n", crate::telemetry::utc_timestamp(started)), 0o640);
    let mut next = state(sys);
    let outcome = match detect(sys).os.packager {
        None => Err("This system uses neither apt nor pacman, so Lignite cannot look after its packages.".to_string()),
        Some(packager) => {
            let upgraded = if kind != UPGRADE {
                Ok(String::new())
            } else {
                // Configuration files Lignite or the administrator changed are kept as they are:
                // a question about one would wait for an answer nobody is there to give.
                let before = look(sys, packager).map(|(updates, _)| updates.len());
                match before {
                    Err(e) => Err(e),
                    Ok(_) if !logged(sys, if packager == Packager::Apt { APT_UPGRADE } else { PACMAN_UPGRADE }) => Err("The package manager reported a failure. Its last lines are below.".to_string()),
                    Ok(n) => Ok(format!("{n} {} installed.", if n == 1 { "update was" } else { "updates were" })),
                }
            };
            upgraded.and_then(|done| {
                let (updates, installed) = look(sys, packager)?;
                let found = match updates.len() {
                    0 => "Everything is up to date.".to_string(),
                    1 => "1 update is available.".to_string(),
                    n => format!("{n} updates are available."),
                };
                next.checked = Some(now());
                next.updates = updates;
                next.installed = installed.or(next.installed);
                Ok(if done.is_empty() { found } else { format!("{done} {found}") })
            })
        }
    };
    let ok = outcome.is_ok();
    next.last = Some(Last { kind: kind.to_string(), time: now(), ok, summary: outcome.unwrap_or_else(|e| e) });
    let _ = sys.write(STATE, &serde_json::to_string_pretty(&next).unwrap_or_default(), 0o644);
    let _ = sys.remove(JOB);
    ok
}

/// Starts a job in a unit of its own and returns at once.
fn start_job(sys: &Sys, kind: &str) -> Result<(), String> {
    if let Some(running) = job(sys, now()) {
        return Err(if running.kind == UPGRADE { "Updates are being installed already.".into() } else { "Updates are being looked for already.".into() });
    }
    // The installed program, not this process: after an update of Lignite this process is the old one.
    let program = if std::path::Path::new(crate::update::BIN_PATH).exists() { PathBuf::from(crate::update::BIN_PATH) } else { std::env::current_exe().map_err(|e| e.to_string())? };
    let program = program.display().to_string();
    let limit = format!("--property=RuntimeMaxSec={JOB_LIMIT_SECS}");
    let out = sys.run("systemd-run", &["--unit", UNIT, "--collect", "--quiet", "--description", "Lignite: operating system packages", &limit, &program, "os-job", kind]);
    if out.ok {
        Ok(())
    } else {
        Err(format!("The job could not be started: {}", out.reason()))
    }
}

// ---- restart needed ------------------------------------------------------------------------

/// Whether the router should be restarted to finish an update, and why.
/// `booted` is when it last started, in Unix seconds.
pub fn restart_needed(sys: &Sys, kernel: Option<&str>, booted: u64) -> Option<String> {
    if sys.exists("/run/reboot-required") || sys.exists("/var/run/reboot-required") {
        return Some("The system says a restart is needed to finish an update.".into());
    }
    let kernels = sys.list("/usr/lib/modules");
    let running = kernel?;
    if kernels.is_empty() {
        return None;
    }
    // Arch removes the running kernel's modules when it installs the next one.
    if !kernels.iter().any(|k| k == running) {
        return Some(format!("The running kernel ({running}) has been replaced by an update. Until the router restarts, it cannot load drivers it has not loaded already."));
    }
    // Debian keeps the old kernel and installs the new one beside it.
    let installed_since_boot = |name: &String| std::fs::metadata(sys.path(&format!("/usr/lib/modules/{name}"))).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|t| t.as_secs() > booted);
    kernels.iter().find(|k| *k != running && installed_since_boot(k)).map(|newer| format!("A kernel ({newer}) was installed since the router started. It is used from the next restart."))
}

// ---- answering ----------------------------------------------------------------------------

fn sys_for(request: &Request) -> Sys {
    Sys::new(request.facts.root.as_ref().map(PathBuf::from), true)
}

fn tail(text: &str, lines: usize) -> Vec<String> {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].iter().map(|l| l.chars().filter(|c| !c.is_control()).take(300).collect()).collect()
}

/// Everything the page shows.
pub fn report(sys: &Sys) -> serde_json::Value {
    let machine = detect(sys);
    let time = now();
    let uptime = sys.read("/proc/uptime").and_then(|t| t.split('.').next()?.trim().parse::<u64>().ok()).unwrap_or(0);
    let state = state(sys);
    json!({
        "os": machine.os,
        "arch": machine.arch,
        "kernel": machine.kernel,
        "hardware": machine.hardware,
        "lignite": { "version": env!("CARGO_PKG_VERSION"), "builtFor": classify_arch(std::env::consts::ARCH).name },
        "packages": state,
        "job": job(sys, time),
        "log": sys.read(LOG).map(|t| tail(&t, LOG_LINES)).unwrap_or_default(),
        "restart": restart_needed(sys, machine.kernel.as_deref(), time.saturating_sub(uptime)),
    })
}

/// What the page shows off the router: a made-up machine with updates waiting.
fn demo_report() -> serde_json::Value {
    let os = classify(&parse_os_release("PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nID=debian\nVERSION_ID=\"13\"\nVERSION_CODENAME=trixie\n"), false);
    let update = |name: &str, from: &str, to: &str| Update { name: name.into(), from: Some(from.into()), to: to.into() };
    json!({
        "os": os,
        "arch": classify_arch("x86_64"),
        "kernel": "6.12.38+deb13-amd64",
        "hardware": "Dell Inc. OptiPlex 5060",
        "lignite": { "version": env!("CARGO_PKG_VERSION"), "builtFor": "x86-64" },
        "packages": State {
            checked: Some(now() / 3600 * 3600 - 1800),
            updates: vec![update("libssl3t64", "3.5.1-1", "3.5.1-1+deb13u1"), update("openssl", "3.5.1-1", "3.5.1-1+deb13u1"), update("dnsmasq-base", "2.91-1", "2.91-1+deb13u1"), Update { name: "linux-image-6.12.41+deb13-amd64".into(), from: None, to: "6.12.41-1".into() }],
            installed: Some(612),
            last: Some(Last { kind: CHECK.into(), time: now() / 3600 * 3600 - 1800, ok: true, summary: "4 updates are available.".into() }),
        },
        "job": null,
        "log": ["Looking for updates.", "", "$ apt-get update -q", "Hit:1 http://deb.debian.org/debian trixie InRelease", "Get:2 http://security.debian.org/debian-security trixie-security InRelease [43.4 kB]", "Reading package lists..."],
        "restart": null,
    })
}

pub fn answer(request: &Request) -> Answer {
    match request.call {
        // The system under Lignite asks nothing of a configuration.
        Call::Plan => Answer::default(),
        Call::Status => Answer { status: if request.facts.demo { demo_report() } else { report(&sys_for(request)) }, ..Answer::default() },
        Call::Action => {
            let kind = request.action.as_str();
            if kind != CHECK && kind != UPGRADE {
                return Answer { error: Some(format!("The operating system plugin has no action named {kind}.")), ..Answer::default() };
            }
            if request.facts.demo {
                return Answer::default();
            }
            if request.facts.root.is_some() {
                return Answer { error: Some("Packages are only looked after on a real router, not on a directory standing in for one.".into()), ..Answer::default() };
            }
            match start_job(&sys_for(request), kind) {
                Ok(()) => Answer::default(),
                Err(e) => Answer { error: Some(e), ..Answer::default() },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEBIAN: &str = "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nNAME=\"Debian GNU/Linux\"\nVERSION_ID=\"13\"\nVERSION=\"13 (trixie)\"\nVERSION_CODENAME=trixie\nID=debian\nHOME_URL=\"https://www.debian.org/\"\n";
    const ARCH: &str = "NAME=\"Arch Linux\"\nPRETTY_NAME=\"Arch Linux\"\nID=arch\nBUILD_ID=rolling\nANSI_COLOR=\"38;2;23;147;209\"\n";

    fn os(text: &str, additions: bool) -> Os {
        classify(&parse_os_release(text), additions)
    }

    #[test]
    fn tells_the_three_systems_apart() {
        let debian = os(DEBIAN, false);
        assert_eq!((debian.kind, debian.name.as_str(), debian.version.as_deref(), debian.codename.as_deref(), debian.packager, debian.recognised, debian.note.is_none()), (Kind::Debian, "Debian GNU/Linux 13 (trixie)", Some("13"), Some("trixie"), Some(Packager::Apt), true, true));
        // The 64-bit Raspberry Pi OS calls itself Debian; its own package source gives it away.
        let pi = os(&DEBIAN.replace("13", "12").replace("trixie", "bookworm"), true);
        assert_eq!((pi.kind, pi.name.as_str(), pi.packager, pi.recognised), (Kind::RaspberryPiOs, "Raspberry Pi OS (Debian GNU/Linux 12 (bookworm))", Some(Packager::Apt), true));
        assert!(pi.note.unwrap().contains("ported to this system"));
        // The 32-bit one says so itself.
        let raspbian = os("PRETTY_NAME=\"Raspbian GNU/Linux 12 (bookworm)\"\nID=raspbian\nID_LIKE=debian\nVERSION_ID=\"12\"\n", false);
        assert_eq!((raspbian.kind, raspbian.packager), (Kind::RaspberryPiOs, Some(Packager::Apt)));
        let arch = os(ARCH, false);
        assert_eq!((arch.kind, arch.name.as_str(), arch.version, arch.packager, arch.recognised), (Kind::Arch, "Arch Linux", None, Some(Packager::Pacman), true));
        assert_eq!(os("NAME=\"Arch Linux ARM\"\nID=archarm\nID_LIKE=arch\n", false).kind, Kind::Arch);
        // An older Debian is Debian, with a word on what Lignite is tested on.
        assert!(os(&DEBIAN.replace("13", "12"), false).note.is_some());
        // Relatives are not recognised, but their package manager is known.
        let ubuntu = os("PRETTY_NAME=\"Ubuntu 24.04 LTS\"\nID=ubuntu\nID_LIKE=debian\nVERSION_ID=\"24.04\"\n", false);
        assert_eq!((ubuntu.kind, ubuntu.packager, ubuntu.recognised), (Kind::Other, Some(Packager::Apt), false));
        assert_eq!(os("ID=manjaro\nID_LIKE=arch\n", false).packager, Some(Packager::Pacman));
        let fedora = os("NAME=\"Fedora Linux\"\nID=fedora\nVERSION_ID=41\n", false);
        assert_eq!((fedora.kind, fedora.packager, fedora.name.as_str()), (Kind::Other, None, "Fedora Linux"));
        assert!(fedora.note.unwrap().contains("does not recognise"));
        let nothing = os("", false);
        assert_eq!((nothing.kind, nothing.id.as_str(), nothing.name.as_str()), (Kind::Other, "linux", "An unnamed Linux system"));
        assert_eq!(Kind::RaspberryPiOs.as_str(), "raspberry-pi-os");
        assert_eq!(serde_json::to_value(Kind::RaspberryPiOs).unwrap(), "raspberry-pi-os");
    }

    #[test]
    fn reads_os_release_as_written() {
        let r = parse_os_release("# a comment\nNAME='Single quoted'\nPRETTY_NAME=\"With \\\"quotes\\\" and \\$\"\nID=plain\n\nBROKEN LINE\n=novalue\nEMPTY=\n");
        assert_eq!(r.get("NAME").unwrap(), "Single quoted");
        assert_eq!(r.get("PRETTY_NAME").unwrap(), "With \"quotes\" and $");
        assert_eq!(r.get("ID").unwrap(), "plain");
        assert_eq!(r.get("EMPTY").unwrap(), "");
        assert_eq!(r.len(), 4);
    }

    #[test]
    fn names_the_architecture() {
        let named = |machine: &str| {
            let a = classify_arch(machine);
            (a.name.clone(), a.family, a.bits, a.short())
        };
        assert_eq!(named("x86_64"), ("x86-64".into(), "x86", 64, "x86-64".into()));
        assert_eq!(named("aarch64\n"), ("ARM 64-bit".into(), "arm", 64, "arm64".into()));
        assert_eq!(named("armv7l"), ("ARM 32-bit".into(), "arm", 32, "arm".into()));
        assert_eq!(named("armv6l").1, "arm");
        assert_eq!(named("i686"), ("x86 32-bit".into(), "x86", 32, "i686".into()));
        assert_eq!(named("riscv64"), ("riscv64".into(), "other", 64, "riscv64".into()));
        // The name Rust has for what this program was built for is understood too.
        assert_ne!(classify_arch(std::env::consts::ARCH).family, "other");
    }

    fn fake(name: &str, files: &[(&str, &str)]) -> (Sys, PathBuf) {
        let dir = std::env::temp_dir().join(format!("lignite-os-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sys = Sys::new(Some(dir.clone()), false);
        for (path, text) in files {
            sys.write(path, text, 0o644).unwrap();
        }
        (sys, dir)
    }

    #[test]
    fn looks_at_the_machine() {
        let (sys, dir) = fake("pi", &[
            ("/etc/os-release", &DEBIAN.replace("13", "12").replace("trixie", "bookworm")),
            ("/etc/rpi-issue", "Raspberry Pi reference 2024-07-04\n"),
            ("/proc/sys/kernel/arch", "aarch64\n"),
            ("/proc/sys/kernel/osrelease", "6.6.31+rpt-rpi-v8\n"),
            ("/proc/device-tree/model", "Raspberry Pi 4 Model B Rev 1.4\0"),
        ]);
        let m = detect(&sys);
        assert_eq!((m.os.kind, m.arch.short().as_str(), m.kernel.as_deref(), m.hardware.as_deref()), (Kind::RaspberryPiOs, "arm64", Some("6.6.31+rpt-rpi-v8"), Some("Raspberry Pi 4 Model B Rev 1.4")));
        std::fs::remove_dir_all(dir).ok();

        // A PC says what it is in its firmware's tables; placeholders are not names.
        let (sys, dir) = fake("pc", &[("/usr/lib/os-release", ARCH), ("/proc/sys/kernel/arch", "x86_64\n"), ("/sys/class/dmi/id/sys_vendor", "Dell Inc.\n"), ("/sys/class/dmi/id/product_name", "OptiPlex 5060\n")]);
        let m = detect(&sys);
        assert_eq!((m.os.kind, m.arch.name.as_str(), m.hardware.as_deref(), m.kernel), (Kind::Arch, "x86-64", Some("Dell Inc. OptiPlex 5060"), None));
        sys.write("/sys/class/dmi/id/product_name", "To Be Filled By O.E.M.\n", 0o644).unwrap();
        assert_eq!(detect(&sys).hardware.as_deref(), Some("Dell Inc."));
        sys.write("/sys/class/dmi/id/sys_vendor", "System manufacturer\n", 0o644).unwrap();
        assert_eq!(detect(&sys).hardware, None);
        std::fs::remove_dir_all(dir).ok();

        // Nothing to read: still an answer, with this program's own architecture.
        let (sys, dir) = fake("bare", &[]);
        let m = detect(&sys);
        assert_eq!((m.os.kind, m.os.packager, m.arch.machine.as_str()), (Kind::Other, None, std::env::consts::ARCH));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn reads_what_there_is_to_update() {
        let apt = "Reading package lists...\nBuilding dependency tree...\nCalculating upgrade...\nThe following NEW packages will be installed:\n  linux-image-6.12.41+deb13-amd64\nThe following packages will be upgraded:\n  libssl3t64 openssl\n\
                   Inst libssl3t64 [3.5.1-1] (3.5.1-1+deb13u1 Debian-Security:13/stable-security [amd64])\nInst openssl [3.5.1-1] (3.5.1-1+deb13u1 Debian-Security:13/stable-security [amd64])\n\
                   Inst linux-image-6.12.41+deb13-amd64 (6.12.41-1 Debian:13.1/stable [amd64])\nConf libssl3t64 (3.5.1-1+deb13u1 Debian-Security:13/stable-security [amd64])\nInst\nInst broken\n";
        let updates = parse_apt(apt);
        assert_eq!(updates.len(), 3);
        assert_eq!(updates[0], Update { name: "libssl3t64".into(), from: Some("3.5.1-1".into()), to: "3.5.1-1+deb13u1".into() });
        assert_eq!(updates[2], Update { name: "linux-image-6.12.41+deb13-amd64".into(), from: None, to: "6.12.41-1".into() });
        assert!(parse_apt("Reading package lists...\n0 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n").is_empty());

        let pacman = "linux 6.6.8.arch1-1 -> 6.6.9.arch1-1\nopenssl 3.2.0-1 -> 3.2.1-1\nheld-back 1.0-1 -> 2.0-1 [ignored]\n:: some notice\n";
        let updates = parse_pacman(pacman);
        assert_eq!(updates, vec![Update { name: "linux".into(), from: Some("6.6.8.arch1-1".into()), to: "6.6.9.arch1-1".into() }, Update { name: "openssl".into(), from: Some("3.2.0-1".into()), to: "3.2.1-1".into() }]);
        assert!(parse_pacman("").is_empty());
    }

    #[test]
    fn knows_when_a_restart_would_finish_an_update() {
        let (sys, dir) = fake("restart", &[("/usr/lib/modules/6.12.38-amd64/modules.dep", ""), ("/usr/lib/modules/6.12.41-amd64/modules.dep", "")]);
        let long_ago = 1;
        let just_now = now() + 3600;
        // Both kernels were there when the router started: nothing to do.
        assert_eq!(restart_needed(&sys, Some("6.12.41-amd64"), just_now), None);
        // One was installed since.
        let why = restart_needed(&sys, Some("6.12.38-amd64"), long_ago).unwrap();
        assert!(why.contains("6.12.41-amd64") && why.contains("next restart"), "{why}");
        // The running one is gone, as on Arch after a kernel update.
        assert!(restart_needed(&sys, Some("6.6.8-arch1-1"), just_now).unwrap().contains("has been replaced"));
        // The system's own flag settles it.
        sys.write("/run/reboot-required", "", 0o644).unwrap();
        assert!(restart_needed(&sys, Some("6.12.41-amd64"), just_now).unwrap().contains("says a restart"));
        std::fs::remove_dir_all(dir).ok();
        // Where nothing can be told, nothing is claimed.
        let (sys, dir) = fake("unknown", &[]);
        assert_eq!(restart_needed(&sys, Some("6.1.0"), long_ago), None);
        assert_eq!(restart_needed(&sys, None, long_ago), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_job_leaves_its_findings_and_status_reads_them() {
        // Commands are off here, so this is the bookkeeping without the package manager.
        let (sys, dir) = fake("job", &[("/etc/os-release", DEBIAN), ("/proc/sys/kernel/arch", "x86_64"), ("/proc/uptime", "5000.11 9000.00\n")]);
        assert_eq!(state(&sys), State::default());
        assert!(run_job(&sys, CHECK));
        let after = state(&sys);
        assert!(after.checked.is_some() && after.updates.is_empty());
        assert_eq!(after.last.as_ref().map(|l| (l.kind.as_str(), l.ok, l.summary.as_str())), Some((CHECK, true, "Everything is up to date.")));
        assert!(job(&sys, now()).is_none(), "the note of the job is cleared when it ends");
        assert!(sys.read(LOG).unwrap().starts_with("Looking for updates, started "));
        assert!(run_job(&sys, UPGRADE));
        assert_eq!(state(&sys).last.unwrap().summary, "0 updates were installed. Everything is up to date.");
        let r = report(&sys);
        assert_eq!((r["os"]["kind"].as_str(), r["arch"]["name"].as_str(), r["os"]["packager"].as_str(), r["job"].is_null(), r["restart"].is_null()), (Some("debian"), Some("x86-64"), Some("apt"), true, true));
        assert_eq!(r["packages"]["last"]["kind"], UPGRADE);
        assert!(r["log"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().starts_with("Installing updates")));
        // A job under way shows; one whose time is long up does not.
        sys.write(JOB, &serde_json::to_string(&Job { kind: UPGRADE.into(), started: now(), pid: 1 }).unwrap(), 0o644).unwrap();
        assert_eq!(report(&sys)["job"]["kind"], UPGRADE);
        assert!(job(&sys, now() + JOB_LIMIT_SECS + 1).is_none());
        std::fs::remove_dir_all(dir).ok();

        // A system with neither package manager is told so, not left with a silent failure.
        let (sys, dir) = fake("fedora", &[("/etc/os-release", "ID=fedora\nNAME=Fedora\n")]);
        assert!(!run_job(&sys, CHECK));
        let last = state(&sys).last.unwrap();
        assert!(!last.ok && last.summary.contains("neither apt nor pacman"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn answers_as_a_plugin() {
        use lignite_core::config::Config;
        use lignite_core::plugin::Facts;
        let request = |call: Call, action: &str, facts: Facts| Request { protocol: PROTOCOL, call, enabled: true, config: Config::demo(), settings: json!({}), facts, action: action.into(), args: serde_json::Value::Null };
        let demo = Facts { demo: true, ..Facts::debian() };
        let m = manifest();
        assert_eq!((m.id.as_str(), m.nav.parent.as_deref(), m.nav.after.as_deref(), m.actions.len(), m.problem()), ("os", None, Some("system"), 2, None));
        // It asks nothing of a configuration, on or off.
        assert_eq!(answer(&request(Call::Plan, "", Facts::debian())), Answer::default());
        let status = answer(&request(Call::Status, "", demo.clone())).status;
        assert_eq!((status["os"]["kind"].as_str(), status["arch"]["name"].as_str(), status["packages"]["updates"].as_array().map(Vec::len)), (Some("debian"), Some("x86-64"), Some(4)));
        assert!(status["packages"]["updates"][3]["from"].is_null());
        assert_eq!(answer(&request(Call::Action, UPGRADE, demo.clone())).error, None, "the demo pretends");
        assert!(answer(&request(Call::Action, "reinstall", demo)).error.unwrap().contains("no action named reinstall"));
        // On a directory standing in for a router nothing is started.
        let stand_in = Facts { root: Some("/tmp/somewhere".into()), ..Facts::debian() };
        assert!(answer(&request(Call::Action, CHECK, stand_in)).error.unwrap().contains("real router"));
    }
}
