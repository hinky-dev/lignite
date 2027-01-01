//! Configuration checks. Nothing is rendered or applied while an error stands.

use crate::config::*;
use crate::net::*;
use crate::plugin::Resolved;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub severity: Severity,
    pub path: String,
    pub message: String,
}

#[derive(Default)]
struct Report(Vec<Issue>);

impl Report {
    fn error(&mut self, path: impl Into<String>, message: impl Into<String>) {
        self.0.push(Issue {
            severity: Severity::Error,
            path: path.into(),
            message: message.into(),
        });
    }
    fn warn(&mut self, path: impl Into<String>, message: impl Into<String>) {
        self.0.push(Issue {
            severity: Severity::Warning,
            path: path.into(),
            message: message.into(),
        });
    }
}

pub fn has_errors(issues: &[Issue]) -> bool {
    issues.iter().any(|i| i.severity == Severity::Error)
}

/// Ports the router itself listens on; a port forward must not shadow them
/// without the administrator noticing.
const RESERVED_TCP: &[u16] = &[53, PORTAL_PORT];

/// Checks a configuration together with what its plugins answered for it.
/// Their own errors and warnings are part of the result.
pub fn validate(resolved: &Resolved) -> Vec<Issue> {
    let cfg = resolved.cfg;
    let mut r = Report::default();

    if cfg.version != CONFIG_VERSION {
        r.error("version", format!("Unsupported configuration version {} (expected {CONFIG_VERSION}).", cfg.version));
    }

    system(cfg, &mut r);
    networks(cfg, &mut r);
    tunnels(cfg, &mut r);

    let zones = cfg.zones();
    let zone_names: HashSet<&str> = zones.iter().map(|z| z.name.as_str()).collect();

    hosts(cfg, &zones, &mut r);
    rules(cfg, &zones, &mut r);
    dns(cfg, &mut r);
    ids(cfg, &zone_names, &mut r);
    samba(cfg, &zones, &mut r);
    media(cfg, &zones, &mut r);
    traffic(cfg, &zones, &mut r);
    on_this_system(resolved, &mut r);
    ddns(resolved, &zones, &mut r);
    portal(cfg, &zones, &mut r);
    plugins(resolved, &mut r);
    ipv6(resolved, &zones, &mut r);

    r.0
}

fn system(cfg: &Config, r: &mut Report) {
    let s = &cfg.system;
    if !valid_hostname(&s.hostname) {
        r.error("system.hostname", "Hostname must be a single DNS label (letters, digits, hyphens).");
    }
    if !valid_domain(&s.domain) {
        r.error("system.domain", "Local domain must be a valid DNS name, such as lan or home.arpa.");
    }
    for (path, port) in [("system.adminPort", s.admin_port), ("system.sshPort", s.ssh_port)] {
        if port == 0 {
            r.error(path, "Port must be between 1 and 65535.");
        }
    }
    if s.admin_port == s.ssh_port {
        r.error("system.adminPort", "The console and SSH cannot share a port.");
    }
    if [53, PORTAL_PORT, UNBOUND_PORT, 445].contains(&s.admin_port) {
        r.error("system.adminPort", "This port is used by another router service.");
    }
    if cfg.media.enabled && [s.admin_port, s.ssh_port].contains(&MEDIA_PORT) {
        r.error("media.enabled", format!("The media server uses port {MEDIA_PORT}, which the console or SSH is set to. Move that to another port first."));
    }
    // Interfaces that are let in without being one of the networks.
    let mut let_in: Vec<&str> = vec![];
    for (i, name) in s.management_interfaces.iter().enumerate() {
        let p = format!("system.managementInterfaces[{i}]");
        if !valid_ifname(name) || name == "lo" {
            r.error(p, "Give the interface's name as the system has it, such as wlan0.");
        } else if let Some(n) = cfg.networks.iter().find(|n| n.interface == *name || n.ifname() == *name) {
            r.error(p, format!("{name} is the interface of the network {0}, so it cannot also be listed under \"Also let in from these interfaces\" on the System page. Take it off that list. To reach SSH and the console through it, tick \"Allow this console and SSH from this network\" on {0}.", n.name));
        } else if cfg.vpn.wireguard.iter().any(|t| t.interface == *name) {
            r.error(p, format!("{name} is a VPN tunnel here, so it cannot also be listed under \"Also let in from these interfaces\" on the System page. Take it off that list. To reach SSH and the console through it, tick \"Allow this console and SSH through the tunnel\" on the tunnel."));
        } else if let_in.contains(&name.as_str()) {
            r.error(p, format!("{name} is listed twice."));
        } else {
            let_in.push(name);
        }
    }
    if s.management_interfaces.len() > 8 {
        r.error("system.managementInterfaces", "List at most 8 interfaces.");
    } else if !let_in.is_empty() {
        let (which, it) = if let_in.len() == 1 { ("is not one of the networks here", "it") } else { ("are not among the networks here", "them") };
        r.warn(
            "system.managementInterfaces",
            format!("SSH and the console can be reached through {}, which {which}. Lignite does not configure {it}: whoever is on the other side can try to sign in.", let_in.join(", ")),
        );
    }
    let mut seen = HashSet::new();
    for (i, k) in s.ssh_keys.iter().enumerate() {
        let p = format!("system.sshKeys[{i}]");
        if k.name.trim().is_empty() || k.name.len() > 60 || safe_text(&k.name, 60) != k.name.trim() {
            r.error(format!("{p}.name"), "Give the key a name of up to 60 letters, digits, spaces and simple punctuation.");
        }
        if !crate::sshkey::valid_account(&k.user) {
            r.error(format!("{p}.user"), "Choose the account this key logs in to (lowercase letters, digits, - and _).");
        } else if k.user == "root" {
            r.warn(format!("{p}.user"), format!("The key \"{}\" logs in as root, with full control of the router and nothing to confirm. An ordinary account that uses sudo is safer.", k.name.trim()));
        }
        match crate::sshkey::parse(&k.key) {
            Err(message) => r.error(format!("{p}.key"), message),
            // Stored exactly as it will be written: type and key, nothing else.
            Ok(parsed) if parsed.canonical() != k.key => r.error(format!("{p}.key"), "Store the key as its type and the key only, without a comment."),
            Ok(parsed) => {
                if !seen.insert((k.user.clone(), parsed.blob)) {
                    r.error(format!("{p}.key"), format!("This key is already listed for {}.", k.user));
                }
            }
        }
    }
    if !s.ssh_password_login && s.ssh_keys.is_empty() {
        r.warn(
            "system.sshPasswordLogin",
            "Password logins over SSH are being turned off and no SSH key is listed here. Unless a key is already installed in an account's own ~/.ssh/authorized_keys, nobody will be able to log in over SSH. The console, and a keyboard and screen on the router, still work.",
        );
    }
    if s.ssh_keys.len() > 64 {
        r.error("system.sshKeys", "At most 64 SSH keys.");
    }
}

/// More than one way out: which one is used, and what Lignite does not do yet.
fn several_upstreams(cfg: &Config, r: &mut Report) {
    let mut ways: Vec<&Network> = cfg.networks.iter().filter(|n| n.default_route()).collect();
    if ways.len() < 2 {
        return;
    }
    ways.sort_by_key(|n| n.route_metric());
    let tied: Vec<&str> = ways.iter().filter(|n| ways.iter().filter(|o| o.route_metric() == n.route_metric()).count() > 1).map(|n| n.name.as_str()).collect();
    if !tied.is_empty() {
        r.warn(
            "networks",
            format!("{} have the same metric ({}), so which of them carries the traffic is left to chance. Give each upstream network a metric of its own; the lowest is used first.", list(&tied), ways.iter().find(|n| n.name == tied[0]).map(|n| n.route_metric()).unwrap_or(0)),
        );
    } else {
        let rest: Vec<&str> = ways[1..].iter().map(|n| n.name.as_str()).collect();
        r.warn(
            "networks",
            format!(
                "{} carries the traffic; {} {} over only when the link before it goes down. Lignite does not yet test whether the internet can be reached through a link that is up, so a provider that stops answering is not noticed.",
                ways[0].name,
                list(&rest),
                if rest.len() == 1 { "takes" } else { "take" }
            ),
        );
    }
    // A rule names one network: what is allowed out through one upstream says
    // nothing about another.
    let open = |n: &Network| cfg.rules.iter().any(|rule| rule.enabled && rule.action == Action::Allow && rule.nat.is_none() && (rule.destination == n.name || rule.destination == ANY));
    if ways.iter().any(|n| open(n)) {
        for (i, n) in cfg.networks.iter().enumerate().filter(|(_, n)| n.default_route() && !open(n)) {
            r.warn(format!("networks[{i}]"), format!("No rule allows anything out through {}. Rules that name another upstream network do not cover it: add one with {} as its destination for the networks that should use it.", n.name, n.name));
        }
    }
}

/// `A`, `A and B`, `A, B and C`.
fn list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => one.to_string(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn networks(cfg: &Config, r: &mut Report) {
    let mut names = HashSet::new();
    let mut ifnames = HashSet::new();
    let mut subnets: Vec<(usize, Cidr4)> = vec![];

    if !cfg.networks.iter().any(|n| n.kind == NetworkKind::Wan) {
        r.warn("networks", "No WAN network is defined; the router has no upstream.");
    }
    several_upstreams(cfg, r);
    if !cfg.networks.iter().any(|n| n.management) && !cfg.vpn.wireguard.iter().any(|t| t.management) {
        r.error("networks", "No network allows management access; you would be locked out of the console and SSH.");
    }

    for (i, n) in cfg.networks.iter().enumerate() {
        let p = format!("networks[{i}]");
        if !valid_zone_name(&n.name) {
            r.error(format!("{p}.name"), "Name must start with a letter and use only letters, digits, - and _ (max 24).");
        }
        if !names.insert(n.name.to_ascii_lowercase()) {
            r.error(format!("{p}.name"), format!("Network name {} is used more than once.", n.name));
        }
        if !valid_ifname(&n.interface) {
            r.error(format!("{p}.interface"), "Not a valid interface name.");
            continue;
        }
        if let Some(v) = n.vlan {
            if !(1..=4094).contains(&v) {
                r.error(format!("{p}.vlan"), "VLAN id must be between 1 and 4094.");
            }
        }
        let ifname = n.ifname();
        if !valid_ifname(&ifname) {
            r.error(format!("{p}.vlan"), format!("Interface name {ifname} is longer than 15 characters."));
        }
        if !ifnames.insert(ifname.clone()) {
            let hint = if n.vlan.is_some() && !ifname.contains('.') { " VLANs on long interface names are named vlan<id>, so the same VLAN id cannot be used on two such interfaces." } else { "" };
            r.error(format!("{p}.interface"), format!("{ifname} carries more than one network.{hint}"));
        }
        if let Some(mtu) = n.mtu {
            if !(576..=9216).contains(&mtu) {
                r.error(format!("{p}.mtu"), "MTU must be between 576 and 9216.");
            }
        }
        if let Some(ap) = &n.access_point {
            access_point(cfg, i, n, ap, r);
        }

        match (&n.address, n.kind) {
            (None, NetworkKind::Lan) => r.error(format!("{p}.address"), "A local network needs a static address, such as 192.168.10.1/24."),
            (None, NetworkKind::Wan) => {
                if n.gateway.is_some() {
                    r.error(format!("{p}.gateway"), "A gateway only applies to a static address.");
                }
            }
            (Some(a), _) => match Cidr4::parse(a) {
                None => r.error(format!("{p}.address"), "Address must be IPv4 CIDR, such as 192.168.10.1/24."),
                Some(c) => {
                    if !c.is_host_address() || c.prefix < 8 {
                        r.error(format!("{p}.address"), "Use the router's own address inside the subnet, not the network or broadcast address.");
                    }
                    for (j, other) in &subnets {
                        if c.overlaps(other) {
                            r.error(format!("{p}.address"), format!("Subnet overlaps with {}.", cfg.networks[*j].name));
                        }
                    }
                    subnets.push((i, c));
                    if let Some(g) = &n.gateway {
                        match parse_ipv4(g) {
                            Some(ip) if c.contains(ip) && ip != c.addr => {}
                            _ => r.error(format!("{p}.gateway"), "Gateway must be another address inside this network's subnet."),
                        }
                    }
                    if n.kind == NetworkKind::Wan && n.gateway.is_none() {
                        r.warn(format!("{p}.gateway"), "Static WAN without a gateway: no default route will exist.");
                    }
                }
            },
        }
        if n.kind == NetworkKind::Lan && n.gateway.is_some() {
            r.error(format!("{p}.gateway"), "Only a WAN network takes a gateway.");
        }
        if let Some(m) = n.metric {
            if n.kind == NetworkKind::Lan {
                r.error(format!("{p}.metric"), "Only an upstream network takes a metric.");
            } else if !(1..=65535).contains(&m) {
                r.error(format!("{p}.metric"), "A metric is a number from 1 to 65535. Among several upstream networks the lowest is used first.");
            }
        }

        if let Some(d) = &n.dhcp {
            let dp = format!("{p}.dhcp");
            if n.kind == NetworkKind::Wan {
                r.error(&dp, "A DHCP server cannot run on a WAN network.");
            }
            if !(1..=24 * 365).contains(&d.lease_hours) {
                r.error(format!("{dp}.leaseHours"), "Lease time must be between 1 hour and 1 year.");
            }
            match (parse_ipv4(&d.start), parse_ipv4(&d.end), n.cidr()) {
                (Some(s), Some(e), Some(c)) => {
                    if !c.contains(s) || !c.contains(e) {
                        r.error(&dp, "DHCP range must lie inside the network's subnet.");
                    } else if u32::from(s) > u32::from(e) {
                        r.error(&dp, "DHCP range start is after its end.");
                    } else if u32::from(s) <= u32::from(c.addr) && u32::from(c.addr) <= u32::from(e) {
                        r.error(&dp, "DHCP range must not include the router's own address.");
                    }
                }
                (None, _, _) | (_, None, _) => r.error(&dp, "DHCP range start and end must be IPv4 addresses."),
                _ => {}
            }
        }
        if n.kind == NetworkKind::Wan && n.management {
            r.warn(format!("{p}.management"), "The console and SSH will be reachable from this network's side: from the internet, when that is where it leads.");
        }
    }
}

/// A Wi-Fi network the router offers on one of its own radios.
fn access_point(cfg: &Config, i: usize, n: &Network, ap: &AccessPoint, r: &mut Report) {
    use crate::wifi;
    let p = format!("networks[{i}].accessPoint");
    if n.kind != NetworkKind::Lan {
        r.error(&p, "Only a local network can be a Wi-Fi access point. An upstream network on a Wi-Fi interface joins someone else's Wi-Fi network instead.");
        return;
    }
    if n.vlan.is_some() {
        r.error(format!("networks[{i}].vlan"), "A Wi-Fi access point has no VLANs: the devices that join are all on this one network.");
    }
    if !wifi::plain_ifname(&n.interface) {
        r.error(format!("networks[{i}].interface"), format!("An access point's interface is named with letters, digits and _ only; {} has something else in it.", n.interface));
    }
    if let Some(other) = cfg.networks.iter().find(|o| o.name != n.name && o.interface == n.interface) {
        r.error(format!("networks[{i}].interface"), format!("{} is the access point's radio and cannot carry {} as well.", n.interface, other.name));
    }
    if !valid_id(&ap.id) {
        r.error(format!("{p}.id"), "Invalid access point id.");
    } else if cfg.networks.iter().take(i).filter_map(|o| o.access_point.as_ref()).any(|o| o.id == ap.id) {
        r.error(format!("{p}.id"), "Two access points share an id, and with it their passphrase. Give each its own.");
    }
    if !wifi::valid_ssid(&ap.ssid) {
        r.error(format!("{p}.ssid"), "Give the Wi-Fi network a name of 1 to 32 characters (fewer with accents or emoji, which take more room), with no space at either end.");
    }
    if !wifi::valid_country(&ap.country) {
        r.error(format!("{p}.country"), "Give the country the router is in as its two-letter code, such as US, GB or NL. It decides which channels the radio may use.");
    }
    if !wifi::valid_channel(ap.band, ap.channel) {
        let offered = match ap.band {
            WifiBand::Band24 => "1 to 13".to_string(),
            WifiBand::Band5 => wifi::CHANNELS_5.iter().map(u16::to_string).collect::<Vec<_>>().join(", "),
        };
        r.error(format!("{p}.channel"), format!("Channel {} is not one Lignite offers on this band. Choose from {offered}.", ap.channel));
    } else if !wifi::valid_width(ap.band, ap.channel, ap.width) {
        let why = match (ap.band, ap.channel) {
            (WifiBand::Band24, _) => "On 2.4 GHz a channel is 20 MHz wide: a wider one would cover most of the band and the neighbours' networks with it.",
            (_, 165) => "Channel 165 stands alone and can only be 20 MHz wide.",
            _ => "A channel is 20, 40 or 80 MHz wide.",
        };
        r.error(format!("{p}.width"), why);
    }
    if ap.security == WifiSecurity::Open {
        let also = if n.management { " It also allows the console and SSH, so anyone in range can try to sign in to the router." } else { "" };
        r.warn(format!("{p}.security"), format!("{} has no passphrase: anyone in range can join {}, and nothing sent over it is encrypted.{also}", ap.ssid, n.name));
    }
}

fn tunnels(cfg: &Config, r: &mut Report) {
    let mut names: HashSet<String> = cfg.networks.iter().map(|n| n.name.to_ascii_lowercase()).collect();
    let mut ifnames: HashSet<String> = cfg.networks.iter().map(|n| n.ifname()).collect();
    let mut ports = HashSet::new();
    for (i, t) in cfg.vpn.wireguard.iter().enumerate() {
        let p = format!("vpn.wireguard[{i}]");
        if !valid_zone_name(&t.name) {
            r.error(format!("{p}.name"), "Name must start with a letter and use only letters, digits, - and _.");
        }
        if !names.insert(t.name.to_ascii_lowercase()) {
            r.error(format!("{p}.name"), format!("Name {} is already used by another network or tunnel.", t.name));
        }
        if !valid_ifname(&t.interface) {
            r.error(format!("{p}.interface"), "Not a valid interface name.");
        } else if !ifnames.insert(t.interface.clone()) {
            r.error(format!("{p}.interface"), format!("Interface {} is already in use.", t.interface));
        }
        let cidr = Cidr4::parse(&t.address);
        match cidr {
            Some(c) if c.is_host_address() => {
                for n in &cfg.networks {
                    if n.cidr().is_some_and(|o| o.overlaps(&c)) {
                        r.error(format!("{p}.address"), format!("Tunnel subnet overlaps with {}.", n.name));
                    }
                }
            }
            _ => r.error(format!("{p}.address"), "Tunnel address must be IPv4 CIDR, such as 10.90.0.1/24."),
        }
        if t.listen_port == 0 || !ports.insert(t.listen_port) {
            r.error(format!("{p}.listenPort"), "Listen port must be unique and between 1 and 65535.");
        }
        let mut keys = HashSet::new();
        for (j, peer) in t.peers.iter().enumerate() {
            let pp = format!("{p}.peers[{j}]");
            if safe_text(&peer.name, 48).is_empty() {
                r.error(format!("{pp}.name"), "Give this peer a name.");
            }
            if !valid_wg_key(&peer.public_key) {
                r.error(format!("{pp}.publicKey"), "Not a WireGuard public key.");
            } else if !keys.insert(&peer.public_key) {
                r.error(format!("{pp}.publicKey"), "This key is already used by another peer on the tunnel.");
            }
            if peer.allowed_ips.is_empty() {
                r.error(format!("{pp}.allowedIps"), "A peer needs at least one allowed address.");
            }
            for a in &peer.allowed_ips {
                if Cidr4::parse(a).is_none() {
                    r.error(format!("{pp}.allowedIps"), format!("{a} is not IPv4 CIDR (for one client use /32)."));
                }
            }
            if let Some(e) = &peer.endpoint {
                let ok = e.rsplit_once(':').is_some_and(|(h, port)| {
                    (valid_domain(h) || parse_ipv4(h).is_some()) && Ports::parse(port).is_some_and(|p| matches!(p, Ports::Single(_)))
                });
                if !ok {
                    r.error(format!("{pp}.endpoint"), "Endpoint must be host:port.");
                }
            }
        }
    }
}

fn hosts(cfg: &Config, zones: &[Zone], r: &mut Report) {
    let mut ids = HashSet::new();
    let mut addrs = HashSet::new();
    let mut macs = HashSet::new();
    for (i, h) in cfg.hosts.iter().enumerate() {
        let p = format!("hosts[{i}]");
        if !valid_id(&h.id) || !ids.insert(&h.id) {
            r.error(format!("{p}.id"), "Host id must be unique and use letters, digits, - and _.");
        }
        if h.name.trim().is_empty() || h.name.len() > 64 {
            r.error(format!("{p}.name"), "Host name is required (max 64 characters).");
        }
        if !h.position.iter().all(|v| v.is_finite()) {
            r.error(format!("{p}.position"), "Position must be finite numbers.");
        }
        let ip = parse_ipv4(&h.address);
        if ip.is_none() {
            r.error(format!("{p}.address"), "Host address must be a single IPv4 address.");
        } else if !addrs.insert(&h.address) {
            r.error(format!("{p}.address"), format!("Address {} belongs to more than one host.", h.address));
        }
        let zone = zones.iter().find(|z| z.name == h.zone);
        match zone {
            None => r.error(format!("{p}.zone"), format!("Unknown network {}.", h.zone)),
            Some(z) => {
                if let (Some(ip), Some(c), true) = (ip, z.cidr, z.kind != ZoneKind::Wan) {
                    if !c.contains(ip) {
                        r.warn(format!("{p}.address"), format!("{} is outside {}'s subnet {}.", h.address, z.name, c.network_string()));
                    }
                }
            }
        }
        if let Some(mac) = &h.mac {
            if !valid_mac(mac) {
                r.error(format!("{p}.mac"), "MAC address must look like aa:bb:cc:dd:ee:ff.");
            } else if !macs.insert(mac.to_ascii_lowercase()) {
                r.error(format!("{p}.mac"), "This MAC address is reserved for another host.");
            }
            if zone.is_some_and(|z| !z.dhcp) {
                r.warn(format!("{p}.mac"), "This host's network has no DHCP server, so the reservation has no effect.");
            }
        }
    }
}

fn rules(cfg: &Config, zones: &[Zone], r: &mut Report) {
    let mut ids = HashSet::new();
    let mut forwards = HashSet::new();
    let kind = |name: &str| zones.iter().find(|z| z.name == name).map(|z| z.kind);
    for (i, rule) in cfg.rules.iter().enumerate() {
        let p = format!("rules[{i}]");
        if !valid_id(&rule.id) || !ids.insert(&rule.id) {
            r.error(format!("{p}.id"), "Rule id must be unique and use letters, digits, - and _.");
        }
        if rule.name.trim().is_empty() || rule.name.len() > 100 {
            r.error(format!("{p}.name"), "Rule name is required (max 100 characters).");
        }
        for (side, zone) in [("source", &rule.source), ("destination", &rule.destination)] {
            if zone != ANY && kind(zone).is_none() {
                r.error(format!("{p}.{side}"), format!("Unknown network {zone}."));
            }
        }
        for (side, addr, host) in [
            ("source", &rule.source_address, &rule.source_host),
            ("destination", &rule.destination_address, &rule.destination_host),
        ] {
            if let Some(a) = addr {
                if parse_ipv4_or_cidr(a).is_none() && parse_ipv6_or_cidr(a).is_none() {
                    r.error(format!("{p}.{side}Address"), "Address must be an IPv4 or IPv6 address, or a network in CIDR form.");
                }
            }
            if let Some(id) = host {
                match cfg.hosts.iter().find(|h| &h.id == id) {
                    None => r.error(format!("{p}.{side}Host"), format!("Rule refers to a host that no longer exists ({id}).")),
                    Some(h) => {
                        if addr.as_deref() != Some(h.address.as_str()) {
                            r.error(format!("{p}.{side}Address"), format!("Address is out of date for host {}.", h.name));
                        }
                    }
                }
            }
        }
        if let (Some(a), Some(b)) = (&rule.source_address, &rule.destination_address) {
            if is_ipv6(a) != is_ipv6(b) {
                r.error(format!("{p}.destinationAddress"), "One address is IPv4 and the other IPv6, so no connection can match both.");
            }
        }
        let ports = Ports::parse(&rule.port);
        match (rule.protocol, ports) {
            (_, None) => r.error(format!("{p}.port"), "Port must be Any, a port (443) or a range (8000-8100)."),
            (Protocol::Any | Protocol::Icmp, Some(Ports::Single(_) | Ports::Range(..))) => {
                r.error(format!("{p}.port"), "A port only applies to TCP or UDP.")
            }
            _ => {}
        }
        if let Some(nat) = &rule.nat {
            let np = format!("{p}.nat");
            if kind(&rule.source) != Some(ZoneKind::Wan) {
                r.error(&np, "A port forward needs a WAN network as its source.");
            }
            if matches!(kind(&rule.destination), Some(ZoneKind::Wan) | None) {
                r.error(&np, "A port forward needs a local network as its destination.");
            }
            if !matches!(rule.protocol, Protocol::Tcp | Protocol::Udp) || rule.action != Action::Allow {
                r.error(&np, "A port forward must be an Allow rule for TCP or UDP.");
            }
            if !rule.destination_address.as_deref().is_some_and(|a| parse_ipv4(a).is_some()) {
                r.error(&np, "A port forward needs a single destination host address.");
            }
            if rule.source_address.as_deref().is_some_and(is_ipv6) {
                r.error(format!("{p}.sourceAddress"), "A port forward is for IPv4, so its source address must be an IPv4 one.");
            }
            if !matches!(ports, Some(Ports::Single(_))) {
                r.error(format!("{p}.port"), "A port forward needs a single internal port.");
            }
            if nat.public_address != ANY && parse_ipv4(&nat.public_address).is_none() {
                r.error(format!("{np}.publicAddress"), "Public address must be IPv4 or Any.");
            }
            match Ports::parse(&nat.public_port) {
                Some(Ports::Single(port)) => {
                    if rule.enabled && !forwards.insert((rule.protocol, nat.public_address.clone(), port)) {
                        r.error(format!("{np}.publicPort"), "Another enabled port forward already uses this public port.");
                    }
                    if rule.protocol == Protocol::Tcp && (RESERVED_TCP.contains(&port) || port == cfg.system.admin_port || port == cfg.system.ssh_port) {
                        r.warn(format!("{np}.publicPort"), format!("Public port {port} is also used by the router itself on some networks."));
                    }
                }
                _ => r.error(format!("{np}.publicPort"), "Public port must be a single port between 1 and 65535."),
            }
        }
        if rule.enabled
            && rule.action == Action::Allow
            && kind(&rule.source) == Some(ZoneKind::Wan)
            && rule.source_address.is_none()
            && rule.nat.is_none()
            && rule.destination != rule.source
        {
            r.warn(&p, "This allows unsolicited traffic from the whole internet into a local network.");
        }
    }
}

fn dns(cfg: &Config, r: &mut Report) {
    let d = &cfg.dns;
    if d.mode == DnsMode::Forward && d.forwarders.is_empty() {
        r.error("dns.forwarders", "Forwarding mode needs at least one upstream resolver.");
    }
    for (i, f) in d.forwarders.iter().enumerate() {
        if parse_ipv4(&f.address).is_none() {
            r.error(format!("dns.forwarders[{i}].address"), "Resolver must be an IPv4 address.");
        }
        if let Some(n) = &f.tls_name {
            if !valid_domain(n) {
                r.error(format!("dns.forwarders[{i}].tlsName"), "TLS name must be the resolver's certificate host name.");
            }
        }
    }
    let with_tls = d.forwarders.iter().filter(|f| f.tls_name.is_some()).count();
    if d.mode == DnsMode::Forward && with_tls != 0 && with_tls != d.forwarders.len() {
        r.error("dns.forwarders", "Either every resolver uses TLS or none does.");
    }
    for (i, l) in d.blocking.lists.iter().enumerate() {
        let ok = l.url.len() <= 500
            && (l.url.starts_with("https://") || l.url.starts_with("http://"))
            && l.url.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\'' | b'\\' | b'`' | b'<' | b'>'));
        if !ok {
            r.error(format!("dns.blocking.lists[{i}].url"), "List URL must be an http(s) URL.");
        } else if l.url.starts_with("http://") {
            r.warn(format!("dns.blocking.lists[{i}].url"), "This list is fetched without TLS and could be altered in transit.");
        }
    }
    for (name, list) in [("allow", &d.blocking.allow), ("deny", &d.blocking.deny)] {
        for (i, dom) in list.iter().enumerate() {
            if !valid_domain(dom) {
                r.error(format!("dns.blocking.{name}[{i}]"), format!("{dom} is not a valid domain name."));
            }
        }
    }
    for (i, rec) in d.records.iter().enumerate() {
        if !valid_domain(&rec.name) {
            r.error(format!("dns.records[{i}].name"), "Record name must be a valid DNS name.");
        }
        if parse_ipv4(&rec.address).is_none() {
            r.error(format!("dns.records[{i}].address"), "Record address must be IPv4.");
        }
    }
}

fn ids(cfg: &Config, zone_names: &HashSet<&str>, r: &mut Report) {
    let i = &cfg.ids;
    for (n, z) in i.networks.iter().enumerate() {
        if !zone_names.contains(z.as_str()) {
            r.error(format!("ids.networks[{n}]"), format!("Unknown network {z}."));
        }
    }
    for (n, expr) in i.drop.iter().enumerate() {
        let ok = !expr.is_empty()
            && expr.len() <= 120
            && expr.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'.' | b'-' | b'_' | b'*' | b' ' | b'/'));
        if !ok {
            r.error(format!("ids.drop[{n}]"), "Use suricata-update match syntax, such as group:emerging-malware.rules or a signature id.");
        }
    }
    if !i.enabled {
        return;
    }
    match i.mode {
        IdsMode::Ids if i.networks.is_empty() => r.error("ids.networks", "Choose at least one network to monitor."),
        IdsMode::Ips if cfg.firewall.flow_offload => {
            r.warn("firewall.flowOffload", "Inline inspection needs every packet, so flow offload is switched off while IPS is enabled.")
        }
        _ => {}
    }
}

fn samba(cfg: &Config, zones: &[Zone], r: &mut Report) {
    let s = &cfg.samba;
    let ok_group = !s.workgroup.is_empty() && s.workgroup.len() <= 15 && s.workgroup.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !ok_group {
        r.error("samba.workgroup", "Workgroup must be 1–15 letters, digits, - or _.");
    }
    for (i, z) in s.networks.iter().enumerate() {
        match zones.iter().find(|x| &x.name == z) {
            None => r.error(format!("samba.networks[{i}]"), format!("Unknown network {z}.")),
            Some(x) if x.kind == ZoneKind::Wan => r.error(format!("samba.networks[{i}]"), "File sharing cannot be offered on a WAN network."),
            _ => {}
        }
    }
    if s.enabled && s.networks.is_empty() {
        r.error("samba.networks", "Choose at least one network to share files on.");
    }
    let mut names = HashSet::new();
    for (i, sh) in s.shares.iter().enumerate() {
        let p = format!("samba.shares[{i}]");
        let reserved = ["global", "homes", "printers", "print$", "ipc$"];
        let ok = !sh.name.is_empty()
            && sh.name.len() <= 32
            && sh.name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            && !reserved.contains(&sh.name.to_ascii_lowercase().as_str());
        if !ok || !names.insert(sh.name.to_ascii_lowercase()) {
            r.error(format!("{p}.name"), "Share name must be unique: letters, digits, - and _ (max 32).");
        }
        if let Some(s3) = &sh.s3 {
            s3_backing(s3, &p, r);
        } else if !valid_path(&sh.path) || sh.path == "/" {
            r.error(format!("{p}.path"), "Path must be an absolute directory, such as /srv/share.");
        } else if ["/etc", "/boot", "/proc", "/sys", "/dev", "/run", "/root", "/var/lib/lignite", S3_MOUNT_ROOT, S3_CACHE_ROOT].iter().any(|d| sh.path == *d || sh.path.starts_with(&format!("{d}/"))) {
            r.error(format!("{p}.path"), "This directory holds system files and cannot be shared.");
        }
        if sh.as_owner && sh.s3.is_some() {
            r.error(format!("{p}.asOwner"), "A share kept in S3 has no folder owner to act as. Switch this off.");
        } else if sh.as_owner && sh.guest {
            r.error(format!("{p}.asOwner"), "A share cannot both act as its folder's owner and let people in without a password: anyone on the network would have the owner's rights. Switch one of them off.");
        }
        for u in &sh.users {
            if !valid_user(u) {
                r.error(format!("{p}.users"), format!("{u} is not a valid account name."));
            }
        }
        if sh.guest && !sh.read_only {
            r.warn(&p, "Anyone on the selected networks can write to this share without a password.");
        }
    }
}

fn ddns(resolved: &Resolved, zones: &[Zone], r: &mut Report) {
    let cfg = resolved.cfg;
    use crate::ddns::{host_for, valid_login, valid_server};
    let d = &cfg.ddns;
    if d.enabled && d.entries.is_empty() {
        r.error("ddns.entries", "Add at least one name to keep up to date.");
    }
    if d.enabled && !zones.iter().any(|z| z.kind == ZoneKind::Wan) {
        r.error("ddns.enabled", "There is no upstream (WAN) network whose address could be published.");
    }
    if d.entries.len() > 16 {
        r.error("ddns.entries", "At most 16 accounts.");
    }
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for (i, e) in d.entries.iter().enumerate() {
        let p = format!("ddns.entries[{i}]");
        if !valid_id(&e.id) || !ids.insert(e.id.as_str()) {
            r.error(format!("{p}.id"), "Each account needs its own id: letters, digits, - and _.");
        }
        if e.hostnames.is_empty() || e.hostnames.len() > 16 {
            r.error(format!("{p}.hostnames"), "Give between 1 and 16 names.");
        }
        let zone = e.zone.to_ascii_lowercase();
        if e.provider == DdnsProvider::Cloudflare {
            if !valid_domain(&zone) || !zone.contains('.') || zone.contains('_') {
                r.error(format!("{p}.zone"), "Give the domain the names are in, as Cloudflare lists it: example.com.");
            }
        } else if !e.zone.is_empty() {
            r.error(format!("{p}.zone"), "Only Cloudflare takes a domain.");
        }
        let needs_login = matches!(e.provider, DdnsProvider::Noip | DdnsProvider::Dyndns2);
        if needs_login && !valid_login(&e.login) {
            r.error(format!("{p}.login"), "Give the account name or e-mail address you sign in to the service with.");
        } else if !needs_login && !e.login.is_empty() {
            r.error(format!("{p}.login"), "This service is signed in to with a token alone.");
        }
        if e.provider == DdnsProvider::Dyndns2 {
            if !valid_server(&e.server) {
                r.error(format!("{p}.server"), "Give the service's update server, such as members.dyndns.org, without https:// or a path.");
            }
        } else if !e.server.is_empty() {
            r.error(format!("{p}.server"), "Only the generic service takes a server.");
        }
        if e.ipv6 && e.provider == DdnsProvider::Noip {
            r.error(format!("{p}.ipv6"), "No-IP is only given the IPv4 address.");
        } else if e.ipv6 && d.enabled && !resolved.ipv6_active() {
            r.warn(format!("{p}.ipv6"), "IPv6 is not switched on, so there is no IPv6 address to publish for these names.");
        }
        for (j, h) in e.hostnames.iter().enumerate() {
            let hp = format!("{p}.hostnames[{j}]");
            let host = host_for(e.provider, h);
            let ok = match e.provider {
                DdnsProvider::Duckdns => valid_hostname(&host),
                DdnsProvider::Cloudflare => valid_domain(&host) && !host.contains('_') && (host == zone || host.ends_with(&format!(".{zone}"))),
                _ => valid_domain(&host) && host.contains('.') && !host.contains('_'),
            };
            if !ok {
                r.error(&hp, match e.provider {
                    DdnsProvider::Duckdns => "A DuckDNS name is one word, such as myhouse or myhouse.duckdns.org.",
                    DdnsProvider::Cloudflare => "The name has to be in the domain given: home.example.com for example.com.",
                    _ => "Give the full name, such as myhouse.ddns.net.",
                });
            } else if !names.insert((e.provider == DdnsProvider::Duckdns, host)) {
                r.error(&hp, "This name is listed twice.");
            }
        }
    }
}

/// Directories that are never offered to other machines.
const SYSTEM_DIRS: &[&str] = &["/etc", "/boot", "/proc", "/sys", "/dev", "/run", "/root", "/var/lib/lignite"];

/// What works differently, or not by itself, on the system this is for.
fn on_this_system(resolved: &Resolved, r: &mut Report) {
    let (cfg, platform) = (resolved.cfg, &resolved.platform);
    if cfg.ids.enabled && platform.package("suricata").is_none() {
        r.warn("ids.enabled", format!("{} has no Suricata package. This can only be applied once Suricata is installed some other way (on Arch it is in the AUR); until then, applying stops with a message saying so.", platform.source_name()));
    }
    if platform.is_arch() && cfg.media.enabled {
        for (i, folder) in cfg.media.folders.iter().enumerate() {
            if folder.path == "/home" || folder.path.starts_with("/home/") || folder.path == "/root" || folder.path.starts_with("/root/") {
                r.warn(format!("media.folders[{i}].path"), "Arch's media server is kept out of home directories, so it will find nothing in this folder. Use one outside /home, such as a folder on an attached drive.");
            }
        }
    }
}

fn traffic(cfg: &Config, zones: &[Zone], r: &mut Report) {
    let t = &cfg.traffic;
    for (i, z) in t.networks.iter().enumerate() {
        match zones.iter().find(|x| &x.name == z) {
            None => r.error(format!("traffic.networks[{i}]"), format!("Unknown network {z}.")),
            Some(x) if x.kind == ZoneKind::Wan => r.error(format!("traffic.networks[{i}]"), "Connections are recorded for the machines of local networks, not for a WAN network."),
            _ => {}
        }
    }
    if t.days == 0 || t.days > TRAFFIC_MAX_DAYS {
        r.error("traffic.days", format!("Keep connections for between 1 and {TRAFFIC_MAX_DAYS} days."));
    }
    if !(TRAFFIC_MIN_MEMORY_MB..=TRAFFIC_MAX_MEMORY_MB).contains(&t.memory_mb) {
        r.error("traffic.memoryMb", format!("Give the history between {TRAFFIC_MIN_MEMORY_MB} and {TRAFFIC_MAX_MEMORY_MB} megabytes of memory."));
    }
    if t.enabled && !cfg.dns.query_log {
        r.warn("traffic.enabled", "The DNS query log is switched off, so connections will be shown by address only: the names of sites come from what machines look up.");
    }
}

fn media(cfg: &Config, zones: &[Zone], r: &mut Report) {
    let m = &cfg.media;
    let name = m.name.trim();
    if name.is_empty() || name.chars().count() > 64 || name != m.name || name.starts_with('#') || m.name.chars().any(char::is_control) {
        r.error("media.name", "Give the media server a name of up to 64 characters, as players will show it.");
    }
    for (i, z) in m.networks.iter().enumerate() {
        match zones.iter().find(|x| &x.name == z) {
            None => r.error(format!("media.networks[{i}]"), format!("Unknown network {z}.")),
            Some(x) if x.kind == ZoneKind::Wan => r.error(format!("media.networks[{i}]"), "A media server cannot be offered on a WAN network."),
            _ => {}
        }
    }
    if m.networks.len() > MEDIA_MAX_NETWORKS {
        r.error("media.networks", format!("The media server can be offered on at most {MEDIA_MAX_NETWORKS} networks."));
    }
    if m.enabled && m.networks.is_empty() {
        r.error("media.networks", "Choose at least one network to offer the media server on.");
    }
    if m.enabled && m.folders.is_empty() {
        r.error("media.folders", "Add at least one folder for the media server to look in.");
    }
    if m.folders.len() > 16 {
        r.error("media.folders", "At most 16 folders.");
    }
    let within = |path: &str, dir: &str| path == dir || path.starts_with(&format!("{dir}/"));
    let mut seen: Vec<&str> = vec![];
    for (i, f) in m.folders.iter().enumerate() {
        let p = format!("media.folders[{i}].path");
        let path = f.path.trim_end_matches('/');
        if !valid_path(&f.path) || path.is_empty() || f.path.ends_with('/') || f.path.starts_with(' ') || f.path.ends_with(' ') {
            r.error(p, "Path must be an absolute directory, such as /srv/media, without a trailing slash.");
        } else if within(path, S3_MOUNT_ROOT) || within(path, S3_CACHE_ROOT) {
            r.error(p, "Files kept in S3 cannot be served as media: the media server would download every one of them to read what it is.");
        } else if SYSTEM_DIRS.iter().any(|d| within(path, d)) {
            r.error(p, "This directory holds system files and cannot be served.");
        } else if seen.iter().any(|other| within(path, other) || within(other, path)) {
            r.error(p, "This folder is the same as, inside, or around another one in the list. Each file should be reachable through one folder only.");
        } else {
            seen.push(path);
        }
    }
}

fn s3_backing(s3: &S3Backing, p: &str, r: &mut Report) {
    // General purpose bucket names: 3–63 of lowercase letters, digits, dots
    // and hyphens, starting and ending with a letter or digit.
    let b = s3.bucket.as_bytes();
    let bucket_ok = (3..=63).contains(&b.len())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'.'))
        && b[0].is_ascii_alphanumeric()
        && b[b.len() - 1].is_ascii_alphanumeric()
        && !s3.bucket.contains("..");
    if !bucket_ok {
        r.error(format!("{p}.s3.bucket"), "Bucket name must be 3–63 lowercase letters, digits, dots or hyphens.");
    }
    let prefix_ok = s3.prefix.len() <= 200
        && !s3.prefix.starts_with('/')
        && !s3.prefix.ends_with('/')
        && !s3.prefix.split('/').any(|part| part == ".." || part == "." || (part.is_empty() && !s3.prefix.is_empty()))
        && s3.prefix.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'_' | b'.'));
    if !prefix_ok {
        r.error(format!("{p}.s3.prefix"), "Folder must be a plain path inside the bucket, such as shared/office, without leading or trailing slashes.");
    }
    let region_ok = (1..=32).contains(&s3.region.len()) && s3.region.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
    if !region_ok {
        r.error(format!("{p}.s3.region"), "Region must look like us-east-1.");
    }
    if let Some(e) = &s3.endpoint {
        let ok = e.len() <= 200
            && e.strip_prefix("https://").is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b':' | b'/')));
        if !ok {
            r.error(format!("{p}.s3.endpoint"), "Endpoint must be an https:// address, such as https://s3.example.com.");
        }
    }
    if !(1..=2000).contains(&s3.cache_gb) {
        r.error(format!("{p}.s3.cacheGb"), "Buffer size must be between 1 and 2000 GB.");
    }
    if s3.upload_delay_secs > 3600 {
        r.error(format!("{p}.s3.uploadDelaySecs"), "Upload delay must be at most an hour.");
    } else if s3.upload_delay_secs > 60 {
        r.warn(format!("{p}.s3.uploadDelaySecs"), "Until a file has been uploaded it exists only on the router. A long delay widens that window.");
    }
}

fn portal(cfg: &Config, zones: &[Zone], r: &mut Report) {
    let pt = &cfg.portal;
    for (i, z) in pt.networks.iter().enumerate() {
        match zones.iter().find(|x| &x.name == z) {
            None => r.error(format!("portal.networks[{i}]"), format!("Unknown network {z}.")),
            Some(x) if x.kind != ZoneKind::Lan => r.error(format!("portal.networks[{i}]"), "The portal can only guard a local network."),
            Some(x) if x.management && pt.enabled => r.warn(format!("portal.networks[{i}]"), format!("{z} is also a management network; its clients will have to pass the portal too.")),
            _ => {}
        }
    }
    if pt.enabled && pt.networks.is_empty() {
        r.error("portal.networks", "Choose the network the portal guards.");
    }
    if !(1..=60 * 24 * 30).contains(&pt.session_minutes) {
        r.error("portal.sessionMinutes", "Session length must be between 1 minute and 30 days.");
    }
    if pt.title.len() > 80 || pt.message.len() > 2000 {
        r.error("portal.message", "Portal title or message is too long.");
    }
    if let Some(p) = &pt.passphrase {
        if p.is_empty() || p.len() > 64 {
            r.error("portal.passphrase", "Access code must be 1–64 characters.");
        }
    }
}

fn ipv6(resolved: &Resolved, zones: &[Zone], r: &mut Report) {
    let cfg = resolved.cfg;
    // The order is checked whether or not IPv6 is on, so a stale name never
    // sits in the configuration waiting for the day it is switched on.
    let mut named = HashSet::new();
    for (i, name) in cfg.ipv6.order.iter().enumerate() {
        let path = format!("ipv6.order[{i}]");
        match zones.iter().find(|z| &z.name == name) {
            None => r.error(path, format!("Unknown network {name}.")),
            Some(z) if z.kind != ZoneKind::Lan => r.error(path, format!("{name} is not a local network; only local networks are given a share of the provider's block.")),
            Some(_) if !named.insert(name) => r.error(path, format!("{name} is named twice.")),
            Some(_) => {}
        }
    }
    if !cfg.ipv6.enabled {
        return;
    }
    if let Some(reason) = &resolved.ext.effects.ipv6_off {
        r.warn("ipv6.enabled", reason.clone());
        return;
    }
    if !zones.iter().any(|z| z.kind == ZoneKind::Wan) {
        r.warn("ipv6.enabled", "IPv6 needs an upstream (WAN) network to get addresses from.");
    }
    let takers: Vec<&str> = resolved.ipv6_networks().iter().map(|n| n.name.as_str()).collect();
    if takers.is_empty() {
        r.warn("ipv6.enabled", "No local network takes part in IPv6, so only the router itself would use it. Networks behind the guest portal, or that a plugin polices by IPv4 address, never take part.");
    }
    if takers.len() > 1 {
        r.warn(
            "ipv6.enabled",
            format!(
                "Each local network needs its own block of addresses from the provider. Some providers hand out only one; in that case {} gets IPv6 and {} {} without until more are available.",
                takers[0],
                takers[1..].join(", "),
                if takers.len() == 2 { "goes" } else { "go" }
            ),
        );
    }
    // Devices get public addresses and there is no address translation, so
    // rules mean something they did not mean with IPv4 alone.
    let kind = |name: &str| zones.iter().find(|z| z.name == name).map(|z| z.kind);
    let takes = |name: &str| name == ANY || takers.contains(&name);
    for (i, rule) in cfg.rules.iter().enumerate().filter(|(_, rule)| rule.enabled) {
        let by_address = rule.source_address.is_some() || rule.destination_address.is_some();
        let by_ipv4 = [&rule.source_address, &rule.destination_address].into_iter().flatten().any(|a| !is_ipv6(a));
        let from_outside = rule.source == ANY || kind(&rule.source) == Some(ZoneKind::Wan);
        if rule.action == Action::Allow && !by_address && from_outside && takes(&rule.destination) && !takers.is_empty() {
            r.warn(
                format!("rules[{i}]"),
                format!("With IPv6 on, rule \"{}\" lets the internet open connections to devices on {}: they have public IPv6 addresses, with no address translation in front of them.", rule.name, if rule.destination == ANY { "every local network".to_string() } else { rule.destination.clone() }),
            );
        }
        if rule.action == Action::Block && by_ipv4 && (takes(&rule.source) || takes(&rule.destination)) && !takers.is_empty() {
            r.warn(
                format!("rules[{i}]"),
                format!("Rule \"{}\" blocks by IPv4 address. With IPv6 on it does not stop the same device's IPv6 traffic, which the rules after it decide.", rule.name),
            );
        }
    }
}

/// What the plugins said about this configuration, and entries that
/// cannot belong to any plugin.
fn plugins(resolved: &Resolved, r: &mut Report) {
    for id in resolved.cfg.plugins.keys().filter(|id| !crate::plugin::valid_id(id)) {
        r.error(format!("plugins.{id}"), "A plugin's name is a lowercase letter followed by lowercase letters, digits or dashes.");
    }
    r.0.extend(resolved.ext.issues.iter().cloned());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::{Answer, Contributions, Effects};

    /// These tests are about the core alone: no plugin takes part.
    fn validate(cfg: &Config) -> Vec<Issue> {
        super::validate(&Resolved::without_plugins(cfg))
    }

    fn ipv6_networks(cfg: &Config) -> Vec<&str> {
        Resolved::without_plugins(cfg).ipv6_networks().iter().map(|n| n.name.as_str()).collect()
    }

    fn errors(cfg: &Config) -> Vec<String> {
        validate(cfg).into_iter().filter(|i| i.severity == Severity::Error).map(|i| format!("{}: {}", i.path, i.message)).collect()
    }

    #[test]
    fn starter_and_demo_are_valid() {
        assert_eq!(errors(&Config::starter("enp1s0f0", "enp1s0f1", "192.168.10.1/24")), Vec::<String>::new());
        assert_eq!(errors(&Config::demo()), Vec::<String>::new());
    }

    #[test]
    fn dynamic_dns_settings_are_checked() {
        let entry = |id: &str, provider: DdnsProvider, hostnames: &[&str]| DdnsEntry { id: id.into(), provider, hostnames: hostnames.iter().map(|h| h.to_string()).collect(), zone: String::new(), login: String::new(), server: String::new(), ipv6: false };
        let mut c = Config::demo();
        assert_eq!(errors(&c), Vec::<String>::new());
        c.ddns.enabled = true;
        assert!(errors(&c).iter().any(|m| m.starts_with("ddns.entries:")));
        c.ddns.entries = vec![
            DdnsEntry { zone: "example.com".into(), ..entry("cf", DdnsProvider::Cloudflare, &["home.example.com", "example.com"]) },
            entry("duck", DdnsProvider::Duckdns, &["myhouse.duckdns.org", "cabin"]),
            DdnsEntry { login: "sam@example.org".into(), ..entry("noip", DdnsProvider::Noip, &["myhouse.ddns.net"]) },
            DdnsEntry { login: "sam".into(), server: "members.dyndns.org".into(), ipv6: false, ..entry("other", DdnsProvider::Dyndns2, &["home.example.net"]) },
        ];
        assert_eq!(errors(&c), Vec::<String>::new());

        let broken = |change: &dyn Fn(&mut Config), path: &str| {
            let mut d = c.clone();
            change(&mut d);
            let e = errors(&d);
            assert!(e.iter().any(|m| m.starts_with(path)), "{path}: {e:?}");
        };
        broken(&|d| d.ddns.entries[1].id = "cf".into(), "ddns.entries[1].id:");
        broken(&|d| d.ddns.entries[0].id = "../x".into(), "ddns.entries[0].id:");
        broken(&|d| d.ddns.entries[0].hostnames.clear(), "ddns.entries[0].hostnames:");
        broken(&|d| d.ddns.entries[0].zone = "example".into(), "ddns.entries[0].zone:");
        broken(&|d| d.ddns.entries[0].hostnames[0] = "home.example.org".into(), "ddns.entries[0].hostnames[0]:");
        broken(&|d| d.ddns.entries[0].hostnames[0] = "notexample.com".into(), "ddns.entries[0].hostnames[0]:");
        broken(&|d| d.ddns.entries[0].login = "sam".into(), "ddns.entries[0].login:");
        broken(&|d| d.ddns.entries[1].hostnames[1] = "my house".into(), "ddns.entries[1].hostnames[1]:");
        broken(&|d| d.ddns.entries[1].hostnames[1] = "a.b".into(), "ddns.entries[1].hostnames[1]:");
        broken(&|d| d.ddns.entries[1].hostnames[1] = "MyHouse".into(), "ddns.entries[1].hostnames[1]:");
        broken(&|d| d.ddns.entries[1].zone = "duckdns.org".into(), "ddns.entries[1].zone:");
        broken(&|d| d.ddns.entries[2].login = "sam b".into(), "ddns.entries[2].login:");
        broken(&|d| d.ddns.entries[2].hostnames[0] = "myhouse".into(), "ddns.entries[2].hostnames[0]:");
        broken(&|d| d.ddns.entries[2].ipv6 = true, "ddns.entries[2].ipv6:");
        broken(&|d| d.ddns.entries[2].server = "x.example".into(), "ddns.entries[2].server:");
        broken(&|d| d.ddns.entries[3].server = "https://members.dyndns.org/nic".into(), "ddns.entries[3].server:");
        broken(&|d| d.ddns.entries[3].hostnames[0] = "a b\nprotocol=x".into(), "ddns.entries[3].hostnames[0]:");
        broken(&|d| d.networks.retain(|n| n.kind != NetworkKind::Wan), "ddns.enabled:");
        // A configuration written before dynamic DNS existed still loads.
        let mut old = serde_json::to_value(Config::demo()).unwrap();
        old.as_object_mut().unwrap().remove("ddns");
        assert_eq!(serde_json::from_value::<Config>(old).unwrap().ddns, Ddns::default());
        // No password or token is ever part of the configuration.
        let text = serde_json::to_string(&c).unwrap();
        assert!(!text.contains("password") && !text.contains("token") && !text.contains("secret"));
    }

    #[test]
    fn media_server_settings_are_checked() {
        let folder = |path: &str| MediaFolder { path: path.into(), kind: MediaKind::All };
        let mut c = Config::demo();
        assert_eq!(errors(&c), Vec::<String>::new(), "switched off and empty is fine");
        c.media.enabled = true;
        let e = errors(&c);
        assert!(e.iter().any(|m| m.starts_with("media.networks:")) && e.iter().any(|m| m.starts_with("media.folders:")), "{e:?}");
        c.media.networks = vec!["LAN".into(), "IoT".into()];
        c.media.folders = vec![folder("/srv/media/films"), MediaFolder { path: "/srv/music".into(), kind: MediaKind::Audio }];
        assert_eq!(errors(&c), Vec::<String>::new());

        for (bad, why) in [
            ("srv/media", "absolute"),
            ("/", "absolute"),
            ("/srv/media/", "trailing slash"),
            ("/srv/../etc", "absolute"),
            ("/srv/a,b", "absolute"),
            ("/srv/a\nmedia_dir=/etc", "absolute"),
            ("/etc/ssl", "system files"),
            ("/root", "system files"),
            ("/var/lib/lignite", "system files"),
            ("/srv/lignite/s3/photos", "kept in S3"),
            ("/var/cache/lignite/s3/photos", "kept in S3"),
            ("/srv/media", "inside, or around"),
            ("/srv/media/films/new", "inside, or around"),
            ("/srv/music", "inside, or around"),
        ] {
            let mut d = c.clone();
            d.media.folders.push(folder(bad));
            let e = errors(&d);
            assert!(e.iter().any(|m| m.starts_with("media.folders[2].path:") && m.contains(why)), "{bad:?}: {e:?}");
        }
        // A folder whose name only starts like another's is a different folder.
        let mut d = c.clone();
        d.media.folders.push(folder("/srv/media/films 2"));
        d.media.folders.push(folder("/srv/musical"));
        assert_eq!(errors(&d), Vec::<String>::new());

        for (name, ok) in [("Living room", true), ("Films & música", true), ("", false), (" padded ", false), ("#1", false), ("two\nlines", false), (&"x".repeat(65), false)] {
            let mut d = c.clone();
            d.media.name = name.into();
            assert_eq!(!errors(&d).iter().any(|m| m.starts_with("media.name:")), ok, "{name:?}");
        }
        let mut d = c.clone();
        d.media.networks = vec!["WAN".into(), "Nowhere".into()];
        let e = errors(&d);
        assert!(e.iter().any(|m| m.contains("cannot be offered on a WAN")) && e.iter().any(|m| m.contains("Unknown network Nowhere")), "{e:?}");
        // Nothing else on the router may already hold the media port.
        let mut d = c.clone();
        d.system.admin_port = MEDIA_PORT;
        assert!(errors(&d).iter().any(|m| m.starts_with("media.enabled:")));
        d.media.enabled = false;
        assert!(!errors(&d).iter().any(|m| m.starts_with("media.enabled:")), "only while the media server is on");
        // A configuration written before the media server existed still loads.
        let mut old = serde_json::to_value(Config::demo()).unwrap();
        old.as_object_mut().unwrap().remove("media");
        assert_eq!(serde_json::from_value::<Config>(old).unwrap().media, Media::default());
    }

    #[test]
    fn long_interface_names_still_take_vlans() {
        // X710 ports (i40e) carry a port suffix: enp1s0f0np0 is 11 characters.
        let mut c = Config::starter("enp1s0f0np0", "enp1s0f1np1", "192.168.10.1/24");
        let vlan = |name: &str, id: u16, third: u8| Network { name: name.into(), kind: NetworkKind::Lan, interface: "enp1s0f1np1".into(), vlan: Some(id), address: Some(format!("192.168.{third}.1/24")), gateway: None, mtu: None, dhcp: None, management: false, ping: true, ipv6: true, metric: None, access_point: None };
        c.networks.push(vlan("Guest", 20, 20));
        c.networks.push(vlan("Cameras", 1000, 30));
        assert_eq!(c.networks[2].ifname(), "enp1s0f1np1.20");
        assert_eq!(c.networks[3].ifname(), "vlan1000", "the dotted name would be 16 characters");
        assert_eq!(errors(&c), Vec::<String>::new());
        let files = crate::render(&Resolved::without_plugins(&c), &crate::Runtime::default());
        let get = |path: &str| files.iter().find(|f| f.path == path).map(|f| f.content.clone()).unwrap_or_else(|| panic!("{path} not rendered"));
        assert!(get("/etc/systemd/network/10-lignite-enp1s0f1np1.network").contains("VLAN=enp1s0f1np1.20\nVLAN=vlan1000\n"));
        assert!(get("/etc/systemd/network/10-lignite-vlan1000.netdev").contains("Name=vlan1000\nKind=vlan\n\n[VLAN]\nId=1000"));
        assert!(get("/etc/nftables.conf").contains("iifname \"vlan1000\""));

        // The same id on a second long-named trunk would collide.
        c.networks.push(Network { interface: "enp1s0f0np0".into(), address: Some("192.168.40.1/24".into()), ..vlan("Other", 1000, 40) });
        assert!(errors(&c).iter().any(|e| e.contains("vlan1000 carries more than one network")));
    }

    #[test]
    fn a_share_acting_as_its_owner_must_ask_who_is_there() {
        let share = |guest: bool, as_owner: bool| Share { name: "backups".into(), path: "/mnt/drive/backups".into(), comment: String::new(), read_only: false, guest, users: vec![], s3: None, as_owner };
        let mut c = Config::demo();
        c.samba.enabled = true;
        c.samba.networks = vec!["LAN".into()];
        c.samba.shares = vec![share(false, true)];
        assert_eq!(errors(&c), Vec::<String>::new());
        c.samba.shares = vec![share(true, false)];
        assert_eq!(errors(&c), Vec::<String>::new());
        // Both together would give anyone on the network the owner's rights.
        c.samba.shares = vec![share(true, true)];
        let found = errors(&c);
        assert!(found.len() == 1 && found[0].starts_with("samba.shares[0].asOwner: ") && found[0].contains("without a password"), "{found:?}");
        // The setting is absent from a configuration that does not use it, and absent means off.
        assert!(!serde_json::to_string(&share(false, false)).unwrap().contains("asOwner"));
        assert!(serde_json::to_string(&share(false, true)).unwrap().contains(r#""asOwner":true"#));
        let old: Share = serde_json::from_str(r#"{"name":"media","path":"/srv/media"}"#).unwrap();
        assert!(!old.as_owner);
    }

    #[test]
    fn s3_shares() {
        let s3 = |bucket: &str, prefix: &str| S3Backing { bucket: bucket.into(), prefix: prefix.into(), region: "us-east-1".into(), endpoint: None, cache_gb: 10, upload_delay_secs: 5 };
        let share = |b: S3Backing| Share { name: "team".into(), path: String::new(), comment: String::new(), read_only: false, guest: false, users: vec![], s3: Some(b), as_owner: false };
        let mut c = Config::demo();
        c.samba.enabled = true;
        c.samba.networks = vec!["LAN".into()];
        // An S3 share needs no local path.
        c.samba.shares = vec![share(s3("my-team-files", "shared/office"))];
        assert_eq!(errors(&c), Vec::<String>::new());
        assert_eq!(c.samba.shares[0].directory(), "/srv/lignite/s3/team");
        assert_eq!(c.samba.shares[0].mount_unit(), "lignite-s3-team.service");

        for (bucket, prefix, field) in [
            ("My_Bucket", "", "s3.bucket"),
            ("ab", "", "s3.bucket"),
            ("bucket\n[evil]", "", "s3.bucket"),
            ("good-bucket", "/leading", "s3.prefix"),
            ("good-bucket", "a/../b", "s3.prefix"),
            ("good-bucket", "x --config /etc/shadow", "s3.prefix"),
        ] {
            c.samba.shares = vec![share(s3(bucket, prefix))];
            assert!(errors(&c).iter().any(|e| e.contains(field)), "{bucket:?} {prefix:?} should fail on {field}: {:?}", errors(&c));
        }
        let mut b = s3("good-bucket", "");
        b.region = "us east".into();
        b.endpoint = Some("http://plain.example".into());
        b.cache_gb = 0;
        c.samba.shares = vec![share(b)];
        let e = errors(&c);
        for field in ["s3.region", "s3.endpoint", "s3.cacheGb"] {
            assert!(e.iter().any(|m| m.contains(field)), "missing {field} in {e:?}");
        }
        // Older configurations, without the new fields, still load.
        let old: Samba = serde_json::from_str(r#"{"enabled":true,"shares":[{"name":"media","path":"/srv/media"}]}"#).unwrap();
        assert!(!old.discovery && old.shares[0].s3.is_none());
    }

    #[test]
    fn ipv6_changes_what_rules_mean() {
        let warned = |c: &Config, text: &str| validate(c).iter().any(|i| i.severity == Severity::Warning && i.message.contains(text));
        let mut c = Config::demo();
        let quiet = validate(&c).len();
        c.ipv6.enabled = true;
        assert_eq!(errors(&c), Vec::<String>::new());
        // The demo has three local networks: say plainly what happens if the provider gives one block.
        assert!(warned(&c, "LAN gets IPv6 and Guest, IoT go without"));
        assert_eq!(validate(&c).len(), quiet + 1, "nothing else to say about the demo policy: {:?}", validate(&c));

        // A rule from the internet into a local network now reaches real devices.
        let mut inbound = c.rules[0].clone();
        inbound.id = "in".into();
        inbound.name = "Web in".into();
        inbound.source = "WAN".into();
        inbound.destination = "LAN".into();
        c.rules.push(inbound.clone());
        assert!(warned(&c, "\"Web in\" lets the internet open connections to devices on LAN"));
        // Not when the rule is tied to an IPv4 address (a port forward), switched off, or aimed at a network without IPv6.
        c.rules.last_mut().unwrap().destination_address = Some("192.168.10.20".into());
        assert!(!warned(&c, "lets the internet open connections"));
        c.rules.last_mut().unwrap().destination_address = None;
        c.rules.last_mut().unwrap().enabled = false;
        assert!(!warned(&c, "lets the internet open connections"));
        c.rules.last_mut().unwrap().enabled = true;
        c.networks.iter_mut().find(|n| n.name == "LAN").unwrap().ipv6 = false;
        assert!(!warned(&c, "lets the internet open connections"));
        c.networks.iter_mut().find(|n| n.name == "LAN").unwrap().ipv6 = true;
        c.rules.last_mut().unwrap().source = ANY.into();
        c.rules.last_mut().unwrap().destination = ANY.into();
        assert!(warned(&c, "devices on every local network"));
        c.rules.pop();

        // A rule can name an IPv6 address, as long as both ends are of one kind and it is no port forward.
        let mut six = inbound.clone();
        six.id = "six".into();
        six.name = "One address".into();
        six.source = "LAN".into();
        six.destination = "WAN".into();
        six.action = Action::Block;
        six.destination_address = Some("2001:db8::1".into());
        c.rules.push(six.clone());
        assert_eq!(errors(&c), Vec::<String>::new());
        assert!(!warned(&c, "\"One address\" blocks by IPv4 address"), "an IPv6 address is not an IPv4 one");
        c.rules.last_mut().unwrap().source_address = Some("192.168.10.102".into());
        assert!(errors(&c).iter().any(|e| e.contains("One address is IPv4 and the other IPv6")), "{:?}", errors(&c));
        c.rules.last_mut().unwrap().source_address = None;
        c.rules.last_mut().unwrap().destination_address = Some("2001:db8::1/129".into());
        assert!(errors(&c).iter().any(|e| e.contains("Address must be an IPv4 or IPv6 address")), "{:?}", errors(&c));
        c.rules.pop();

        // A block by IPv4 address no longer covers everything that device sends.
        let mut block = inbound;
        block.name = "Block the TV".into();
        block.source = "LAN".into();
        block.destination = "WAN".into();
        block.action = Action::Block;
        block.source_address = Some("192.168.10.102".into());
        c.rules.insert(0, block);
        assert!(warned(&c, "\"Block the TV\" blocks by IPv4 address"));
        c.ipv6.enabled = false;
        assert!(!warned(&c, "blocks by IPv4 address") && !warned(&c, "gets IPv6"));

        // Which network is first in line for the provider's block is the user's choice.
        let mut c = Config::demo();
        c.ipv6.enabled = true;
        assert_eq!(ipv6_networks(&c), ["LAN", "Guest", "IoT"]);
        c.ipv6.order = vec!["IoT".into()];
        assert_eq!(ipv6_networks(&c), ["IoT", "LAN", "Guest"]);
        assert!(warned(&c, "IoT gets IPv6 and LAN, Guest go without"));
        c.ipv6.order = vec!["Guest".into(), "IoT".into()];
        assert_eq!(ipv6_networks(&c), ["Guest", "IoT", "LAN"]);
        // A named network that takes no part is simply passed over.
        c.networks.iter_mut().find(|n| n.name == "Guest").unwrap().ipv6 = false;
        assert_eq!(ipv6_networks(&c), ["IoT", "LAN"]);
        assert_eq!(errors(&c), Vec::<String>::new());
        // Names that cannot be right are refused, with IPv6 on or off.
        c.ipv6.order = vec!["WAN".into(), "Nowhere".into(), "IoT".into(), "IoT".into()];
        for on in [true, false] {
            c.ipv6.enabled = on;
            let e = errors(&c);
            assert!(e.iter().any(|m| m.starts_with("ipv6.order[0]") && m.contains("not a local network")), "{e:?}");
            assert!(e.iter().any(|m| m.starts_with("ipv6.order[1]") && m.contains("Unknown network Nowhere")), "{e:?}");
            assert!(e.iter().any(|m| m.starts_with("ipv6.order[3]") && m.contains("named twice")), "{e:?}");
            assert_eq!(e.len(), 3, "{e:?}");
        }

        // Switched on but ruled out by a plugin: one warning giving its reason, and none of the others.
        let mut c = Config::demo();
        c.rules.insert(0, {
            let mut block = c.rules[0].clone();
            block.id = "blk".into();
            block.action = Action::Block;
            block.source_address = Some("192.168.10.102".into());
            block
        });
        c.ipv6.enabled = true;
        let mut ext = Contributions::default();
        ext.add(&c, "proxy", true, Answer { effects: Effects { ipv6_off: Some("IPv6 stays off while the proxy carries everything.".into()), ..Effects::default() }, ..Answer::default() });
        let issues = super::validate(&Resolved { cfg: &c, ext, platform: Default::default() });
        assert!(issues.iter().any(|i| i.path == "ipv6.enabled" && i.message.contains("while the proxy carries everything")), "{issues:?}");
        assert!(!issues.iter().any(|i| i.message.contains("blocks by IPv4 address")));
    }

    #[test]
    fn ssh_keys_are_checked_before_they_reach_a_file() {
        const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILPrIfLL0MPyXc3Ly8WiE3Ny+7kQgur0l1VbQ0RYWRr3";
        let key = |name: &str, user: &str, key: &str| SshKey { name: name.into(), user: user.into(), key: key.into() };
        let mut c = Config::demo();
        c.system.ssh_keys = vec![key("Work laptop", "admin", KEY)];
        assert_eq!(validate(&c).len(), validate(&Config::demo()).len(), "a good key raises nothing");

        // The same key for another account is fine; twice for one account is not.
        c.system.ssh_keys.push(key("Same key, other account", "backup", KEY));
        assert_eq!(errors(&c), Vec::<String>::new());
        c.system.ssh_keys.push(key("Again", "admin", KEY));
        assert!(errors(&c).iter().any(|e| e.starts_with("system.sshKeys[2].key") && e.contains("already listed for admin")));
        c.system.ssh_keys.pop();

        for (bad, path, needle) in [
            (key("x", "admin", &format!("command=\"/bin/sh\" {KEY}")), "system.sshKeys[2].key", "Nothing may come before the key type"),
            (key("x", "admin", &format!("{KEY} me@laptop")), "system.sshKeys[2].key", "without a comment"),
            (key("x", "admin", &format!("{KEY}\n{KEY}")), "system.sshKeys[2].key", "single key on one line"),
            (key("x", "admin", "-----BEGIN OPENSSH PRIVATE KEY-----"), "system.sshKeys[2].key", "private key"),
            (key("x", "../../root", KEY), "system.sshKeys[2].user", "Choose the account"),
            (key("x", "@wheel", KEY), "system.sshKeys[2].user", "Choose the account"),
            (key("", "admin", KEY), "system.sshKeys[2].name", "Give the key a name"),
            (key("evil\nssh-rsa AAAA", "admin", KEY), "system.sshKeys[2].name", "Give the key a name"),
            (key("quote\"s", "admin", KEY), "system.sshKeys[2].name", "Give the key a name"),
        ] {
            c.system.ssh_keys.push(bad);
            let e = errors(&c);
            assert!(e.iter().any(|m| m.starts_with(path) && m.contains(needle)), "wanted {path}: {needle} in {e:?}");
            c.system.ssh_keys.pop();
        }

        // Turning passwords off with no key listed is allowed, and called out; with a key it is not.
        let warned = |c: &Config| validate(c).iter().any(|i| i.severity == Severity::Warning && i.path == "system.sshPasswordLogin");
        assert!(!warned(&c));
        c.system.ssh_password_login = false;
        assert!(!warned(&c), "a key is listed");
        let saved = std::mem::take(&mut c.system.ssh_keys);
        assert!(warned(&c) && errors(&c).is_empty());
        c.system.ssh_password_login = true;
        assert!(!warned(&c));
        c.system.ssh_keys = saved;

        // Logging in as root is allowed, and called out.
        c.system.ssh_keys.push(key("Emergency", "root", KEY));
        assert_eq!(errors(&c), Vec::<String>::new());
        assert!(validate(&c).iter().any(|i| i.severity == Severity::Warning && i.path == "system.sshKeys[2].user" && i.message.contains("logs in as root")));
    }

    #[test]
    fn says_what_this_system_cannot_do_by_itself() {
        use crate::platform::Platform;
        let mut c = Config::demo();
        c.ids.enabled = true;
        c.ids.networks = vec!["WAN".into()];
        c.media.enabled = true;
        c.media.networks = vec!["LAN".into()];
        c.media.folders = vec![MediaFolder { path: "/home/me/films".into(), kind: MediaKind::Video }, MediaFolder { path: "/mnt/drive/music".into(), kind: MediaKind::Audio }];
        let on = |platform: Platform| super::validate(&Resolved { cfg: &c, ext: Default::default(), platform });
        let about = |issues: &[Issue], path: &str| issues.iter().filter(|i| i.path == path).map(|i| (i.severity, i.message.clone())).collect::<Vec<_>>();
        let (debian, arch) = (on(Platform::debian()), on(Platform::arch_linux()));
        // On Debian both simply work.
        assert!(about(&debian, "ids.enabled").is_empty() && about(&debian, "media.folders[0].path").is_empty());
        // On Arch they are allowed, with a word on what is needed: nothing is refused that the administrator can make work.
        let ids = about(&arch, "ids.enabled");
        assert!(ids.len() == 1 && ids[0].0 == Severity::Warning && ids[0].1.contains("no Suricata package"), "{ids:?}");
        assert_eq!(about(&arch, "media.folders[0].path").len(), 1);
        assert!(about(&arch, "media.folders[1].path").is_empty());
        assert_eq!(has_errors(&debian), has_errors(&arch));
    }

    #[test]
    fn plugins_have_their_say() {
        let mut c = Config::demo();
        let quiet = validate(&c).len();
        // What a plugin reports is part of the result, errors included.
        let mut ext = Contributions::default();
        ext.add(&c, "tor", true, Answer { issues: vec![Issue { severity: Severity::Error, path: "plugins.tor.settings.networks".into(), message: "Choose at least one network.".into() }], ..Answer::default() });
        let issues = super::validate(&Resolved { cfg: &c, ext, platform: Default::default() });
        assert_eq!(issues.len(), quiet + 1);
        assert!(has_errors(&issues));
        // A plugin that could not be asked stops everything.
        let mut ext = Contributions::default();
        ext.fail("tor", "its program did not answer");
        assert!(has_errors(&super::validate(&Resolved { cfg: &c, ext, platform: Default::default() })));
        // An entry that cannot name a plugin is refused.
        c.plugins.insert("../x".into(), PluginState::default());
        assert!(errors(&c).iter().any(|e| e.starts_with("plugins.../x")));
    }

    #[test]
    fn version_one_files_carry_tor_over() {
        // No tor section, or Tor not in use: no plugin entry at all.
        let old: Config = serde_json::from_str(r#"{"version":1,"networks":[]}"#).unwrap();
        assert!(old.plugins.is_empty() && old.version == CONFIG_VERSION);
        let off: Config = serde_json::from_str(r#"{"version":1,"tor":{"scope":"off","networks":["Guest"],"routerTraffic":"direct","directNtp":true}}"#).unwrap();
        assert!(off.plugins.is_empty());
        // In use: switched on, settings unchanged.
        for tor in [r#"{"scope":"networks","networks":["Guest"]}"#, r#"{"scope":"all"}"#, r#"{"scope":"off","routerTraffic":"tor"}"#] {
            let c: Config = serde_json::from_str(&format!(r#"{{"version":1,"tor":{tor}}}"#)).unwrap();
            let p = &c.plugins["tor"];
            assert!(p.enabled && p.settings == serde_json::from_str::<serde_json::Value>(tor).unwrap(), "{tor}");
            assert_eq!(errors(&c).iter().filter(|e| e.starts_with("version")).count(), 0);
        }
        // What is written back is version 2, without the old section, and reads back the same.
        let c: Config = serde_json::from_str(r#"{"version":1,"tor":{"scope":"all"}}"#).unwrap();
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains(r#""version":2"#) && !text.contains(r#""tor":{"scope""#) && text.contains(r#""plugins":{"tor":{"enabled":true"#), "{text}");
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), c);
        // A version 2 file's own entry wins over a stray old section.
        let both: Config = serde_json::from_str(r#"{"version":2,"tor":{"scope":"all"},"plugins":{"tor":{"enabled":false,"settings":{}}}}"#).unwrap();
        assert!(!both.plugins["tor"].enabled);
        // Versions this Lignite does not know are refused.
        let future: Config = serde_json::from_str(r#"{"version":3}"#).unwrap();
        assert!(errors(&future).iter().any(|e| e.starts_with("version")));
    }

    #[test]
    fn a_wifi_access_point_is_checked() {
        let warnings = |c: &Config| -> Vec<String> { validate(c).into_iter().filter(|i| i.severity == Severity::Warning && i.path.contains("accessPoint")).map(|i| format!("{}: {}", i.path, i.message)).collect() };
        let ap = || AccessPoint { id: "ap1".into(), ssid: "Home".into(), band: WifiBand::Band5, channel: 36, width: 80, country: "US".into(), security: WifiSecurity::Wpa2, hidden: false, isolate: false };
        let with = |change: &dyn Fn(&mut Config)| {
            let mut c = Config::starter("eth0", "wlan1", "192.168.10.1/24");
            c.networks[1].access_point = Some(ap());
            change(&mut c);
            c
        };
        let has = |c: &Config, start: &str| errors(c).iter().any(|e| e.starts_with(start));
        // As it should be: a local network on its own radio.
        let good = with(&|_| {});
        assert_eq!(errors(&good), Vec::<String>::new());
        assert!(warnings(&good).is_empty());
        // What is stored leaves the passphrase out, and reads back the same.
        let text = serde_json::to_string(&good).unwrap();
        assert!(text.contains(r#""accessPoint":{"id":"ap1","ssid":"Home","band":"5","channel":36,"width":80,"country":"US","security":"wpa2","hidden":false,"isolate":false}"#), "{text}");
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), good);
        assert!(!serde_json::to_string(&Config::demo()).unwrap().contains("accessPoint"), "a network without one says nothing of it");

        // Not on an upstream network, a VLAN, or a radio that carries another network too.
        assert!(has(&with(&|c| { c.networks[0].access_point = Some(AccessPoint { id: "ap2".into(), ..ap() }); }), "networks[0].accessPoint: Only a local network"));
        assert!(has(&with(&|c| c.networks[1].vlan = Some(20)), "networks[1].vlan: A Wi-Fi access point has no VLANs"));
        let shared = with(&|c| {
            let mut guest = c.networks[1].clone();
            guest.name = "Guest".into();
            guest.vlan = Some(30);
            guest.address = Some("192.168.30.1/24".into());
            guest.dhcp = None;
            guest.access_point = None;
            c.networks.push(guest);
        });
        assert!(has(&shared, "networks[1].interface: wlan1 is the access point's radio and cannot carry Guest as well."), "{:?}", errors(&shared));
        assert!(has(&with(&|c| c.networks[1].interface = "wl-ap".into()), "networks[1].interface: An access point's interface is named with letters, digits and _ only"));

        // Each setting.
        let set = |change: &dyn Fn(&mut AccessPoint)| with(&|c| change(c.networks[1].access_point.as_mut().unwrap()));
        assert!(has(&set(&|a| a.id = "no/slash".into()), "networks[1].accessPoint.id: Invalid"));
        assert!(has(&set(&|a| a.ssid = String::new()), "networks[1].accessPoint.ssid:"));
        assert!(has(&set(&|a| a.ssid = "x".repeat(33)), "networks[1].accessPoint.ssid:"));
        assert!(has(&set(&|a| a.country = "usa".into()), "networks[1].accessPoint.country:"));
        assert!(has(&set(&|a| a.channel = 52), "networks[1].accessPoint.channel: Channel 52 is not one Lignite offers on this band. Choose from 36, 40, 44, 48, 149, 153, 157, 161, 165."));
        assert!(has(&set(&|a| { a.band = WifiBand::Band24; a.channel = 14; a.width = 20; }), "networks[1].accessPoint.channel: Channel 14 is not one Lignite offers on this band. Choose from 1 to 13."));
        assert!(has(&set(&|a| { a.band = WifiBand::Band24; a.channel = 6; a.width = 40; }), "networks[1].accessPoint.width: On 2.4 GHz"));
        assert!(has(&set(&|a| a.channel = 165), "networks[1].accessPoint.width: Channel 165 stands alone"));
        assert!(has(&set(&|a| a.width = 160), "networks[1].accessPoint.width: A channel is 20, 40 or 80 MHz wide."));
        assert_eq!(errors(&set(&|a| { a.channel = 165; a.width = 20; })), Vec::<String>::new());

        // Two access points cannot share an id, since the id names the passphrase.
        let twice = with(&|c| {
            let mut second = c.networks[1].clone();
            second.name = "Guest".into();
            second.interface = "wlan2".into();
            second.address = Some("192.168.30.1/24".into());
            second.dhcp = None;
            second.management = false;
            c.networks.push(second);
        });
        assert!(has(&twice, "networks[2].accessPoint.id: Two access points share an id"), "{:?}", errors(&twice));

        // Without a passphrase it is allowed, and said; more so when the router can be managed from it.
        let open = set(&|a| a.security = WifiSecurity::Open);
        assert_eq!(errors(&open), Vec::<String>::new());
        assert_eq!(warnings(&open).len(), 1);
        assert!(warnings(&open)[0].contains("Home has no passphrase: anyone in range can join LAN") && warnings(&open)[0].contains("anyone in range can try to sign in to the router"), "{:?}", warnings(&open));
        let guest = with(&|c| {
            let mut second = c.networks[1].clone();
            second.name = "Guest".into();
            second.interface = "wlan2".into();
            second.address = Some("192.168.30.1/24".into());
            second.dhcp = None;
            second.management = false;
            second.access_point = Some(AccessPoint { id: "ap2".into(), ssid: "Visitors".into(), security: WifiSecurity::Open, ..ap() });
            c.networks.push(second);
        });
        assert!(warnings(&guest).iter().any(|w| w.contains("Visitors has no passphrase") && !w.contains("sign in to the router")), "{:?}", warnings(&guest));
    }

    #[test]
    fn several_upstream_networks_and_their_metrics() {
        let warnings = |c: &Config| -> Vec<String> { validate(c).into_iter().filter(|i| i.severity == Severity::Warning && i.path.starts_with("networks")).map(|i| format!("{}: {}", i.path, i.message)).collect() };
        let second = |c: &mut Config, metric: Option<u32>| {
            let mut wifi = c.networks[0].clone();
            wifi.name = "WIFI".into();
            wifi.interface = "wlan0".into();
            wifi.metric = metric;
            c.networks.push(wifi);
        };
        // One upstream network: nothing to say, with or without a metric.
        let mut c = Config::demo();
        assert!(warnings(&c).is_empty(), "{:?}", warnings(&c));
        c.networks[0].metric = Some(100);
        assert_eq!(errors(&c), Vec::<String>::new());
        assert!(warnings(&c).is_empty());

        // Two with different metrics: which one goes first, and what is not done yet.
        second(&mut c, Some(600));
        assert_eq!(errors(&c), Vec::<String>::new());
        let w = warnings(&c);
        assert!(w.iter().any(|m| m.starts_with("networks: WAN carries the traffic; WIFI takes over only when the link before it goes down.") && m.contains("does not yet test whether the internet can be reached")), "{w:?}");
        // A rule names one network: the new upstream carries nothing until one names it.
        assert!(w.iter().any(|m| m.starts_with(&format!("networks[{}]: No rule allows anything out through WIFI.", c.networks.len() - 1))), "{w:?}");
        let mut out = c.rules.iter().find(|r| r.destination == "WAN" && r.action == Action::Allow).cloned().expect("the demo lets something out");
        out.id = "out-wifi".into();
        out.destination = "WIFI".into();
        c.rules.push(out);
        assert!(!warnings(&c).iter().any(|m| m.contains("No rule allows anything out")), "{:?}", warnings(&c));
        // The lower number goes first, whichever is listed first.
        c.networks[0].metric = Some(700);
        assert!(warnings(&c).iter().any(|m| m.starts_with("networks: WIFI carries the traffic; WAN takes over")));

        // Left to the system, or given the same number: the order is chance, and that is said.
        for (a, b, metric) in [(None, None, 1024), (Some(300), Some(300), 300), (None, Some(1024), 1024)] {
            let mut c = Config::demo();
            c.networks[0].metric = a;
            second(&mut c, b);
            assert!(warnings(&c).iter().any(|m| m.starts_with(&format!("networks: WAN and WIFI have the same metric ({metric}), so which of them carries the traffic is left to chance."))), "{a:?} {b:?}: {:?}", warnings(&c));
        }

        // The number itself.
        let mut c = Config::demo();
        for bad in [0, 65536, u32::MAX] {
            c.networks[0].metric = Some(bad);
            assert!(errors(&c).iter().any(|e| e.starts_with("networks[0].metric: A metric is a number from 1 to 65535")), "{bad}");
        }
        c.networks[0].metric = None;
        c.networks[1].metric = Some(100);
        assert!(errors(&c).iter().any(|e| e == "networks[1].metric: Only an upstream network takes a metric."));
        // Left out of the file when there is none, so a configuration that does not use it is written as before.
        assert!(!serde_json::to_string(&Config::demo()).unwrap().contains("metric"));
        assert_eq!(serde_json::from_str::<Config>(&serde_json::to_string(&Config::demo()).unwrap()).unwrap(), Config::demo());
    }

    #[test]
    fn interfaces_let_in_from_outside_the_networks() {
        let with = |names: &[&str]| {
            let mut c = Config::demo();
            c.system.management_interfaces = names.iter().map(|n| n.to_string()).collect();
            c
        };
        let warnings = |c: &Config| -> Vec<String> { validate(c).into_iter().filter(|i| i.severity == Severity::Warning && i.path.starts_with("system.managementInterfaces")).map(|i| i.message).collect() };
        // Nothing listed: nothing said.
        assert!(warnings(&Config::demo()).is_empty());
        // Accepted, and said out loud: Lignite knows nothing about what is behind it.
        let c = with(&["wlan0"]);
        assert_eq!(errors(&c), Vec::<String>::new());
        assert_eq!(warnings(&c), ["SSH and the console can be reached through wlan0, which is not one of the networks here. Lignite does not configure it: whoever is on the other side can try to sign in."]);
        assert!(warnings(&with(&["wlan0", "usb0"]))[0].contains("through wlan0, usb0, which are not among the networks here"));
        // Not a way round a network's own switch, and not a name that is none.
        let demo = Config::demo();
        let lan = demo.networks.iter().find(|n| n.name == "LAN").unwrap();
        assert!(errors(&with(&[&lan.interface])).iter().any(|e| e.starts_with("system.managementInterfaces[0]") && e.contains("is the interface of the network")), "{:?}", errors(&with(&[&lan.interface])));
        for bad in ["lo", "", "wlan 0", "wlan0\"; drop", "a-name-longer-than-the-kernel-allows"] {
            assert!(errors(&with(&[bad])).iter().any(|e| e.starts_with("system.managementInterfaces[0]")), "{bad:?}");
        }
        assert!(warnings(&with(&[&lan.interface])).is_empty(), "a name that is refused is not also described as let in");
        assert!(warnings(&with(&["wlan0", &lan.interface]))[0].contains("through wlan0, which is not one"));
        assert!(errors(&with(&["wlan0", "wlan0"])).iter().any(|e| e.contains("listed twice")));
        assert!(errors(&with(&["a0", "a1", "a2", "a3", "a4", "a5", "a6", "a7", "a8"])).iter().any(|e| e.contains("at most 8")));
        // It does not count as a way in: a router whose networks all refuse management is still locked out.
        let mut c = with(&["wlan0"]);
        for n in &mut c.networks {
            n.management = false;
        }
        assert!(errors(&c).iter().any(|e| e.contains("locked out")));
        // Left out of the file when empty, so a configuration that does not use it is written as before.
        assert!(!serde_json::to_string(&Config::demo()).unwrap().contains("managementInterfaces"));
        assert!(serde_json::to_string(&with(&["wlan0"])).unwrap().contains("\"managementInterfaces\":[\"wlan0\"]"));
    }

    #[test]
    fn lockout_and_overlap_are_errors() {
        let mut c = Config::demo();
        c.networks[1].management = false;
        assert!(errors(&c).iter().any(|e| e.contains("locked out")));

        let mut c = Config::demo();
        c.networks[2].address = Some("192.168.10.129/25".into());
        assert!(errors(&c).iter().any(|e| e.contains("overlaps")));
    }

    #[test]
    fn injection_attempts_are_rejected() {
        let mut c = Config::demo();
        c.networks[1].interface = "eth0\"; drop".into();
        c.rules[0].id = "x\" accept comment \"".into();
        c.rules[1].port = "443; accept".into();
        c.dns.blocking.deny = vec!["evil.com\nserver=1.2.3.4".into()];
        c.samba.shares = vec![Share { name: "a]\n[b".into(), path: "/srv/x\npath=/etc".into(), comment: String::new(), read_only: false, guest: false, users: vec!["root;".into()], s3: None, as_owner: false }];
        let e = errors(&c);
        for needle in ["networks[1].interface", "rules[0].id", "rules[1].port", "dns.blocking.deny[0]", "samba.shares[0].name", "samba.shares[0].path", "samba.shares[0].users"] {
            assert!(e.iter().any(|m| m.starts_with(needle)), "missing {needle} in {e:?}");
        }
    }

    #[test]
    fn port_forward_requirements() {
        let mut c = Config::demo();
        c.rules.push(Rule {
            id: "fw".into(),
            name: "Web".into(),
            source: "WAN".into(),
            destination: "LAN".into(),
            protocol: Protocol::Tcp,
            port: "443".into(),
            action: Action::Allow,
            enabled: true,
            source_host: None,
            destination_host: Some("app-server".into()),
            source_address: None,
            destination_address: Some("192.168.10.20".into()),
            nat: Some(Nat { public_address: ANY.into(), public_port: "8443".into() }),
            log: false,
        });
        assert_eq!(errors(&c), Vec::<String>::new());
        assert!(validate(&c).iter().any(|i| i.severity == Severity::Warning && i.path.ends_with("publicPort")));
        c.rules.last_mut().unwrap().source = "Guest".into();
        assert!(errors(&c).iter().any(|e| e.contains("WAN network as its source")));
    }
}
