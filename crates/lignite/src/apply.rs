//! Making a configuration real, and undoing it.
//!
//! Every apply saves a numbered generation first. With a confirm window the
//! new state is provisional: unless someone confirms before the deadline, the
//! daemon (or the CLI that started it) re-applies the previous generation.
//! A change that cuts off the administrator therefore heals itself.

use crate::sys::{now, Sys};
use crate::{nic, plugins, s3, vpn};
use anyhow::{anyhow, bail, Context, Result};
use lignite_core::config::Config;
use lignite_core::render::{self, Runtime, Subsystem};
use lignite_core::platform::Unit;
use lignite_core::{has_errors, validate, Issue, Platform, Resolved};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::net::Ipv4Addr;

pub const CONFIG_PATH: &str = "/etc/lignite/config.json";
pub const STATE_PATH: &str = "/var/lib/lignite/state.json";
/// The services that ran this machine's network before the first activation.
const TAKEN_OVER_PATH: &str = "/var/lib/lignite/taken-over.json";
pub const GENERATIONS_DIR: &str = "/var/lib/lignite/generations";
pub const PORTAL_SESSIONS_PATH: &str = "/var/lib/lignite/portal-sessions.json";
const LOCK_PATH: &str = "/run/lignite/apply.lock";
const CHECK_DIR: &str = "/run/lignite/check";
const KEEP_GENERATIONS: usize = 30;
/// Steps of an activation that take at least this long are reported.
const SLOW_STEP: std::time::Duration = std::time::Duration::from_secs(3);
pub const DEFAULT_CONFIRM_SECS: u64 = 90;
/// Pseudo-generation: the network setup Lignite found on first activation.
pub const PRE_LIGNITE: u64 = 0;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    /// Number of the generation in `config.json`.
    pub generation: Option<u64>,
    /// False until a configuration has been activated on this machine.
    pub applied: bool,
    pub pending: Option<Pending>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    /// Unix time after which the previous generation is restored.
    pub deadline: u64,
    /// Generation to return to. [`PRE_LIGNITE`] means "the machine as it was
    /// before the first activation".
    pub previous_generation: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub ok: bool,
    pub generation: u64,
    /// Seconds the caller has to confirm; 0 when nothing is pending.
    pub confirm_seconds: u64,
    pub issues: Vec<Issue>,
    pub log: Vec<String>,
}

/// Raised when validation stops an apply; carries the issues for the caller.
#[derive(Debug)]
pub struct Invalid(pub Vec<Issue>);

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "configuration has errors")
    }
}
impl std::error::Error for Invalid {}

/// Serialises applies across the daemon and CLI invocations.
struct Lock(#[allow(dead_code)] File);

fn lock(sys: &Sys) -> Result<Lock> {
    let path = sys.path(LOCK_PATH);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = File::create(&path).with_context(|| format!("opening {}", path.display()))?;
    file.lock().context("waiting for another apply to finish")?;
    Ok(Lock(file))
}

pub fn load_config(sys: &Sys) -> Result<Config> {
    let text = sys.read(CONFIG_PATH).ok_or_else(|| anyhow!("{} not found; run `lignite init` first", sys.path(CONFIG_PATH).display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {CONFIG_PATH}"))
}

pub fn load_state(sys: &Sys) -> State {
    sys.read(STATE_PATH).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_state(sys: &Sys, state: &State) -> Result<()> {
    sys.write(STATE_PATH, &serde_json::to_string_pretty(state)?, 0o600)?;
    Ok(())
}

fn generation_path(n: u64) -> String {
    format!("{GENERATIONS_DIR}/{n:06}.json")
}

fn load_generation(sys: &Sys, n: u64) -> Option<Config> {
    sys.read(&generation_path(n)).and_then(|t| serde_json::from_str(&t).ok())
}

/// Stores `cfg` as the next generation and as the current configuration.
fn save_generation(sys: &Sys, state: &State, cfg: &Config) -> Result<u64> {
    let text = serde_json::to_string_pretty(cfg)? + "\n";
    let next = state.generation.unwrap_or(0) + 1;
    sys.mkdir(GENERATIONS_DIR, 0o700)?;
    // The config can hold a portal access code, so keep it root-only.
    sys.write(&generation_path(next), &text, 0o600)?;
    sys.write(CONFIG_PATH, &text, 0o600)?;
    let old: Vec<String> = sys.list(GENERATIONS_DIR).into_iter().filter(|n| n.ends_with(".json")).collect();
    for name in old.iter().rev().skip(KEEP_GENERATIONS) {
        let _ = sys.remove(&format!("{GENERATIONS_DIR}/{name}"));
    }
    Ok(next)
}

/// Writes a configuration without activating it (used by `lignite init`).
pub fn stage(sys: &Sys, cfg: &Config) -> Result<u64> {
    let _guard = lock(sys)?;
    let mut state = load_state(sys);
    let generation = save_generation(sys, &state, cfg)?;
    state.generation = Some(generation);
    state.pending = None;
    save_state(sys, &state)?;
    Ok(generation)
}

/// Validates, saves and activates `cfg`. With `confirm_secs`, the change is
/// rolled back unless [`confirm`] is called in time.
pub fn apply(sys: &Sys, cfg: &Config, confirm_secs: Option<u64>) -> Result<Outcome> {
    // A plugin that is switched on and cannot be asked is an error here, so
    // nothing below ever works from a configuration with part of it missing.
    let resolved = plugins::resolve(sys, cfg);
    let issues = validate(&resolved);
    if has_errors(&issues) {
        return Err(Invalid(issues).into());
    }
    let _guard = lock(sys)?;
    precheck(sys, &resolved)?;

    let mut state = load_state(sys);
    // The very first activation can be undone too: its "previous generation"
    // is the ifupdown setup the installer found.
    let previous = if state.applied { state.generation } else { Some(PRE_LIGNITE) };
    let generation = save_generation(sys, &state, cfg)?;
    let mut log = vec![];
    let ok = activate(sys, &resolved, &mut log);

    state.generation = Some(generation);
    state.applied = true;
    state.pending = match (confirm_secs, previous) {
        (Some(secs), Some(previous_generation)) if secs > 0 => Some(Pending { deadline: now() + secs, previous_generation }),
        _ => None,
    };
    save_state(sys, &state)?;
    let confirm_seconds = state.pending.as_ref().map(|p| p.deadline.saturating_sub(now())).unwrap_or(0);
    Ok(Outcome { ok, generation, confirm_seconds, issues, log })
}

/// Keeps the provisional configuration.
pub fn confirm(sys: &Sys) -> Result<()> {
    let _guard = lock(sys)?;
    let mut state = load_state(sys);
    state.pending = None;
    save_state(sys, &state)
}

/// Returns to the generation before the pending one, or simply the one before
/// the current when nothing is pending.
pub fn rollback(sys: &Sys) -> Result<Outcome> {
    let _guard = lock(sys)?;
    rollback_locked(sys, false)
}

/// Rolls back only when a confirm window has run out. Safe to call often.
pub fn rollback_if_expired(sys: &Sys) -> Result<Option<Outcome>> {
    if !load_state(sys).pending.is_some_and(|p| p.deadline <= now()) {
        return Ok(None);
    }
    let _guard = lock(sys)?;
    // Someone may have confirmed or rolled back while we waited for the lock.
    if !load_state(sys).pending.is_some_and(|p| p.deadline <= now()) {
        return Ok(None);
    }
    rollback_locked(sys, true).map(Some)
}

fn rollback_locked(sys: &Sys, expired: bool) -> Result<Outcome> {
    let mut state = load_state(sys);
    let current = state.generation.ok_or_else(|| anyhow!("nothing has been applied yet"))?;
    let target = match &state.pending {
        Some(p) => p.previous_generation,
        None => (1..current).rev().find(|n| sys.exists(&generation_path(*n))).ok_or_else(|| anyhow!("there is no earlier generation to return to"))?,
    };
    if target == PRE_LIGNITE {
        let mut log = vec![if expired { "Not confirmed in time: handing the network back to its previous setup.".to_string() } else { "Handing the network back to its previous setup.".to_string() }];
        let ok = deactivate(sys, &mut log);
        state.applied = false;
        state.pending = None;
        save_state(sys, &state)?;
        return Ok(Outcome { ok, generation: current, confirm_seconds: 0, issues: vec![], log });
    }
    let cfg = load_generation(sys, target).ok_or_else(|| anyhow!("generation {target} is no longer stored"))?;
    let generation = save_generation(sys, &state, &cfg)?;
    let mut log = vec![if expired {
        format!("Not confirmed in time: restoring generation {target}.")
    } else {
        format!("Restoring generation {target}.")
    }];
    let ok = activate(sys, &plugins::resolve(sys, &cfg), &mut log);
    state.generation = Some(generation);
    state.applied = true;
    state.pending = None;
    save_state(sys, &state)?;
    Ok(Outcome { ok, generation, confirm_seconds: 0, issues: vec![], log })
}

/// Re-activates the stored configuration, e.g. when the daemon starts after a
/// reboot. Files that are already right are left alone, so this mostly just
/// loads the full firewall ruleset.
pub fn reactivate(sys: &Sys) -> Result<Vec<String>> {
    let _guard = lock(sys)?;
    let cfg = load_config(sys)?;
    let resolved = plugins::resolve(sys, &cfg);
    let issues = validate(&resolved);
    if has_errors(&issues) {
        return Err(Invalid(issues).into());
    }
    let mut log = vec![];
    activate(sys, &resolved, &mut log);
    Ok(log)
}

/// Loads the firewall's rules again, complete with what is only known while
/// running, as applying does. For the console's "reload" of the firewall.
pub fn reload_firewall(sys: &Sys) -> Result<()> {
    let _guard = lock(sys)?;
    let cfg = load_config(sys)?;
    let resolved = plugins::resolve(sys, &cfg);
    let issues = validate(&resolved);
    if has_errors(&issues) {
        return Err(Invalid(issues).into());
    }
    if !sys.exec {
        return Ok(());
    }
    let mut log = vec![];
    if load_live_ruleset(sys, &resolved, &mut log) {
        Ok(())
    } else {
        bail!("{}", log.join("; "))
    }
}

// ---- checks before anything is touched --------------------------------------

fn precheck(sys: &Sys, cfg: &Resolved) -> Result<()> {
    cfg.ext.ensure_complete().map_err(|e| anyhow!(e))?;
    if !sys.exec {
        return Ok(());
    }
    // A key for an account that does not exist would never be read, and
    // would start working the day someone creates an account of that name.
    let mut accounts: Vec<&str> = cfg.system.ssh_keys.iter().map(|k| k.user.as_str()).collect();
    accounts.sort_unstable();
    accounts.dedup();
    for account in accounts {
        if !sys.run("getent", &["passwd", account]).ok {
            bail!("there is no account named {account} on this router, so the SSH key for it cannot be used. Choose an existing account for the key, or create the account first (`adduser {account}`)");
        }
    }
    // The list of who makes which network cards, for the Devices page. It is
    // only data, and nothing depends on it: a failure to fetch it is not a
    // reason to refuse a configuration.
    let platform = &cfg.platform;
    ensure_vendor_list(sys, platform);
    // Optional features bring their packages with them the first time they
    // are used. A plugin's come first: the firewall may name an account its
    // package creates, which has to exist before the ruleset is even checked.
    for (_, package) in &cfg.ext.packages {
        let names: Vec<&str> = package.packages.iter().map(String::as_str).collect();
        // A plugin is told which system this is and names that system's packages itself.
        install_packages(sys, platform, &package.program, &names)?;
    }
    if cfg.samba.enabled && cfg.samba.shares.iter().any(|s| s.s3.is_some()) {
        ensure_packages(sys, platform, "rclone", &["rclone", "fuse3"])?;
    }
    // The installer brings Suricata where the system has a package for it. Where it has none,
    // this says so now instead of leaving a service that cannot start to fail the apply.
    if cfg.ids.enabled {
        ensure_packages(sys, platform, "suricata", &["suricata"])?;
    }
    // The history of connections is read from the firewall's own tracking with this.
    if cfg.traffic.enabled {
        ensure_packages(sys, platform, "conntrack", &["conntrack"])?;
    }
    // Debian starts a service the moment its package is installed, with the
    // package's stock settings: MiniDLNA's announce it on every interface,
    // the upstream one included. These two are held back until Lignite's
    // settings are in place: a unit cannot be started while it is masked.
    let held = |program: &str, package: &str, unit: &str| -> Result<()> {
        if sys.has(program) {
            return Ok(());
        }
        let _ = sys.run("systemctl", &["mask", "--runtime", "--quiet", unit]);
        let installed = ensure_packages(sys, platform, program, &[package]);
        let _ = sys.run("systemctl", &["unmask", "--runtime", "--quiet", unit]);
        installed
    };
    if cfg.media.enabled {
        held(crate::media::PROGRAM, crate::media::PACKAGE, render::MINIDLNA_UNIT)?;
    }
    if cfg.ddns.enabled {
        held(crate::ddns::PROGRAM, crate::ddns::PACKAGE, lignite_core::ddns::DDCLIENT_UNIT)?;
    }
    // A Wi-Fi access point: hostapd runs it, iw tells what the radio can do,
    // and the radio rules of each country come in a package of their own,
    // without which the kernel allows little on 5 GHz. Debian would start
    // hostapd with its own (empty) settings; Lignite runs it under a service
    // of its own instead, so the package's is held back.
    if lignite_core::wifi::access_points(cfg).next().is_some() {
        held(lignite_core::wifi::PROGRAM, lignite_core::wifi::PACKAGE, "hostapd.service")?;
        ensure_packages(sys, platform, "iw", &["iw"])?;
        ensure_packages(sys, platform, "rfkill", &["rfkill"])?;
        if sys.exec && !["/lib/firmware", "/usr/lib/firmware"].iter().any(|dir| sys.list(dir).iter().any(|f| f.starts_with("regulatory.db"))) {
            // Nothing to find it by but its file, so it is asked for outright.
            let (installer, args) = platform.install_command(&["wireless-regdb"]);
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            if !sys.run(installer, &args).ok {
                err!("apply: the radio rules (wireless-regdb) could not be installed; 5 GHz channels may be refused until `{}` succeeds", platform.install_hint(&["wireless-regdb"]));
            }
        }
    }
    if cfg.samba.enabled && cfg.samba.discovery {
        ensure_packages(sys, platform, "avahi-daemon", &["avahi-daemon"])?;
        ensure_packages(sys, platform, platform.ws_discovery_program(), &["wsdd2"])?;
    }
    let files = render::render(cfg, &Runtime::default());
    let content = |path: &str| files.iter().find(|f| f.path == path).map(|f| f.content.as_str());

    if sys.has("nft") {
        let out = sys.run_input("nft", &["-c", "-f", "-"], content(render::NFTABLES_CONF));
        if !out.ok {
            bail!("nftables rejected the generated ruleset: {}", out.reason());
        }
    }
    ensure_runtime_files(sys);
    // Samba's settings name these files; they have to be there to be checked.
    crate::shares::placeholders(sys, cfg);
    sys.mkdir(CHECK_DIR, 0o700)?;
    let checks: [(&str, &str, &str, &[&str]); 3] = [
        ("dnsmasq", render::DNSMASQ_CONF, "dnsmasq.conf", &["--test", "--conf-file=/run/lignite/check/dnsmasq.conf"]),
        ("unbound-checkconf", render::UNBOUND_CONF, "unbound.conf", &["/run/lignite/check/unbound.conf"]),
        ("testparm", render::SMB_CONF, "smb.conf", &["-s", "/run/lignite/check/smb.conf"]),
    ];
    for (program, source, name, args) in checks {
        let Some(text) = content(source) else { continue };
        if !sys.has(program) {
            continue;
        }
        sys.write(&format!("{CHECK_DIR}/{name}"), text, 0o600)?;
        let out = sys.run(program, args);
        if !out.ok {
            bail!("{program} rejected the generated configuration: {}", out.reason());
        }
    }
    // Plugins name the programs that check their own files.
    for (id, check) in &cfg.ext.checks {
        let Some(text) = content(&check.file) else { continue };
        if !sys.has(&check.program) {
            continue;
        }
        let name = format!("{id}-{}", check.file.rsplit('/').next().unwrap_or("file"));
        let copy = format!("{CHECK_DIR}/{name}");
        sys.write(&copy, text, 0o600)?;
        let args: Vec<String> = check.args.iter().map(|a| a.replace("{file}", &copy).replace("{dir}", CHECK_DIR)).collect();
        let out = sys.run(&check.program, &args.iter().map(String::as_str).collect::<Vec<_>>());
        if !out.ok {
            bail!("{} rejected the configuration the {id} plugin generated: {}", check.program, out.reason());
        }
    }
    Ok(())
}

/// Installs the packages a feature needs, unless `program` is already there.
/// The names given are Debian's; each system has its own for the same thing,
/// or none. Like every package Lignite drives, they come straight from the
/// system's own repositories. Anything a package starts by itself is
/// configured and restarted, or stopped, later in the same apply.
pub(crate) fn ensure_packages(sys: &Sys, platform: &Platform, program: &str, packages: &[&str]) -> Result<()> {
    if sys.has(program) {
        return Ok(());
    }
    let mut native = vec![];
    for package in packages {
        match platform.package(package) {
            Some(name) => native.push(name),
            None => bail!("{program} is not installed, and {} has no package for it. Install {program} yourself and apply again, or switch off the feature that needs it.", platform.source_name()),
        }
    }
    install_packages(sys, platform, program, &native)
}

/// The same for packages already named as this system names them.
fn install_packages(sys: &Sys, platform: &Platform, program: &str, packages: &[&str]) -> Result<()> {
    if sys.has(program) {
        return Ok(());
    }
    let names = packages.join(" ");
    err!("apply: installing {names} from {}", platform.source_name());
    let (installer, args) = platform.install_command(packages);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut out = sys.run(installer, &args);
    if !out.ok && platform.may_refresh_lists() {
        // Package lists may simply be stale.
        let _ = sys.run("apt-get", &["update", "-q"]);
        out = sys.run(installer, &args);
    }
    if !out.ok || !sys.has(program) {
        bail!("{names} is not installed and could not be installed automatically ({}). Run `{}` on the router, then apply again.", out.reason(), platform.install_hint(packages));
    }
    Ok(())
}

/// Fetches the IEEE's list of network-card vendors from the system's
/// repositories if it is not there. One quiet attempt a day: a router that
/// cannot reach them should not spend every apply finding that out again.
fn ensure_vendor_list(sys: &Sys, platform: &Platform) {
    const TRIED: &str = "/var/lib/lignite/vendor-list-tried";
    if !sys.exec || crate::oui::Vendors::installed(sys) {
        return;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let last: u64 = sys.read(TRIED).and_then(|t| t.trim().parse().ok()).unwrap_or(0);
    if now.saturating_sub(last) < 86_400 {
        return;
    }
    let _ = sys.mkdir("/var/lib/lignite", 0o755);
    let _ = sys.write(TRIED, &format!("{now}\n"), 0o644);
    let Some(package) = platform.package(crate::oui::PACKAGE) else { return };
    err!("apply: installing {package} from {}, to name the vendors of devices", platform.source_name());
    let (installer, args) = platform.install_command(&[package]);
    let out = sys.run(installer, &args.iter().map(String::as_str).collect::<Vec<_>>());
    if !out.ok {
        err!("apply: {package} could not be installed ({}); devices will be listed without their vendors", out.reason());
    }
}

/// Files and directories services expect to exist before they start.
fn ensure_runtime_files(sys: &Sys) {
    let _ = sys.mkdir("/var/lib/lignite/dns", 0o755);
    let _ = sys.mkdir("/var/log/lignite", 0o755);
    if !sys.exists(render::BLOCKLIST_FILE) {
        let _ = sys.write(render::BLOCKLIST_FILE, "", 0o644);
    }
}

// ---- activation ----------------------------------------------------------------

struct Run<'a> {
    sys: &'a Sys,
    log: &'a mut Vec<String>,
    ok: bool,
}

impl Run<'_> {
    fn note(&mut self, text: impl Into<String>) {
        let text = text.into();
        err!("apply: {text}");
        self.log.push(text);
    }

    fn step(&mut self, what: &str, program: &str, args: &[&str]) -> bool {
        let began = std::time::Instant::now();
        let out = self.sys.run(program, args);
        // A step that keeps everyone waiting says so, so a slow apply or a
        // slow start can be traced to its cause.
        if began.elapsed() >= SLOW_STEP {
            self.note(format!("{what} took {} s", began.elapsed().as_secs()));
        }
        if !out.ok {
            self.ok = false;
            self.note(format!("{what} failed: {}", out.reason()));
        }
        out.ok
    }

    fn quiet(&self, program: &str, args: &[&str]) -> bool {
        self.sys.run(program, args).ok
    }

    /// Brings a unit to the wanted state, restarting it when its files changed.
    fn unit(&mut self, unit: &str, wanted: bool, changed: bool) {
        let active = self.quiet("systemctl", &["is-active", "--quiet", unit]);
        let enabled = self.quiet("systemctl", &["is-enabled", "--quiet", unit]);
        if wanted {
            if !enabled {
                self.step(&format!("enabling {unit}"), "systemctl", &["enable", "--quiet", unit]);
            }
            if (!active || changed)
                && self.step(&format!("restarting {unit}"), "systemctl", &["restart", unit]) {
                    self.note(format!("{unit} restarted"));
                }
        } else if (active || enabled)
            && self.step(&format!("stopping {unit}"), "systemctl", &["disable", "--quiet", "--now", unit]) {
                self.note(format!("{unit} stopped and disabled"));
            }
    }
}

fn activate(sys: &Sys, cfg: &Resolved, log: &mut Vec<String>) -> bool {
    // With a switched-on plugin's part missing, what would be written could
    // let out exactly what the plugin was there to hold. Leave things be.
    if let Err(why) = cfg.ext.ensure_complete() {
        log.push(format!("NOT activated: {why}. The router keeps running what it had."));
        return false;
    }
    let mut run = Run { sys, log, ok: true };
    ensure_runtime_files(sys);
    vpn::ensure_keys(sys, cfg, &mut |m| run.note(m));

    // 1. Files.
    backup_once(sys, render::RESOLV_CONF);
    let files = render::render(cfg, &Runtime::default());
    let mut changed: HashSet<Subsystem> = HashSet::new();
    // Plugins whose own files changed: their services have to notice.
    let mut changed_plugins: HashSet<&str> = HashSet::new();
    let mut unit_files_changed = false;
    // Key files are read at every login, so only a change to the SSH
    // server's own setting needs the server to re-read anything.
    let mut sshd_setting_changed = false;
    // Whether any network is about to get a different share of the
    // provider's IPv6 block than it has now (or none, or its first).
    let mut ipv6_moved = false;
    for f in &files {
        if f.subsystem == Subsystem::Networkd {
            let before = sys.read(&f.path).unwrap_or_default();
            ipv6_moved |= nic::delegation(&before) != nic::delegation(&f.content);
        }
        match sys.write(&f.path, &f.content, f.mode) {
            Ok(true) => {
                changed.insert(f.subsystem);
                changed_plugins.extend(f.plugin.as_deref());
                sshd_setting_changed |= f.path == render::SSHD_DROPIN;
                unit_files_changed |= f.path.starts_with("/etc/systemd/system/");
                run.note(format!("wrote {}", f.path));
            }
            Ok(false) => {}
            Err(e) => {
                run.ok = false;
                run.note(format!("could not write {}: {e}", f.path));
            }
        }
    }
    // Who shares that act as their folder's owner act as: known only by
    // looking at the folders, so not among the files above.
    if crate::shares::sync(sys, cfg) {
        changed.insert(Subsystem::Samba);
        run.note("updated who file shares act as");
    }
    let wanted: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let mut stale_devices = vec![];
    for name in sys.list(render::NETWORKD_DIR) {
        let path = format!("{}/{name}", render::NETWORKD_DIR);
        if name.starts_with(render::NETWORKD_PREFIX) && !wanted.contains(path.as_str()) {
            // A network that is going away may have held a share too.
            ipv6_moved |= !nic::delegation(&sys.read(&path).unwrap_or_default()).is_empty();
        }
        if name.starts_with(render::NETWORKD_PREFIX) && !wanted.contains(path.as_str()) && sys.remove(&path).unwrap_or(false) {
            changed.insert(Subsystem::Networkd);
            run.note(format!("removed {path}"));
            if let Some(dev) = name.strip_prefix(render::NETWORKD_PREFIX).and_then(|n| n.strip_suffix(".netdev")) {
                stale_devices.push(dev.to_string());
            }
        }
    }
    // The SSH server reads a key file as the account logging in, so that
    // account must be able to enter the directory, whatever the default
    // permissions of the process writing it. A directory it cannot enter
    // makes every key fail without a word in the server's log.
    if wanted.iter().any(|p| p.starts_with(render::SSH_KEYS_DIR)) {
        if let Err(e) = sys.mkdir(render::SSH_KEYS_DIR, 0o755) {
            run.ok = false;
            run.note(format!("could not set permissions on {}: {e}", render::SSH_KEYS_DIR));
        }
    }
    // SSH keys: the file of an account that has none left, and the server
    // setting once no key is left at all.
    for name in sys.list(render::SSH_KEYS_DIR) {
        let path = format!("{}/{name}", render::SSH_KEYS_DIR);
        if !wanted.contains(path.as_str()) && sys.remove(&path).unwrap_or(false) {
            changed.insert(Subsystem::Ssh);
            run.note(format!("removed {path}"));
        }
    }
    if !wanted.contains(render::SSHD_DROPIN) && sys.remove(render::SSHD_DROPIN).unwrap_or(false) {
        changed.insert(Subsystem::Ssh);
        sshd_setting_changed = true;
        run.note(format!("removed {}", render::SSHD_DROPIN));
    }
    for path in render::OPTIONAL_FILES {
        if !wanted.contains(path) && sys.remove(path).unwrap_or(false) {
            changed.insert(Subsystem::Suricata);
            unit_files_changed |= path.starts_with("/etc/systemd/system/");
            run.note(format!("removed {path}"));
        }
    }
    // S3 shares: the rclone configuration holds the access keys, so it is
    // written here rather than rendered with the other files. Mount units
    // left over from shares that no longer exist are stopped and removed.
    let s3_shares: Vec<&lignite_core::config::Share> = if cfg.samba.enabled { cfg.samba.shares.iter().filter(|s| s.s3.is_some()).collect() } else { vec![] };
    let mut without_key: Vec<String> = vec![];
    if !s3_shares.is_empty() || sys.exists(render::RCLONE_CONF) {
        match s3::write_conf(sys, cfg) {
            Ok((conf_changed, missing)) => {
                if conf_changed {
                    changed.insert(Subsystem::S3);
                }
                without_key = missing;
            }
            Err(e) => {
                run.ok = false;
                run.note(format!("could not write {}: {e}", render::RCLONE_CONF));
            }
        }
    }
    for name in sys.list(render::UNIT_DIR) {
        let path = format!("{}/{name}", render::UNIT_DIR);
        if name.starts_with(render::S3_UNIT_PREFIX) && name.ends_with(".service") && !wanted.contains(path.as_str()) {
            let _ = sys.run("systemctl", &["disable", "--quiet", "--now", &name]);
            if sys.remove(&path).unwrap_or(false) {
                unit_files_changed = true;
                run.note(format!("removed {path} (its buffer under /var/cache/lignite/s3 is kept)"));
            }
        }
    }
    // Access points that are gone: each is stopped, and its settings removed.
    // The service they all ran under goes with the last of them.
    for name in sys.list(lignite_core::wifi::HOSTAPD_DIR) {
        let path = format!("{}/{name}", lignite_core::wifi::HOSTAPD_DIR);
        let Some(ifname) = name.strip_suffix(".conf") else { continue };
        if !wanted.contains(path.as_str()) {
            let _ = sys.run("systemctl", &["disable", "--quiet", "--now", &lignite_core::wifi::unit(ifname)]);
            if sys.remove(&path).unwrap_or(false) {
                run.note(format!("removed {path}: {ifname} is no longer an access point"));
            }
        }
    }
    let ap_template = format!("{}/{}", render::UNIT_DIR, lignite_core::wifi::UNIT_TEMPLATE);
    if !wanted.contains(ap_template.as_str()) && sys.remove(&ap_template).unwrap_or(false) {
        unit_files_changed = true;
    }
    for id in crate::wifi::forget_orphans(sys, cfg) {
        run.note(format!("Wi-Fi: removed the stored passphrase of the deleted access point {id}"));
    }
    // Dynamic DNS: ddclient's settings hold the passwords and tokens, so they
    // are written here rather than rendered with the other files.
    let mut ddns_changed = false;
    let mut ddns_ready = false;
    if cfg.ddns.enabled {
        match crate::ddns::write_conf(sys, cfg, cfg.platform.ddclient_conf()) {
            Ok((file_changed, missing)) => {
                ddns_changed = file_changed;
                ddns_ready = missing.len() < cfg.ddns.entries.len();
                if file_changed {
                    run.note(format!("wrote {}", cfg.platform.ddclient_conf()));
                }
                for e in cfg.ddns.entries.iter().filter(|e| missing.contains(&e.id)) {
                    run.note(format!("dynamic DNS: no password or token is stored for {}, so it is not being updated. Enter it on the DNS page", e.hostnames.join(", ")));
                }
            }
            Err(e) => {
                run.ok = false;
                run.note(format!("could not write {}: {e}", cfg.platform.ddclient_conf()));
            }
        }
    }
    for id in crate::ddns::forget_orphans(sys, cfg) {
        run.note(format!("dynamic DNS: removed the stored password of the deleted account {id}"));
    }
    for tunnel in &cfg.vpn.wireguard {
        // systemd-networkd reads the netdev (and the key it names) as its own user.
        let netdev = format!("{}/{}{}.netdev", render::NETWORKD_DIR, render::NETWORKD_PREFIX, tunnel.interface);
        let _ = sys.run("chgrp", &["systemd-network", &sys.path(&netdev).to_string_lossy()]);
    }

    if !sys.exec {
        run.note("dry run: files written, no service touched");
        return run.ok;
    }

    // 2. Kernel settings and the firewall come first, so nothing below is ever
    //    reachable unfiltered.
    if changed.contains(&Subsystem::Sysctl) {
        // `-e`: a setting for a port that is not there right now (an upstream
        // USB adapter that is unplugged) is passed over, not an error.
        run.step("loading kernel settings", "sysctl", &["-e", "-q", "-p", render::SYSCTL_CONF]);
    }
    if unit_files_changed {
        run.step("reloading systemd units", "systemctl", &["daemon-reload"]);
    }
    if changed.contains(&Subsystem::System) {
        // Through the kernel setting: the `hostname` program is not part of
        // every system (Arch has it in a package a plain install leaves out).
        run.step("setting hostname", "sysctl", &["-q", "-w", &format!("kernel.hostname={}", cfg.system.hostname)]);
    }
    if !run.step("loading firewall", "nft", &["-f", render::NFTABLES_CONF]) {
        run.note("The firewall was NOT loaded; fix this before trusting the router.");
    } else if sys.exec {
        note_firewall_loaded(sys);
    }
    run.unit("nftables.service", true, false);

    // 3. Interfaces.
    take_over_networking(&mut run);
    // Access points first: a radio has no link, and so gets no address,
    // until its access point is running. Each needs its passphrase, and its
    // radio to be there; one whose radio is unplugged starts when it appears.
    for (n, ap) in lignite_core::wifi::access_points(cfg) {
        let unit = lignite_core::wifi::unit(&n.interface);
        if !crate::wifi::ready(sys, ap) {
            run.note(format!("Wi-Fi: no passphrase is stored for {}, so its access point is not started. Enter it on the Networks page", ap.ssid));
            run.unit(&unit, false, false);
        } else if sys.exists(&format!("/sys/class/net/{}", n.interface)) {
            run.unit(&unit, true, changed.contains(&Subsystem::AccessPoint));
        } else {
            if !run.quiet("systemctl", &["is-enabled", "--quiet", &unit]) {
                run.step(&format!("enabling {unit}"), "systemctl", &["enable", "--quiet", &unit]);
            }
            run.note(format!("Wi-Fi: {} is not there right now; the access point {} starts when it is plugged in", n.interface, ap.ssid));
        }
    }
    let networkd_active = run.quiet("systemctl", &["is-active", "--quiet", "systemd-networkd.service"]);
    run.unit("systemd-networkd.service", true, false);
    if networkd_active && changed.contains(&Subsystem::Networkd) {
        for dev in &stale_devices {
            if sys.exists(&format!("/sys/class/net/{dev}")) {
                run.step(&format!("removing interface {dev}"), "ip", &["link", "delete", dev]);
            }
        }
        if ipv6_moved {
            // systemd-networkd hands the block out afresh when the networks
            // are reconfigured below, but leaves the address and route a
            // network had before. Clear every local network first, so the
            // block ends up where the configuration says and nowhere else.
            for zone in cfg.zones().iter().filter(|z| z.kind == lignite_core::config::ZoneKind::Lan) {
                if let Some(done) = nic::clear_stale_ipv6(sys, &zone.ifname) {
                    run.note(done);
                }
            }
        }
        run.step("reloading network configuration", "networkctl", &["reload"]);
        for zone in cfg.zones() {
            if sys.exists(&format!("/sys/class/net/{}", zone.ifname)) {
                let _ = sys.run("networkctl", &["reconfigure", &zone.ifname]);
            }
        }
        run.note("network configuration reloaded");
    }
    wait_for_interfaces(sys, cfg);
    // The link drop-in sets the ports' receive rings from the next boot on;
    // this makes it true now. A port that is already large enough is left
    // alone, so it only ever restarts a port once.
    for port in nic::ports(cfg) {
        if let Some(done) = nic::ensure_rx_ring(sys, &port) {
            run.note(done);
        }
    }

    // A local network that does not take part in IPv6 must not keep an
    // address from a block it was given earlier; see `clear_stale_ipv6`.
    let takes_part: HashSet<String> = cfg.ipv6_networks().iter().map(|n| n.ifname()).collect();
    for zone in cfg.zones().iter().filter(|z| z.kind == lignite_core::config::ZoneKind::Lan && !takes_part.contains(&z.ifname)) {
        if let Some(done) = nic::clear_stale_ipv6(sys, &zone.ifname) {
            run.note(done);
        }
    }

    // 4. The full ruleset, now that devices exist.
    load_live_ruleset(sys, cfg, run.log);

    // 5. Services. Those a plugin wants first come first: when the router's
    //    own traffic depends on one (Tor), nothing else on the router
    //    reaches the internet until it is up. A unit that only exists once
    //    its package is installed is left alone until then.
    let plugin_units = |run: &mut Run, first: bool| {
        for (id, service) in cfg.ext.services.iter().filter(|(_, s)| s.first == first) {
            if service.wanted || service.if_installed.as_deref().is_none_or(|program| sys.has(program)) {
                run.unit(&service.unit, service.wanted, changed_plugins.contains(id.as_str()));
            }
        }
    };
    plugin_units(&mut run, true);
    run.unit("unbound.service", cfg.ext.effects.dns_upstream.is_none(), changed.contains(&Subsystem::Unbound));
    run.unit("dnsmasq.service", true, changed.contains(&Subsystem::Dnsmasq));
    run.unit(cfg.platform.unit(Unit::Nmb), false, false);
    // Buckets are mounted before the file server offers them.
    for share in &s3_shares {
        let unit = share.mount_unit();
        if without_key.contains(&share.name) {
            run.note(format!("share {} has no access key stored yet, so its bucket is not mounted", share.name));
            run.unit(&unit, false, false);
        } else {
            run.unit(&unit, true, changed.contains(&Subsystem::S3));
        }
    }
    run.unit(cfg.platform.unit(Unit::Smb), cfg.samba.enabled, changed.contains(&Subsystem::Samba));
    // Announcing the file server. These units only exist once their packages do.
    let announce = cfg.samba.enabled && cfg.samba.discovery;
    if announce || sys.has("avahi-daemon") {
        if !announce {
            run.unit("avahi-daemon.socket", false, false);
        }
        run.unit("avahi-daemon.service", announce, changed.contains(&Subsystem::Discovery));
    }
    if announce || sys.has(cfg.platform.ws_discovery_program()) {
        run.unit(cfg.platform.unit(Unit::WsDiscovery), announce, changed.contains(&Subsystem::Discovery));
    }
    // Dynamic DNS runs only while there is something it can sign in for.
    if cfg.ddns.enabled || sys.has(crate::ddns::PROGRAM) {
        run.unit(lignite_core::ddns::DDCLIENT_UNIT, cfg.ddns.enabled && ddns_ready, ddns_changed);
    }
    // The media server. Its unit only exists once its package does.
    if cfg.media.enabled || sys.has(crate::media::PROGRAM) {
        run.unit(render::MINIDLNA_UNIT, cfg.media.enabled, changed.contains(&Subsystem::Media));
    }
    if cfg.media.enabled {
        for folder in &cfg.media.folders {
            if let Some(note) = crate::media::folder_note(&folder.path, crate::media::folder_state(sys, &folder.path)) {
                run.note(note);
            }
        }
    }
    if cfg.ids.enabled {
        let have_rules = sys.exists("/var/lib/suricata/rules/suricata.rules");
        if !have_rules || changed.contains(&Subsystem::Suricata) {
            run.note("updating intrusion-detection rules (this can take a minute)");
            if !sys.run("suricata-update", &["--no-test", "--no-reload"]).ok && !have_rules {
                run.ok = false;
                run.note("could not download detection rules; Suricata will not start until `suricata-update` succeeds");
            }
        }
    }
    run.unit("suricata.service", cfg.ids.enabled, changed.contains(&Subsystem::Suricata));
    plugin_units(&mut run, false);
    if sshd_setting_changed {
        reload_sshd(&mut run, cfg.platform.unit(Unit::Ssh), !cfg.system.ssh_keys.is_empty(), !cfg.system.ssh_password_login);
    }
    run.ok
}

/// Has the SSH server pick up a change to its settings, and checks that
/// what Lignite asked for is really in effect. The server is never
/// restarted, and a configuration it rejects is never loaded: sessions in
/// progress, and the way back in, are left alone.
fn reload_sshd(run: &mut Run, ssh_unit: &str, keys_wanted: bool, passwords_off: bool) {
    if !run.sys.has("sshd") {
        run.note("the SSH server is not installed, so the SSH settings are stored but have no effect yet");
        return;
    }
    if !run.step("checking the SSH server's configuration", "sshd", &["-t"]) {
        run.note("the SSH server keeps its previous settings until its configuration is valid");
        return;
    }
    if run.quiet("systemctl", &["is-active", "--quiet", ssh_unit]) {
        run.step("reloading the SSH server", "systemctl", &["reload", ssh_unit]);
    }
    // The server takes the first value it reads for a setting; another file
    // under sshd_config.d sorted before Lignite's would win. Ask the server.
    let effective = run.sys.run("sshd", &["-T"]);
    if !effective.ok {
        return;
    }
    for line in effective_ssh_report(&effective.stdout, keys_wanted, passwords_off) {
        if line.starts_with("WARNING") {
            run.ok = false;
        }
        run.note(line);
    }
}

/// Compares what the SSH server says its settings are (`sshd -T`) with what
/// the configuration asked for. Lines starting with `WARNING` mean the
/// server is not doing what the console shows.
fn effective_ssh_report(sshd_t: &str, keys_wanted: bool, passwords_off: bool) -> Vec<String> {
    // Setting names are printed in lower case by older servers and as written by newer ones.
    let value = |name: &str| sshd_t.lines().find_map(|l| l.split_once(' ').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_ascii_lowercase()));
    let mut out = vec![];
    if keys_wanted {
        if sshd_t.contains(render::SSH_KEYS_DIR) {
            out.push("the SSH server reads the keys added in the console".to_string());
        } else {
            out.push(format!(
                "WARNING: the SSH server is not reading keys from {}: another setting of AuthorizedKeysFile in /etc/ssh takes precedence over Lignite's. Keys added in the console will not work until that is removed",
                render::SSH_KEYS_DIR
            ));
        }
    }
    let passwords = value("passwordauthentication").unwrap_or_default();
    let interactive = value("kbdinteractiveauthentication").unwrap_or_default();
    if passwords_off {
        if passwords == "no" && interactive != "yes" {
            out.push("password logins over SSH are off: keys only".to_string());
        } else {
            out.push("WARNING: password logins over SSH are still accepted: another setting in /etc/ssh takes precedence over Lignite's. Remove it, or passwords stay usable whatever the console shows".to_string());
        }
    } else if passwords == "yes" {
        out.push("password logins over SSH are allowed".to_string());
    }
    out
}

/// One-time hand-over from Debian's ifupdown (or NetworkManager) to
/// systemd-networkd. The previous `/etc/network/interfaces` is kept beside it.
fn take_over_networking(run: &mut Run) {
    if run.sys.read(INTERFACES).is_some_and(|t| !t.contains(MARK)) {
        if run.quiet("systemctl", &["is-active", "--quiet", "networking.service"]) {
            run.step("stopping ifupdown", "systemctl", &["stop", "networking.service"]);
        }
        backup_once(run.sys, INTERFACES);
        let ours = format!("{MARK}: interfaces are configured by systemd-networkd.\n# The previous file is saved as interfaces{BACKUP_SUFFIX}.\nauto lo\niface lo inet loopback\n");
        match run.sys.write(INTERFACES, &ours, 0o644) {
            Ok(_) => run.note("took over network configuration from ifupdown"),
            Err(e) => run.note(format!("could not rewrite {INTERFACES}: {e}")),
        }
    }
    for unit in ["NetworkManager.service", "dhcpcd.service", "systemd-resolved.service"] {
        let active = run.quiet("systemctl", &["is-active", "--quiet", unit]);
        let enabled = run.quiet("systemctl", &["is-enabled", "--quiet", unit]);
        if active || enabled {
            // Written down first: if this apply is not kept, these are what
            // gave the machine its network, and they have to come back.
            if run.sys.exec {
                remember_taken_over(run.sys, unit, enabled, active);
            }
            run.step(&format!("disabling {unit}"), "systemctl", &["disable", "--quiet", "--now", unit]);
            run.note(format!("{unit} disabled (Lignite manages this instead)"));
        }
    }
}

/// A service that ran this machine's network before Lignite, and how
/// Lignite found it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TakenOver {
    unit: String,
    enabled: bool,
    active: bool,
}

fn taken_over(sys: &Sys) -> Vec<TakenOver> {
    sys.read(TAKEN_OVER_PATH).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Keeps the first sighting of a unit: later applies find it already off.
fn remember_taken_over(sys: &Sys, unit: &str, enabled: bool, active: bool) {
    let mut list = taken_over(sys);
    if list.iter().any(|t| t.unit == unit) {
        return;
    }
    list.push(TakenOver { unit: unit.to_string(), enabled, active });
    if let Ok(text) = serde_json::to_string_pretty(&list) {
        let _ = sys.write(TAKEN_OVER_PATH, &text, 0o600);
    }
}

/// Gives the network back to the services Lignite switched off when it took
/// over. True when at least one of them is running again.
fn hand_back_services(run: &mut Run, ifupdown_restored: bool) -> bool {
    let mut list = taken_over(run.sys);
    // A machine taken over before this was written down, with nothing else to
    // return to: a NetworkManager that is installed and switched off is the
    // likeliest thing to have run its network, and better than no network.
    const GUESS: &str = "NetworkManager.service";
    if list.is_empty() && !ifupdown_restored && run.quiet("systemctl", &["cat", GUESS]) && !run.quiet("systemctl", &["is-enabled", "--quiet", GUESS]) {
        run.note(format!("nothing says what ran this machine's network before Lignite; {GUESS} is installed and switched off, so it is started"));
        list.push(TakenOver { unit: GUESS.to_string(), enabled: true, active: true });
    }
    let mut any = false;
    for t in &list {
        let args: &[&str] = if t.enabled { &["enable", "--quiet", "--now", &t.unit] } else { &["start", &t.unit] };
        if run.step(&format!("starting {} again", t.unit), "systemctl", args) {
            run.note(format!("{} is running again, as before Lignite", t.unit));
            any = true;
        }
    }
    let _ = run.sys.remove(TAKEN_OVER_PATH);
    any
}

const BACKUP_SUFFIX: &str = ".pre-lignite";
const INTERFACES: &str = "/etc/network/interfaces";
const MARK: &str = "# Managed by Lignite";

/// Keeps the first non-Lignite version of a file so it can be put back.
fn backup_once(sys: &Sys, path: &str) {
    let backup = format!("{path}{BACKUP_SUFFIX}");
    if let Some(text) = sys.read(path).filter(|t| !t.contains("Generated by Lignite") && !t.contains(MARK)) {
        if !sys.exists(&backup) {
            let _ = sys.write(&backup, &text, 0o644);
        }
    }
}

fn restore_backup(sys: &Sys, path: &str) -> bool {
    let backup = format!("{path}{BACKUP_SUFFIX}");
    match sys.read(&backup) {
        Some(text) => sys.write(path, &text, 0o644).is_ok() && sys.remove(&backup).is_ok(),
        None => false,
    }
}

/// Undoes a first activation: removes Lignite's firewall and interfaces and
/// gives the machine back to the network setup it had before.
fn deactivate(sys: &Sys, log: &mut Vec<String>) -> bool {
    let mut run = Run { sys, log, ok: true };
    let cfg = load_config(sys).ok();
    let platform = plugins::platform(sys);
    let mut created = vec![];
    for name in sys.list(render::NETWORKD_DIR) {
        if let Some(rest) = name.strip_prefix(render::NETWORKD_PREFIX) {
            if let Some(dev) = rest.strip_suffix(".netdev") {
                created.push(dev.to_string());
            }
            let _ = sys.remove(&format!("{}/{name}", render::NETWORKD_DIR));
        }
    }
    // Keys added in the console go with the rest of Lignite's configuration.
    for name in sys.list(render::SSH_KEYS_DIR) {
        let _ = sys.remove(&format!("{}/{name}", render::SSH_KEYS_DIR));
    }
    let _ = std::fs::remove_dir(sys.path(render::SSH_KEYS_DIR));
    if sys.remove(render::SSHD_DROPIN).unwrap_or(false) && sys.exec && sys.run("sshd", &["-t"]).ok {
        let _ = sys.run("systemctl", &["reload", platform.unit(Unit::Ssh)]);
    }
    for dropin in [render::LINK_DROPIN, render::WAIT_ONLINE_DROPIN] {
        let _ = sys.remove(dropin);
        if let Some(dir) = sys.path(dropin).parent() {
            // Only goes if nothing else was put there.
            let _ = std::fs::remove_dir(dir);
        }
    }
    let restored = restore_backup(sys, INTERFACES);
    restore_backup(sys, render::RESOLV_CONF);
    if !sys.exec {
        run.note("dry run: files restored, no service touched");
        return run.ok;
    }
    for name in sys.list(render::UNIT_DIR) {
        if name.starts_with(render::S3_UNIT_PREFIX) && name.ends_with(".service") {
            run.unit(&name, false, false);
        }
    }
    for name in sys.list(lignite_core::wifi::HOSTAPD_DIR) {
        if let Some(ifname) = name.strip_suffix(".conf") {
            run.unit(&lignite_core::wifi::unit(ifname), false, false);
        }
    }
    for unit in ["suricata.service", platform.unit(Unit::Smb), render::MINIDLNA_UNIT, lignite_core::ddns::DDCLIENT_UNIT, "dnsmasq.service", "unbound.service"] {
        run.unit(unit, false, false);
    }
    // Whatever plugins had running goes too.
    if let Some(cfg) = &cfg {
        for (_, service) in &plugins::resolve(sys, cfg).ext.services {
            if service.if_installed.as_deref().is_none_or(|program| sys.has(program)) {
                run.unit(&service.unit, false, false);
            }
        }
    }
    let _ = sys.run("nft", &["delete", "table", "inet", "lignite"]);
    run.unit("nftables.service", false, false);
    run.unit("systemd-networkd.service", false, false);
    let _ = sys.run("systemctl", &["stop", "systemd-networkd.socket"]);
    for dev in &created {
        let _ = sys.run("ip", &["link", "delete", dev]);
    }
    for zone in cfg.iter().flat_map(|c| c.zones()) {
        let _ = sys.run("ip", &["-4", "addr", "flush", "dev", &zone.ifname, "scope", "global"]);
    }
    if restored && run.step("restarting ifupdown", "systemctl", &["restart", "networking.service"]) {
        run.note("previous network configuration restored");
    }
    let handed_back = hand_back_services(&mut run, restored);
    if !restored && !handed_back {
        run.note("no earlier network configuration was saved; interfaces are left unconfigured");
    }
    run.ok
}

fn wait_for_interfaces(sys: &Sys, cfg: &Config) {
    let names: Vec<String> = cfg.zones().into_iter().map(|z| z.ifname).collect();
    for _ in 0..20 {
        if names.iter().all(|n| sys.exists(&format!("/sys/class/net/{n}"))) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

fn load_live_ruleset(sys: &Sys, cfg: &Resolved, log: &mut Vec<String>) -> bool {
    let rt = Runtime {
        flow_devices: cfg.flow_candidates().into_iter().filter(|d| sys.exists(&format!("/sys/class/net/{d}"))).collect(),
        portal_sessions: portal_sessions(sys).into_iter().collect() };
    let out = sys.run_input("nft", &["-f", "-"], Some(&render::live_ruleset(cfg, &rt)));
    if !out.ok {
        log.push(format!("full ruleset not loaded ({}); the boot ruleset stays active, without flow offload", out.reason()));
    } else if !out.skipped {
        note_firewall_loaded(sys);
    }
    out.ok
}

/// Notes when the firewall's rules were loaded, for the list of services.
fn note_firewall_loaded(sys: &Sys) {
    let _ = sys.write(crate::services::FIREWALL_LOADED, &now().to_string(), 0o644);
}

/// Signed-in captive-portal clients and the seconds they have left.
pub fn portal_sessions(sys: &Sys) -> HashMap<Ipv4Addr, u64> {
    let stored: HashMap<String, u64> = sys.read(PORTAL_SESSIONS_PATH).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let t = now();
    stored.into_iter().filter_map(|(ip, expiry)| Some((ip.parse().ok()?, expiry.checked_sub(t).filter(|s| *s > 0)?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_what_the_ssh_server_is_really_doing() {
        let keys = format!("authorizedkeysfile .ssh/authorized_keys .ssh/authorized_keys2 {}/%u", render::SSH_KEYS_DIR);
        let server = |passwords: &str, interactive: &str, with_keys: bool| format!("port 22\n{}\npasswordauthentication {passwords}\nkbdinteractiveauthentication {interactive}\n", if with_keys { keys.as_str() } else { "authorizedkeysfile .ssh/authorized_keys" });
        let warns = |lines: &[String]| lines.iter().filter(|l| l.starts_with("WARNING")).count();

        // Everything as asked.
        let ok = effective_ssh_report(&server("no", "no", true), true, true);
        assert_eq!((ok.len(), warns(&ok)), (2, 0), "{ok:?}");
        assert!(ok[1].contains("keys only"));
        // Passwords were meant to be off, but something else on the router keeps them on.
        let still_on = effective_ssh_report(&server("yes", "no", true), true, true);
        assert!(still_on.iter().any(|l| l.starts_with("WARNING: password logins over SSH are still accepted")), "{still_on:?}");
        // Off directly but still offered through the challenge-and-response route.
        assert_eq!(warns(&effective_ssh_report(&server("no", "yes", true), true, true)), 1);
        // The keys directory is not what the server reads.
        let no_keys = effective_ssh_report(&server("yes", "no", false), true, false);
        assert!(no_keys[0].starts_with("WARNING: the SSH server is not reading keys"), "{no_keys:?}");
        // Passwords allowed and no keys: one plain line, no warning.
        assert_eq!(effective_ssh_report(&server("yes", "no", false), false, false), ["password logins over SSH are allowed"]);
        // Newer servers print setting names as written.
        let newer = format!("AuthorizedKeysFile {}/%u\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n", render::SSH_KEYS_DIR);
        assert_eq!(warns(&effective_ssh_report(&newer, true, true)), 0);
        assert_eq!(effective_ssh_report(&newer, true, true).len(), 2);
    }

    fn scratch(name: &str) -> Sys {
        let dir = std::env::temp_dir().join(format!("lignite-apply-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Sys::new(Some(dir), false)
    }

    #[test]
    fn what_ran_the_network_before_is_written_down_once_and_handed_back() {
        let sys = scratch("taken-over");
        assert!(taken_over(&sys).is_empty());
        remember_taken_over(&sys, "NetworkManager.service", true, true);
        remember_taken_over(&sys, "systemd-resolved.service", false, true);
        // A later apply finds it switched off; the first sighting stays.
        remember_taken_over(&sys, "NetworkManager.service", false, false);
        assert_eq!(
            taken_over(&sys),
            [TakenOver { unit: "NetworkManager.service".into(), enabled: true, active: true }, TakenOver { unit: "systemd-resolved.service".into(), enabled: false, active: true }]
        );
        let mut log = vec![];
        let mut run = Run { sys: &sys, log: &mut log, ok: true };
        assert!(hand_back_services(&mut run, false));
        assert!(run.ok);
        assert_eq!(log, ["NetworkManager.service is running again, as before Lignite", "systemd-resolved.service is running again, as before Lignite"]);
        // Handed back once: the note goes with it.
        assert!(taken_over(&sys).is_empty());
    }

    #[test]
    fn apply_confirm_and_rollback_in_a_scratch_root() {
        let sys = scratch("flow");
        let first = Config::demo();

        // First apply is provisional as well: letting it lapse hands the
        // machine back to the setup that was there before.
        sys.write("/etc/network/interfaces", "auto eno1\niface eno1 inet dhcp\n", 0o644).unwrap();
        sys.write("/etc/resolv.conf", "nameserver 192.0.2.53\n", 0o644).unwrap();
        let out = apply(&sys, &first, Some(60)).unwrap();
        assert!(out.ok && out.generation == 1 && out.confirm_seconds > 0);
        assert_eq!(load_state(&sys).pending.unwrap().previous_generation, PRE_LIGNITE);
        assert!(sys.read("/etc/resolv.conf").unwrap().contains("127.0.0.1"));
        let mut state = load_state(&sys);
        state.pending.as_mut().unwrap().deadline = now() - 1;
        save_state(&sys, &state).unwrap();
        let out = rollback_if_expired(&sys).unwrap().expect("first activation is undone");
        assert_eq!(out.generation, 1);
        assert!(!load_state(&sys).applied);
        assert_eq!(sys.read("/etc/resolv.conf").unwrap(), "nameserver 192.0.2.53\n");
        assert!(sys.list("/etc/systemd/network").is_empty());

        // Apply again and keep it this time.
        let out = apply(&sys, &first, Some(60)).unwrap();
        assert_eq!(out.generation, 2);
        confirm(&sys).unwrap();
        assert!(sys.read("/etc/nftables.conf").unwrap().contains("rule:01"));
        assert!(sys.exists("/etc/systemd/network/10-lignite-enp1s0f1.30.netdev"));

        // Second apply removes a VLAN and is provisional.
        let mut second = first.clone();
        second.networks.retain(|n| n.name != "IoT");
        second.rules.retain(|r| r.source != "IoT");
        let out = apply(&sys, &second, Some(60)).unwrap();
        assert!(out.generation == 3 && out.confirm_seconds > 0);
        assert!(!sys.exists("/etc/systemd/network/10-lignite-enp1s0f1.30.netdev"));
        assert_eq!(load_state(&sys).pending.unwrap().previous_generation, 2);
        assert!(rollback_if_expired(&sys).unwrap().is_none(), "window still open");

        // Let the window lapse: the first configuration comes back as generation 3.
        let mut state = load_state(&sys);
        state.pending.as_mut().unwrap().deadline = now() - 1;
        save_state(&sys, &state).unwrap();
        let out = rollback_if_expired(&sys).unwrap().expect("expired window rolls back");
        assert_eq!(out.generation, 4);
        assert_eq!(load_config(&sys).unwrap(), first);
        assert!(sys.exists("/etc/systemd/network/10-lignite-enp1s0f1.30.netdev"));
        assert!(load_state(&sys).pending.is_none());

        // A confirmed change sticks.
        apply(&sys, &second, Some(60)).unwrap();
        confirm(&sys).unwrap();
        assert!(rollback_if_expired(&sys).unwrap().is_none());
        assert_eq!(load_config(&sys).unwrap(), second);

        // Invalid configurations never reach the disk.
        let mut bad = second.clone();
        bad.networks[1].management = false;
        let err = apply(&sys, &bad, None).unwrap_err();
        assert!(err.downcast_ref::<Invalid>().is_some());
        assert_eq!(load_config(&sys).unwrap(), second);
        let _ = std::fs::remove_dir_all(&sys.root);
    }
}
