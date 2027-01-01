//! The services Lignite runs, for the console: which there are on this
//! router, whether each is running and since when, and restarting one.
//!
//! Only what the configuration has in use is listed, and only what is listed
//! can be restarted: the console never names a unit of its own choosing.
//! Three are not restarted the plain way. The firewall is reloaded as
//! applying does it, in one step with what is only known while running (the
//! fast path's ports, signed-in portal guests); restarting its unit would
//! load the boot-time rules without those. Lignite's own service is
//! restarted without waiting, since the answer has to be sent by the very
//! process that is about to end.
//!
//! A drive that is mounted again (moved to another socket, say) leaves the
//! services that serve folders on it looking at what was there before: the
//! media server has lost its watches, and a share that was open shows an
//! empty folder. `using` says which services those are, so that they can be
//! restarted, by hand or by Lignite when it mounts the drive.

use crate::sys::{now, Sys};
use lignite_core::config::{Config, IdsMode};
use lignite_core::ddns::DDCLIENT_UNIT;
use lignite_core::platform::Unit;
use lignite_core::plugin::Resolved;
use lignite_core::render::MINIDLNA_UNIT;
use serde::Serialize;

pub const OWN_UNIT: &str = "lignite.service";
const FIREWALL_UNIT: &str = "nftables.service";
/// Where Lignite notes when it last loaded the firewall's rules. Gone at a
/// restart of the router, when the system's own loader is what loaded them.
pub const FIREWALL_LOADED: &str = "/run/lignite/firewall-loaded";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum How {
    Restart,
    /// Load the firewall's rules again, as applying a configuration does.
    ReloadFirewall,
    /// Lignite itself: asked for without waiting for it.
    Own,
}

/// A service that is in use on this router.
#[derive(Debug, Clone, PartialEq)]
pub struct Managed {
    pub unit: String,
    pub name: String,
    /// What it does, in a line.
    pub what: String,
    /// What restarting it interrupts, when that is worth asking about first.
    pub caution: Option<String>,
    pub how: How,
}

fn managed(unit: &str, name: &str, what: &str, caution: Option<&str>) -> Managed {
    Managed { unit: unit.into(), name: name.into(), what: what.into(), caution: caution.map(str::to_string), how: How::Restart }
}

/// Every service the configuration has in use, in the order the console lists them.
pub fn in_use(resolved: &Resolved) -> Vec<Managed> {
    let cfg = resolved.cfg;
    let platform = &resolved.platform;
    let mut list = vec![
        Managed { how: How::Own, ..managed(OWN_UNIT, "Lignite", "This console, and everything Lignite does in the background.", Some("The console disconnects for a few seconds and comes back by itself.")) },
        Managed { how: How::ReloadFirewall, ..managed(FIREWALL_UNIT, "Firewall", "The rules that decide what passes. They are loaded again in one step; connections in progress carry on.", None) },
        managed("systemd-networkd.service", "Network interfaces", "Addresses, VLANs and the upstream connection.", Some("The upstream connection may drop for a few seconds, and this console with it.")),
        managed("dnsmasq.service", "DNS and DHCP", "Answers names and hands out addresses on the local networks.", Some("Names stop resolving for a second or two.")),
    ];
    if resolved.ext.effects.dns_upstream.is_none() {
        list.push(managed("unbound.service", "Resolver", "Looks names up on the internet for the DNS server.", Some("Names stop resolving for a second or two.")));
    }
    list.push(managed(platform.unit(Unit::Ssh), "SSH server", "Remote login to the router. Sessions that are open carry on.", None));
    for (n, ap) in lignite_core::wifi::access_points(cfg) {
        list.push(managed(&lignite_core::wifi::unit(&n.interface), &format!("Wi-Fi access point for {}", n.name), &format!("The Wi-Fi network {} on {}.", lignite_core::net::safe_text(&ap.ssid, 32), n.interface), Some("Devices on this Wi-Fi network are disconnected for a few seconds and join again by themselves.")));
    }
    if cfg.samba.enabled {
        list.push(managed(platform.unit(Unit::Smb), "File sharing", "The shares on this router.", Some("Files that are open on a share are closed.")));
        for share in cfg.samba.shares.iter().filter(|s| s.s3.is_some()) {
            list.push(managed(&share.mount_unit(), &format!("S3 storage for {}", share.name), "Connects the share to its bucket.", Some("The share is unavailable while it reconnects, and a file being written may be cut off.")));
        }
        if cfg.samba.discovery {
            list.push(managed("avahi-daemon.service", "Share discovery (Bonjour)", "Lets Macs and Linux computers find the shares.", None));
            list.push(managed(platform.unit(Unit::WsDiscovery), "Share discovery (Windows)", "Lets Windows find the shares.", None));
        }
    }
    if cfg.media.enabled {
        list.push(managed(MINIDLNA_UNIT, "Media server", "Offers the media folders to players. Restarting makes it go through the folders again.", None));
    }
    if cfg.ids.enabled {
        let caution = if cfg.ids.mode == IdsMode::Ips { "Traffic on the watched networks pauses until it is running again, which can take a minute." } else { "Traffic is not watched until it is running again, which can take a minute." };
        list.push(managed("suricata.service", "Intrusion detection", "Watches traffic for known threats.", Some(caution)));
    }
    if cfg.ddns.enabled {
        list.push(managed(DDCLIENT_UNIT, "Dynamic DNS", "Keeps names pointed at this router's address.", None));
    }
    for (plugin, service) in resolved.ext.services.iter().filter(|(_, s)| s.wanted) {
        let mut name = plugin.clone();
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        list.push(managed(&service.unit, &name, &format!("Run by the {plugin} plugin."), Some("What this plugin carries is interrupted until it is running again.")));
    }
    // A unit named twice (two plugins, or a plugin and the core) is one service.
    let mut seen = std::collections::HashSet::new();
    list.retain(|m| seen.insert(m.unit.clone()));
    list
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub unit: String,
    pub name: String,
    pub what: String,
    /// `running`, `starting`, `stopped`, `failed`, or `missing` when the system has no such unit.
    pub state: &'static str,
    /// When it last started, in seconds since 1970, while it is running.
    pub since: Option<u64>,
    pub caution: Option<String>,
    /// `restart`, or `reload` for the firewall.
    pub action: &'static str,
}

/// What `systemctl show` says of a unit. Times are in seconds since the system started.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub id: String,
    pub load: String,
    pub active: String,
    /// When it became active.
    pub entered: Option<f64>,
    /// When it last came to rest, for a unit that does its work and ends.
    pub ended: Option<f64>,
}

/// What `systemctl show` says of each unit.
pub fn parse_show(text: &str) -> Vec<Shown> {
    text.split("\n\n")
        .filter_map(|block| {
            let field = |name: &str| block.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('='));
            let time = |name: &str| field(name).and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0).map(|v| v / 1e6);
            Some(Shown { id: field("Id")?.to_string(), load: field("LoadState").unwrap_or("").to_string(), active: field("ActiveState").unwrap_or("").to_string(), entered: time("ActiveEnterTimestampMonotonic"), ended: time("InactiveEnterTimestampMonotonic") })
        })
        .collect()
}

/// Whether Lignite's rules are among the tables `nft list tables` names.
pub fn has_table(listing: &str) -> bool {
    listing.lines().any(|l| l.split_whitespace().eq(["table", "inet", "lignite"]))
}

/// The firewall's state. Its unit only loads the rules and ends, and on some
/// systems (Arch) it then counts as stopped while the rules are in force; on
/// others (Debian) it counts as running even after the rules were flushed by
/// hand. So the kernel is asked: `loaded` is whether Lignite's rules are in
/// it, `None` when that could not be asked, and then the unit is all there is.
fn firewall_state(loaded: Option<bool>, unit: &'static str) -> &'static str {
    match (loaded, unit) {
        (Some(true), _) => "running",
        (Some(false), "failed" | "missing") => unit,
        (Some(false), _) => "stopped",
        (None, _) => unit,
    }
}

fn state_of(load: &str, active: &str) -> &'static str {
    match (load, active) {
        ("not-found", _) => "missing",
        (_, "active" | "reloading") => "running",
        (_, "activating") => "starting",
        (_, "failed") => "failed",
        _ => "stopped",
    }
}

/// The state of every service in use.
pub fn list(sys: &Sys, resolved: &Resolved) -> Vec<Status> {
    let services = in_use(resolved);
    let mut args = vec!["show", "--property=Id,LoadState,ActiveState,ActiveEnterTimestampMonotonic,InactiveEnterTimestampMonotonic"];
    args.extend(services.iter().map(|m| m.unit.as_str()));
    let shown = parse_show(&sys.run("systemctl", &args).stdout);
    let uptime: Option<f64> = sys.read("/proc/uptime").and_then(|t| t.split_whitespace().next()?.parse().ok());
    let time = now();
    let tables = sys.run("nft", &["list", "tables"]);
    let rules_loaded = (tables.ok && !tables.skipped).then(|| has_table(&tables.stdout));
    let loaded_at: Option<u64> = sys.read(FIREWALL_LOADED).and_then(|t| t.trim().parse().ok()).filter(|at| *at <= time);
    services
        .into_iter()
        .map(|m| {
            let found = shown.iter().find(|s| s.id == m.unit);
            let unit_state = found.map_or("stopped", |s| state_of(&s.load, &s.active));
            let firewall = m.how == How::ReloadFirewall;
            let state = if firewall { firewall_state(rules_loaded, unit_state) } else { unit_state };
            // The firewall's rules date from when Lignite last loaded them, or else from when the system's loader ran.
            let began = found.and_then(|s| if firewall { s.entered.or(s.ended) } else { s.entered });
            let since = match (state, began, uptime) {
                ("running", _, _) if firewall && loaded_at.is_some() => loaded_at,
                ("running", Some(began), Some(up)) if up >= began => Some(time.saturating_sub((up - began) as u64)),
                _ => None,
            };
            Status { state, since, action: if m.how == How::ReloadFirewall { "reload" } else { "restart" }, unit: m.unit, name: m.name, what: m.what, caution: m.caution }
        })
        .collect()
}

/// Restarts one of the services in use. Says what was done, or why it could not be.
pub fn restart(sys: &Sys, resolved: &Resolved, unit: &str) -> Result<String, String> {
    let Some(service) = in_use(resolved).into_iter().find(|m| m.unit == unit) else {
        return Err("Lignite does not run a service of that name on this router.".into());
    };
    match service.how {
        How::ReloadFirewall => crate::apply::reload_firewall(sys).map(|()| "The firewall's rules were loaded again.".to_string()).map_err(|e| format!("The firewall's rules could not be loaded again: {e:#}")),
        How::Own => {
            let out = sys.run("systemctl", &["--no-block", "restart", OWN_UNIT]);
            if out.ok || out.skipped { Ok("Lignite is restarting.".into()) } else { Err(format!("Lignite could not be restarted: {}", out.reason())) }
        }
        How::Restart => {
            let out = sys.run("systemctl", &["restart", &service.unit]);
            if out.ok || out.skipped {
                Ok(format!("{} was restarted.", service.name))
            } else {
                Err(format!("{} could not be restarted: {}. `journalctl -u {}` on the router says more.", service.name, out.reason(), service.unit))
            }
        }
    }
}

/// A service that serves folders on a drive.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub unit: String,
    pub name: String,
    /// The shares or folders of it that are on the drive.
    pub because: Vec<String>,
}

/// The services with folders at or below a place a drive is mounted.
pub fn using(resolved: &Resolved, mountpoint: &str) -> Vec<User> {
    let cfg: &Config = resolved.cfg;
    let below = |path: &str| {
        let (path, mount) = (path.trim_end_matches('/'), mountpoint.trim_end_matches('/'));
        !mount.is_empty() && (path == mount || path.strip_prefix(mount).is_some_and(|rest| rest.starts_with('/')))
    };
    let mut users = vec![];
    if cfg.samba.enabled {
        let shares: Vec<String> = cfg.samba.shares.iter().filter(|s| s.s3.is_none() && below(&s.path)).map(|s| format!("share {}", s.name)).collect();
        if !shares.is_empty() {
            users.push(User { unit: resolved.platform.unit(Unit::Smb).into(), name: "File sharing".into(), because: shares });
        }
    }
    if cfg.media.enabled {
        let folders: Vec<String> = cfg.media.folders.iter().filter(|f| below(&f.path)).map(|f| format!("folder {}", f.path)).collect();
        if !folders.is_empty() {
            users.push(User { unit: MINIDLNA_UNIT.into(), name: "Media server".into(), because: folders });
        }
    }
    users
}

/// Restarts the services that serve folders on a drive mounted at a place.
/// Returns the names of those restarted and what went wrong with the rest.
pub fn restart_using(sys: &Sys, resolved: &Resolved, mountpoint: &str) -> (Vec<String>, Vec<String>) {
    let (mut done, mut problems) = (vec![], vec![]);
    for user in using(resolved, mountpoint) {
        match restart(sys, resolved, &user.unit) {
            Ok(_) => done.push(user.name),
            Err(e) => problems.push(e),
        }
    }
    (done, problems)
}

/// Unmounts a drive. When that fails because it is in use, and services
/// Lignite runs serve folders on it, they are stopped for the moment of the
/// unmount and started again after it, whether or not it then worked.
/// Returns the volume and the names of the services that were stopped.
pub fn unmount(sys: &Sys, resolved: &Resolved, loops: bool, device: &str) -> Result<(crate::drives::Volume, Vec<String>), crate::drives::Problem> {
    use crate::drives::Problem;
    let mounted_at: Vec<String> = crate::drives::list(sys, loops)?.into_iter().filter(|v| v.device == device).filter_map(|v| v.mountpoint).collect();
    let first = crate::drives::unmount(sys, loops, device);
    let users: Vec<User> = mounted_at.iter().flat_map(|at| using(resolved, at)).collect();
    match first {
        Err(problem) if problem.in_use() && !users.is_empty() => {
            for user in &users {
                sys.run("systemctl", &["stop", &user.unit]);
            }
            let again = crate::drives::unmount(sys, loops, device);
            let mut not_back = vec![];
            for user in &users {
                if !sys.run("systemctl", &["start", &user.unit]).ok {
                    not_back.push(user.name.clone());
                }
            }
            let names: Vec<String> = users.iter().map(|u| u.name.clone()).collect();
            match again {
                Ok(volume) if not_back.is_empty() => Ok((volume, names)),
                Ok(_) => Err(Problem::Failed(format!("It is unmounted, but {} did not start again. See Services on the System page.", not_back.join(" and ")))),
                Err(e) => {
                    let (was, is) = if names.len() == 1 { ("was", "is") } else { ("were", "are") };
                    Err(Problem::Failed(format!("{} {} {was} stopped for the attempt and {is} running again.", e.message(), names.join(" and "))))
                }
            }
        }
        other => other.map(|volume| (volume, vec![])),
    }
}

/// The list as a table, for `lignite services`.
pub fn table(services: &[Status], time: u64) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let _ = writeln!(s, "{:<28} {:<10} {:<16} UNIT", "SERVICE", "STATE", "SINCE");
    for v in services {
        let since = v.since.map_or("-".to_string(), |t| {
            let secs = time.saturating_sub(t);
            match secs {
                0..=119 => format!("{secs} s"),
                120..=7199 => format!("{} min", secs / 60),
                7200..=172_799 => format!("{} h", secs / 3600),
                _ => format!("{} days", secs / 86_400),
            }
        });
        let _ = writeln!(s, "{:<28} {:<10} {:<16} {}", v.name, v.state, since, v.unit);
    }
    s
}

/// Made-up states for demo mode: everything running since the demo began, or since it was last "restarted" there.
pub fn demo(resolved: &Resolved, started: u64, restarted: &std::collections::HashMap<String, u64>) -> Vec<Status> {
    in_use(resolved)
        .into_iter()
        .map(|m| Status { state: "running", since: Some(restarted.get(&m.unit).copied().unwrap_or(started)), action: if m.how == How::ReloadFirewall { "reload" } else { "restart" }, unit: m.unit, name: m.name, what: m.what, caution: m.caution })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lignite_core::config::{MediaFolder, MediaKind};

    fn units(cfg: &Config) -> Vec<String> {
        in_use(&Resolved::without_plugins(cfg)).into_iter().map(|m| m.unit).collect()
    }

    #[test]
    fn only_what_is_in_use_is_listed() {
        let mut cfg = Config::demo();
        cfg.samba.enabled = false;
        cfg.media.enabled = false;
        cfg.ids.enabled = false;
        cfg.ddns.enabled = false;
        assert_eq!(units(&cfg), ["lignite.service", "nftables.service", "systemd-networkd.service", "dnsmasq.service", "unbound.service", "ssh.service"]);
        cfg.samba.enabled = true;
        cfg.samba.discovery = true;
        cfg.media.enabled = true;
        cfg.ids.enabled = true;
        cfg.ddns.enabled = true;
        let all = units(&cfg);
        for unit in ["smbd.service", "avahi-daemon.service", "wsdd2.service", "minidlna.service", "suricata.service", "ddclient.service"] {
            assert!(all.contains(&unit.to_string()), "{unit} is missing from {all:?}");
        }
        // The firewall is reloaded, Lignite restarts itself without waiting, the rest are restarted.
        let how: Vec<(String, How)> = in_use(&Resolved::without_plugins(&cfg)).into_iter().filter(|m| m.how != How::Restart).map(|m| (m.unit, m.how)).collect();
        assert_eq!(how, [("lignite.service".to_string(), How::Own), ("nftables.service".to_string(), How::ReloadFirewall)]);
        // In blocking mode a restart of the detector holds traffic up, and the warning says so.
        let warning = |cfg: &Config| in_use(&Resolved::without_plugins(cfg)).into_iter().find(|m| m.unit == "suricata.service").unwrap().caution.unwrap();
        assert!(warning(&cfg).contains("not watched"));
        cfg.ids.mode = IdsMode::Ips;
        assert!(warning(&cfg).contains("pauses"));
    }

    #[test]
    fn the_systems_account_of_each_service_is_read() {
        let shown = parse_show("Id=dnsmasq.service\nLoadState=loaded\nActiveState=active\nActiveEnterTimestampMonotonic=5000000\n\nId=smbd.service\nLoadState=loaded\nActiveState=failed\nActiveEnterTimestampMonotonic=0\n\nId=wsdd2.service\nLoadState=not-found\nActiveState=inactive\nActiveEnterTimestampMonotonic=0\n\nId=suricata.service\nLoadState=loaded\nActiveState=activating\nActiveEnterTimestampMonotonic=0\n");
        assert_eq!(shown.iter().map(|s| (s.id.as_str(), state_of(&s.load, &s.active), s.entered)).collect::<Vec<_>>(), [("dnsmasq.service", "running", Some(5.0)), ("smbd.service", "failed", None), ("wsdd2.service", "missing", None), ("suricata.service", "starting", None)]);
        assert_eq!([state_of("loaded", "inactive"), state_of("loaded", "deactivating"), state_of("loaded", "reloading"), state_of("", "")], ["stopped", "stopped", "running", "stopped"]);
        assert!(parse_show("").is_empty());

        // Without a system to ask (a dry run), everything in use is listed as stopped, and nothing is claimed about when.
        let cfg = Config::demo();
        let sys = Sys::new(Some(std::env::temp_dir().join("lignite-services-none")), false);
        let listed = list(&sys, &Resolved::without_plugins(&cfg));
        assert!(listed.len() >= 6 && listed.iter().all(|s| s.state == "stopped" && s.since.is_none()));
        assert_eq!(listed.iter().filter(|s| s.action == "reload").map(|s| s.unit.as_str()).collect::<Vec<_>>(), ["nftables.service"]);
        let text = table(&[Status { unit: "dnsmasq.service".into(), name: "DNS and DHCP".into(), what: String::new(), state: "running", since: Some(1000), caution: None, action: "restart" }], 1000 + 3 * 3600);
        assert!(text.contains("DNS and DHCP") && text.contains("running") && text.contains("3 h") && text.contains("dnsmasq.service"), "{text}");
    }

    #[test]
    fn the_firewall_is_running_when_its_rules_are_in_the_kernel() {
        // Arch's loader does its work and ends: the unit is at rest, and says when it got there.
        let arch = parse_show("Id=nftables.service\nLoadState=loaded\nActiveState=inactive\nActiveEnterTimestampMonotonic=0\nInactiveEnterTimestampMonotonic=7000000\n");
        assert_eq!((state_of(&arch[0].load, &arch[0].active), arch[0].entered, arch[0].ended), ("stopped", None, Some(7.0)));
        // What the kernel holds decides, whatever the unit says.
        assert!(has_table("table inet lignite\n"));
        assert!(has_table("table ip filter\ntable inet lignite\ntable ip6 nat\n"));
        assert!(!has_table(""));
        assert!(!has_table("table ip lignite\ntable inet lignite2\ntable inet filter\n"));
        assert_eq!(firewall_state(Some(true), "stopped"), "running");
        assert_eq!(firewall_state(Some(true), "failed"), "running");
        // Debian's unit stays "running" after the rules were flushed by hand.
        assert_eq!(firewall_state(Some(false), "running"), "stopped");
        assert_eq!(firewall_state(Some(false), "failed"), "failed");
        assert_eq!(firewall_state(Some(false), "missing"), "missing");
        // When the kernel cannot be asked, the unit is all there is.
        assert_eq!(firewall_state(None, "running"), "running");
        assert_eq!(firewall_state(None, "stopped"), "stopped");
    }

    #[test]
    fn only_a_service_in_use_can_be_restarted() {
        let mut cfg = Config::demo();
        cfg.media.enabled = false;
        let sys = Sys::new(Some(std::env::temp_dir().join("lignite-services-none")), false);
        let resolved = Resolved::without_plugins(&cfg);
        assert_eq!(restart(&sys, &resolved, "dnsmasq.service"), Ok("DNS and DHCP was restarted.".into()));
        assert_eq!(restart(&sys, &resolved, OWN_UNIT), Ok("Lignite is restarting.".into()));
        for unit in ["minidlna.service", "sshd.service", "getty@tty1.service", "dnsmasq.service; reboot", ""] {
            assert!(restart(&sys, &resolved, unit).unwrap_err().contains("does not run a service of that name"), "{unit}");
        }
    }

    #[test]
    fn the_services_that_serve_folders_on_a_drive_are_named() {
        let mut cfg = Config::demo();
        cfg.samba.enabled = true;
        let share = |name: &str, path: &str| {
            let mut s = cfg.samba.shares.first().cloned().unwrap_or_else(|| serde_json::from_value(serde_json::json!({ "name": "x", "path": "/srv/x" })).unwrap());
            s.name = name.into();
            s.path = path.into();
            s.s3 = None;
            s
        };
        cfg.samba.shares = vec![share("films", "/mnt/archive/films"), share("docs", "/mnt/archive"), share("other", "/mnt/archive2/x"), share("home", "/srv/home")];
        cfg.media.enabled = true;
        cfg.media.folders = vec![MediaFolder { path: "/mnt/archive/films/".into(), kind: MediaKind::Video }, MediaFolder { path: "/srv/music".into(), kind: MediaKind::Audio }];
        let resolved = Resolved::without_plugins(&cfg);
        assert_eq!(
            using(&resolved, "/mnt/archive"),
            [User { unit: "smbd.service".into(), name: "File sharing".into(), because: vec!["share films".into(), "share docs".into()] }, User { unit: "minidlna.service".into(), name: "Media server".into(), because: vec!["folder /mnt/archive/films/".into()] }]
        );
        // A place with a similar name is another place; a drive nothing is served from has no users.
        assert_eq!(using(&resolved, "/mnt/archive2/").iter().map(|u| u.because.clone()).collect::<Vec<_>>(), [vec!["share other".to_string()]]);
        assert!(using(&resolved, "/mnt/backup").is_empty() && using(&resolved, "").is_empty() && using(&resolved, "/").is_empty());
        // Switched off, a service uses nothing.
        cfg.samba.enabled = false;
        cfg.media.enabled = false;
        assert!(using(&Resolved::without_plugins(&cfg), "/mnt/archive").is_empty());

        // Restarting them names what was restarted (a dry run restarts nothing and counts as done).
        cfg.samba.enabled = true;
        cfg.media.enabled = true;
        let sys = Sys::new(Some(std::env::temp_dir().join("lignite-services-none")), false);
        assert_eq!(restart_using(&sys, &Resolved::without_plugins(&cfg), "/mnt/archive"), (vec!["File sharing".to_string(), "Media server".to_string()], vec![]));
    }

    #[test]
    fn the_demo_remembers_what_was_restarted() {
        let cfg = Config::demo();
        let resolved = Resolved::without_plugins(&cfg);
        let mut restarted = std::collections::HashMap::new();
        restarted.insert("dnsmasq.service".to_string(), 900);
        let shown = demo(&resolved, 100, &restarted);
        assert!(shown.iter().all(|s| s.state == "running"));
        assert_eq!(shown.iter().find(|s| s.unit == "dnsmasq.service").unwrap().since, Some(900));
        assert_eq!(shown.iter().find(|s| s.unit == "nftables.service").map(|s| (s.since, s.action)), Some((Some(100), "reload")));
    }
}
