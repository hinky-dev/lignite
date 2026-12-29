//! The contract between Lignite and its plugins.
//!
//! A plugin is a separate program. Lignite hands it one [`Request`] as JSON
//! and reads one [`Answer`] as JSON. A plugin never edits what the core
//! generates: it returns files, services and packages of its own, and where
//! it needs the core to behave differently it says so in terms the core owns:
//! [`FirewallRequest`]s, which the core turns into rules, and [`Effects`],
//! which the core's generators honour.
//!
//! [`Resolved`] is a configuration together with what its plugins answered.
//! Every generator takes one, so nothing can be generated without the
//! plugins having been asked.

use crate::config::{Config, Network, NetworkKind, Zone, ZoneKind};
use crate::net::Cidr4;
use crate::validate::{Issue, Severity};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ops::Deref;

/// Version of the request and answer shapes. A plugin whose manifest names
/// another one is not run.
pub const PROTOCOL: u32 = 1;

/// Where outside plugins live: one folder each, named after the plugin.
pub const PLUGIN_DIR: &str = "/usr/local/lib/lignite/plugins";
/// The manifest inside a plugin's folder.
pub const MANIFEST_FILE: &str = "plugin.json";

/// What a plugin says about itself.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Manifest {
    /// Lowercase letters, digits and dashes. Also the name of its folder and
    /// of its entry under `plugins` in the configuration.
    pub id: String,
    pub name: String,
    /// One sentence for the Plugins page.
    pub summary: String,
    pub version: String,
    pub protocol: u32,
    /// The program inside the plugin's folder. Plugins that ship inside
    /// Lignite have none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    pub nav: Nav,
    pub heading: Heading,
    /// Settings a newly activated plugin starts with.
    pub settings: Value,
    /// Names of those settings that are lists of network names. The console
    /// keeps them right when a network is renamed or removed, which it could
    /// not do otherwise: a plugin's settings mean nothing to anyone else.
    pub zone_lists: Vec<String>,
    /// How often the console may ask for `status`, in seconds. 0: it has none.
    pub status_secs: u64,
    pub actions: Vec<ActionInfo>,
}

/// Where a plugin's page sits in the console's left navigation.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Nav {
    pub label: String,
    /// One of the console's icon names; an unknown one gets a generic icon.
    pub icon: String,
    /// The item this one sits under. None: the top level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The sibling this one follows. None: after its last sibling.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// The title and line under it at the top of a plugin's page.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Heading {
    pub title: String,
    pub tagline: String,
}

/// A button a plugin offers on its page.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ActionInfo {
    pub id: String,
    pub label: String,
}

/// A plugin id: a lowercase letter, then lowercase letters, digits and dashes.
pub fn valid_id(id: &str) -> bool {
    id.len() <= 32 && id.starts_with(|c: char| c.is_ascii_lowercase()) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl Manifest {
    /// Why this manifest cannot be used, if it cannot.
    pub fn problem(&self) -> Option<String> {
        if !valid_id(&self.id) {
            return Some("its id must be a lowercase letter followed by lowercase letters, digits or dashes".into());
        }
        if self.protocol != PROTOCOL {
            return Some(format!("it speaks version {} of the plugin protocol; this Lignite speaks version {PROTOCOL}", self.protocol));
        }
        if self.name.trim().is_empty() {
            return Some("it has no name".into());
        }
        if self.nav.label.trim().is_empty() {
            return Some("it does not say what to call its page in the navigation".into());
        }
        if self.nav.parent.as_deref().is_some_and(|p| p == self.id) {
            return Some("it names itself as its parent in the navigation".into());
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Call {
    /// What this configuration needs from the plugin. Must not touch the
    /// system, and must answer the same for the same request.
    Plan,
    /// What the plugin observes right now, for its page.
    Status,
    /// One of the buttons named in the manifest was pressed.
    Action,
}

/// Facts about the machine a plugin may need and cannot know by itself.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Facts {
    /// Lignite is working on this directory instead of the real filesystem.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// The console is showing made-up data; `status` should too.
    pub demo: bool,
    /// Accounts the core's own services run as, by role. `resolver`: Unbound.
    pub accounts: BTreeMap<String, String>,
    /// The operating system underneath: `debian`, `raspberry-pi-os`, `arch`,
    /// or `other` for one Lignite does not recognise.
    pub os: String,
    /// The machine's architecture: `x86-64`, `arm64`, `arm`, or the kernel's
    /// own name for anything else.
    pub arch: String,
    /// Whose ways the system follows for packages, service names and file
    /// places: `debian` (also Raspberry Pi OS) or `arch`.
    pub family: String,
    /// The system's names for services a plugin may need, by role. `tor`.
    pub units: BTreeMap<String, String>,
}

impl Facts {
    /// Debian on a PC, with the accounts Debian's packages create.
    pub fn debian() -> Self {
        Self::on(&crate::platform::Platform::debian())
    }

    /// What plugins are told about a system.
    pub fn on(platform: &crate::platform::Platform) -> Self {
        Self {
            root: None,
            demo: false,
            accounts: BTreeMap::from([("resolver".to_string(), "unbound".to_string()), ("tor".to_string(), platform.tor_account().to_string())]),
            os: platform.os.clone(),
            arch: platform.arch.clone(),
            family: if platform.is_arch() { "arch" } else { "debian" }.into(),
            units: BTreeMap::from([("tor".to_string(), platform.unit(crate::platform::Unit::Tor).to_string())]),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub protocol: u32,
    pub call: Call,
    /// False when the plugin is switched off. It is still asked to plan, so
    /// it can name services to stop; everything else it answers is ignored.
    pub enabled: bool,
    /// The whole configuration being checked or applied.
    pub config: Config,
    /// This plugin's own settings from that configuration.
    pub settings: Value,
    #[serde(default)]
    pub facts: Facts,
    /// For [`Call::Action`]: which button.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub action: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub args: Value,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Answer {
    /// Errors and warnings, with paths into the configuration.
    pub issues: Vec<Issue>,
    pub effects: Effects,
    pub firewall: Vec<FirewallRequest>,
    pub files: Vec<PluginFile>,
    pub services: Vec<PluginService>,
    pub packages: Vec<Package>,
    pub checks: Vec<Check>,
    /// For [`Call::Status`]: whatever the plugin's page shows.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub status: Value,
    /// The plugin could not do what was asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Ways a plugin changes how the core itself behaves. The core's generators
/// read these; they never read a plugin's settings.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Effects {
    /// The router's DNS server asks this local port instead of the router's
    /// own resolver, which is then switched off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns_upstream: Option<u16>,
    /// The router's own lookups go to this address instead of its DNS server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub router_resolver: Option<String>,
    /// IPv6 is not used at all, whatever its switch says. The text is shown
    /// to the administrator as the reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ipv6_off: Option<String>,
    /// Networks that take no part in IPv6 and whose devices may not reach
    /// the router's services over it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub no_ipv6_zones: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Proto {
    Tcp,
    Udp,
    Both,
}

/// Which of a network's traffic a redirect takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "camelCase")]
pub enum Traffic {
    /// Every DNS question, including those put to the router.
    Dns,
    /// DNS questions put to any resolver other than the router.
    DnsElsewhere,
    /// TCP connections to this range of addresses.
    TcpTo { net: String },
    /// TCP connections bound for the internet: not to the router, not to
    /// one of its networks, not to private or reserved ranges.
    InternetTcp,
}

/// Something a plugin needs from the firewall, in the core's terms. The core
/// writes the rules, places them among its own, and can describe them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FirewallRequest {
    /// Let these networks reach a port on the router. On a guest-portal
    /// network only signed-in guests may.
    #[serde(rename_all = "camelCase")]
    Open { zones: Vec<String>, port: u16, protocol: Proto, label: String },
    /// Send some of these networks' traffic to a port on the router instead
    /// of where it was going.
    #[serde(rename_all = "camelCase")]
    Redirect { zones: Vec<String>, traffic: Traffic, port: u16, comment: String },
    /// Nothing from these networks is routed to the internet. What a
    /// redirect took is unaffected, and the router's other networks stay
    /// reachable, subject to the rules.
    #[serde(rename_all = "camelCase")]
    NoDirectInternet { zones: Vec<String>, comment: String },
    /// The router's own connections to the internet go to a local port, and
    /// nothing else leaves it except what is listed.
    #[serde(rename_all = "camelCase")]
    LockRouterEgress {
        port: u16,
        /// Accounts whose connections leave directly.
        exempt: Vec<Exempt>,
        /// Let time synchronisation out directly; the text is the rule's comment.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ntp: Option<String>,
        redirect_comment: String,
        comment: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exempt {
    pub account: String,
    pub comment: String,
}

/// Text that goes inside a quoted comment of the ruleset.
fn safe_comment(s: &str) -> bool {
    !s.is_empty() && s.len() <= 120 && s.chars().all(|c| c != '"' && c != '\\' && !c.is_control())
}

fn safe_account(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl FirewallRequest {
    fn zones(&self) -> &[String] {
        match self {
            Self::Open { zones, .. } | Self::Redirect { zones, .. } | Self::NoDirectInternet { zones, .. } => zones,
            Self::LockRouterEgress { .. } => &[],
        }
    }

    /// Why the core will not act on this request, if it will not. Everything
    /// here ends up in the ruleset, so nothing is taken on trust.
    pub fn problem(&self, zones: &[Zone]) -> Option<String> {
        for name in self.zones() {
            match zones.iter().find(|z| &z.name == name) {
                None => return Some(format!("it names a network that does not exist ({name})")),
                Some(z) if z.kind == ZoneKind::Wan => return Some(format!("it asks for firewall changes on an upstream network ({name})")),
                Some(_) => {}
            }
        }
        let (ports, texts): (Vec<u16>, Vec<&str>) = match self {
            Self::Open { port, label, .. } => (vec![*port], vec![label]),
            Self::Redirect { port, comment, traffic, .. } => {
                if let Traffic::TcpTo { net } = traffic {
                    if Cidr4::parse(net).is_none() {
                        return Some(format!("it names a range of addresses that is not one ({net})"));
                    }
                }
                (vec![*port], vec![comment])
            }
            Self::NoDirectInternet { comment, .. } => (vec![], vec![comment]),
            Self::LockRouterEgress { port, exempt, ntp, redirect_comment, comment } => {
                if let Some(bad) = exempt.iter().find(|e| !safe_account(&e.account)) {
                    return Some(format!("it names an account that cannot be one ({})", bad.account));
                }
                let mut texts: Vec<&str> = vec![redirect_comment, comment];
                texts.extend(exempt.iter().map(|e| e.comment.as_str()));
                texts.extend(ntp.as_deref());
                (vec![*port], texts)
            }
        };
        if ports.contains(&0) {
            return Some("it names port 0".into());
        }
        if texts.iter().any(|t| !safe_comment(t)) {
            return Some("one of its rule descriptions is empty, too long, or contains a quote, a backslash or a control character".into());
        }
        None
    }

    /// The request in plain words, for the console's Firewall page.
    pub fn describe(&self) -> String {
        let on = |zones: &[String]| zones.join(", ");
        match self {
            Self::Open { zones, port, protocol, .. } => {
                let p = match protocol {
                    Proto::Tcp => "TCP",
                    Proto::Udp => "UDP",
                    Proto::Both => "TCP and UDP",
                };
                format!("{}: may reach {p} port {port} on the router.", on(zones))
            }
            Self::Redirect { zones, traffic, port, .. } => match traffic {
                Traffic::Dns => format!("{}: every DNS lookup is answered from port {port} on the router.", on(zones)),
                Traffic::DnsElsewhere => format!("{}: DNS lookups sent to other resolvers are brought back to the router.", on(zones)),
                Traffic::TcpTo { net } => format!("{}: TCP connections to {net} are taken to port {port} on the router.", on(zones)),
                Traffic::InternetTcp => format!("{}: TCP connections to the internet are taken to port {port} on the router.", on(zones)),
            },
            Self::NoDirectInternet { zones, .. } => format!("{}: nothing else is routed to the internet, and IPv6 is dropped.", on(zones)),
            Self::LockRouterEgress { port, ntp, .. } => format!(
                "The router's own TCP connections to the internet are taken to port {port} on the router; nothing else leaves it directly{}.",
                if ntp.is_some() { " except time synchronisation" } else { "" }
            ),
        }
    }
}

fn default_mode() -> u32 {
    0o644
}

/// A file the plugin wants written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginFile {
    pub path: String,
    pub content: String,
    #[serde(default = "default_mode")]
    pub mode: u32,
}

/// A systemd unit the plugin wants running, or stopped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginService {
    pub unit: String,
    pub wanted: bool,
    /// Start it before the core's own services.
    #[serde(default)]
    pub first: bool,
    /// Leave the unit alone unless this program is installed: there is
    /// nothing to stop on a router that never had it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_installed: Option<String>,
}

/// Packages to install from the distribution unless `program` is there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    pub program: String,
    pub packages: Vec<String>,
}

/// A program that checks one of the plugin's files before anything is
/// applied. In `args`, `{file}` is where a copy of the file is put and
/// `{dir}` a scratch directory beside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub program: String,
    /// Path of one of the plugin's `files`.
    pub file: String,
    pub args: Vec<String>,
}

/// What every plugin answered for one configuration, merged.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Contributions {
    pub issues: Vec<Issue>,
    pub effects: Effects,
    /// Each with the id of the plugin that asked.
    pub firewall: Vec<(String, FirewallRequest)>,
    pub files: Vec<(String, PluginFile)>,
    pub services: Vec<(String, PluginService)>,
    pub packages: Vec<(String, Package)>,
    pub checks: Vec<(String, Check)>,
    /// Plugins that are switched on and could not be asked, or answered
    /// something unusable, with the reason. Nothing may be generated while
    /// this is not empty.
    pub failed: Vec<(String, String)>,
    /// The plugin that ruled IPv6 out, and the one that took each network
    /// out of it, so the console can say who.
    pub ipv6_off_by: Option<String>,
    pub no_ipv6_by: BTreeMap<String, String>,
    #[serde(skip)]
    dns_upstream_by: Option<String>,
    #[serde(skip)]
    router_resolver_by: Option<String>,
    #[serde(skip)]
    egress_by: Option<String>,
}

fn plugin_path(id: &str) -> String {
    format!("plugins.{id}")
}

impl Contributions {
    /// Records that a switched-on plugin could not contribute.
    pub fn fail(&mut self, id: &str, why: impl Into<String>) {
        let why = why.into();
        self.issues.push(Issue { severity: Severity::Error, path: plugin_path(id), message: format!("The {id} plugin could not be used: {why}.") });
        self.failed.push((id.to_string(), why));
    }

    fn conflict(&mut self, id: &str, other: &str, what: &str) {
        self.issues.push(Issue { severity: Severity::Error, path: plugin_path(id), message: format!("The {id} and {other} plugins both want to {what}. Only one of them can; switch one off or change its settings.") });
    }

    /// Takes in one plugin's answer to `plan`.
    pub fn add(&mut self, cfg: &Config, id: &str, enabled: bool, answer: Answer) {
        if !enabled {
            // A plugin that is off may only name services to stop.
            self.services.extend(answer.services.into_iter().filter(|s| !s.wanted).map(|s| (id.to_string(), s)));
            return;
        }
        if let Some(e) = answer.error {
            return self.fail(id, e);
        }
        let zones = cfg.zones();
        if let Some(why) = answer.firewall.iter().find_map(|f| f.problem(&zones)) {
            return self.fail(id, why);
        }
        if let Some(bad) = answer.files.iter().find(|f| !f.path.starts_with('/') || f.path.split('/').any(|part| part == "..")) {
            return self.fail(id, format!("it wants to write a file at a path that is not absolute ({})", bad.path));
        }
        if let Some(bad) = answer.effects.no_ipv6_zones.iter().find(|n| !zones.iter().any(|z| &z.name == *n)) {
            return self.fail(id, format!("it names a network that does not exist ({bad})"));
        }
        if answer.effects.router_resolver.as_deref().is_some_and(|a| a.parse::<std::net::Ipv4Addr>().is_err()) {
            return self.fail(id, "the address it gives for the router's own lookups is not one");
        }
        self.issues.extend(answer.issues);

        let e = answer.effects;
        if let Some(port) = e.dns_upstream {
            match self.dns_upstream_by.clone() {
                Some(other) => self.conflict(id, &other, "choose where DNS lookups are sent"),
                None => (self.effects.dns_upstream, self.dns_upstream_by) = (Some(port), Some(id.to_string())),
            }
        }
        if let Some(addr) = e.router_resolver {
            match self.router_resolver_by.clone() {
                Some(other) => self.conflict(id, &other, "choose where the router's own lookups are sent"),
                None => (self.effects.router_resolver, self.router_resolver_by) = (Some(addr), Some(id.to_string())),
            }
        }
        if self.effects.ipv6_off.is_none() && e.ipv6_off.is_some() {
            self.effects.ipv6_off = e.ipv6_off;
            self.ipv6_off_by = Some(id.to_string());
        }
        for zone in e.no_ipv6_zones {
            if !self.effects.no_ipv6_zones.contains(&zone) {
                self.no_ipv6_by.insert(zone.clone(), id.to_string());
                self.effects.no_ipv6_zones.push(zone);
            }
        }
        for request in answer.firewall {
            if matches!(request, FirewallRequest::LockRouterEgress { .. }) {
                match self.egress_by.clone() {
                    Some(other) => {
                        self.conflict(id, &other, "decide how the router's own traffic leaves");
                        continue;
                    }
                    None => self.egress_by = Some(id.to_string()),
                }
            }
            self.firewall.push((id.to_string(), request));
        }
        self.files.extend(answer.files.into_iter().map(|f| (id.to_string(), f)));
        self.services.extend(answer.services.into_iter().map(|s| (id.to_string(), s)));
        self.packages.extend(answer.packages.into_iter().map(|p| (id.to_string(), p)));
        self.checks.extend(answer.checks.into_iter().map(|c| (id.to_string(), c)));
    }

    /// Refuses to go on when a switched-on plugin's part is missing: a
    /// ruleset without it could let out what the plugin was there to hold.
    pub fn ensure_complete(&self) -> Result<(), String> {
        match self.failed.first() {
            None => Ok(()),
            Some((id, why)) => Err(format!("the {id} plugin could not be used: {why}")),
        }
    }

    /// The request that locks the router's own traffic, if a plugin made one.
    pub fn egress_lock(&self) -> Option<&FirewallRequest> {
        self.firewall.iter().map(|(_, f)| f).find(|f| matches!(f, FirewallRequest::LockRouterEgress { .. }))
    }
}

/// A configuration together with what its plugins answered for it.
#[derive(Debug, Clone)]
pub struct Resolved<'a> {
    pub cfg: &'a Config,
    pub ext: Contributions,
    /// The system all of it is for: what its services, accounts and packages are called.
    pub platform: crate::platform::Platform,
}

impl Deref for Resolved<'_> {
    type Target = Config;
    fn deref(&self) -> &Config {
        self.cfg
    }
}

impl<'a> Resolved<'a> {
    /// The configuration as it would be with no plugin taking part. For
    /// tests, and for configurations known to switch none on; everything
    /// else asks the plugins.
    pub fn without_plugins(cfg: &'a Config) -> Self {
        Self { cfg, ext: Contributions::default(), platform: crate::platform::Platform::default() }
    }

    /// Whether IPv6 is really in use: switched on, and not ruled out by a
    /// plugin that could not police it.
    pub fn ipv6_active(&self) -> bool {
        self.cfg.ipv6.enabled && self.ext.effects.ipv6_off.is_none()
    }

    /// The local networks that get IPv6, in the order their subnets are
    /// numbered. Networks a plugin has taken out, and those behind the
    /// captive portal, never do: both are policed by IPv4 address, and IPv6
    /// would be a way around that.
    pub fn ipv6_networks(&self) -> Vec<&'a Network> {
        if !self.ipv6_active() {
            return vec![];
        }
        let cfg = self.cfg;
        let mut takers: Vec<&Network> = cfg
            .networks
            .iter()
            .filter(|n| n.kind == NetworkKind::Lan && n.ipv6)
            .filter(|n| !self.ext.effects.no_ipv6_zones.contains(&n.name) && !(cfg.portal.enabled && cfg.portal.networks.contains(&n.name)))
            .collect();
        // Named networks first, in the order named; the sort is stable, so
        // the rest keep the order of the list.
        takers.sort_by_key(|n| cfg.ipv6.order.iter().position(|name| name == &n.name).unwrap_or(usize::MAX));
        takers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(zone: &str) -> FirewallRequest {
        FirewallRequest::Open { zones: vec![zone.into()], port: 9040, protocol: Proto::Tcp, label: "tor".into() }
    }

    #[test]
    fn ids_and_manifests() {
        assert!(valid_id("tor") && valid_id("media-server2"));
        for bad in ["", "Tor", "2fast", "a b", "a/b", "../x", "-x"] {
            assert!(!valid_id(bad), "{bad}");
        }
        let mut m = Manifest { id: "tor".into(), name: "Tor".into(), protocol: PROTOCOL, nav: Nav { label: "Tor".into(), ..Nav::default() }, ..Manifest::default() };
        assert_eq!(m.problem(), None);
        m.protocol = 7;
        assert!(m.problem().unwrap().contains("version 7"));
        m.protocol = PROTOCOL;
        m.nav.parent = Some("tor".into());
        assert!(m.problem().unwrap().contains("itself"));
    }

    #[test]
    fn requests_are_not_taken_on_trust() {
        let cfg = Config::demo();
        let zones = cfg.zones();
        assert_eq!(open("Guest").problem(&zones), None);
        assert!(open("Nowhere").problem(&zones).unwrap().contains("does not exist"));
        assert!(open("WAN").problem(&zones).unwrap().contains("upstream"));
        let quote = FirewallRequest::NoDirectInternet { zones: vec!["Guest".into()], comment: "x\" accept; #".into() };
        assert!(quote.problem(&zones).unwrap().contains("quote"));
        let account = FirewallRequest::LockRouterEgress { port: 9040, exempt: vec![Exempt { account: "a\" accept".into(), comment: "x".into() }], ntp: None, redirect_comment: "r".into(), comment: "c".into() };
        assert!(account.problem(&zones).unwrap().contains("account"));
        let net = FirewallRequest::Redirect { zones: vec!["Guest".into()], traffic: Traffic::TcpTo { net: "10.0.0.0/33".into() }, port: 1, comment: "c".into() };
        assert!(net.problem(&zones).unwrap().contains("range"));
        // The wire names plugin authors write.
        assert_eq!(serde_json::to_value(open("Guest")).unwrap(), serde_json::json!({"kind": "open", "zones": ["Guest"], "port": 9040, "protocol": "tcp", "label": "tor"}));
        let r: FirewallRequest = serde_json::from_value(serde_json::json!({"kind": "redirect", "zones": ["Guest"], "traffic": {"what": "internetTcp"}, "port": 9040, "comment": "c"})).unwrap();
        assert!(matches!(r, FirewallRequest::Redirect { traffic: Traffic::InternetTcp, .. }));
    }

    #[test]
    fn merging_answers() {
        let cfg = Config::demo();
        let mut c = Contributions::default();
        // Off: only services to stop are kept.
        let off = Answer {
            firewall: vec![open("Guest")],
            effects: Effects { dns_upstream: Some(9053), ..Effects::default() },
            services: vec![PluginService { unit: "a.service".into(), wanted: true, first: false, if_installed: None }, PluginService { unit: "b.service".into(), wanted: false, first: false, if_installed: None }],
            ..Answer::default()
        };
        c.add(&cfg, "one", false, off.clone());
        assert!(c.firewall.is_empty() && c.effects == Effects::default());
        assert_eq!(c.services.iter().map(|(_, s)| s.unit.as_str()).collect::<Vec<_>>(), ["b.service"]);

        c.add(&cfg, "one", true, off.clone());
        assert_eq!((c.effects.dns_upstream, c.firewall.len(), c.issues.len()), (Some(9053), 1, 0));
        // A second plugin claiming the same thing is an error naming both, and the first keeps it.
        c.add(&cfg, "two", true, Answer { effects: Effects { dns_upstream: Some(1), ..Effects::default() }, ..Answer::default() });
        assert_eq!(c.effects.dns_upstream, Some(9053));
        assert!(c.issues[0].message.contains("two and one") && c.issues[0].severity == Severity::Error, "{:?}", c.issues);
        assert_eq!(c.ensure_complete(), Ok(()));

        // An unusable answer takes the whole plugin out and blocks generation.
        c.add(&cfg, "three", true, Answer { firewall: vec![open("Nowhere")], files: vec![PluginFile { path: "/etc/x".into(), content: String::new(), mode: 0o644 }], ..Answer::default() });
        assert!(!c.files.iter().any(|(id, _)| id == "three"));
        assert!(c.ensure_complete().unwrap_err().contains("three"));
        let mut c = Contributions::default();
        c.add(&cfg, "four", true, Answer { files: vec![PluginFile { path: "etc/../x".into(), content: String::new(), mode: 0o644 }], ..Answer::default() });
        assert!(c.ensure_complete().is_err());
        let mut c = Contributions::default();
        c.add(&cfg, "five", true, Answer { error: Some("it broke".into()), ..Answer::default() });
        assert!(c.issues[0].message.contains("it broke"));
    }

    #[test]
    fn ipv6_follows_effects() {
        let mut cfg = Config::demo();
        cfg.ipv6.enabled = true;
        let mut r = Resolved::without_plugins(&cfg);
        let all = r.ipv6_networks().len();
        assert!(r.ipv6_active() && all >= 2);
        r.ext.effects.no_ipv6_zones = vec!["Guest".into()];
        assert_eq!(r.ipv6_networks().len(), all - 1);
        r.ext.effects.ipv6_off = Some("because".into());
        assert!(!r.ipv6_active() && r.ipv6_networks().is_empty());
    }
}
