//! Turns a validated [`Config`] into the files each system service reads.
//!
//! Rendering is pure: same config in, same bytes out. The daemon decides what
//! to restart by comparing the result with what is already on disk.

use crate::config::*;
use crate::net::safe_text;
use crate::nft;
use crate::platform::Unit;
use crate::plugin::Resolved;
use serde::Serialize;
use std::fmt::Write;
use std::net::Ipv4Addr;

/// Facts about the running machine that the ruleset depends on.
#[derive(Debug, Clone, Default)]
pub struct Runtime {
    /// Interfaces that exist right now and may join the flowtable.
    pub flow_devices: Vec<String>,
    /// Captive-portal clients that are signed in, with seconds remaining.
    pub portal_sessions: Vec<(Ipv4Addr, u64)>,
}


/// Which service has to notice when a file changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Subsystem {
    Sysctl,
    Nftables,
    Networkd,
    Dnsmasq,
    Unbound,
    Samba,
    Suricata,
    /// A file or service that belongs to a plugin; which one is named beside it.
    Plugin,
    /// S3-backed shares: one mount unit each.
    S3,
    /// Announcing the file server on local networks.
    Discovery,
    /// The DLNA media server.
    Media,
    /// Read when the system starts rather than applied now: hardware settings of
    /// the network ports (udev), and how long start-up waits for the upstream.
    Link,
    /// SSH keys added in the console, and the setting that makes the SSH
    /// server read them.
    Ssh,
    /// A Wi-Fi access point: hostapd's settings and the service it runs under.
    #[serde(rename = "accesspoint")]
    AccessPoint,
    System,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RenderedFile {
    pub path: String,
    pub content: String,
    #[serde(skip)]
    pub mode: u32,
    pub subsystem: Subsystem,
    /// The plugin this file belongs to, when it is not one of the core's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

/// A systemd unit and whether this configuration wants it running.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Service {
    pub unit: &'static str,
    pub wanted: bool,
    pub subsystem: Subsystem,
}

pub const NFTABLES_CONF: &str = "/etc/nftables.conf";
pub const NETWORKD_DIR: &str = "/etc/systemd/network";
pub const NETWORKD_PREFIX: &str = "10-lignite-";
/// Added to systemd's own `99-default.link`, which names every port: a
/// drop-in changes one setting and leaves the naming rules alone.
pub const LINK_DROPIN: &str = "/etc/systemd/network/99-default.link.d/10-lignite.conf";
/// Added to systemd's own `systemd-networkd-wait-online.service`, which holds
/// back everything that asks to start once the network is online. Left alone
/// it waits two minutes for the upstream port; with the upstream down, a
/// router would start its resolver (Arch's Unbound asks for the network to be
/// online) and its S3 shares that much later.
pub const WAIT_ONLINE_DROPIN: &str = "/etc/systemd/system/systemd-networkd-wait-online.service.d/10-lignite.conf";
/// How long start-up waits for the upstream port before going on without it.
/// A port with a cable and a working provider is online well within this.
pub const WAIT_ONLINE_SECS: u32 = 30;
/// systemd's program for that wait, where Debian and Arch both keep it.
pub const WAIT_ONLINE_PROGRAM: &str = "/usr/lib/systemd/systemd-networkd-wait-online";
/// Slots in a port's receive ring. Card defaults (512 on Intel X710) overflow
/// when a burst arrives while the processor is in a deep idle state.
pub const RX_RING: u32 = 4096;
pub const DNSMASQ_CONF: &str = "/etc/dnsmasq.d/lignite.conf";
/// The router's own name, once for each of its local addresses. dnsmasq
/// answers with the one on the network the question came from.
pub const ROUTER_HOSTS: &str = "/var/lib/lignite/dns/router.hosts";
pub const UNBOUND_CONF: &str = "/etc/unbound/unbound.conf.d/lignite.conf";
pub const SMB_CONF: &str = "/etc/samba/smb.conf";
pub const SURICATA_DROPIN: &str = "/etc/systemd/system/suricata.service.d/10-lignite.conf";
pub const SURICATA_DROP_CONF: &str = "/etc/suricata/drop.conf";
pub const SYSCTL_CONF: &str = "/etc/sysctl.d/90-lignite.conf";
pub const RESOLV_CONF: &str = "/etc/resolv.conf";
pub const HOSTNAME_FILE: &str = "/etc/hostname";
pub const BLOCKLIST_FILE: &str = "/var/lib/lignite/dns/blocklist.conf";
pub const DNS_LOG: &str = "/var/log/lignite/dnsmasq.log";
pub const WG_KEY_DIR: &str = "/etc/lignite/keys";

/// Files Lignite owns only while a feature is on. When a render does not
/// produce one of these, the daemon removes it.
/// Keys added in the console: one file per account, named after it. Kept
/// outside home directories, where only root can change them.
pub const SSH_KEYS_DIR: &str = "/etc/ssh/lignite-authorized-keys";
/// Tells the SSH server to read `SSH_KEYS_DIR` as well as the usual files.
pub const SSHD_DROPIN: &str = "/etc/ssh/sshd_config.d/10-lignite.conf";
pub const OPTIONAL_FILES: &[&str] = &[SURICATA_DROPIN, SURICATA_DROP_CONF, WSDD_DROPIN];
pub const UNIT_DIR: &str = "/etc/systemd/system";
/// Mount units are named `lignite-s3-<share>.service`; any other file with
/// this prefix belongs to a share that no longer exists.
pub const S3_UNIT_PREFIX: &str = "lignite-s3-";
/// Holds the access keys, so it is written by the daemon, never rendered here.
pub const RCLONE_CONF: &str = "/etc/lignite/rclone.conf";
pub const MINIDLNA_CONF: &str = "/etc/minidlna.conf";
pub const MINIDLNA_UNIT: &str = "minidlna.service";
pub const AVAHI_CONF: &str = "/etc/avahi/avahi-daemon.conf";
pub const WSDD_DROPIN: &str = "/etc/systemd/system/wsdd2.service.d/10-lignite.conf";
/// Arch announces shares to Windows with `wsdd`, which takes its arguments from here.
pub const WSDD_CONF: &str = "/etc/conf.d/wsdd";
/// On Arch, dnsmasq and Unbound each read one file and nothing else, where
/// Debian's read a directory of extra settings. There Lignite writes that
/// one file too: it only points at the directory its settings are in.
pub const DNSMASQ_MAIN: &str = "/etc/dnsmasq.conf";
pub const UNBOUND_MAIN: &str = "/etc/unbound/unbound.conf";
/// What the DHCP server runs for each request, to tell Lignite what the
/// machine said about itself. It only hands over to the `lignite` program.
pub const DHCP_EVENT: &str = "/usr/local/lib/lignite/dhcp-event";
/// Where those notes wait until the daemon takes them in.
pub const DHCP_NOTES_DIR: &str = "/run/lignite/dhcp-notes";

const HEADER: &str = "# Generated by Lignite. Do not edit: changes are overwritten on the next apply.\n";

pub fn render(resolved: &Resolved, rt: &Runtime) -> Vec<RenderedFile> {
    let cfg = resolved.cfg;
    let mut files = vec![
        file(SYSCTL_CONF, sysctl(resolved), Subsystem::Sysctl),
        // The boot-time ruleset never names devices or portal sessions, so it
        // loads before the network exists. The daemon layers the full ruleset
        // on top once interfaces are up.
        RenderedFile { mode: 0o755, ..file(NFTABLES_CONF, nft::render(resolved, &Runtime::default()), Subsystem::Nftables) },
        file(DNSMASQ_CONF, dnsmasq(resolved), Subsystem::Dnsmasq),
        file(ROUTER_HOSTS, router_hosts(cfg), Subsystem::Dnsmasq),
        file(UNBOUND_CONF, unbound(resolved), Subsystem::Unbound),
        // The router's own lookups: its dnsmasq normally, or wherever a
        // plugin that carries the router's own traffic says they must go.
        file(RESOLV_CONF, format!("{HEADER}nameserver {}\nsearch {}\n", resolved.ext.effects.router_resolver.as_deref().unwrap_or("127.0.0.1"), cfg.system.domain), Subsystem::System),
        file(HOSTNAME_FILE, format!("{}\n", cfg.system.hostname), Subsystem::System),
        file(LINK_DROPIN, format!("{HEADER}# A receive ring large enough for a burst that arrives while the processor\n# is in a deep idle state. Applied by udev when a port appears; ports that\n# cannot do it keep what they have.\n[Link]\nRxBufferSize={RX_RING}\n"), Subsystem::Link),
        file(WAIT_ONLINE_DROPIN, wait_online(cfg), Subsystem::Link),
    ];
    if resolved.platform.is_arch() {
        files.push(file(DNSMASQ_MAIN, format!("{HEADER}# Arch's dnsmasq reads this file only; Lignite's settings are in the directory.\nconf-dir=/etc/dnsmasq.d/,*.conf\n"), Subsystem::Dnsmasq));
        // The trust anchor is the one Arch's own unbound.conf names, kept current by the dnssec-anchors package.
        files.push(file(UNBOUND_MAIN, format!("{HEADER}# Arch's Unbound reads this file only; Lignite's settings are in the directory.\nserver:\n\ttrust-anchor-file: \"/etc/unbound/trusted-key.key\"\n\ninclude: \"/etc/unbound/unbound.conf.d/*.conf\"\n"), Subsystem::Unbound));
    }
    files.extend(networkd(resolved));
    files.extend(ssh_keys(cfg));
    if cfg.devices.identify {
        files.push(RenderedFile { mode: 0o755, ..file(DHCP_EVENT, format!("#!/bin/sh\n{HEADER}exec /usr/local/bin/lignite dhcp-event \"$@\"\n"), Subsystem::Dnsmasq) });
    }
    files.extend(resolved.ext.files.iter().map(|(id, f)| RenderedFile { path: f.path.clone(), content: f.content.clone(), mode: f.mode, subsystem: Subsystem::Plugin, plugin: Some(id.clone()) }));
    if cfg.samba.enabled {
        files.push(file(SMB_CONF, samba(cfg), Subsystem::Samba));
        for sh in cfg.samba.shares.iter().filter(|s| s.s3.is_some()) {
            files.push(file(&format!("{UNIT_DIR}/{}", sh.mount_unit()), s3_unit(sh, resolved.platform.unit(Unit::Smb)), Subsystem::S3));
        }
        if cfg.samba.discovery {
            files.push(file(AVAHI_CONF, avahi(cfg), Subsystem::Discovery));
            if resolved.platform.is_arch() {
                files.push(file(WSDD_CONF, wsdd(cfg), Subsystem::Discovery));
            } else {
                files.push(file(WSDD_DROPIN, format!("{HEADER}[Service]\nType=simple\nExecStart=\nExecStart=/usr/sbin/wsdd2 -w -4\n"), Subsystem::Discovery));
            }
        }
    }
    if cfg.media.enabled {
        files.push(file(MINIDLNA_CONF, minidlna(cfg), Subsystem::Media));
    }
    // A Wi-Fi access point on each radio that is one: the service all of them
    // run under, and hostapd's settings for each. The passphrases are not here.
    let mut radios = crate::wifi::access_points(cfg).peekable();
    if radios.peek().is_some() {
        files.push(file(&format!("{UNIT_DIR}/{}", crate::wifi::UNIT_TEMPLATE), crate::wifi::unit_template(HEADER), Subsystem::AccessPoint));
    }
    for (n, ap) in radios {
        files.push(file(&crate::wifi::conf_path(&n.interface), crate::wifi::hostapd_conf(HEADER, &n.interface, ap), Subsystem::AccessPoint));
    }
    if cfg.ids.enabled {
        files.push(file(SURICATA_DROPIN, suricata_dropin(cfg), Subsystem::Suricata));
        if cfg.ids.mode == IdsMode::Ips {
            let body: String = cfg.ids.drop.iter().map(|d| format!("{d}\n")).collect();
            files.push(file(SURICATA_DROP_CONF, format!("{HEADER}{body}"), Subsystem::Suricata));
        }
    }
    let _ = rt;
    files
}

/// The ruleset the daemon loads once interfaces exist.
pub fn live_ruleset(resolved: &Resolved, rt: &Runtime) -> String {
    nft::render(resolved, rt)
}

/// The core's own services. Those of plugins are in what the plugins answered.
pub fn services(resolved: &Resolved) -> Vec<Service> {
    let cfg = resolved.cfg;
    let s = |unit, wanted, subsystem| Service { unit, wanted, subsystem };
    vec![
        s("nftables.service", true, Subsystem::Nftables),
        s("systemd-networkd.service", true, Subsystem::Networkd),
        s("dnsmasq.service", true, Subsystem::Dnsmasq),
        // When a plugin answers every lookup itself, dnsmasq asks it and
        // nothing may resolve directly, so Unbound is switched off.
        s("unbound.service", resolved.ext.effects.dns_upstream.is_none(), Subsystem::Unbound),
        s(resolved.platform.unit(Unit::Smb), cfg.samba.enabled, Subsystem::Samba),
        s(resolved.platform.unit(Unit::Nmb), false, Subsystem::Samba),
        s("avahi-daemon.service", cfg.samba.enabled && cfg.samba.discovery, Subsystem::Discovery),
        s(resolved.platform.unit(Unit::WsDiscovery), cfg.samba.enabled && cfg.samba.discovery, Subsystem::Discovery),
        s(MINIDLNA_UNIT, cfg.media.enabled, Subsystem::Media),
        s("suricata.service", cfg.ids.enabled, Subsystem::Suricata),
    ]
}

/// What Lignite adds to systemd's wait for the network at start-up: a limit,
/// and with several upstream networks, that one of them being online is
/// enough. Left alone it waits for every one of them, so a second upstream
/// that is not there (a phone that is not tethered) would hold every start up
/// for the whole limit.
fn wait_online(cfg: &Config) -> String {
    let mut s = format!("{HEADER}# Start-up waits this long for the upstream port to come online, then goes\n# on without it: the local networks need their resolver whether or not the\n# provider is there. systemd's own limit is two minutes.\n[Service]\nTimeoutStartSec={WAIT_ONLINE_SECS}\n");
    if cfg.networks.iter().filter(|n| n.kind == NetworkKind::Wan).count() > 1 {
        let _ = write!(s, "# More than one upstream network: any one of them online will do.\nExecStart=\nExecStart={WAIT_ONLINE_PROGRAM} --any\n");
    }
    s
}

fn file(path: &str, content: String, subsystem: Subsystem) -> RenderedFile {
    RenderedFile { path: path.into(), content, mode: 0o644, subsystem, plugin: None }
}

fn sysctl(cfg: &Resolved) -> String {
    // IPv6 is only routed when it is switched on; the firewall decides what.
    let forward6 = u8::from(cfg.ipv6_active());
    let several_upstreams = upstream_rp_filter(cfg);
    format!(
        "{HEADER}\
net.ipv4.ip_forward = 1
net.ipv4.conf.all.rp_filter = 1
net.ipv4.conf.default.rp_filter = 1
net.ipv4.conf.all.accept_redirects = 0
net.ipv4.conf.default.accept_redirects = 0
net.ipv4.conf.all.send_redirects = 0
net.ipv4.conf.default.send_redirects = 0
net.ipv4.conf.all.accept_source_route = 0
net.ipv4.tcp_syncookies = 1
net.ipv6.conf.all.forwarding = {forward6}
net.ipv6.conf.all.accept_redirects = 0
net.core.netdev_max_backlog = 16384
net.core.rmem_max = 16777216
net.core.wmem_max = 16777216
{several_upstreams}"
    )
}

/// With more than one upstream network, the kernel's strict check of where a
/// packet came from is loosened on the upstream ports, and only there. Strict,
/// it throws away everything that arrives on an upstream other than the one
/// the router would itself use to answer: all of the second upstream's
/// traffic while the first is up, and every open connection when they change
/// places. Local ports keep the strict check.
///
/// The lines start with `-` so that a port which is not there (a USB adapter
/// that is unplugged) is passed over; systemd applies them again when the port
/// appears. Names are given with `/` between the parts, since a VLAN's own
/// name has a dot in it.
fn upstream_rp_filter(cfg: &Config) -> String {
    let upstream: Vec<String> = cfg.networks.iter().filter(|n| n.kind == NetworkKind::Wan).map(|n| n.ifname()).collect();
    if upstream.len() < 2 {
        return String::new();
    }
    upstream.iter().map(|ifname| format!("-net/ipv4/conf/{ifname}/rp_filter = 2\n")).collect()
}

// ---- SSH keys ---------------------------------------------------------------

/// One `authorized_keys` file per account that has keys, and the SSH server
/// settings Lignite adds: where those files are, and whether passwords are
/// accepted. With no keys and passwords allowed there is nothing to add, and
/// the server's configuration is not touched.
///
/// Each line is rebuilt from a checked key type, the key, and a label made of
/// harmless characters, so nothing pasted into the console can become an
/// option that runs a command or forwards a port.
fn ssh_keys(cfg: &Config) -> Vec<RenderedFile> {
    let mut accounts: Vec<&str> = cfg.system.ssh_keys.iter().map(|k| k.user.as_str()).filter(|u| crate::sshkey::valid_account(u)).collect();
    accounts.sort_unstable();
    accounts.dedup();
    let mut out = vec![];
    for account in &accounts {
        let mut s = String::from(HEADER);
        for k in cfg.system.ssh_keys.iter().filter(|k| k.user == *account) {
            if let Ok(key) = crate::sshkey::parse(&k.key) {
                let _ = writeln!(s, "{} {} {}", key.kind, key.blob, crate::net::safe_text(&k.name, 60));
            }
        }
        out.push(file(&format!("{SSH_KEYS_DIR}/{account}"), s, Subsystem::Ssh));
    }
    // The server takes the first value it reads for each setting, and reads
    // this directory before its main file, so these lines decide unless a
    // file sorted before this one says otherwise (activation checks).
    let mut settings = String::new();
    if !out.is_empty() {
        let _ = write!(
            settings,
            "# Keys added in the Lignite console are kept in one file per account, outside\n# home directories. The usual files in each home directory still work.\nAuthorizedKeysFile .ssh/authorized_keys .ssh/authorized_keys2 {SSH_KEYS_DIR}/%u\n"
        );
    }
    if !cfg.system.ssh_password_login {
        // Both ways a password can be typed: directly, and through the
        // challenge-and-response exchange that PAM offers.
        settings.push_str("# Password logins are switched off in the Lignite console: keys only.\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n");
    }
    if !settings.is_empty() {
        out.push(file(SSHD_DROPIN, format!("{HEADER}{settings}"), Subsystem::Ssh));
    }
    out
}

// ---- systemd-networkd -------------------------------------------------------

fn unit_path(name: &str, ext: &str) -> String {
    format!("{NETWORKD_DIR}/{NETWORKD_PREFIX}{name}.{ext}")
}

fn networkd(cfg: &Resolved) -> Vec<RenderedFile> {
    let mut out = vec![];
    let mut parents: Vec<&str> = cfg.networks.iter().map(|n| n.interface.as_str()).collect();
    parents.sort_unstable();
    parents.dedup();

    for parent in parents {
        let untagged = cfg.networks.iter().find(|n| n.interface == parent && n.vlan.is_none());
        let vlans: Vec<&Network> = cfg.networks.iter().filter(|n| n.interface == parent && n.vlan.is_some()).collect();

        let mut s = format!("{HEADER}[Match]\nName={parent}\n");
        let mtu = cfg.networks.iter().filter(|n| n.interface == parent).filter_map(|n| n.mtu).max();
        // Only an upstream link should hold up `network-online.target`.
        let upstream = untagged.is_some_and(|n| n.kind == NetworkKind::Wan);
        s.push_str(&link_section(mtu, upstream));
        s.push_str("\n[Network]\n");
        for v in &vlans {
            let _ = writeln!(s, "VLAN={}", v.ifname());
        }
        match untagged {
            Some(n) => s.push_str(&l3(cfg, n)),
            // A trunk that only carries tagged networks has no address of its own.
            None => s.push_str("LinkLocalAddressing=no\nIPv6AcceptRA=no\nConfigureWithoutCarrier=yes\n"),
        }
        out.push(file(&unit_path(parent, "network"), s, Subsystem::Networkd));

        for v in vlans {
            let ifn = v.ifname();
            let netdev = format!("{HEADER}[NetDev]\nName={ifn}\nKind=vlan\n\n[VLAN]\nId={}\n", v.vlan.unwrap_or_default());
            out.push(file(&unit_path(&ifn, "netdev"), netdev, Subsystem::Networkd));
            let mut s = format!("{HEADER}[Match]\nName={ifn}\n");
            s.push_str(&link_section(v.mtu, v.kind == NetworkKind::Wan));
            s.push_str("\n[Network]\n");
            s.push_str(&l3(cfg, v));
            out.push(file(&unit_path(&ifn, "network"), s, Subsystem::Networkd));
        }
    }

    for t in &cfg.vpn.wireguard {
        let mut s = format!(
            "{HEADER}[NetDev]\nName={}\nKind=wireguard\n\n[WireGuard]\nPrivateKeyFile={WG_KEY_DIR}/{}.key\nListenPort={}\n",
            t.interface, t.interface, t.listen_port
        );
        for p in &t.peers {
            let _ = write!(s, "\n# {}\n[WireGuardPeer]\nPublicKey={}\n", safe_text(&p.name, 48), p.public_key);
            for a in &p.allowed_ips {
                let _ = writeln!(s, "AllowedIPs={a}");
            }
            if let Some(e) = &p.endpoint {
                let _ = writeln!(s, "Endpoint={e}");
            }
            if let Some(k) = p.keepalive {
                let _ = writeln!(s, "PersistentKeepalive={k}");
            }
        }
        // The netdev names a key file only systemd-network may read.
        out.push(RenderedFile { mode: 0o640, ..file(&unit_path(&t.interface, "netdev"), s, Subsystem::Networkd) });
        let net = format!("{HEADER}[Match]\nName={}\n\n[Link]\nRequiredForOnline=no\n\n[Network]\nAddress={}\nIPv6AcceptRA=no\n", t.interface, t.address);
        out.push(file(&unit_path(&t.interface, "network"), net, Subsystem::Networkd));
    }
    out
}

fn link_section(mtu: Option<u32>, upstream: bool) -> String {
    let mut s = String::new();
    if mtu.is_some() || !upstream {
        s.push_str("\n[Link]\n");
        if let Some(mtu) = mtu {
            let _ = writeln!(s, "MTUBytes={mtu}");
        }
        if !upstream {
            s.push_str("RequiredForOnline=no\n");
        }
    }
    s
}

/// Layer-3 part of a `.network` file's `[Network]` section (and what follows).
fn l3(cfg: &Resolved, n: &Network) -> String {
    let mut s = String::new();
    // An upstream network asks the provider for IPv6: an address for the
    // router (router advertisement, or DHCPv6) and a block to hand on.
    let upstream6 = cfg.ipv6_active() && n.kind == NetworkKind::Wan && n.ipv6;
    let v6_upstream_keys = if upstream6 { "IPv6AcceptRA=yes\nLinkLocalAddressing=ipv6" } else { "IPv6AcceptRA=no\nLinkLocalAddressing=no" };
    // A local network gets subnet number `subnet` of the delegated block.
    let subnet = cfg.ipv6_networks().iter().position(|x| x.name == n.name);
    match (&n.address, n.kind) {
        (None, _) => {
            // The router resolves through its own dnsmasq, never the ISP's.
            let _ = writeln!(s, "DHCP=ipv4\n{v6_upstream_keys}\n\n[DHCPv4]\nUseDNS=no\nUseNTP=no\nUseHostname=no\nUseDomains=no");
            // Where this upstream stands among several: the route learned
            // here is preferred over one with a higher number.
            if let Some(m) = n.metric {
                let _ = writeln!(s, "RouteMetric={m}");
            }
        }
        (Some(a), NetworkKind::Wan) => {
            let _ = writeln!(s, "Address={a}\n{v6_upstream_keys}");
            match (&n.gateway, n.metric) {
                (Some(g), None) => {
                    let _ = writeln!(s, "Gateway={g}");
                }
                (Some(g), Some(m)) => {
                    let _ = writeln!(s, "\n[Route]\nGateway={g}\nMetric={m}");
                }
                (None, _) => {}
            }
        }
        (Some(a), NetworkKind::Lan) => {
            // Keep the address even with no cable plugged in, so DHCP and DNS
            // can bind and the console stays reachable when a switch reboots.
            let _ = writeln!(s, "Address={a}\nIPv6AcceptRA=no\nConfigureWithoutCarrier=yes\nIgnoreCarrierLoss=yes");
            if let Some(id) = subnet {
                // The router takes ::1 in its subnet and announces the subnet,
                // so devices give themselves addresses (SLAAC). They are told
                // to use the router's link-local address for DNS, which keeps
                // working when the provider changes the block.
                let _ = write!(
                    s,
                    "DHCPPrefixDelegation=yes\nIPv6SendRA=yes\n\n[DHCPPrefixDelegation]\nUplinkInterface=:auto\nSubnetId={id:x}\nAnnounce=yes\nToken=static:::1\n\n[IPv6SendRA]\nEmitDNS=yes\nDNS=_link_local\n"
                );
            }
        }
    }
    if upstream6 {
        // DHCPv6 is started whatever the advertisement's flags say: providers
        // that delegate a block do not all set them. The hint asks for room
        // for sixteen networks; the provider may give less.
        let metric = n.metric.map(|m| format!("RouteMetric={m}\n")).unwrap_or_default();
        let _ = write!(s, "\n[IPv6AcceptRA]\nDHCPv6Client=always\nUseDNS=no\nUseDomains=no\n{metric}\n[DHCPv6]\nPrefixDelegationHint=::/60\nUseDNS=no\nUseNTP=no\nUseHostname=no\nUseDomains=no\n");
    }
    s
}

// ---- dnsmasq: DHCP, local names, blocking -----------------------------------

/// A hosts file naming the router at each of its local IPv4 addresses, the
/// first local network's first (that one also answers for askers on no local
/// network, such as the router itself). `expand-hosts` adds the domain.
fn router_hosts(cfg: &Config) -> String {
    let mut s = String::from(HEADER);
    for z in cfg.zones().iter().filter(|z| z.kind != ZoneKind::Wan) {
        if let Some(c) = z.cidr {
            let _ = writeln!(s, "{} {}", c.addr, cfg.system.hostname);
        }
    }
    s
}

fn dnsmasq(cfg: &Resolved) -> String {
    let mut s = String::from(HEADER);
    let domain = &cfg.system.domain;
    // Blocking, local names and the query log stay with dnsmasq either way;
    // only where it asks for everything else changes.
    let upstream = cfg.ext.effects.dns_upstream.unwrap_or(UNBOUND_PORT);
    let _ = write!(
        s,
        "domain-needed\nbogus-priv\nno-resolv\nno-hosts\nserver=127.0.0.1#{upstream}\n\
         local=/{domain}/\ndomain={domain}\nexpand-hosts\nbind-dynamic\ninterface=lo\ncache-size=10000\nlocal-ttl=60\n"
    );
    let zones = cfg.zones();
    for z in zones.iter().filter(|z| z.kind == ZoneKind::Wan) {
        let _ = writeln!(s, "except-interface={}", z.ifname);
    }
    for z in zones.iter().filter(|z| z.kind != ZoneKind::Wan) {
        let _ = writeln!(s, "interface={}", z.ifname);
        if z.kind == ZoneKind::Vpn {
            // Answer DNS for tunnel clients but never offer DHCP there.
            let _ = writeln!(s, "no-dhcp-interface={}", z.ifname);
        }
    }
    // The router has an address on every local network, and its name has to
    // lead to the one the asker can use: services such as file sharing only
    // listen on the networks they are switched on for, so the address of
    // another network answers "connection refused". The name is listed with
    // every address, and dnsmasq gives out the one on the asker's network.
    let _ = writeln!(s, "addn-hosts={ROUTER_HOSTS}\nlocalise-queries");

    let mut any_dhcp = false;
    for n in cfg.networks.iter().filter(|n| n.kind == NetworkKind::Lan) {
        let (Some(d), Some(c)) = (&n.dhcp, n.cidr()) else { continue };
        any_dhcp = true;
        let tag = n.name.to_ascii_lowercase();
        let _ = writeln!(s, "\n# {}\ndhcp-range=set:{tag},{},{},{},{}h", n.name, d.start, d.end, c.netmask(), d.lease_hours);
        let _ = writeln!(s, "dhcp-option=tag:{tag},option:router,{}", c.addr);
        let _ = writeln!(s, "dhcp-option=tag:{tag},option:dns-server,{}", c.addr);
    }
    if any_dhcp {
        s.push_str("\ndhcp-authoritative\ndhcp-rapid-commit\n");
        for h in &cfg.hosts {
            if let Some(mac) = &h.mac {
                let _ = writeln!(s, "dhcp-host={},{}", mac.to_ascii_lowercase(), h.address);
            }
        }
        if cfg.devices.identify {
            // Each request for an address is also told to Lignite, with what
            // the machine said about itself. Renewals count: most machines
            // already hold a lease when this is switched on.
            let _ = writeln!(s, "dhcp-script={DHCP_EVENT}\nscript-on-renewal");
        }
    }

    if !cfg.dns.records.is_empty() {
        s.push('\n');
        for r in &cfg.dns.records {
            let _ = writeln!(s, "host-record={},{}", r.name, r.address);
        }
    }
    if cfg.dns.blocking.enabled {
        // Written by the daemon's list updater; one `local=/domain/` per line.
        let _ = write!(s, "\nconf-file={BLOCKLIST_FILE}\n");
        for d in &cfg.dns.blocking.deny {
            let _ = writeln!(s, "local=/{d}/");
        }
        for d in &cfg.dns.blocking.allow {
            // `#` sends the name to the normal upstream, overriding a block on a parent domain.
            let _ = writeln!(s, "server=/{d}/#");
        }
    }
    if cfg.dns.query_log {
        // With the connection history on, each line also says which request it
        // belongs to, so an answer can be tied to the machine that asked.
        let extra = if cfg.traffic.enabled { "=extra" } else { "" };
        let _ = write!(s, "\nlog-queries{extra}\nlog-facility={DNS_LOG}\n");
    }
    s
}

// ---- unbound: validating resolver behind dnsmasq ----------------------------

fn unbound(cfg: &Resolved) -> String {
    let mut s = String::from(HEADER);
    // Ask servers over IPv6 too once the router has it. Devices always ask
    // the router; this is only about how the router asks the internet.
    let ip6 = if cfg.ipv6_active() { "yes" } else { "no" };
    let _ = write!(
        s,
        "server:\n\
         \tinterface: 127.0.0.1\n\
         \tport: {UNBOUND_PORT}\n\
         \tdo-ip6: {ip6}\n\
         \taccess-control: 127.0.0.0/8 allow\n\
         \thide-identity: yes\n\
         \thide-version: yes\n\
         \tqname-minimisation: yes\n\
         \tharden-glue: yes\n\
         \tharden-dnssec-stripped: yes\n\
         \tprefetch: yes\n\
         \tnum-threads: 2\n\
         \tmsg-cache-size: 64m\n\
         \trrset-cache-size: 128m\n\
         \ttls-cert-bundle: /etc/ssl/certs/ca-certificates.crt\n"
    );
    if cfg.dns.mode == DnsMode::Forward && !cfg.dns.forwarders.is_empty() {
        let tls = cfg.dns.forwarders.iter().all(|f| f.tls_name.is_some());
        let _ = write!(s, "\nforward-zone:\n\tname: \".\"\n\tforward-tls-upstream: {}\n", if tls { "yes" } else { "no" });
        for f in &cfg.dns.forwarders {
            match &f.tls_name {
                Some(name) if tls => {
                    let _ = writeln!(s, "\tforward-addr: {}@853#{name}", f.address);
                }
                _ => {
                    let _ = writeln!(s, "\tforward-addr: {}", f.address);
                }
            }
        }
    }
    s
}

// ---- samba -------------------------------------------------------------------

fn samba(cfg: &Config) -> String {
    let zones = cfg.zones();
    let ifs: Vec<String> = cfg.samba.networks.iter().filter_map(|n| zones.iter().find(|z| &z.name == n)).map(|z| z.ifname.clone()).collect();
    let guest = cfg.samba.shares.iter().any(|s| s.guest);
    let mut s = String::from(HEADER);
    let _ = write!(
        s,
        "[global]\n\
         \tworkgroup = {}\n\
         \tserver string = {}\n\
         \tserver role = standalone server\n\
         \tinterfaces = lo {}\n\
         \tbind interfaces only = yes\n\
         \tserver min protocol = SMB3\n\
         \tdisable netbios = yes\n\
         \tsmb ports = 445\n\
         \tmap to guest = {}\n\
         \tlogging = file\n\
         \tlog file = /var/log/samba/log.%m\n\
         \tmax log size = 1000\n\
         \tload printers = no\n\
         \tprinting = bsd\n\
         \tprintcap name = /dev/null\n\
         \tdisable spoolss = yes\n",
        cfg.samba.workgroup,
        cfg.system.hostname,
        ifs.join(" "),
        if guest { "Bad User" } else { "Never" },
    );
    for sh in &cfg.samba.shares {
        let dir = sh.directory();
        let _ = write!(s, "\n[{}]\n\tpath = {dir}\n", sh.name);
        if sh.s3.is_some() {
            // Refuse the connection unless the bucket is really mounted, so
            // nothing is ever saved into the empty directory underneath.
            let _ = writeln!(s, "\troot preexec = /usr/bin/mountpoint -q {dir}\n\troot preexec close = yes");
            // S3 keeps no extended attributes or ACLs to store these in.
            s.push_str("\tstore dos attributes = no\n\tea support = no\n\tmap archive = no\n\tnt acl support = no\n");
        }
        let comment = safe_text(&sh.comment, 80);
        if !comment.is_empty() {
            let _ = writeln!(s, "\tcomment = {comment}");
        }
        let _ = writeln!(s, "\tread only = {}", yn(sh.read_only));
        let _ = writeln!(s, "\tguest ok = {}", yn(sh.guest));
        if !sh.users.is_empty() {
            let _ = writeln!(s, "\tvalid users = {}", sh.users.join(" "));
        }
        s.push_str("\tcreate mask = 0664\n\tdirectory mask = 0775\n");
        if sh.as_owner && sh.s3.is_none() && !sh.guest {
            // Who the owner is cannot be said here: it depends on what is in
            // the folder, which may be a drive that is not attached yet. The
            // daemon writes it to this file when it can see the folder.
            let _ = writeln!(s, "\tinclude = {}", sh.owner_file());
        }
    }
    s
}

/// MiniDLNA's settings. It listens only on the chosen networks' interfaces,
/// which is also where it announces itself; the firewall says the same.
fn minidlna(cfg: &Config) -> String {
    let zones = cfg.zones();
    let ifs: Vec<String> = cfg.media.networks.iter().filter_map(|n| zones.iter().find(|z| &z.name == n)).map(|z| z.ifname.clone()).collect();
    let mut s = String::from(HEADER);
    let _ = write!(
        s,
        "friendly_name={}
network_interface={}
port={MEDIA_PORT}
",
        cfg.media.name.chars().filter(|c| !c.is_control()).take(64).collect::<String>(),
        ifs.join(","),
    );
    for f in &cfg.media.folders {
        let kind = match f.kind {
            MediaKind::All => "",
            MediaKind::Audio => "A,",
            MediaKind::Video => "V,",
            MediaKind::Pictures => "P,",
        };
        let _ = writeln!(s, "media_dir={kind}{}", f.path);
    }
    // New and changed files are picked up as they appear. Links that lead
    // out of a folder are not followed, so a folder serves only what is in it.
    s.push_str("db_dir=/var/cache/minidlna
log_dir=/var/log/minidlna
inotify=yes
wide_links=no
notify_interval=895
strict_dlna=no
enable_tivo=no
");
    s
}

/// Mounts one share's bucket with rclone. Files are buffered under the cache
/// directory and uploaded shortly after they are closed; the unit comes up
/// only once the mount is in place.
fn s3_unit(sh: &Share, smb_unit: &str) -> String {
    let s3 = sh.s3.as_ref().expect("only called for S3 shares");
    let dir = sh.directory();
    let cache = format!("{S3_CACHE_ROOT}/{}", sh.name);
    let source = if s3.prefix.is_empty() { format!("{}:{}", sh.remote(), s3.bucket) } else { format!("{}:{}/{}", sh.remote(), s3.bucket, s3.prefix) };
    let read_only = if sh.read_only { " --read-only" } else { "" };
    format!(
        "{HEADER}[Unit]\n\
         Description=Lignite S3 share {name}\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         Before={smb_unit}\n\
         \n\
         [Service]\n\
         Type=notify\n\
         ExecStartPre=-/usr/bin/fusermount3 -u -z {dir}\n\
         ExecStartPre=/usr/bin/install -d -m 0000 {dir}\n\
         ExecStartPre=/usr/bin/install -d -m 0700 {cache}\n\
         ExecStart=/usr/bin/rclone mount {source} {dir} --config {RCLONE_CONF} --cache-dir {cache} \
         --allow-other --umask 000 --vfs-cache-mode full --vfs-cache-max-size {gb}G --vfs-cache-max-age 24h \
         --vfs-write-back {delay}s --dir-cache-time 30s --log-level NOTICE{read_only}\n\
         ExecStop=/usr/bin/fusermount3 -u -z {dir}\n\
         Restart=on-failure\n\
         RestartSec=10\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        name = sh.name,
        gb = s3.cache_gb,
        delay = s3.upload_delay_secs,
    )
}

/// Avahi announces the file server over mDNS (Samba registers itself with it)
/// on the networks that may use the shares, and nowhere else.
/// Arguments for Arch's `wsdd`: the workgroup, IPv4 only, and only the networks the shares are on.
fn wsdd(cfg: &Config) -> String {
    let zones = cfg.zones();
    let mut args = format!("--workgroup {} --ipv4only", cfg.samba.workgroup.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect::<String>());
    for zone in cfg.samba.networks.iter().filter_map(|n| zones.iter().find(|z| &z.name == n)) {
        let _ = write!(args, " --interface {}", zone.ifname);
    }
    format!("{HEADER}WSDD_PARAMS=\"{args}\"\n")
}

fn avahi(cfg: &Config) -> String {
    let zones = cfg.zones();
    let ifs: Vec<String> = cfg.samba.networks.iter().filter_map(|n| zones.iter().find(|z| &z.name == n)).map(|z| z.ifname.clone()).collect();
    format!(
        "{HEADER}[server]\nuse-ipv4=yes\nuse-ipv6=no\nallow-interfaces={}\nratelimit-interval-usec=1000000\nratelimit-burst=1000\n\n\
         [wide-area]\nenable-wide-area=no\n\n[publish]\npublish-hinfo=no\npublish-workstation=no\n\n[reflector]\n\n[rlimits]\n",
        ifs.join(",")
    )
}

fn yn(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

// ---- suricata ----------------------------------------------------------------

/// Debian's unit starts Suricata with `--af-packet` and its stock YAML. The
/// drop-in keeps the stock YAML and only replaces the command line: which
/// interfaces (IDS) or which netfilter queue (IPS), and what counts as "home".
fn suricata_dropin(cfg: &Config) -> String {
    let zones = cfg.zones();
    let home: Vec<String> = zones.iter().filter(|z| z.kind != ZoneKind::Wan).filter_map(|z| z.cidr).map(|c| c.network_string()).collect();
    let capture = match cfg.ids.mode {
        IdsMode::Ips => "-q 0".to_string(),
        IdsMode::Ids => cfg
            .ids
            .networks
            .iter()
            .filter_map(|n| zones.iter().find(|z| &z.name == n))
            .map(|z| format!("--af-packet={}", z.ifname))
            .collect::<Vec<_>>()
            .join(" "),
    };
    format!(
        "{HEADER}[Service]\nExecStart=\nExecStart=/usr/bin/suricata -D {capture} -c /etc/suricata/suricata.yaml --pidfile /run/suricata.pid \
         --set vars.address-groups.HOME_NET=[{}] --set default-rule-path=/var/lib/suricata/rules\n",
        home.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::{Answer, Contributions, Effects, PluginFile};

    /// The core alone: no plugin takes part.
    fn render(cfg: &Config, rt: &Runtime) -> Vec<RenderedFile> {
        super::render(&Resolved::without_plugins(cfg), rt)
    }

    fn services(cfg: &Config) -> Vec<Service> {
        super::services(&Resolved::without_plugins(cfg))
    }

    fn live_ruleset(cfg: &Config, rt: &Runtime) -> String {
        super::live_ruleset(&Resolved::without_plugins(cfg), rt)
    }

    fn with(cfg: &Config, answer: Answer) -> Resolved<'_> {
        let mut ext = Contributions::default();
        ext.add(cfg, "proxy", true, answer);
        assert_eq!(ext.ensure_complete(), Ok(()));
        Resolved { cfg, ext, platform: Default::default() }
    }

    fn get<'a>(files: &'a [RenderedFile], path: &str) -> &'a str {
        files.iter().find(|f| f.path == path).map(|f| f.content.as_str()).unwrap_or_else(|| panic!("{path} not rendered"))
    }

    /// The demo with a second upstream network on Wi-Fi.
    fn two_upstreams(first: Option<u32>, second: Option<u32>) -> Config {
        let mut c = Config::demo();
        c.networks[0].metric = first;
        let mut wifi = c.networks[0].clone();
        wifi.name = "WIFI".into();
        wifi.interface = "wlan0".into();
        wifi.metric = second;
        c.networks.push(wifi);
        c
    }

    #[test]
    fn an_upstream_network_takes_its_metric_to_the_routes() {
        let render = |c: &Config| super::render(&Resolved::without_plugins(c), &Runtime::default());
        let wan = "/etc/systemd/network/10-lignite-enp1s0f0.network";
        let wifi = "/etc/systemd/network/10-lignite-wlan0.network";

        // None asked for: the file says nothing about it, as before.
        let plain = render(&Config::demo());
        assert!(!get(&plain, wan).contains("Metric"));

        let files = render(&two_upstreams(Some(100), Some(600)));
        // An address asked for by DHCP: the metric goes with what DHCP teaches.
        assert!(get(&files, wan).contains("[DHCPv4]\nUseDNS=no\nUseNTP=no\nUseHostname=no\nUseDomains=no\nRouteMetric=100\n"), "{}", get(&files, wan));
        assert!(get(&files, wifi).contains("[Match]\nName=wlan0\n") && get(&files, wifi).contains("DHCP=ipv4") && get(&files, wifi).contains("\nRouteMetric=600\n"));
        // Only the metric is new in the first upstream's file.
        assert_eq!(get(&files, wan).replace("RouteMetric=100\n", ""), get(&plain, wan));

        // With IPv6 on, the route the provider's router advertises gets it too.
        let mut v6 = two_upstreams(Some(100), Some(600));
        v6.ipv6.enabled = true;
        let text = get(&render(&v6), wifi).to_string();
        assert!(text.contains("[IPv6AcceptRA]\nDHCPv6Client=always\nUseDNS=no\nUseDomains=no\nRouteMetric=600\n\n[DHCPv6]\n"), "{text}");

        // A fixed address: the gateway becomes a route of its own, which can carry a metric.
        let mut fixed = two_upstreams(None, Some(600));
        fixed.networks[0].address = Some("203.0.113.2/24".into());
        fixed.networks[0].gateway = Some("203.0.113.1".into());
        assert!(get(&render(&fixed), wan).contains("\nGateway=203.0.113.1\n") && !get(&render(&fixed), wan).contains("[Route]"), "left as it was without a metric");
        fixed.networks[0].metric = Some(50);
        let text = get(&render(&fixed), wan).to_string();
        assert!(text.contains("Address=203.0.113.2/24\n") && text.ends_with("\n[Route]\nGateway=203.0.113.1\nMetric=50\n"), "{text}");
        assert_eq!(text.matches("Gateway=").count(), 1);
    }

    #[test]
    fn several_upstream_networks_work_side_by_side() {
        let render = |c: &Config| super::render(&Resolved::without_plugins(c), &Runtime::default());
        let one = render(&Config::demo());
        let two = render(&two_upstreams(Some(100), Some(600)));

        // One upstream: strict everywhere, and the wait is for that one.
        assert!(!get(&one, SYSCTL_CONF).contains("rp_filter = 2") && !get(&one, WAIT_ONLINE_DROPIN).contains("ExecStart"));

        // Two: answers may arrive on the one that is not preferred, so the check of where a packet came
        // from is loosened on the upstream ports, and on those only. A port that is not there is passed over.
        let sysctl = get(&two, SYSCTL_CONF);
        assert!(sysctl.contains("net.ipv4.conf.all.rp_filter = 1\nnet.ipv4.conf.default.rp_filter = 1\n"));
        assert!(sysctl.ends_with("-net/ipv4/conf/enp1s0f0/rp_filter = 2\n-net/ipv4/conf/wlan0/rp_filter = 2\n"), "{sysctl}");
        assert_eq!(sysctl.matches("rp_filter = 2").count(), 2, "no local port among them");
        assert_eq!(sysctl.replace("-net/ipv4/conf/enp1s0f0/rp_filter = 2\n-net/ipv4/conf/wlan0/rp_filter = 2\n", ""), get(&one, SYSCTL_CONF));

        // And one of them online is enough for start-up to go on.
        let wait = get(&two, WAIT_ONLINE_DROPIN);
        assert!(wait.contains("[Service]\nTimeoutStartSec=30\n") && wait.ends_with("ExecStart=\nExecStart=/usr/lib/systemd/systemd-networkd-wait-online --any\n"), "{wait}");
        // Both still count as upstream for that wait; local ports never do.
        for port in ["enp1s0f0", "wlan0"] {
            assert!(!get(&two, &format!("/etc/systemd/network/10-lignite-{port}.network")).contains("RequiredForOnline=no"));
        }

        // An upstream network on a VLAN is named with its dot, which is why the names are written with slashes.
        let mut tagged = two_upstreams(None, None);
        tagged.networks.last_mut().unwrap().interface = "enp1s0f0".into();
        tagged.networks.last_mut().unwrap().vlan = Some(7);
        assert!(get(&render(&tagged), SYSCTL_CONF).contains("-net/ipv4/conf/enp1s0f0.7/rp_filter = 2\n"));
    }

    #[test]
    fn a_wifi_access_point_gets_its_settings_and_its_service() {
        use crate::config::{AccessPoint, WifiBand, WifiSecurity};
        let mut c = Config::starter("eth0", "wlan1", "192.168.10.1/24");
        let paths = |c: &Config| -> Vec<String> { super::render(&Resolved::without_plugins(c), &Runtime::default()).into_iter().filter(|f| f.subsystem == Subsystem::AccessPoint).map(|f| f.path).collect() };
        assert!(paths(&c).is_empty(), "nothing of it without an access point");
        c.networks[1].access_point = Some(AccessPoint { id: "ap1".into(), ssid: "Home".into(), band: WifiBand::Band24, channel: 6, width: 20, country: "US".into(), security: WifiSecurity::Wpa2, hidden: false, isolate: false });
        assert_eq!(paths(&c), ["/etc/systemd/system/lignite-ap@.service", "/etc/lignite/hostapd/wlan1.conf"]);
        let files = super::render(&Resolved::without_plugins(&c), &Runtime::default());
        let conf = get(&files, "/etc/lignite/hostapd/wlan1.conf");
        assert!(conf.starts_with(HEADER) && conf.contains("interface=wlan1
") && conf.contains("ssid2=486f6d65
"), "{conf}");
        // The interface is a local network like any other: its address, its DNS and DHCP.
        assert!(get(&files, &unit_path("wlan1", "network")).contains("Address=192.168.10.1/24"));
        assert!(get(&files, DNSMASQ_CONF).contains("interface=wlan1
"));
        // No passphrase is among the generated files, only where it is kept.
        assert!(conf.contains("wpa_psk_file=/etc/lignite/secrets/wifi/ap1.psk"));
        assert!(!files.iter().any(|f| f.path.starts_with("/etc/lignite/secrets")));
    }

    #[test]
    fn start_up_does_not_wait_two_minutes_for_a_dead_upstream() {
        use crate::platform::Platform;
        let c = Config::demo();
        for platform in [Platform::debian(), Platform::arch_linux()] {
            let files = super::render(&Resolved { cfg: &c, ext: Default::default(), platform }, &Runtime::default());
            // systemd's own wait, cut short: a setting added to its unit, not a unit of Lignite's.
            assert!(WAIT_ONLINE_DROPIN.starts_with("/etc/systemd/system/systemd-networkd-wait-online.service.d/"));
            let dropin = files.iter().find(|f| f.path == WAIT_ONLINE_DROPIN).expect("the limit on waiting for the upstream");
            assert!(dropin.content.ends_with("[Service]\nTimeoutStartSec=30\n"), "{}", dropin.content);
            // Read at the next start; writing it restarts and reloads nothing by itself.
            assert_eq!(dropin.subsystem, Subsystem::Link);
            // The upstream port is still the one thing that counts as online: local ports never hold start-up back.
            let lan = files.iter().filter(|f| f.path.ends_with(".network") && f.content.contains("RequiredForOnline=no")).count();
            let all = files.iter().filter(|f| f.path.ends_with(".network")).count();
            assert_eq!(all - lan, 1, "every port but the upstream one is left out of the wait");
        }
    }

    #[test]
    fn demo_renders_every_core_file() {
        let files = render(&Config::demo(), &Runtime::default());
        let trunk = get(&files, "/etc/systemd/network/10-lignite-enp1s0f1.network");
        assert!(trunk.contains("VLAN=enp1s0f1.20\nVLAN=enp1s0f1.30\nAddress=192.168.10.1/24"));
        assert!(get(&files, "/etc/systemd/network/10-lignite-enp1s0f1.20.netdev").contains("Kind=vlan\n\n[VLAN]\nId=20"));
        assert!(get(&files, "/etc/systemd/network/10-lignite-enp1s0f0.network").contains("DHCP=ipv4"));
        let dns = get(&files, DNSMASQ_CONF);
        assert!(dns.contains("dhcp-range=set:guest,192.168.20.100,192.168.20.249,255.255.255.0,4h"));
        assert!(dns.contains("except-interface=enp1s0f0"));
        // The router's name is given every local address it has, and answered per network.
        assert!(dns.contains("addn-hosts=/var/lib/lignite/dns/router.hosts\nlocalise-queries\n") && dns.contains("expand-hosts") && !dns.contains("host-record=lignite"));
        let names = get(&files, ROUTER_HOSTS);
        assert!(names.contains("\n192.168.10.1 lignite\n192.168.20.1 lignite\n"), "{names}");
        assert!(!names.contains("lignite.lan"), "the domain is added by dnsmasq: {names}");
        assert!(dns.contains("conf-file=/var/lib/lignite/dns/blocklist.conf"));
        assert!(get(&files, UNBOUND_CONF).contains("port: 5335"));
        assert!(!files.iter().any(|f| f.path == SMB_CONF || f.path == SURICATA_DROPIN));
    }

    #[test]
    fn ipv6_is_asked_for_upstream_and_handed_on_locally() {
        let net = |files: &[RenderedFile], dev: &str| get(files, &format!("/etc/systemd/network/10-lignite-{dev}.network")).to_string();
        // Off, the default: no port speaks IPv6 with the provider and none is routed.
        let mut c = Config::demo();
        let files = render(&c, &Runtime::default());
        assert!(net(&files, "enp1s0f0").contains("IPv6AcceptRA=no\nLinkLocalAddressing=no"));
        assert!(!files.iter().any(|f| f.content.contains("DHCPPrefixDelegation") || f.content.contains("IPv6SendRA")));
        assert!(get(&files, SYSCTL_CONF).contains("net.ipv6.conf.all.forwarding = 0"));
        assert!(get(&files, UNBOUND_CONF).contains("do-ip6: no"));

        c.ipv6.enabled = true;
        let files = render(&c, &Runtime::default());
        // Upstream: accept the provider's router, ask for a block whatever its flags say,
        // and keep the provider's DNS servers out, as for IPv4.
        let wan = net(&files, "enp1s0f0");
        for needle in ["DHCP=ipv4\nIPv6AcceptRA=yes\nLinkLocalAddressing=ipv6", "[IPv6AcceptRA]\nDHCPv6Client=always\nUseDNS=no", "[DHCPv6]\nPrefixDelegationHint=::/60\nUseDNS=no"] {
            assert!(wan.contains(needle), "missing {needle:?} in:\n{wan}");
        }
        // Local networks: one subnet each, numbered in order, announced with the router as DNS.
        let lan = net(&files, "enp1s0f1");
        assert!(lan.contains("IPv6AcceptRA=no\nConfigureWithoutCarrier=yes\nIgnoreCarrierLoss=yes\nDHCPPrefixDelegation=yes\nIPv6SendRA=yes\n\n[DHCPPrefixDelegation]\nUplinkInterface=:auto\nSubnetId=0\nAnnounce=yes\nToken=static:::1\n\n[IPv6SendRA]\nEmitDNS=yes\nDNS=_link_local\n"), "{lan}");
        assert!(net(&files, "enp1s0f1.20").contains("SubnetId=1\n") && net(&files, "enp1s0f1.30").contains("SubnetId=2\n"));
        assert!(!lan.contains("[DHCPv6]"), "a local network asks nobody for addresses");
        assert!(get(&files, SYSCTL_CONF).contains("net.ipv6.conf.all.forwarding = 1"));
        assert!(get(&files, UNBOUND_CONF).contains("do-ip6: yes"));

        // A network opted out, one behind the portal and one a plugin takes out get none; the rest close ranks.
        c.networks.iter_mut().find(|n| n.name == "LAN").unwrap().ipv6 = false;
        c.portal.enabled = true;
        c.portal.networks = vec!["Guest".into()];
        let files = render(&c, &Runtime::default());
        assert!(!net(&files, "enp1s0f1").contains("DHCPPrefixDelegation") && !net(&files, "enp1s0f1.20").contains("DHCPPrefixDelegation"));
        assert!(net(&files, "enp1s0f1.30").contains("SubnetId=0\n"));
        assert_eq!(Resolved::without_plugins(&c).ipv6_networks().iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["IoT"]);
        let taken = with(&c, Answer { effects: Effects { no_ipv6_zones: vec!["IoT".into()], ..Effects::default() }, ..Answer::default() });
        assert!(taken.ipv6_active() && taken.ipv6_networks().is_empty());
        assert!(!net(&super::render(&taken, &Runtime::default()), "enp1s0f1.30").contains("DHCPPrefixDelegation"));

        // The order is the user's to choose: the network named first gets subnet 0.
        let mut ordered = Config::demo();
        ordered.ipv6.enabled = true;
        ordered.ipv6.order = vec!["IoT".into()];
        let files = render(&ordered, &Runtime::default());
        assert!(net(&files, "enp1s0f1.30").contains("SubnetId=0\n") && net(&files, "enp1s0f1").contains("SubnetId=1\n") && net(&files, "enp1s0f1.20").contains("SubnetId=2\n"));

        // An upstream network opted out is left alone.
        c.networks[0].ipv6 = false;
        assert!(net(&render(&c, &Runtime::default()), "enp1s0f0").contains("IPv6AcceptRA=no\nLinkLocalAddressing=no"));

        // A plugin can rule IPv6 out altogether, whatever the switch says.
        let mut c = Config::demo();
        c.ipv6.enabled = true;
        let off = with(&c, Answer { effects: Effects { ipv6_off: Some("the proxy carries no IPv6".into()), ..Effects::default() }, ..Answer::default() });
        let files = super::render(&off, &Runtime::default());
        assert!(!off.ipv6_active() && get(&files, SYSCTL_CONF).contains("forwarding = 0") && !files.iter().any(|f| f.content.contains("IPv6SendRA")));
    }

    #[test]
    fn ssh_keys_become_one_file_per_account() {
        const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILPrIfLL0MPyXc3Ly8WiE3Ny+7kQgur0l1VbQ0RYWRr3";
        let key = |name: &str, user: &str, key: &str| SshKey { name: name.into(), user: user.into(), key: key.into() };
        // No keys: the SSH server's configuration is not touched at all.
        let mut c = Config::demo();
        assert!(!render(&c, &Runtime::default()).iter().any(|f| f.subsystem == Subsystem::Ssh));

        c.system.ssh_keys = vec![key("Work laptop", "admin", KEY), key("Phone", "admin", KEY), key("Backups", "backup", KEY)];
        let files = render(&c, &Runtime::default());
        let admin = get(&files, "/etc/ssh/lignite-authorized-keys/admin");
        assert_eq!(admin.lines().filter(|l| !l.starts_with('#')).collect::<Vec<_>>(), [format!("{KEY} Work laptop"), format!("{KEY} Phone")]);
        assert_eq!(get(&files, "/etc/ssh/lignite-authorized-keys/backup").lines().filter(|l| !l.starts_with('#')).count(), 1);
        let dropin = get(&files, SSHD_DROPIN);
        assert!(dropin.ends_with("AuthorizedKeysFile .ssh/authorized_keys .ssh/authorized_keys2 /etc/ssh/lignite-authorized-keys/%u\n"), "{dropin}");
        assert_eq!(dropin.lines().filter(|l| !l.starts_with('#')).count(), 1, "one setting, nothing else");

        // Passwords off: two more lines. With no keys left, those are all there is; back on, the file goes.
        c.system.ssh_password_login = false;
        let settings = |c: &Config| render(c, &Runtime::default()).iter().find(|f| f.path == SSHD_DROPIN).map(|f| f.content.lines().filter(|l| !l.starts_with('#')).map(str::to_string).collect::<Vec<_>>());
        assert_eq!(settings(&c).unwrap()[1..], ["PasswordAuthentication no", "KbdInteractiveAuthentication no"]);
        assert!(settings(&c).unwrap()[0].starts_with("AuthorizedKeysFile "));
        let saved = std::mem::take(&mut c.system.ssh_keys);
        assert_eq!(settings(&c).unwrap(), ["PasswordAuthentication no", "KbdInteractiveAuthentication no"]);
        c.system.ssh_password_login = true;
        assert_eq!(settings(&c), None, "nothing to say: the server's configuration is left alone");
        c.system.ssh_keys = saved;

        // Even a configuration that skipped validation cannot put more than a key on a line:
        // options and second lines are dropped with the entry, and the label is reduced to harmless characters.
        c.system.ssh_keys = vec![
            key("ok", "admin", KEY),
            key("x", "admin", &format!("command=\"/bin/sh\" {KEY}")),
            key("x", "admin", &format!("{KEY}\nssh-ed25519 AAAA")),
            key("label\ncommand=\"id\" ssh-ed25519 AAAA", "admin", KEY),
            key("x", "../../../root/.ssh/authorized_keys", KEY),
        ];
        let files = render(&c, &Runtime::default());
        let keys: Vec<&RenderedFile> = files.iter().filter(|f| f.path.starts_with(SSH_KEYS_DIR)).collect();
        assert_eq!(keys.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["/etc/ssh/lignite-authorized-keys/admin"], "no path outside the directory");
        let lines: Vec<&str> = keys[0].content.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(lines, [format!("{KEY} ok"), format!("{KEY} labelcommandid ssh-ed25519 AAAA")]);
        assert!(lines.iter().all(|l| l.starts_with("ssh-ed25519 ")), "every line starts with a key type: {lines:?}");
    }

    #[test]
    fn plugins_change_dns_and_add_files() {
        let unit = |r: &Resolved, name: &str| super::services(r).into_iter().find(|s| s.unit == name).unwrap().wanted;
        let c = Config::demo();
        let plain = Resolved::without_plugins(&c);
        let files = super::render(&plain, &Runtime::default());
        assert!(!files.iter().any(|f| f.subsystem == Subsystem::Plugin) && unit(&plain, "unbound.service"));
        assert!(get(&files, DNSMASQ_CONF).contains("server=127.0.0.1#5335"));
        assert!(get(&files, RESOLV_CONF).contains("nameserver 127.0.0.1\n"));

        // A plugin's file is written as it gave it, and named as the plugin's.
        let r = with(&c, Answer { files: vec![PluginFile { path: "/etc/proxy/proxy.conf".into(), content: "Port 9040\n".into(), mode: 0o600 }], ..Answer::default() });
        let files = super::render(&r, &Runtime::default());
        let f = files.iter().find(|f| f.path == "/etc/proxy/proxy.conf").unwrap();
        assert_eq!((f.content.as_str(), f.mode, f.subsystem, f.plugin.as_deref()), ("Port 9040\n", 0o600, Subsystem::Plugin, Some("proxy")));
        assert!(unit(&r, "unbound.service"));

        // A plugin that answers every lookup: dnsmasq asks it, Unbound is off, the router resolves where it says.
        let r = with(&c, Answer { effects: Effects { dns_upstream: Some(9053), router_resolver: Some("127.0.0.2".into()), ..Effects::default() }, ..Answer::default() });
        let files = super::render(&r, &Runtime::default());
        assert!(get(&files, DNSMASQ_CONF).contains("server=127.0.0.1#9053") && !get(&files, DNSMASQ_CONF).contains("5335"));
        assert!(get(&files, RESOLV_CONF).contains("nameserver 127.0.0.2\n"));
        assert!(!unit(&r, "unbound.service"));
        // Blocking still applies, because dnsmasq is still the one answering.
        assert!(get(&files, DNSMASQ_CONF).contains("conf-file=/var/lib/lignite/dns/blocklist.conf"));
    }

    #[test]
    fn the_dhcp_server_reports_requests_only_when_devices_are_to_be_told_apart() {
        let mut c = Config::demo();
        let files = render(&c, &Runtime::default());
        assert!(!get(&files, DNSMASQ_CONF).contains("dhcp-script") && !files.iter().any(|f| f.path == DHCP_EVENT));
        c.devices.identify = true;
        let files = render(&c, &Runtime::default());
        assert!(get(&files, DNSMASQ_CONF).contains("dhcp-script=/usr/local/lib/lignite/dhcp-event\nscript-on-renewal\n"));
        let script = files.iter().find(|f| f.path == DHCP_EVENT).unwrap();
        assert_eq!((script.mode, script.subsystem), (0o755, Subsystem::Dnsmasq));
        assert!(script.content.starts_with("#!/bin/sh\n") && script.content.ends_with("exec /usr/local/bin/lignite dhcp-event \"$@\"\n"));
        // A file written before this existed says nothing about it, and nothing changes.
        let old: Config = serde_json::from_str(&serde_json::to_string(&Config::demo()).unwrap().replace("\"devices\":{\"identify\":false},", "")).unwrap();
        assert!(!old.devices.identify);
    }

    #[test]
    fn arch_gets_its_own_names_and_the_two_files_its_packages_read() {
        use crate::platform::Platform;
        let mut c = Config::demo();
        c.samba.enabled = true;
        c.samba.networks = vec!["LAN".into(), "Guest".into()];
        c.samba.discovery = true;
        c.samba.workgroup = "HOME".into();
        let on = |platform: Platform| Resolved { cfg: &c, ext: Default::default(), platform };
        let debian = super::render(&on(Platform::debian()), &Runtime::default());
        let arch = super::render(&on(Platform::arch_linux()), &Runtime::default());
        let has = |files: &[RenderedFile], path: &str| files.iter().any(|f| f.path == path);

        // Debian's dnsmasq and Unbound read Lignite's directory by themselves; Arch's have to be told.
        assert!(!has(&debian, DNSMASQ_MAIN) && !has(&debian, UNBOUND_MAIN));
        assert!(get(&arch, DNSMASQ_MAIN).ends_with("conf-dir=/etc/dnsmasq.d/,*.conf\n"));
        let unbound = get(&arch, UNBOUND_MAIN);
        assert!(unbound.contains("trust-anchor-file: \"/etc/unbound/trusted-key.key\"") && unbound.ends_with("include: \"/etc/unbound/unbound.conf.d/*.conf\"\n"));
        // The settings themselves are the same files with the same content on both.
        for path in [DNSMASQ_CONF, UNBOUND_CONF, SMB_CONF, AVAHI_CONF, SYSCTL_CONF] {
            assert_eq!(get(&debian, path), get(&arch, path), "{path}");
        }

        // Shares are announced to Windows by a different program on each.
        assert!(has(&debian, WSDD_DROPIN) && !has(&debian, WSDD_CONF));
        assert!(!has(&arch, WSDD_DROPIN));
        assert_eq!(get(&arch, WSDD_CONF).lines().last().unwrap(), "WSDD_PARAMS=\"--workgroup HOME --ipv4only --interface enp1s0f1 --interface enp1s0f1.20\"");

        let units = |platform: Platform| super::services(&on(platform)).into_iter().map(|s| (s.unit, s.wanted)).collect::<Vec<_>>();
        let (d, a) = (units(Platform::debian()), units(Platform::arch_linux()));
        assert!(d.contains(&("smbd.service", true)) && d.contains(&("nmbd.service", false)) && d.contains(&("wsdd2.service", true)));
        assert!(a.contains(&("smb.service", true)) && a.contains(&("nmb.service", false)) && a.contains(&("wsdd.service", true)));
        assert!(!a.iter().any(|(unit, _)| unit.starts_with("smbd") || unit.starts_with("wsdd2")));
        assert_eq!(d.len(), a.len());

        // A workgroup cannot smuggle arguments in.
        c.samba.workgroup = "HOME\" --chroot /".into();
        let odd = super::render(&Resolved { cfg: &c, ext: Default::default(), platform: Platform::arch_linux() }, &Runtime::default());
        assert!(get(&odd, WSDD_CONF).contains("--workgroup HOME--chroot --ipv4only"), "{}", get(&odd, WSDD_CONF));

        // A share kept in S3 is mounted before the file server of that system starts.
        c.samba.workgroup = "HOME".into();
        c.samba.shares.push(Share { name: "team".into(), path: String::new(), comment: String::new(), read_only: false, guest: false, users: vec![], s3: Some(S3Backing { bucket: "b".into(), prefix: String::new(), region: "us-east-1".into(), endpoint: None, cache_gb: 1, upload_delay_secs: 5 }), as_owner: false });
        let unit = |platform: Platform| get(&super::render(&Resolved { cfg: &c, ext: Default::default(), platform }, &Runtime::default()), "/etc/systemd/system/lignite-s3-team.service").to_string();
        assert!(unit(Platform::debian()).contains("Before=smbd.service\n") && unit(Platform::arch_linux()).contains("Before=smb.service\n"));
    }

    #[test]
    fn media_server() {
        let wanted = |c: &Config, unit: &str| services(c).iter().any(|s| s.unit == unit && s.wanted);
        let mut c = Config::demo();
        assert!(!render(&c, &Runtime::default()).iter().any(|f| f.path == MINIDLNA_CONF) && !wanted(&c, MINIDLNA_UNIT));
        c.media.enabled = true;
        c.media.name = "Living room".into();
        c.media.networks = vec!["LAN".into(), "IoT".into()];
        c.media.folders = vec![
            MediaFolder { path: "/srv/media/films".into(), kind: MediaKind::Video },
            MediaFolder { path: "/srv/music".into(), kind: MediaKind::Audio },
            MediaFolder { path: "/srv/photos 2024".into(), kind: MediaKind::Pictures },
            MediaFolder { path: "/srv/everything".into(), kind: MediaKind::All },
        ];
        let files = render(&c, &Runtime::default());
        let conf = get(&files, MINIDLNA_CONF);
        let zones = c.zones();
        let ifname = |name: &str| zones.iter().find(|z| z.name == name).unwrap().ifname.clone();
        assert!(conf.contains("friendly_name=Living room\n"));
        assert!(conf.contains(&format!("network_interface={},{}\n", ifname("LAN"), ifname("IoT"))), "only the chosen networks:\n{conf}");
        assert!(conf.contains("port=8200\n"));
        assert!(conf.contains("media_dir=V,/srv/media/films\nmedia_dir=A,/srv/music\nmedia_dir=P,/srv/photos 2024\nmedia_dir=/srv/everything\n"));
        assert!(conf.contains("inotify=yes\n") && conf.contains("wide_links=no\n"));
        // One setting a line, and nothing a name could smuggle in.
        assert!(conf.lines().all(|l| l.starts_with('#') || l.split_once('=').is_some_and(|(k, _)| k.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))), "{conf}");
        assert!(wanted(&c, MINIDLNA_UNIT));
        // The firewall opens it on those networks and nowhere else.
        let rules = live_ruleset(&c, &Runtime::default());
        let input: Vec<&str> = rules.lines().filter(|l| l.contains("8200")).collect();
        assert_eq!(input.len(), 2, "{input:?}");
        for name in ["LAN", "IoT"] {
            assert!(input.iter().any(|l| l.contains(&format!("iifname \"{}\"", ifname(name))) && l.contains("tcp dport")), "{name}: {input:?}");
            assert!(rules.lines().any(|l| l.contains(&format!("iifname \"{}\"", ifname(name))) && l.contains("udp dport") && l.contains("1900")), "{name} ssdp");
        }
        assert!(!rules.lines().any(|l| l.contains(&format!("iifname \"{}\"", ifname("Guest"))) && l.contains("1900")));
        assert!(!rules.lines().any(|l| l.contains(&format!("iifname \"{}\"", ifname("WAN"))) && (l.contains("1900") || l.contains("8200"))));
    }

    #[test]
    fn a_share_acting_as_its_owner_reads_who_that_is_from_its_own_file() {
        let share = |name: &str, guest: bool, as_owner: bool| Share { name: name.into(), path: format!("/mnt/drive/{name}"), comment: String::new(), read_only: false, guest, users: vec!["alice".into()], s3: None, as_owner };
        let mut c = Config::demo();
        c.samba.enabled = true;
        c.samba.networks = vec!["LAN".into()];
        c.samba.shares = vec![share("backups", false, true), share("plain", false, false), share("open", true, true)];
        let files = render(&c, &Runtime::default());
        let smb = get(&files, SMB_CONF);
        // Who may sign in is unchanged; who the files are handled as comes from the file the daemon keeps.
        assert!(smb.contains("[backups]\n\tpath = /mnt/drive/backups\n\tread only = no\n\tguest ok = no\n\tvalid users = alice\n\tcreate mask = 0664\n\tdirectory mask = 0775\n\tinclude = /var/lib/lignite/samba/owner-backups.conf\n"), "{smb}");
        assert_eq!(smb.matches("include = ").count(), 1, "only the share that asks, and never a passwordless one: {smb}");
        // The owner is never written with the rest of the settings: it is not known from the configuration.
        assert!(!smb.contains("force user") && !files.iter().any(|f| f.path.starts_with(crate::config::SHARE_OWNER_DIR)));
    }

    #[test]
    fn s3_shares_and_discovery() {
        let mut c = Config::demo();
        c.samba.enabled = true;
        c.samba.networks = vec!["LAN".into(), "Guest".into()];
        c.samba.shares = vec![
            Share { name: "media".into(), path: "/srv/media".into(), comment: String::new(), read_only: false, guest: false, users: vec![], s3: None, as_owner: false },
            Share {
                name: "team".into(),
                path: String::new(),
                comment: String::new(),
                read_only: true,
                guest: false,
                users: vec!["alice".into()],
                s3: Some(S3Backing { bucket: "my-team-files".into(), prefix: "shared/office".into(), region: "eu-west-1".into(), endpoint: None, cache_gb: 25, upload_delay_secs: 5 }),
                as_owner: false,
            },
        ];
        assert!(!crate::validate::has_errors(&crate::validate::validate(&Resolved::without_plugins(&c))));
        let files = render(&c, &Runtime::default());
        let unit = get(&files, "/etc/systemd/system/lignite-s3-team.service");
        assert!(unit.contains("ExecStart=/usr/bin/rclone mount share-team:my-team-files/shared/office /srv/lignite/s3/team --config /etc/lignite/rclone.conf --cache-dir /var/cache/lignite/s3/team "));
        assert!(unit.contains("--vfs-cache-max-size 25G") && unit.contains("--vfs-write-back 5s") && unit.contains("--log-level NOTICE --read-only\n"));
        assert!(unit.contains("Type=notify") && unit.contains("ExecStartPre=/usr/bin/install -d -m 0000 /srv/lignite/s3/team"));
        assert!(!files.iter().any(|f| f.path.contains("lignite-s3-media")), "local shares get no mount unit");
        // Nothing rendered here may hold the access key.
        assert!(!files.iter().any(|f| f.path == RCLONE_CONF));
        let smb = get(&files, SMB_CONF);
        assert!(smb.contains("[team]\n\tpath = /srv/lignite/s3/team\n\troot preexec = /usr/bin/mountpoint -q /srv/lignite/s3/team\n\troot preexec close = yes"));
        assert!(smb.contains("[media]\n\tpath = /srv/media\n\tread only = no"));

        // Discovery is off unless asked for.
        let wanted = |c: &Config, unit: &str| services(c).into_iter().find(|s| s.unit == unit).unwrap().wanted;
        assert!(!files.iter().any(|f| f.path == AVAHI_CONF) && !wanted(&c, "avahi-daemon.service"));
        c.samba.discovery = true;
        let files = render(&c, &Runtime::default());
        assert!(get(&files, AVAHI_CONF).contains("allow-interfaces=enp1s0f1,enp1s0f1.20\n"));
        assert!(get(&files, WSDD_DROPIN).contains("ExecStart=/usr/sbin/wsdd2 -w -4"));
        assert!(wanted(&c, "avahi-daemon.service") && wanted(&c, "wsdd2.service"));
        let nft = get(&files, NFTABLES_CONF);
        assert!(nft.contains("iifname \"enp1s0f1\" tcp dport { 22, 53, 445, 3702, 8443 } accept"));
        assert!(nft.contains("iifname \"enp1s0f1.20\" udp dport { 53, 67, 3702, 5353 } accept"));
        assert!(nft.contains("oifname { \"enp1s0f0\" } udp dport { 3702, 5353, 5355 } drop"));
        assert!(!nft.contains("iifname \"enp1s0f1.30\" udp dport { 53, 67, 3702"), "networks without the file server hear nothing");
    }

    #[test]
    fn optional_services() {
        let mut c = Config::demo();
        c.samba.enabled = true;
        c.samba.networks = vec!["LAN".into()];
        c.samba.shares = vec![Share { name: "media".into(), path: "/srv/media".into(), comment: "Films & music".into(), read_only: true, guest: true, users: vec![], s3: None, as_owner: false }];
        c.ids.enabled = true;
        c.ids.networks = vec!["LAN".into(), "IoT".into()];
        c.dns.mode = DnsMode::Forward;
        c.dns.forwarders = vec![Forwarder { address: "1.1.1.1".into(), tls_name: Some("cloudflare-dns.com".into()) }];
        c.vpn.wireguard = vec![WgTunnel {
            name: "VPN".into(),
            interface: "wg0".into(),
            address: "10.90.0.1/24".into(),
            listen_port: 51820,
            management: false,
            peers: vec![WgPeer { name: "phone".into(), public_key: "x".repeat(43) + "=", allowed_ips: vec!["10.90.0.2/32".into()], endpoint: None, keepalive: Some(25) }],
        }];
        assert!(!crate::validate::has_errors(&crate::validate::validate(&Resolved::without_plugins(&c))));
        let files = render(&c, &Runtime::default());
        let smb = get(&files, SMB_CONF);
        assert!(smb.contains("interfaces = lo enp1s0f1\n"));
        assert!(smb.contains("[media]\n\tpath = /srv/media\n\tcomment = Films  music\n\tread only = yes\n\tguest ok = yes"));
        assert!(get(&files, SURICATA_DROPIN).contains("--af-packet=enp1s0f1 --af-packet=enp1s0f1.30 -c"));
        assert!(get(&files, SURICATA_DROPIN).contains("HOME_NET=[192.168.10.0/24,192.168.20.0/24,192.168.30.0/24,10.90.0.0/24]"));
        assert!(get(&files, UNBOUND_CONF).contains("forward-addr: 1.1.1.1@853#cloudflare-dns.com"));
        let wg = get(&files, "/etc/systemd/network/10-lignite-wg0.netdev");
        assert!(wg.contains("PrivateKeyFile=/etc/lignite/keys/wg0.key") && wg.contains("PersistentKeepalive=25"));
        let nft = get(&files, NFTABLES_CONF);
        assert!(nft.contains("iifname \"enp1s0f0\" udp dport 51820 accept"));
        assert!(nft.contains("iifname \"enp1s0f1\" tcp dport { 22, 53, 445, 8443 } accept"));
        assert!(get(&files, DNSMASQ_CONF).contains("interface=wg0\nno-dhcp-interface=wg0"));
    }
}
