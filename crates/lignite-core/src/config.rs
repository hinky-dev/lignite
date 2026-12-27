//! The single declarative document that describes the whole router.
//!
//! It is stored as JSON at `/etc/lignite/config.json`, edited through the
//! management API, validated by [`crate::validate`], and turned into service
//! configuration by [`crate::render`]. Field names are camelCase on the wire so
//! the web console can use the same shapes it was prototyped with.

use crate::net::Cidr4;
use serde::{Deserialize, Serialize};

pub const CONFIG_VERSION: u32 = 1;
/// Plain-HTTP listener the captive portal redirects unauthenticated clients to.
pub const PORTAL_PORT: u16 = 8480;
/// Loopback port Unbound listens on; dnsmasq forwards to it.
pub const UNBOUND_PORT: u16 = 5335;
/// Tor's transparent-proxy listener; redirected TCP connections land here.
pub const TOR_TRANS_PORT: u16 = 9040;
/// Tor's DNS listener.
pub const TOR_DNS_PORT: u16 = 9053;
/// Loopback address where Tor answers DNS on port 53 for the router itself.
pub const TOR_DNS_LOOPBACK: &str = "127.0.0.2";
/// Addresses Tor hands out for names it must map itself (`.onion`).
pub const TOR_VIRTUAL_NET: &str = "10.192.0.0/10";
/// Where S3-backed shares are mounted; Samba serves them from here.
pub const S3_MOUNT_ROOT: &str = "/srv/lignite/s3";
/// Where files wait on the router's disk before they are uploaded.
pub const S3_CACHE_ROOT: &str = "/var/cache/lignite/s3";
/// Rule endpoints use this instead of a zone name to mean "every zone".
pub const ANY: &str = "Any";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub version: u32,
    pub system: System,
    /// Layer-3 networks. Each one is also a firewall zone.
    pub networks: Vec<Network>,
    /// Named hosts: topology nodes, rule endpoints and static DHCP leases.
    pub hosts: Vec<Host>,
    /// Forwarding policy, evaluated top to bottom, first match wins.
    pub rules: Vec<Rule>,
    pub firewall: FirewallOptions,
    pub dns: Dns,
    pub vpn: Vpn,
    pub ids: Ids,
    pub samba: Samba,
    pub media: Media,
    pub portal: Portal,
    pub tor: Tor,
    pub ipv6: Ipv6,
    pub ddns: Ddns,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            system: System::default(),
            networks: vec![],
            hosts: vec![],
            rules: vec![],
            firewall: FirewallOptions::default(),
            dns: Dns::default(),
            vpn: Vpn::default(),
            ids: Ids::default(),
            samba: Samba::default(),
            media: Media::default(),
            portal: Portal::default(),
            tor: Tor::default(),
            ipv6: Ipv6::default(),
            ddns: Ddns::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct System {
    pub hostname: String,
    /// Local DNS domain handed out by DHCP, e.g. `lan`.
    pub domain: String,
    /// HTTPS port of the management console.
    pub admin_port: u16,
    pub ssh_port: u16,
    /// SSH public keys that may log in to the router, each to one account.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ssh_keys: Vec<SshKey>,
    /// Whether the SSH server accepts an account's password. Off leaves keys
    /// as the only way in over SSH; the console and a keyboard and screen on
    /// the router itself are not affected.
    pub ssh_password_login: bool,
}

/// One SSH public key and the account it logs in to. Public keys are not
/// secret, so they live in the configuration like everything else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKey {
    /// What the key is called in the console, e.g. `Work laptop`.
    pub name: String,
    /// The account on the router this key logs in to.
    pub user: String,
    /// `<type> <key>`, as in a `.pub` file without its comment.
    pub key: String,
}

impl Default for System {
    fn default() -> Self {
        Self {
            hostname: "lignite".into(),
            domain: "lan".into(),
            admin_port: 8443,
            ssh_port: 22,
            ssh_keys: vec![],
            ssh_password_login: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkKind {
    /// Upstream side: masqueraded, nothing inbound unless a rule says so.
    Wan,
    /// A local network the router serves DNS (and optionally DHCP) to.
    Lan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Network {
    /// Zone name, e.g. `WAN`, `LAN`, `Guest`.
    pub name: String,
    pub kind: NetworkKind,
    /// Physical interface, e.g. `enp1s0f0`.
    pub interface: String,
    /// 802.1Q tag. `None` means untagged on `interface`.
    #[serde(default)]
    pub vlan: Option<u16>,
    /// Router address in CIDR form. `None` means DHCP client (WAN only).
    #[serde(default)]
    pub address: Option<String>,
    /// Default gateway for a statically addressed WAN.
    #[serde(default)]
    pub gateway: Option<String>,
    #[serde(default)]
    pub mtu: Option<u32>,
    /// DHCP server for this network.
    #[serde(default)]
    pub dhcp: Option<DhcpServer>,
    /// Allow the management console and SSH from this network.
    #[serde(default)]
    pub management: bool,
    /// Answer ICMP echo requests arriving from this network.
    #[serde(default)]
    pub ping: bool,
    /// Take part in IPv6 when it is switched on: an upstream network asks the
    /// provider for addresses, a local one gets a subnet of what was delegated.
    #[serde(default = "yes")]
    pub ipv6: bool,
}

impl Network {
    /// Kernel interface name carrying this network.
    ///
    /// A VLAN is normally `<parent>.<id>`. Linux caps interface names at 15
    /// characters, and some cards have long names of their own (an X710 port
    /// is `enp1s0f0np0`, so VLAN 1000 would not fit); those VLANs are named
    /// `vlan<id>` instead.
    pub fn ifname(&self) -> String {
        match self.vlan {
            Some(v) => {
                let dotted = format!("{}.{}", self.interface, v);
                if dotted.len() <= crate::net::IFNAME_MAX {
                    dotted
                } else {
                    format!("vlan{v}")
                }
            }
            None => self.interface.clone(),
        }
    }

    pub fn cidr(&self) -> Option<Cidr4> {
        self.address.as_deref().and_then(Cidr4::parse)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DhcpServer {
    pub start: String,
    pub end: String,
    #[serde(default = "default_lease_hours")]
    pub lease_hours: u32,
}

fn default_lease_hours() -> u32 {
    12
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub id: String,
    pub name: String,
    pub address: String,
    pub zone: String,
    /// When set, DHCP always hands `address` to this MAC.
    #[serde(default)]
    pub mac: Option<String>,
    /// Where the node sits on the topology canvas. Purely visual.
    #[serde(default = "default_position")]
    pub position: [f64; 3],
}

fn default_position() -> [f64; 3] {
    [0.0, 0.4, 0.0]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Protocol {
    Any,
    #[serde(rename = "TCP")]
    Tcp,
    #[serde(rename = "UDP")]
    Udp,
    #[serde(rename = "ICMP")]
    Icmp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Allow,
    Block,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub id: String,
    pub name: String,
    /// Zone name or `Any`.
    pub source: String,
    /// Zone name or `Any`.
    pub destination: String,
    pub protocol: Protocol,
    /// `Any`, a port (`443`) or a range (`8000-8100`).
    pub port: String,
    pub action: Action,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Host ids, kept so the topology can draw the rule between nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_host: Option<String>,
    /// IPv4 address or CIDR narrowing the zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_address: Option<String>,
    /// Port forward: traffic to `publicAddress:publicPort` on the source (WAN)
    /// zone is translated to `destinationAddress:port`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nat: Option<Nat>,
    /// Log packets matching this rule to the kernel log.
    #[serde(default)]
    pub log: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Nat {
    /// The router's public IPv4 address, or `Any` for whatever address the WAN
    /// interface currently holds (the right choice on a DHCP WAN).
    pub public_address: String,
    pub public_port: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FirewallOptions {
    /// Software fast path (nftables flowtable) for established connections.
    pub flow_offload: bool,
    /// Log packets dropped by the default policy (rate limited).
    pub log_drops: bool,
}

impl Default for FirewallOptions {
    fn default() -> Self {
        Self {
            flow_offload: true,
            log_drops: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DnsMode {
    /// Unbound resolves from the root servers itself, validating DNSSEC.
    Recursive,
    /// Unbound forwards to the listed resolvers.
    Forward,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Dns {
    pub mode: DnsMode,
    pub forwarders: Vec<Forwarder>,
    /// Redirect DNS that clients send to other resolvers back to the router.
    pub intercept: bool,
    /// Keep a query log; required for the statistics page.
    pub query_log: bool,
    pub blocking: Blocking,
    /// Extra local names.
    pub records: Vec<DnsRecord>,
}

impl Default for Dns {
    fn default() -> Self {
        Self {
            mode: DnsMode::Recursive,
            forwarders: vec![],
            intercept: false,
            query_log: true,
            blocking: Blocking::default(),
            records: vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Forwarder {
    pub address: String,
    /// When set, queries go over DNS-over-TLS and the certificate must match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Blocking {
    pub enabled: bool,
    pub lists: Vec<Blocklist>,
    /// Domains never blocked, even when a list contains them.
    pub allow: Vec<String>,
    /// Domains always blocked.
    pub deny: Vec<String>,
}

impl Default for Blocking {
    fn default() -> Self {
        Self {
            enabled: true,
            lists: vec![Blocklist {
                name: "StevenBlack unified hosts".into(),
                url: "https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts".into(),
                enabled: true,
            }],
            allow: vec![],
            deny: vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Blocklist {
    pub name: String,
    pub url: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DnsRecord {
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Vpn {
    pub wireguard: Vec<WgTunnel>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WgTunnel {
    /// Zone name for firewall rules, e.g. `VPN`.
    pub name: String,
    /// Interface name, e.g. `wg0`.
    pub interface: String,
    /// Tunnel address of the router in CIDR form, e.g. `10.90.0.1/24`.
    pub address: String,
    pub listen_port: u16,
    #[serde(default)]
    pub management: bool,
    #[serde(default)]
    pub peers: Vec<WgPeer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WgPeer {
    pub name: String,
    pub public_key: String,
    /// Addresses routed to this peer, e.g. `10.90.0.2/32`.
    pub allowed_ips: Vec<String>,
    /// `host:port`, only for site-to-site peers the router dials out to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keepalive: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdsMode {
    /// Passive: Suricata watches a copy of the traffic and raises alerts.
    Ids,
    /// Inline: forwarded packets pass through Suricata, which may drop them.
    Ips,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ids {
    pub enabled: bool,
    pub mode: IdsMode,
    /// Zones whose interfaces are monitored in IDS mode.
    pub networks: Vec<String>,
    /// suricata-update match expressions whose rules drop in IPS mode.
    pub drop: Vec<String>,
}

impl Default for Ids {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: IdsMode::Ids,
            networks: vec![],
            drop: vec![
                "group:botcc.rules".into(),
                "group:compromised.rules".into(),
                "group:drop.rules".into(),
                "group:dshield.rules".into(),
                "group:emerging-malware.rules".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Samba {
    pub enabled: bool,
    pub workgroup: String,
    /// Zones the file server is reachable from.
    pub networks: Vec<String>,
    pub shares: Vec<Share>,
    /// Announce the file server on those networks so it shows up in Windows
    /// Explorer and macOS Finder without typing an address.
    pub discovery: bool,
}

impl Default for Samba {
    fn default() -> Self {
        Self {
            enabled: false,
            workgroup: "WORKGROUP".into(),
            networks: vec![],
            shares: vec![],
            discovery: false,
        }
    }
}

/// Dynamic DNS: names kept pointed at this router's public address as the
/// provider changes it, so the router can be found from outside (for a VPN
/// home, say). Updated by `ddclient`. Passwords and tokens are not part of
/// the configuration: they are stored separately on the router, readable by
/// root only.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ddns {
    pub enabled: bool,
    pub entries: Vec<DdnsEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DdnsEntry {
    /// Names the stored password or token. Never shown.
    pub id: String,
    pub provider: DdnsProvider,
    /// The names to keep up to date, all with the same account.
    pub hostnames: Vec<String>,
    /// Cloudflare: the domain the names are in.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub zone: String,
    /// No-IP and other services: the account name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub login: String,
    /// Other services: where updates are sent, `host` or `host:port`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
    /// Publish the router's IPv6 address as well.
    #[serde(default)]
    pub ipv6: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DdnsProvider {
    Cloudflare,
    Duckdns,
    Noip,
    /// Any service that speaks the common "dyndns2" update protocol.
    Dyndns2,
}

/// The port players fetch films, music and pictures from.
pub const MEDIA_PORT: u16 = 8200;
/// MiniDLNA listens on at most this many interfaces.
pub const MEDIA_MAX_NETWORKS: usize = 8;

/// A DLNA media server (MiniDLNA): televisions, consoles and players on the
/// chosen networks find it by themselves and play what is in its folders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Media {
    pub enabled: bool,
    /// The name players show for it.
    pub name: String,
    /// Zones the media server is offered on.
    pub networks: Vec<String>,
    pub folders: Vec<MediaFolder>,
}

impl Default for Media {
    fn default() -> Self {
        Self { enabled: false, name: "Lignite".into(), networks: vec![], folders: vec![] }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaFolder {
    /// Directory on the router.
    pub path: String,
    /// What to look for in it.
    #[serde(default)]
    pub kind: MediaKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    #[default]
    All,
    Audio,
    Video,
    Pictures,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Share {
    pub name: String,
    /// Directory on the router. Unused when the share is backed by S3.
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub read_only: bool,
    /// Allow access without a password.
    #[serde(default)]
    pub guest: bool,
    /// Accounts allowed in. Empty means any authenticated user.
    #[serde(default)]
    pub users: Vec<String>,
    /// When set, the share's files live in this bucket, not on the router.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3: Option<S3Backing>,
    /// Read and write files as whoever owns the share's folder, whichever
    /// account signed in. For a drive from another computer, whose files
    /// belong to accounts the router may not have.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub as_owner: bool,
}

/// Where the router keeps, for each share that acts as its folder's owner,
/// who that is. Samba reads the share's file from here; the daemon writes it
/// when a configuration is applied and when a drive is mounted, because the
/// owner is only known while the folder is there.
pub const SHARE_OWNER_DIR: &str = "/var/lib/lignite/samba";

impl Share {
    /// The file that says who this share acts as.
    pub fn owner_file(&self) -> String {
        format!("{SHARE_OWNER_DIR}/owner-{}.conf", self.name)
    }
}

/// An S3 bucket (or a folder inside one) behind a share. The access key is
/// deliberately not part of the configuration: it is stored separately on the
/// router, readable by root only, and never leaves it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3Backing {
    pub bucket: String,
    /// Folder inside the bucket; empty for the whole bucket.
    #[serde(default)]
    pub prefix: String,
    pub region: String,
    /// For S3-compatible services other than AWS, e.g. `https://s3.example.com`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// How much of the router's disk may hold files on their way to or from S3.
    #[serde(default = "default_cache_gb")]
    pub cache_gb: u32,
    /// Seconds a saved file waits before its upload starts.
    #[serde(default = "default_upload_delay")]
    pub upload_delay_secs: u32,
}

fn default_cache_gb() -> u32 {
    10
}

fn default_upload_delay() -> u32 {
    5
}

impl Share {
    /// Directory Samba serves: the mount point for an S3 share, else `path`.
    pub fn directory(&self) -> String {
        match self.s3 {
            Some(_) => format!("{S3_MOUNT_ROOT}/{}", self.name),
            None => self.path.clone(),
        }
    }

    /// systemd unit that mounts this share's bucket.
    pub fn mount_unit(&self) -> String {
        format!("lignite-s3-{}.service", self.name)
    }

    /// Name of this share's section in the rclone configuration.
    pub fn remote(&self) -> String {
        format!("share-{}", self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Portal {
    pub enabled: bool,
    /// Zones whose clients must pass the portal before reaching anything else.
    pub networks: Vec<String>,
    pub title: String,
    pub message: String,
    pub session_minutes: u32,
    /// Optional shared access code visitors must enter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passphrase: Option<String>,
}

impl Default for Portal {
    fn default() -> Self {
        Self {
            enabled: false,
            networks: vec![],
            title: "Welcome".into(),
            message: "Accept the terms of use to get online.".into(),
            session_minutes: 240,
            passphrase: None,
        }
    }
}

/// Which networks have their traffic sent through Tor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TorScope {
    Off,
    /// Only the networks listed in `networks`.
    Networks,
    /// Every local network and VPN tunnel ("whole router").
    All,
}

/// How the router's own traffic (updates, list downloads) leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RouterTraffic {
    Direct,
    Tor,
}

/// Routing through Tor. Tor carries TCP and DNS only, so everything else a
/// Tor-routed network sends to the internet is refused rather than leaked.
///
/// IPv6. Off by default: with it on, devices on local networks get public
/// addresses, so nothing but the firewall stands between them and the internet.
///
/// The router asks the provider for an address (router advertisements and
/// DHCPv6) and for a block of addresses to hand on (prefix delegation), gives
/// each taking-part local network a /64 of that block, and announces it there
/// so devices configure themselves (SLAAC). There is no IPv6 address
/// translation and no IPv6 port forwarding.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ipv6 {
    pub enabled: bool,
    /// Local networks in the order they are given a share of the provider's
    /// block: the first named gets the first /64, and so on. Networks not
    /// named follow in the order of `networks`. It matters most with a
    /// provider that delegates a single /64, where only the first gets IPv6.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
}

/// `scope: all` together with `routerTraffic: tor` is "paranoid" mode: nothing
/// leaves the router for the internet except through Tor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Tor {
    pub scope: TorScope,
    /// Zones routed through Tor when `scope` is `networks`.
    pub networks: Vec<String>,
    pub router_traffic: RouterTraffic,
    /// Keep time synchronisation (NTP, which is UDP and cannot use Tor) going
    /// out directly when the router's own traffic uses Tor. Tor stops working
    /// when the clock drifts.
    pub direct_ntp: bool,
}

impl Default for Tor {
    fn default() -> Self {
        Self { scope: TorScope::Off, networks: vec![], router_traffic: RouterTraffic::Direct, direct_ntp: true }
    }
}

impl Tor {
    /// The Tor service is needed at all.
    pub fn active(&self) -> bool {
        self.scope != TorScope::Off || self.router_traffic == RouterTraffic::Tor
    }

    /// Whole router plus the router's own traffic.
    pub fn paranoid(&self) -> bool {
        self.scope == TorScope::All && self.router_traffic == RouterTraffic::Tor
    }

    /// Short name of the current arrangement, for status displays.
    pub fn mode(&self) -> &'static str {
        match (self.scope, self.router_traffic) {
            (TorScope::Off, RouterTraffic::Direct) => "off",
            (TorScope::Off, RouterTraffic::Tor) => "router-traffic",
            (TorScope::Networks, _) => "networks",
            (TorScope::All, RouterTraffic::Direct) => "router",
            (TorScope::All, RouterTraffic::Tor) => "paranoid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneKind {
    Wan,
    Lan,
    Vpn,
}

/// A firewall zone resolved from either a network or a VPN tunnel.
#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub name: String,
    pub kind: ZoneKind,
    pub ifname: String,
    pub cidr: Option<Cidr4>,
    pub management: bool,
    pub ping: bool,
    pub dhcp: bool,
}

impl Config {
    pub fn zones(&self) -> Vec<Zone> {
        let mut out: Vec<Zone> = self
            .networks
            .iter()
            .map(|n| Zone {
                name: n.name.clone(),
                kind: match n.kind {
                    NetworkKind::Wan => ZoneKind::Wan,
                    NetworkKind::Lan => ZoneKind::Lan,
                },
                ifname: n.ifname(),
                cidr: n.cidr(),
                management: n.management,
                ping: n.ping,
                dhcp: n.dhcp.is_some(),
            })
            .collect();
        out.extend(self.vpn.wireguard.iter().map(|t| Zone {
            name: t.name.clone(),
            kind: ZoneKind::Vpn,
            ifname: t.interface.clone(),
            cidr: Cidr4::parse(&t.address),
            management: t.management,
            ping: true,
            dhcp: false,
        }));
        out
    }

    /// Zones whose traffic is sent through Tor.
    pub fn tor_zones(&self) -> Vec<Zone> {
        self.zones()
            .into_iter()
            .filter(|z| z.kind != ZoneKind::Wan)
            .filter(|z| match self.tor.scope {
                TorScope::Off => false,
                TorScope::Networks => self.tor.networks.contains(&z.name),
                TorScope::All => true,
            })
            .collect()
    }

    /// Whether IPv6 is really in use. Sending everything through Tor rules
    /// it out: Tor carries no IPv6 here, so it would be a way around Tor.
    pub fn ipv6_active(&self) -> bool {
        self.ipv6.enabled && self.tor.scope != TorScope::All && self.tor.router_traffic != RouterTraffic::Tor
    }

    /// The local networks that get IPv6, in the order their subnets are
    /// numbered. Networks behind Tor or the captive portal never do: both
    /// work by IPv4 address, and IPv6 would be a way around them.
    pub fn ipv6_networks(&self) -> Vec<&Network> {
        if !self.ipv6_active() {
            return vec![];
        }
        let tor: Vec<String> = self.tor_zones().into_iter().map(|z| z.name).collect();
        let mut takers: Vec<&Network> = self
            .networks
            .iter()
            .filter(|n| n.kind == NetworkKind::Lan && n.ipv6)
            .filter(|n| !tor.contains(&n.name) && !(self.portal.enabled && self.portal.networks.contains(&n.name)))
            .collect();
        // Named networks first, in the order named; the sort is stable, so
        // the rest keep the order of the list.
        takers.sort_by_key(|n| self.ipv6.order.iter().position(|name| name == &n.name).unwrap_or(usize::MAX));
        takers
    }

    pub fn zone(&self, name: &str) -> Option<Zone> {
        self.zones().into_iter().find(|z| z.name == name)
    }

    /// Interfaces eligible for the nftables flowtable. The caller keeps only
    /// those that currently exist, because a flowtable cannot name a missing
    /// device. Tunnels and portal networks always take the slow path.
    pub fn flow_candidates(&self) -> Vec<String> {
        let portal: Vec<&String> = if self.portal.enabled {
            self.portal.networks.iter().collect()
        } else {
            vec![]
        };
        self.zones()
            .into_iter()
            .filter(|z| z.kind != ZoneKind::Vpn && !portal.contains(&&z.name))
            .map(|z| z.ifname)
            .collect()
    }

    /// A first configuration for a freshly installed box.
    pub fn starter(wan_if: &str, lan_if: &str, lan_address: &str) -> Self {
        let lan = Cidr4::parse(lan_address);
        let pool = lan.filter(|c| c.prefix <= 24).map(|c| {
            let base = u32::from(c.network());
            DhcpServer {
                start: std::net::Ipv4Addr::from(base + 100).to_string(),
                end: std::net::Ipv4Addr::from(base + 249).to_string(),
                lease_hours: 12,
            }
        });
        Self {
            networks: vec![
                Network {
                    name: "WAN".into(),
                    kind: NetworkKind::Wan,
                    interface: wan_if.into(),
                    vlan: None,
                    address: None,
                    gateway: None,
                    mtu: None,
                    dhcp: None,
                    management: false,
                    ping: false,
                    ipv6: true,
                },
                Network {
                    name: "LAN".into(),
                    kind: NetworkKind::Lan,
                    interface: lan_if.into(),
                    vlan: None,
                    address: Some(lan_address.into()),
                    gateway: None,
                    mtu: None,
                    dhcp: pool,
                    management: true,
                    ping: true,
                    ipv6: true,
                },
            ],
            rules: vec![Rule {
                id: "lan-internet".into(),
                name: "Trusted internet access".into(),
                source: "LAN".into(),
                destination: "WAN".into(),
                protocol: Protocol::Any,
                port: ANY.into(),
                action: Action::Allow,
                enabled: true,
                source_host: None,
                destination_host: None,
                source_address: None,
                destination_address: None,
                nat: None,
                log: false,
            }],
            ..Self::default()
        }
    }

    /// The four-zone layout the console was prototyped against. Used by
    /// `lignite daemon --demo` and by the test suite.
    pub fn demo() -> Self {
        let mut c = Self::starter("enp1s0f0", "enp1s0f1", "192.168.10.1/24");
        let vlan = |name: &str, id: u16, third: u8| Network {
            name: name.into(),
            kind: NetworkKind::Lan,
            interface: "enp1s0f1".into(),
            vlan: Some(id),
            address: Some(format!("192.168.{third}.1/24")),
            gateway: None,
            mtu: None,
            dhcp: Some(DhcpServer {
                start: format!("192.168.{third}.100"),
                end: format!("192.168.{third}.249"),
                lease_hours: 4,
            }),
            management: false,
            ping: true,
            ipv6: true,
        };
        c.networks.push(vlan("Guest", 20, 20));
        c.networks.push(vlan("IoT", 30, 30));
        let host = |id: &str, name: &str, address: &str, zone: &str, position: [f64; 3]| Host {
            id: id.into(),
            name: name.into(),
            address: address.into(),
            zone: zone.into(),
            mac: None,
            position,
        };
        c.hosts = vec![
            host("remote-admin", "Remote administrator", "198.51.100.10", "WAN", [-6.0, 0.4, -1.3]),
            host("app-server", "Application server", "192.168.10.20", "LAN", [4.0, 0.4, -2.4]),
            host("workstation", "Workstation", "192.168.10.30", "LAN", [6.0, 0.4, -3.0]),
        ];
        let rule = |id: &str, name: &str, s: &str, d: &str, protocol: Protocol, port: &str, action: Action| Rule {
            id: id.into(),
            name: name.into(),
            source: s.into(),
            destination: d.into(),
            protocol,
            port: port.into(),
            action,
            enabled: true,
            source_host: None,
            destination_host: None,
            source_address: None,
            destination_address: None,
            nat: None,
            log: false,
        };
        c.rules = vec![
            rule("01", "Trusted internet access", "LAN", "WAN", Protocol::Any, ANY, Action::Allow),
            rule("02", "Guest web access", "Guest", "WAN", Protocol::Tcp, "443", Action::Allow),
            rule("03", "Isolate guest network", "Guest", "LAN", Protocol::Any, ANY, Action::Block),
            rule("04", "IoT DNS resolution", "IoT", "WAN", Protocol::Udp, "53", Action::Allow),
            rule("05", "Guest admin access", "Guest", "LAN", Protocol::Tcp, "443", Action::Allow),
        ];
        c
    }
}
